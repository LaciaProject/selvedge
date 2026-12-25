//! The web dashboard's listener (RFC 0003 §5): its own origin, served by the
//! API process. It serves the dashboard's files, logs people in (OpenID
//! Connect, or an API token), and hands `/client/v4` and `/tail/v1` requests
//! to the same handlers as the public listener, with the caller taken from
//! the session cookie instead of a Bearer token.

mod files;
pub mod oidc;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::extract::{Query, Request, State as AxState};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use selvedge_store::Principal;
use selvedge_store::dash::{SessionOwner, SessionStart};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower::ServiceExt;

use crate::api::{DashCaller, State as ApiStateRef};
use crate::error::{ApiError, ApiResult, ok};

pub use oidc::OidcConfig;

pub struct DashConfig {
    /// The dashboard's public URL (`https://dash.example.com`): its origin is
    /// what requests must come from, and OpenID Connect redirects back to it.
    pub url: url::Url,
    /// The built dashboard (`dash/dist`), if installed.
    pub static_dir: Option<std::path::PathBuf>,
    pub token_login: bool,
    pub auto_create_account: bool,
    pub session_idle: Duration,
    pub session_max: Duration,
    pub oidc: Option<OidcConfig>,
}

pub struct Dash {
    cfg: DashConfig,
    /// `scheme://host[:port]`, as browsers send it in `Origin`.
    origin: String,
    secure: bool,
    oidc: Option<oidc::Provider>,
    api: ApiStateRef,
    /// The API's handlers, as the public listener has them.
    api_router: Router,
}

type State = Arc<Dash>;

/// Marks requests from the dashboard's own code: a cross-site form or tag
/// cannot set it.
const DASH_HEADER: &str = "x-selvedge-dash";
const LOGIN_TTL: Duration = Duration::from_secs(600);

impl Dash {
    pub fn new(cfg: DashConfig, api: ApiStateRef) -> Result<Arc<Self>> {
        let origin = cfg.url.origin().ascii_serialization();
        anyhow::ensure!(origin != "null", "the dashboard URL {} has no origin", cfg.url);
        let secure = cfg.url.scheme() == "https";
        if !secure && !matches!(cfg.url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
            tracing::warn!(url = %cfg.url, "the dashboard URL is not https: its cookies are not Secure");
        }
        let oidc = cfg.oidc.clone().map(oidc::Provider::new).transpose()?;
        let api_router = crate::api::router(api.clone());
        Ok(Arc::new(Self { origin, secure, oidc, api, api_router, cfg }))
    }

    fn redirect_uri(&self) -> String {
        format!("{}/auth/callback", self.origin)
    }

    fn access_idp_redirect_uri(&self) -> String {
        format!("{}/auth/access/idp/callback", self.origin)
    }

    fn cookie_name(&self, base: &str) -> String {
        // __Host-: Secure, Path=/, no Domain; the browser holds us to it.
        if self.secure { format!("__Host-selvedge-{base}") } else { format!("selvedge-{base}") }
    }

    fn set_cookie(&self, base: &str, value: &str, max_age: Duration) -> HeaderValue {
        let secure = if self.secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
            self.cookie_name(base),
            max_age.as_secs()
        ))
        .expect("cookie values are hex or base64url")
    }

    fn cookie<'a>(&self, headers: &'a HeaderMap, base: &str) -> Option<&'a str> {
        let name = self.cookie_name(base);
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }

    /// The caller behind the session cookie, if it holds a live session.
    async fn caller(&self, headers: &HeaderMap) -> Result<Option<DashCaller>> {
        let Some(value) = self.cookie(headers, "session") else { return Ok(None) };
        Ok(match self.api.db.session(value, self.cfg.session_idle).await? {
            None => None,
            Some(SessionOwner::Token { id, name, principal }) => {
                Some(DashCaller { principal, user: None, token_id: Some(id), token_name: Some(name) })
            }
            Some(SessionOwner::User(user)) => {
                // Memberships and roles are read on each request, so changes
                // take effect at once.
                let principal = if user.admin {
                    Principal::Admin
                } else {
                    let roles = self.api.db.user_accounts(&user).await?;
                    let accounts = roles.keys().cloned().collect();
                    Principal::User { id: user.id.clone(), accounts, roles }
                };
                Some(DashCaller { principal, user: Some(user), token_id: None, token_name: None })
            }
        })
    }

    /// Requests that act must come from the dashboard's own pages.
    fn check_origin(&self, headers: &HeaderMap) -> ApiResult<()> {
        match headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
            Some(o) if o == self.origin => Ok(()),
            _ => Err(ApiError::new(StatusCode::FORBIDDEN, 10000, "Cross-origin request refused")),
        }
    }

    fn check_request(&self, req: &Request) -> ApiResult<()> {
        if req.headers().get(DASH_HEADER).is_none_or(|v| v != "1") {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                10000,
                format!("Missing the {DASH_HEADER} header"),
            ));
        }
        if !matches!(*req.method(), Method::GET | Method::HEAD) {
            self.check_origin(req.headers())?;
        }
        Ok(())
    }
}

pub fn router(dash: State) -> Router {
    Router::new()
        .route("/auth/config", get(config))
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/access/authorize", get(access_authorize))
        .route("/auth/access/idp/login", get(access_idp_login))
        .route("/auth/access/idp/callback", get(access_idp_callback))
        .route("/auth/access/launcher", get(access_launcher))
        .route("/auth/token", post(token_login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .fallback(files::serve)
        .layer(axum::middleware::from_fn_with_state(dash.clone(), front))
        .with_state(dash)
}

/// Every request: the API's paths go to the API's handlers with the session's
/// caller, the rest to the routes above; all answers get the security headers.
async fn front(AxState(d): AxState<State>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let resp = if path == "/client/v4" || path.starts_with("/client/v4/") {
        // The only way in here is the session cookie.
        req.headers_mut().remove(header::AUTHORIZATION);
        match d.check_request(&req) {
            Err(e) => e.into_response(),
            Ok(()) => match d.caller(req.headers()).await {
                Err(e) => ApiError::from(e).into_response(),
                Ok(None) => ApiError::unauthorized().into_response(),
                Ok(Some(caller)) => {
                    let method = req.method().clone();
                    let who = caller.user.as_ref().map(|u| (u.id.clone(), u.email.clone()));
                    req.extensions_mut().insert(caller);
                    d.forwarded(&mut req);
                    let resp = api(&d, req).await;
                    // RFC 0003 §4.5: who changed what from the dashboard.
                    if !matches!(method, Method::GET | Method::HEAD) {
                        let (user, email) = who.unzip();
                        tracing::info!(
                            %method, path, status = resp.status().as_u16(), user, email = email.flatten(),
                            "dashboard change"
                        );
                    }
                    resp
                }
            },
        }
    } else if path.starts_with("/d1/v1/transfers/") {
        // D1 import and export files: the path's token is the credential.
        // Downloads are navigations, which send no Origin.
        match req.method() {
            &Method::GET | &Method::HEAD => api(&d, req).await,
            _ => match d.check_origin(req.headers()) {
                Err(e) => e.into_response(),
                Ok(()) => api(&d, req).await,
            },
        }
    } else if path.starts_with("/tail/v1/") {
        // A WebSocket: browsers cannot add headers to it, but they do send
        // its Origin. The path's token is what grants access.
        match d.check_origin(req.headers()) {
            Err(e) => e.into_response(),
            Ok(()) => api(&d, req).await,
        }
    } else {
        if matches!(path.as_str(), "/auth/me" | "/auth/token" | "/auth/logout") {
            if let Err(e) = d.check_request(&req) {
                return with_headers(&d, e.into_response(), true);
            }
        }
        next.run(req).await
    };
    let private = path.starts_with("/client/v4") || path.starts_with("/auth/");
    with_headers(&d, resp, private)
}

impl Dash {
    /// The API builds URLs (the tail WebSocket) from these: make them the
    /// dashboard's, whatever proxies are in between.
    fn forwarded(&self, req: &mut Request) {
        let h = req.headers_mut();
        if let Some(host) = self.cfg.url.host_str() {
            let host = match self.cfg.url.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_owned(),
            };
            if let Ok(v) = HeaderValue::from_str(&host) {
                h.insert("x-forwarded-host", v);
            }
        }
        h.insert("x-forwarded-proto", HeaderValue::from_static(if self.secure { "https" } else { "http" }));
    }
}

async fn api(d: &Dash, req: Request) -> Response {
    match d.api_router.clone().oneshot(req).await {
        Ok(r) => r,
        Err(e) => match e {},
    }
}

fn with_headers(d: &Dash, mut resp: Response, private: bool) -> Response {
    let ws = d.origin.replacen("http", "ws", 1);
    let csp = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
         font-src 'self'; connect-src 'self' {ws}; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; \
         form-action 'self'"
    );
    let h = resp.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&csp).expect("ASCII"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    h.insert("cross-origin-opener-policy", HeaderValue::from_static("same-origin"));
    if private {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}

// ---- login ----

async fn config(AxState(d): AxState<State>) -> Response {
    ok(json!({
        "oidc": d.oidc.as_ref().map(|p| json!({ "name": p.cfg.name })),
        "token_login": d.cfg.token_login,
        "auto_create_account": d.cfg.auto_create_account,
        // For showing Workers' workers.dev-style URLs.
        "workers_dev_zone": d.api.workers_dev_zone,
        "dash_url": d.origin,
    }))
}

/// The login in progress, sealed into a short-lived cookie between leaving
/// for the provider and coming back.
#[derive(Serialize, Deserialize)]
struct Pending {
    state: String,
    nonce: String,
    verifier: String,
    return_to: String,
    expires: i64,
}

const LOGIN_AAD: &str = "selvedge-dash-login";

#[derive(Deserialize)]
struct LoginQuery {
    return_to: Option<String>,
}

/// Only a path on this site: never `//elsewhere` or a URL.
fn safe_return(to: Option<&str>) -> String {
    match to {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && (!p.starts_with("/auth/")
                    || p.starts_with("/auth/access/authorize?")
                    || p == "/auth/access/launcher") =>
        {
            p.to_owned()
        }
        _ => "/".to_owned(),
    }
}

/// Back to the login page, which explains `error` in the reader's language.
fn login_failed(error: &str) -> Response {
    Redirect::to(&format!("/login?error={error}")).into_response()
}

async fn login(AxState(d): AxState<State>, Query(q): Query<LoginQuery>) -> Response {
    let Some(p) = &d.oidc else { return login_failed("oidc_disabled") };
    let pending = Pending {
        state: oidc::random_token(),
        nonce: oidc::random_token(),
        verifier: oidc::random_token(),
        return_to: safe_return(q.return_to.as_deref()),
        expires: unix_now() + LOGIN_TTL.as_secs() as i64,
    };
    let url =
        match p.authorization_url(&d.redirect_uri(), &pending.state, &pending.nonce, &pending.verifier).await
        {
            Ok(u) => u,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "OIDC provider unavailable");
                return login_failed("provider_unavailable");
            }
        };
    let sealed = match d.api.secrets.seal(&serde_json::to_vec(&pending).expect("serializable"), LOGIN_AAD) {
        Ok(s) => s,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let cookie = d.set_cookie("login", &base64url(&sealed), LOGIN_TTL);
    ([(header::SET_COOKIE, cookie)], Redirect::to(&url)).into_response()
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

async fn callback(
    AxState(d): AxState<State>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let clear = d.set_cookie("login", "", Duration::ZERO);
    let resp = match finish_login(&d, &headers, &q).await {
        Ok((session, return_to)) => (
            [(header::SET_COOKIE, d.set_cookie("session", &session, d.cfg.session_max))],
            Redirect::to(&return_to),
        )
            .into_response(),
        Err(code) => login_failed(code),
    };
    let mut resp = resp;
    resp.headers_mut().append(header::SET_COOKIE, clear);
    resp
}

async fn finish_login(
    d: &Dash,
    headers: &HeaderMap,
    q: &CallbackQuery,
) -> std::result::Result<(String, String), &'static str> {
    let p = d.oidc.as_ref().ok_or("oidc_disabled")?;
    if let Some(e) = &q.error {
        tracing::warn!(
            error = e,
            description = q.error_description.as_deref(),
            "the OIDC provider refused the login"
        );
        return Err(if e == "access_denied" { "access_denied" } else { "provider_error" });
    }
    let pending: Pending = d
        .cookie(headers, "login")
        .and_then(unbase64url)
        .and_then(|sealed| d.api.secrets.open(&sealed, LOGIN_AAD).ok())
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .ok_or("login_expired")?;
    if pending.expires < unix_now() {
        return Err("login_expired");
    }
    if q.state.as_deref() != Some(pending.state.as_str()) {
        tracing::warn!("OIDC callback with a state that does not match the login's");
        return Err("login_expired");
    }
    let code = q.code.as_deref().ok_or("provider_error")?;
    let id = p.finish(code, &d.redirect_uri(), &pending.verifier, &pending.nonce).await.map_err(|e| {
        tracing::error!(error = %format!("{e:#}"), "OIDC login failed");
        "login_failed"
    })?;
    let issuer = p.cfg.issuer.as_str();
    let admin = id.is_admin(&p.cfg);
    let user = d
        .api
        .db
        .login_user(&selvedge_store::dash::Login {
            issuer,
            subject: &id.subject,
            email: id.email.as_deref(),
            email_verified: id.email_verified || p.cfg.trust_unverified_email,
            name: id.name.as_deref(),
            admin,
            groups: &id.groups,
            auto_create_account: d.cfg.auto_create_account,
        })
        .await
        .map_err(server_error)?;
    let session = d
        .api
        .db
        .create_session(SessionStart::User(&user.id), d.cfg.session_max)
        .await
        .map_err(server_error)?;
    tracing::info!(user = user.id, email = user.email.as_deref(), admin, "dashboard login");
    Ok((session, pending.return_to))
}

fn server_error(e: anyhow::Error) -> &'static str {
    tracing::error!(error = %format!("{e:#}"), "dashboard login failed");
    "server_error"
}

#[derive(Deserialize)]
struct AccessAuthorizeQuery {
    app: String,
    redirect: String,
    method: Option<String>,
}

#[derive(Deserialize)]
struct AccessIdpLoginQuery {
    app: String,
    idp: String,
    redirect: String,
}

#[derive(Serialize, Deserialize)]
struct PendingAccessIdp {
    app_id: String,
    idp_id: String,
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
    expires: i64,
}

const ACCESS_IDP_AAD: &str = "selvedge-access-idp-login";

fn pct(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn access_denied_page(app_name: &str, email: Option<&str>, reason: &str) -> Response {
    let who = email.map(html_escape).unwrap_or_else(|| "unknown".into());
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Access Denied</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;background:#0f1117;color:#e5e7eb;\
         display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:24px}}\
         .card{{max-width:440px;width:100%;background:#181b23;border:1px solid #2b3040;\
         border-radius:12px;padding:28px}}h1{{margin:0 0 8px;font-size:20px}}\
         p{{margin:8px 0;color:#9ca3af;font-size:14px;line-height:1.5}}\
         code{{background:#11131a;padding:2px 6px;border-radius:4px;color:#e5e7eb}}</style></head>\
         <body><div class=\"card\"><h1>Access Denied</h1>\
         <p>You are not authorized to access <strong>{}</strong>.</p>\
         <p>Signed in as <code>{}</code></p>\
         <p>{}</p></div></body></html>",
        html_escape(app_name),
        who,
        html_escape(reason)
    );
    (StatusCode::FORBIDDEN, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

fn idp_type_label(t: selvedge_store::access::IdpType) -> &'static str {
    match t {
        selvedge_store::access::IdpType::Oidc => "OIDC",
        selvedge_store::access::IdpType::Oauth2 => "OAuth 2.0",
        selvedge_store::access::IdpType::Github => "GitHub",
        selvedge_store::access::IdpType::Google => "Google",
    }
}

fn access_idp_chooser_page(
    app: &selvedge_store::access::AccessApp,
    redirect: &str,
    custom_idps: &[selvedge_store::access::IdentityProvider],
    platform_name: Option<&str>,
) -> Response {
    let mut buttons = String::new();
    for idp in custom_idps {
        let href = format!(
            "/auth/access/idp/login?app={}&idp={}&redirect={}",
            pct(&app.id),
            pct(&idp.id),
            pct(redirect)
        );
        buttons.push_str(&format!(
            "<a class=\"btn\" href=\"{}\"><span class=\"name\">{}</span><span class=\"tag\">{}</span></a>",
            html_escape(&href),
            html_escape(&idp.name),
            idp_type_label(idp.provider_type),
        ));
    }
    if let Some(name) = platform_name {
        let href =
            format!("/auth/access/authorize?app={}&redirect={}&method=platform", pct(&app.id), pct(redirect));
        buttons.push_str(&format!(
            "<a class=\"btn\" href=\"{}\"><span class=\"name\">{}</span><span class=\"tag\">Platform SSO</span></a>",
            html_escape(&href),
            html_escape(name),
        ));
    }
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Sign in — {}</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;background:#0f1117;color:#e5e7eb;\
         display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:24px}}\
         .card{{max-width:440px;width:100%;background:#181b23;border:1px solid #2b3040;\
         border-radius:14px;padding:28px;box-shadow:0 12px 32px rgba(0,0,0,.35)}}\
         .eyebrow{{font-size:11px;font-weight:600;letter-spacing:.08em;text-transform:uppercase;\
         color:#f59e0b;margin:0 0 8px}}h1{{margin:0 0 6px;font-size:21px;font-weight:600}}\
         .sub{{margin:0 0 20px;color:#9ca3af;font-size:13px;word-break:break-all}}\
         .list{{display:flex;flex-direction:column;gap:10px}}\
         .btn{{display:flex;align-items:center;justify-content:space-between;gap:12px;\
         padding:12px 14px;border-radius:10px;background:#11131a;border:1px solid #2b3040;\
         color:#f3f4f6;text-decoration:none;font-size:14px;font-weight:500;transition:border-color .15s,background .15s}}\
         .btn:hover{{border-color:#f59e0b;background:#1d2230}}\
         .tag{{font-size:11px;color:#9ca3af;background:#181b23;border:1px solid #2b3040;\
         padding:2px 8px;border-radius:999px;white-space:nowrap}}</style></head>\
         <body><div class=\"card\"><p class=\"eyebrow\">Selvedge Access</p>\
         <h1>{}</h1><p class=\"sub\">{}</p>\
         <div class=\"list\">{}</div></div></body></html>",
        html_escape(&app.name),
        html_escape(&app.name),
        html_escape(&app.domain),
        buttons,
    );
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

fn app_allows_idp(app: &selvedge_store::access::AccessApp, idp_id: &str) -> bool {
    app.allowed_idps.is_empty() || app.allowed_idps.iter().any(|x| x == idp_id)
}

struct AccessLoginActor<'a> {
    sub: &'a str,
    email: Option<&'a str>,
    name: Option<&'a str>,
    groups: &'a [String],
    idp_id: Option<&'a str>,
    idp_name: Option<&'a str>,
}

fn header_client_ip(headers: &HeaderMap) -> Option<String> {
    for key in ["cf-connecting-ip", "x-forwarded-for", "x-real-ip"] {
        if let Some(raw) = headers.get(key).and_then(|v| v.to_str().ok()) {
            let first = raw.split(',').next().map(str::trim).unwrap_or("");
            if !first.is_empty() {
                return Some(first.to_owned());
            }
        }
    }
    None
}

async fn issue_access_redirect(
    d: &Dash,
    headers: &HeaderMap,
    app: &selvedge_store::access::AccessApp,
    redirect_url: &url::Url,
    actor: AccessLoginActor<'_>,
) -> Response {
    let groups_table = match app.account_id.parse::<selvedge_core::AccountId>() {
        Ok(acct) => match d.api.db.list_access_groups(&acct).await {
            Ok(g) => g,
            Err(e) => return ApiError::from(e).into_response(),
        },
        Err(_) => Vec::new(),
    };
    let outcome = crate::access::evaluate_app(
        app,
        &crate::access::EvalContext {
            identity: Some(crate::access::UserIdentity {
                email: actor.email,
                groups: actor.groups,
                idp_id: actor.idp_id,
            }),
            groups_table: &groups_table,
            ..Default::default()
        },
    );
    let client_ip = header_client_ip(headers);
    let user_agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(str::to_owned);
    match outcome {
        crate::access::EvalOutcome::AllowUser { ref policy_name, .. }
        | crate::access::EvalOutcome::Bypass { ref policy_name, .. } => {
            let key = match crate::access::ensure_active_key(&d.api.db, &d.api.secrets).await {
                Ok(k) => k,
                Err(e) => return ApiError::from(e).into_response(),
            };
            let now = crate::access::unix_now();
            let duration = crate::access::effective_session_duration(app, &outcome);
            let exp = now + duration as i64;
            let sid = selvedge_core::new_uuid_v7();
            let claims = crate::access::AccessClaims {
                aud: vec![app.aud.clone()],
                sub: actor.sub.to_owned(),
                sid: Some(sid.clone()),
                email: actor.email.map(str::to_owned),
                groups: actor.groups.to_vec(),
                idp_id: actor.idp_id.map(str::to_owned),
                common_name: None,
                iss: d.origin.clone(),
                iat: now,
                exp,
                token_type: "app".into(),
            };
            let jwt = match crate::access::sign_jwt(&key, &claims) {
                Ok(t) => t,
                Err(e) => return ApiError::from(e).into_response(),
            };
            let (device_os, device_browser, device_type) =
                crate::access::parse_user_agent(user_agent.as_deref());
            let _ = d
                .api
                .db
                .create_access_session(&selvedge_store::access::NewAccessSessionInput {
                    id: sid,
                    account_id: app.account_id.clone(),
                    app_id: app.id.clone(),
                    app_name: app.name.clone(),
                    app_domain: app.domain.clone(),
                    user_email: actor.email.unwrap_or(actor.sub).to_owned(),
                    user_name: actor.name.map(str::to_owned),
                    user_sub: actor.sub.to_owned(),
                    idp_id: actor.idp_id.map(str::to_owned),
                    idp_name: actor.idp_name.map(str::to_owned),
                    client_ip: client_ip.clone(),
                    country: None,
                    user_agent,
                    device_os,
                    device_browser,
                    device_type,
                    expires_at_unix: exp,
                })
                .await;
            let mut rel = redirect_url.path().to_owned();
            if let Some(qs) = redirect_url.query() {
                rel.push('?');
                rel.push_str(qs);
            }
            let cb = format!(
                "{}/cdn-cgi/access/callback?token={}&redirect={}",
                redirect_url.origin().ascii_serialization(),
                pct(&jwt),
                pct(&rel)
            );
            let _ = d
                .api
                .db
                .insert_access_auth_logs(&[selvedge_store::access::AccessAuthLogInput {
                    account_id: app.account_id.clone(),
                    app_id: Some(app.id.clone()),
                    app_name: app.name.clone(),
                    domain: app.domain.clone(),
                    event_type: "login".into(),
                    outcome: "allow".into(),
                    user_email: actor.email.map(str::to_owned),
                    idp_id: actor.idp_id.map(str::to_owned),
                    service_token_id: None,
                    policy_name: Some(policy_name.clone()),
                    client_ip: client_ip.clone(),
                    country: None,
                }])
                .await;
            tracing::info!(
                app = %app.id,
                domain = %app.domain,
                user = %actor.sub,
                email = actor.email,
                idp_id = actor.idp_id,
                "access login granted"
            );
            ([(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"))], Redirect::to(&cb))
                .into_response()
        }
        crate::access::EvalOutcome::Deny { reason, policy_name, .. } => {
            let _ = d
                .api
                .db
                .insert_access_auth_logs(&[selvedge_store::access::AccessAuthLogInput {
                    account_id: app.account_id.clone(),
                    app_id: Some(app.id.clone()),
                    app_name: app.name.clone(),
                    domain: app.domain.clone(),
                    event_type: "login".into(),
                    outcome: "deny".into(),
                    user_email: actor.email.map(str::to_owned),
                    idp_id: actor.idp_id.map(str::to_owned),
                    service_token_id: None,
                    policy_name,
                    client_ip,
                    country: None,
                }])
                .await;
            tracing::info!(
                app = %app.id,
                domain = %app.domain,
                user = %actor.sub,
                email = actor.email,
                idp_id = actor.idp_id,
                %reason,
                "access login denied"
            );
            access_denied_page(&app.name, actor.email, &reason)
        }
        crate::access::EvalOutcome::Unauthenticated
        | crate::access::EvalOutcome::AllowServiceToken { .. } => {
            access_denied_page(&app.name, actor.email, "Access policy denied this request.")
        }
    }
}

/// Entry point for Selvedge Access authentication (RFC 0005, RFC 0009).
/// Supports per-app Identity Provider selection, `auto_redirect_to_identity`,
/// tenant-managed OAuth/OIDC clients, and platform OIDC SSO.
async fn access_authorize(
    AxState(d): AxState<State>,
    headers: HeaderMap,
    Query(q): Query<AccessAuthorizeQuery>,
) -> Response {
    let app = match d.api.db.get_access_app_by_id(&q.app).await {
        Ok(Some(a)) if a.enabled => a,
        Ok(_) => return (StatusCode::NOT_FOUND, "Access application not found").into_response(),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let Ok(redirect_url) = url::Url::parse(&q.redirect) else {
        return (StatusCode::BAD_REQUEST, "Invalid redirect URL").into_response();
    };
    if !crate::access::url_matches_app(&app, &redirect_url) {
        return (StatusCode::BAD_REQUEST, "Redirect URL does not match application domain").into_response();
    }

    let custom_idps: Vec<_> = match d.api.db.list_enabled_access_idps_for_account(&app.account_id).await {
        Ok(list) => list.into_iter().filter(|idp| app_allows_idp(&app, &idp.id)).collect(),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let platform_name =
        d.oidc.as_ref().filter(|_| app_allows_idp(&app, "platform")).map(|p| p.cfg.name.as_str());

    // Explicit method selection from chooser page or return_to callback.
    if let Some(method) = q.method.as_deref() {
        if method == "platform" {
            if platform_name.is_none() {
                return access_denied_page(
                    &app.name,
                    None,
                    "Platform SSO is not enabled for this application.",
                );
            }
            return continue_platform_access_login(&d, &headers, &app, &q.redirect, &redirect_url).await;
        }
        if custom_idps.iter().any(|idp| idp.id == method) {
            let loc = format!(
                "/auth/access/idp/login?app={}&idp={}&redirect={}",
                pct(&app.id),
                pct(method),
                pct(&q.redirect)
            );
            return Redirect::to(&loc).into_response();
        }
        return access_denied_page(&app.name, None, "Selected identity provider is not allowed.");
    }

    let total = custom_idps.len() + usize::from(platform_name.is_some());
    if total == 0 {
        return access_denied_page(
            &app.name,
            None,
            "No identity provider is configured or allowed for this application.",
        );
    }
    if custom_idps.is_empty() {
        return continue_platform_access_login(&d, &headers, &app, &q.redirect, &redirect_url).await;
    }
    if total == 1 && app.auto_redirect_to_identity {
        let idp = &custom_idps[0];
        let loc = format!(
            "/auth/access/idp/login?app={}&idp={}&redirect={}",
            pct(&app.id),
            pct(&idp.id),
            pct(&q.redirect)
        );
        return Redirect::to(&loc).into_response();
    }
    access_idp_chooser_page(&app, &q.redirect, &custom_idps, platform_name)
}

async fn continue_platform_access_login(
    d: &Dash,
    headers: &HeaderMap,
    app: &selvedge_store::access::AccessApp,
    raw_redirect: &str,
    redirect_url: &url::Url,
) -> Response {
    let user = match d.caller(headers).await {
        Ok(Some(caller)) => caller.user,
        Ok(None) => None,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let Some(user) = user else {
        let return_to = format!(
            "/auth/access/authorize?app={}&redirect={}&method=platform",
            pct(&app.id),
            pct(raw_redirect)
        );
        if d.oidc.is_some() {
            return Redirect::to(&format!("/auth/login?return_to={}", pct(&return_to))).into_response();
        }
        return access_denied_page(
            &app.name,
            None,
            "OpenID Connect single sign-on is not configured on this platform.",
        );
    };
    let idp_name = d.oidc.as_ref().map(|p| p.cfg.name.as_str()).or(Some("Platform SSO"));
    issue_access_redirect(
        d,
        headers,
        app,
        redirect_url,
        AccessLoginActor {
            sub: &user.id,
            email: user.email.as_deref(),
            name: user.name.as_deref(),
            groups: &user.groups,
            idp_id: Some("platform"),
            idp_name,
        },
    )
    .await
}

/// Starts an authorization code flow against a tenant-managed custom OAuth/OIDC IdP.
async fn access_idp_login(AxState(d): AxState<State>, Query(q): Query<AccessIdpLoginQuery>) -> Response {
    let app = match d.api.db.get_access_app_by_id(&q.app).await {
        Ok(Some(a)) if a.enabled => a,
        Ok(_) => return (StatusCode::NOT_FOUND, "Access application not found").into_response(),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let Ok(redirect_url) = url::Url::parse(&q.redirect) else {
        return (StatusCode::BAD_REQUEST, "Invalid redirect URL").into_response();
    };
    if !crate::access::url_matches_app(&app, &redirect_url) {
        return (StatusCode::BAD_REQUEST, "Redirect URL does not match application domain").into_response();
    }
    if !app_allows_idp(&app, &q.idp) {
        return access_denied_page(&app.name, None, "Identity provider is not allowed for this application.");
    }
    let idp = match d.api.db.get_access_idp_secret_by_id(&q.idp).await {
        Ok(Some(p)) if p.provider.enabled && p.provider.account_id == app.account_id => p,
        Ok(_) => return access_denied_page(&app.name, None, "Identity provider not found or disabled."),
        Err(e) => return ApiError::from(e).into_response(),
    };

    let pending = PendingAccessIdp {
        app_id: app.id.clone(),
        idp_id: idp.provider.id.clone(),
        redirect: q.redirect,
        state: oidc::random_token(),
        nonce: oidc::random_token(),
        verifier: oidc::random_token(),
        expires: unix_now() + LOGIN_TTL.as_secs() as i64,
    };
    let auth_url = match crate::access::idp_authorization_url(
        &idp,
        &d.api.secrets,
        &d.access_idp_redirect_uri(),
        &pending.state,
        &pending.nonce,
        &pending.verifier,
    )
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!(idp = %idp.provider.id, error = %format!("{e:#}"), "custom Access IdP unavailable");
            return access_denied_page(
                &app.name,
                None,
                "Identity provider is currently unavailable. Please contact your administrator.",
            );
        }
    };
    let sealed =
        match d.api.secrets.seal(&serde_json::to_vec(&pending).expect("serializable"), ACCESS_IDP_AAD) {
            Ok(s) => s,
            Err(e) => return ApiError::from(e).into_response(),
        };
    let cookie = d.set_cookie("access-idp", &base64url(&sealed), LOGIN_TTL);
    ([(header::SET_COOKIE, cookie)], Redirect::to(&auth_url)).into_response()
}

/// Unified OAuth 2.0 / OIDC callback for tenant-managed custom Access Identity Providers.
async fn access_idp_callback(
    AxState(d): AxState<State>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let clear = d.set_cookie("access-idp", "", Duration::ZERO);
    let mut resp = finish_access_idp_callback(&d, &headers, &q).await;
    resp.headers_mut().append(header::SET_COOKIE, clear);
    resp
}

async fn finish_access_idp_callback(d: &Dash, headers: &HeaderMap, q: &CallbackQuery) -> Response {
    if let Some(err) = &q.error {
        let desc = q.error_description.as_deref().unwrap_or(err.as_str());
        tracing::warn!(error = %err, description = %desc, "custom Access IdP refused login");
        return access_denied_page("Selvedge Access", None, desc);
    }
    let Some(pending) = d
        .cookie(headers, "access-idp")
        .and_then(unbase64url)
        .and_then(|sealed| d.api.secrets.open(&sealed, ACCESS_IDP_AAD).ok())
        .and_then(|plain| serde_json::from_slice::<PendingAccessIdp>(&plain).ok())
    else {
        return access_denied_page("Selvedge Access", None, "Login session expired. Please try again.");
    };
    if pending.expires < unix_now() || q.state.as_deref() != Some(pending.state.as_str()) {
        return access_denied_page(
            "Selvedge Access",
            None,
            "Login state mismatch or expired. Please try again.",
        );
    }
    let Some(code) = q.code.as_deref() else {
        return access_denied_page(
            "Selvedge Access",
            None,
            "Missing authorization code from identity provider.",
        );
    };
    let app = match d.api.db.get_access_app_by_id(&pending.app_id).await {
        Ok(Some(a)) if a.enabled => a,
        Ok(_) => return access_denied_page("Selvedge Access", None, "Access application not found."),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let Ok(redirect_url) = url::Url::parse(&pending.redirect) else {
        return access_denied_page(&app.name, None, "Invalid redirect URL.");
    };
    if !crate::access::url_matches_app(&app, &redirect_url) {
        return access_denied_page(&app.name, None, "Redirect URL no longer matches application domain.");
    }
    let idp = match d.api.db.get_access_idp_secret_by_id(&pending.idp_id).await {
        Ok(Some(p)) if p.provider.enabled && p.provider.account_id == app.account_id => p,
        Ok(_) => return access_denied_page(&app.name, None, "Identity provider not found or disabled."),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let idp_user = match crate::access::idp_exchange_code(
        &idp,
        &d.api.secrets,
        code,
        &d.access_idp_redirect_uri(),
        &pending.verifier,
        &pending.nonce,
    )
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::error!(
                app = %app.id,
                idp = %idp.provider.id,
                error = %format!("{e:#}"),
                "custom Access IdP code exchange failed"
            );
            return access_denied_page(
                &app.name,
                None,
                "Failed to verify identity with the configured OAuth/OIDC provider.",
            );
        }
    };
    let sub = format!("{}:{}", idp.provider.id, idp_user.subject);
    issue_access_redirect(
        d,
        headers,
        &app,
        &redirect_url,
        AccessLoginActor {
            sub: &sub,
            email: idp_user.email.as_deref(),
            name: idp_user.name.as_deref(),
            groups: &idp_user.groups,
            idp_id: Some(&idp.provider.id),
            idp_name: Some(&idp.provider.name),
        },
    )
    .await
}

/// Cloudflare-Access-style App Launcher portal (`/auth/access/launcher`, RFC 0010).
/// Lists all enabled, launcher-visible Access applications across the signed-in user's accounts.
async fn access_launcher(AxState(d): AxState<State>, headers: HeaderMap) -> Response {
    let caller = match d.caller(&headers).await {
        Ok(Some(c)) => c,
        Ok(None) => {
            return Redirect::to(&format!("/login?return_to={}", pct("/auth/access/launcher")))
                .into_response();
        }
        Err(e) => return ApiError::from(e).into_response(),
    };
    let acct_filter: Option<Vec<String>> = match &caller.principal {
        Principal::Admin => None,
        _ => match d.api.db.accounts(&caller.principal).await {
            Ok(list) => Some(list.into_iter().map(|a| a.id.as_str().to_owned()).collect()),
            Err(e) => return ApiError::from(e).into_response(),
        },
    };
    let apps = match d.api.db.list_launcher_access_apps(acct_filter.as_deref()).await {
        Ok(list) => list,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let who = caller
        .user
        .as_ref()
        .and_then(|u| u.email.as_deref().or(u.name.as_deref()))
        .or(caller.token_name.as_deref())
        .unwrap_or("Signed in");
    let scheme = if d.secure { "https" } else { "http" };
    let cards = if apps.is_empty() {
        "<div class=\"empty\"><h2>No applications available</h2>\
         <p>No Access applications are currently enabled and marked visible in the App Launcher.</p></div>"
            .to_owned()
    } else {
        let mut out = String::from("<div class=\"grid\">");
        for app in &apps {
            let href = format!("{scheme}://{}", app.domain);
            let extra = if app.self_hosted_domains.is_empty() {
                String::new()
            } else {
                format!("<span class=\"pill\">+{} more</span>", app.self_hosted_domains.len())
            };
            out.push_str(&format!(
                "<a class=\"app\" href=\"{}\" target=\"_blank\" rel=\"noreferrer\">\
                 <div class=\"app-top\"><span class=\"app-name\">{}</span>{}</div>\
                 <div class=\"app-domain\">{}</div>\
                 <div class=\"app-foot\">Open application &#8599;</div></a>",
                html_escape(&href),
                html_escape(&app.name),
                extra,
                html_escape(&app.domain),
            ));
        }
        out.push_str("</div>");
        out
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Selvedge Access — App Launcher</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;background:#0f1117;color:#e5e7eb;\
         margin:0;min-height:100vh}}.wrap{{max-width:960px;margin:0 auto;padding:32px 20px}}\
         header{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;\
         padding-bottom:20px;border-bottom:1px solid #232837;margin-bottom:28px}}\
         .eyebrow{{font-size:11px;font-weight:600;letter-spacing:.08em;text-transform:uppercase;\
         color:#818cf8;margin:0 0 4px}}h1{{margin:0;font-size:24px;font-weight:600}}\
         .meta{{display:flex;align-items:center;gap:12px;font-size:13px;color:#9ca3af}}\
         .dash-link{{color:#e5e7eb;text-decoration:none;border:1px solid #2b3040;background:#181b23;\
         padding:6px 12px;border-radius:8px;font-size:13px}}.dash-link:hover{{border-color:#818cf8}}\
         .grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(260px,1fr));gap:16px}}\
         .app{{display:flex;flex-direction:column;gap:8px;padding:18px;border-radius:12px;\
         background:#181b23;border:1px solid #262b3b;color:inherit;text-decoration:none;\
         transition:border-color .15s,transform .15s}}.app:hover{{border-color:#818cf8;transform:translateY(-1px)}}\
         .app-top{{display:flex;align-items:center;justify-content:space-between;gap:8px}}\
         .app-name{{font-size:16px;font-weight:600;color:#f9fafb}}\
         .pill{{font-size:11px;color:#9ca3af;background:#11131a;border:1px solid #2b3040;\
         padding:2px 8px;border-radius:999px;white-space:nowrap}}\
         .app-domain{{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;\
         color:#9ca3af;word-break:break-all}}\
         .app-foot{{margin-top:auto;padding-top:10px;font-size:12px;color:#818cf8;font-weight:500}}\
         .empty{{background:#181b23;border:1px solid #262b3b;border-radius:12px;padding:36px;\
         text-align:center}}h2{{margin:0 0 8px;font-size:18px}}p{{margin:0;color:#9ca3af;font-size:14px}}</style></head>\
         <body><div class=\"wrap\"><header><div><p class=\"eyebrow\">Selvedge Zero Trust</p>\
         <h1>App Launcher</h1></div><div class=\"meta\"><span>{}</span>\
         <a class=\"dash-link\" href=\"/\">Dashboard</a></div></header>{}</div></body></html>",
        html_escape(who),
        cards,
    );
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

#[derive(Deserialize)]
struct TokenLogin {
    token: String,
}

async fn token_login(
    AxState(d): AxState<State>,
    crate::api::JsonBody(body): crate::api::JsonBody<TokenLogin>,
) -> ApiResult<Response> {
    if !d.cfg.token_login {
        return Err(ApiError::new(StatusCode::FORBIDDEN, 10000, "Logging in with a token is turned off"));
    }
    let token = body.token.trim();
    let Some(principal) = d.api.db.verify_token(token).await? else {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, 10000, "Invalid API token"));
    };
    if let Principal::Account { permissions, .. } = principal
        && !permissions.may_access_control_plane()
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            10000,
            "AI Gateway tokens cannot log in to the dashboard",
        ));
    }
    let session = d.api.db.create_session(SessionStart::Token(token), d.cfg.session_max).await?;
    Ok(([(header::SET_COOKIE, d.set_cookie("session", &session, d.cfg.session_max))], ok(json!({})))
        .into_response())
}

async fn logout(AxState(d): AxState<State>, headers: HeaderMap) -> ApiResult<Response> {
    let mut provider_logout = None;
    if let Some(value) = d.cookie(&headers, "session") {
        if let (Some(SessionOwner::User(_)), Some(p)) =
            (d.api.db.session(value, d.cfg.session_idle).await?, &d.oidc)
        {
            provider_logout = p.logout_url(&format!("{}/login", d.origin)).await;
        }
        d.api.db.end_session(value).await?;
    }
    Ok((
        [(header::SET_COOKIE, d.set_cookie("session", "", Duration::ZERO))],
        ok(json!({ "logout_url": provider_logout })),
    )
        .into_response())
}

/// Who is logged in, and which accounts they may use.
async fn me(AxState(d): AxState<State>, headers: HeaderMap) -> ApiResult<Response> {
    let caller = d.caller(&headers).await?.ok_or_else(ApiError::unauthorized)?;
    let accounts = d.api.db.accounts(&caller.principal).await?;
    let token_name = match (&caller.user, d.cookie(&headers, "session")) {
        (None, Some(v)) => match d.api.db.session(v, d.cfg.session_idle).await? {
            Some(SessionOwner::Token { name, .. }) => Some(name),
            _ => None,
        },
        _ => None,
    };
    let (token_scope, token_permissions) = match &caller.principal {
        Principal::Account { scope, permissions, .. } => (Some(*scope), Some(permissions)),
        _ => (None, None),
    };
    Ok(ok(json!({
        "user": caller.user,
        "groups": caller.user.as_ref().map(|u| u.groups.as_slice()).unwrap_or(&[]),
        "token": token_name.map(|name| json!({
            "name": name,
            "scope": token_scope,
            "permissions": token_permissions,
        })),
        "admin": caller.principal == Principal::Admin,
        "accounts": accounts
            .iter()
            .map(|a| json!({
                "id": a.id,
                "name": a.name,
                "subdomain": a.subdomain,
                "suspended": a.suspended,
                "role": caller.principal.role_for(&a.id),
            }))
            .collect::<Vec<_>>(),
    })))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn base64url(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn unbase64url(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn return_paths_stay_on_the_site() {
        use super::safe_return;
        assert_eq!(safe_return(Some("/workers/x?tab=logs")), "/workers/x?tab=logs");
        for bad in
            ["//evil.example.com", "https://evil.example.com", "/\\evil.example.com", "evil", "/auth/login"]
        {
            assert_eq!(safe_return(Some(bad)), "/", "{bad}");
        }
        assert_eq!(safe_return(None), "/");
    }
}
