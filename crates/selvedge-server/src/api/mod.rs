//! The control-plane API: Cloudflare's `/client/v4` subset and Selvedge's
//! internal endpoints for agents and gateways.

mod access;
mod accounts;
mod ai_gateway;
mod assets;
pub mod containers;
mod d1;
mod domains;
mod edge;
mod internal;
mod kv;
mod members;
mod notifications;
mod observability;
mod queues;
mod r2;

pub use r2::valid_bucket_name;
mod scripts;
mod tails;
mod versions;
mod workflows;
mod zones;

use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;
use selvedge_core::AccountId;
use selvedge_store::{Blobs, Db, Principal, SecretBox};

use crate::error::{ApiError, ApiResult};

pub struct ApiState {
    pub db: Db,
    pub blobs: Blobs,
    pub secrets: SecretBox,
    /// Shared secret for agents and gateways.
    pub internal_token: String,
    /// Zone for `<script>.<subdomain>.<zone>` hostnames, like workers.dev.
    pub workers_dev_zone: Option<String>,
    /// Zone for public bucket URLs, `pub-<id>.<zone>`, like r2.dev.
    pub r2_dev_zone: Option<String>,
    /// Dedicated AI Gateway hostname (e.g. `ai.example.com`, RFC 0014).
    pub ai_gateway_host: Option<String>,
    /// The gateway, for requests the API sends into account processes (D1).
    pub gateway_url: Option<String>,
    pub http: reqwest::Client,
    pub tails: std::sync::Arc<crate::tail::Hub>,
    /// The registry and limits, if containers are enabled (RFC 0002).
    pub containers: Option<containers::ContainersConfig>,
    /// Per-account Kubernetes Ingress / TLS reconciler, if enabled (RFC 0004).
    pub workers_ingress: Option<Arc<crate::ingress::WorkersIngressController>>,
    /// Dashboard public URL (`https://dash.example.com`), used for Access redirects (RFC 0005).
    pub dash_url: Option<String>,
    /// Platform-wide default per-account quotas (RFC 0006).
    pub default_quotas: selvedge_store::quotas::DefaultQuotas,
    /// Per-account daily persisted Workers Logs quota tracker (RFC 0013).
    pub observability_quota: Arc<crate::workers_obs::DailyLogQuotaTracker>,
}

impl ApiState {
    pub fn notify_workers_ingress(&self) {
        if let Some(c) = &self.workers_ingress {
            c.trigger();
        }
    }
}

pub type State = Arc<ApiState>;

/// Maximum upload size, matching Cloudflare's paid-plan script limit.
pub const MAX_UPLOAD: usize = 64 << 20;

pub fn router(state: State) -> Router {
    Router::new()
        .merge(access::routes())
        .merge(accounts::routes())
        .merge(ai_gateway::routes())
        .merge(members::routes())
        .merge(scripts::routes())
        .merge(assets::routes())
        .merge(tails::routes())
        .merge(workflows::routes())
        .merge(zones::routes())
        .merge(kv::routes())
        .merge(domains::routes())
        .merge(versions::routes())
        .merge(r2::routes())
        .merge(notifications::routes())
        .merge(d1::routes())
        .merge(edge::routes())
        .merge(observability::routes())
        .merge(queues::routes())
        .merge(containers::routes())
        .merge(internal::routes())
        .fallback(no_route)
        .method_not_allowed_fallback(no_method)
        .layer(axum::extract::DefaultBodyLimit::max(MAX_UPLOAD))
        .layer(axum::middleware::from_fn_with_state(state.clone(), guard_and_audit))
        .layer(axum::middleware::from_fn(|r, n| crate::metrics::layer("api", r, n)))
        .with_state(state)
}

/// Cloudflare's answer for a path it does not route.
async fn no_route(uri: axum::http::Uri) -> ApiError {
    ApiError::new(
        http::StatusCode::NOT_FOUND,
        7003,
        format!("Could not route to {}, perhaps your object identifier is invalid?", uri.path()),
    )
}

async fn no_method(method: axum::http::Method, uri: axum::http::Uri) -> ApiError {
    ApiError::new(
        http::StatusCode::METHOD_NOT_ALLOWED,
        10405,
        format!("Method {method} is not supported for {}", uri.path()),
    )
}

/// The caller: from the dashboard session if the dashboard listener found one
/// (see [`DashCaller`]), otherwise from `Authorization: Bearer <token>`.
pub struct Caller(pub Principal);

/// Who a request on the dashboard listener acts for, from its session cookie
/// (RFC 0003). That listener drops `Authorization` headers, and the public
/// listener never sets this, so each listener has exactly one way in.
#[derive(Clone, Debug)]
pub struct DashCaller {
    pub principal: Principal,
    /// The user, for a user's session (not a token's).
    pub user: Option<selvedge_store::dash::User>,
    /// Token id and name when the dashboard session was started from an API token.
    pub token_id: Option<String>,
    pub token_name: Option<String>,
}

impl FromRequestParts<State> for Caller {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &State) -> ApiResult<Self> {
        let principal = if let Some(d) = parts.extensions.get::<DashCaller>() {
            d.principal.clone()
        } else if let Some(t) = parts.extensions.get::<selvedge_store::VerifiedToken>() {
            t.principal.clone()
        } else {
            let token = parts
                .headers
                .get(http::header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .ok_or_else(ApiError::unauthorized)?;
            state.db.verify_token(token.trim()).await?.ok_or_else(ApiError::unauthorized)?
        };
        if let Err(msg) = principal.check_token_permission(parts.method.as_str(), parts.uri.path()) {
            return Err(ApiError::new(http::StatusCode::FORBIDDEN, 10044, msg));
        }
        Ok(Caller(principal))
    }
}

/// Resolves `{account}` and checks the caller may use it.
pub async fn account_access(state: &State, caller: &Caller, account: &str) -> ApiResult<AccountId> {
    let id: AccountId = account.parse().map_err(|_| ApiError::not_found("Account not found"))?;
    if !caller.0.may_access(&id) {
        return Err(ApiError::forbidden());
    }
    if state.db.account(&id).await?.is_none() {
        return Err(ApiError::not_found("Account not found"));
    }
    Ok(id)
}

#[derive(Clone, Copy)]
pub enum QuotaResource {
    Scripts,
    KvNamespaces,
    D1Databases,
    R2Buckets,
    Queues,
    AccessApps,
}

/// Checks whether creating another resource of `kind` would exceed the
/// account's effective quota (RFC 0006).
pub async fn enforce_quota(state: &State, account: &AccountId, kind: QuotaResource) -> ApiResult<()> {
    let overrides = state.db.account_quota_overrides(account).await?;
    let effective = selvedge_store::quotas::EffectiveQuotas::resolve(&overrides, &state.default_quotas);
    let (label, limit) = match kind {
        QuotaResource::Scripts => ("max_scripts", effective.max_scripts),
        QuotaResource::KvNamespaces => ("max_kv_namespaces", effective.max_kv_namespaces),
        QuotaResource::D1Databases => ("max_d1_databases", effective.max_d1_databases),
        QuotaResource::R2Buckets => ("max_r2_buckets", effective.max_r2_buckets),
        QuotaResource::Queues => ("max_queues", effective.max_queues),
        QuotaResource::AccessApps => ("max_access_apps", effective.max_access_apps),
    };
    let Some(limit) = limit else { return Ok(()) };
    let usage = state.db.account_usage(account).await?;
    let current = match kind {
        QuotaResource::Scripts => usage.scripts,
        QuotaResource::KvNamespaces => usage.kv_namespaces,
        QuotaResource::D1Databases => usage.d1_databases,
        QuotaResource::R2Buckets => usage.r2_buckets,
        QuotaResource::Queues => usage.queues,
        QuotaResource::AccessApps => usage.access_apps,
    };
    if current >= limit {
        return Err(ApiError::new(
            http::StatusCode::TOO_MANY_REQUESTS,
            10042,
            format!("Account quota exceeded: {label} ({current}/{limit})"),
        ));
    }
    Ok(())
}

/// Enforces account suspension (RFC 0006), RBAC / token-scope write guards,
/// and persistent audit logging for mutating `/client/v4` requests (RFC 0007).
async fn guard_and_audit(
    axum::extract::State(state): axum::extract::State<State>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let method = req.method().clone();
    if matches!(method, http::Method::GET | http::Method::HEAD | http::Method::OPTIONS) {
        return next.run(req).await;
    }
    let path = req.uri().path().to_owned();
    if !path.starts_with("/client/v4/") && path != "/client/v4" {
        return next.run(req).await;
    }

    let account_id: Option<AccountId> = path
        .strip_prefix("/client/v4/accounts/")
        .and_then(|rest| rest.split('/').next())
        .and_then(|seg| seg.parse::<AccountId>().ok());

    let client_ip: Option<String> = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .or_else(|| req.headers().get("x-real-ip").and_then(|v| v.to_str().ok()))
        .map(|s| s.trim().chars().take(64).collect::<String>())
        .filter(|s| !s.is_empty());

    struct ActorMeta {
        actor_type: &'static str,
        actor_id: String,
        actor_label: Option<String>,
        principal: Principal,
    }

    let actor = if let Some(d) = req.extensions().get::<DashCaller>() {
        if let Some(u) = &d.user {
            Some(ActorMeta {
                actor_type: "user",
                actor_id: u.id.clone(),
                actor_label: u.email.clone().or_else(|| u.name.clone()),
                principal: d.principal.clone(),
            })
        } else {
            Some(ActorMeta {
                actor_type: if d.principal == Principal::Admin { "admin_token" } else { "token" },
                actor_id: d.token_id.clone().unwrap_or_else(|| "session".to_owned()),
                actor_label: d.token_name.clone(),
                principal: d.principal.clone(),
            })
        }
    } else if let Some(tok) = req
        .headers()
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        match state.db.verify_token_info(tok.trim()).await.ok().flatten() {
            Some(vt) => {
                let meta = ActorMeta {
                    actor_type: if vt.principal == Principal::Admin { "admin_token" } else { "token" },
                    actor_id: vt.id.clone(),
                    actor_label: Some(vt.name.clone()),
                    principal: vt.principal.clone(),
                };
                req.extensions_mut().insert(vt);
                Some(meta)
            }
            None => None,
        }
    } else {
        None
    };

    let mut blocked: Option<axum::response::Response> = None;
    if let (Some(a), Some(aid)) = (&actor, &account_id)
        && a.principal.may_access(aid)
    {
        if !matches!(a.principal, Principal::Admin)
            && let Ok(Some(acct)) = state.db.account(aid).await
            && acct.suspended
        {
            let msg = match acct.suspended_reason.as_deref().filter(|s| !s.is_empty()) {
                Some(reason) => format!("Account is suspended: {reason}"),
                None => "Account is suspended".to_owned(),
            };
            blocked = Some(ApiError::new(http::StatusCode::FORBIDDEN, 10043, msg).into_response());
        } else if let Err(msg) = a.principal.check_token_permission(method.as_str(), &path) {
            blocked = Some(ApiError::new(http::StatusCode::FORBIDDEN, 10044, msg).into_response());
        } else if !matches!(a.principal, Principal::Account { .. }) && !a.principal.may_write(aid) {
            blocked = Some(
                ApiError::new(
                    http::StatusCode::FORBIDDEN,
                    10044,
                    "Insufficient role or token scope for write operation",
                )
                .into_response(),
            );
        }
    }

    let resp = match blocked {
        Some(r) => r,
        None => next.run(req).await,
    };

    if let Some(a) = actor {
        let resource = selvedge_store::governance::audit_resource_from_path(&path);
        let acct_str = account_id.as_ref().map(|id| id.as_str());
        if let Err(e) = state
            .db
            .record_audit_log(selvedge_store::NewAuditEntry {
                account_id: acct_str,
                actor_type: a.actor_type,
                actor_id: &a.actor_id,
                actor_label: a.actor_label.as_deref(),
                method: method.as_str(),
                path: &path,
                resource,
                status: resp.status().as_u16(),
                client_ip: client_ip.as_deref(),
            })
            .await
        {
            tracing::warn!(error = %e, %method, %path, "recording audit log failed");
        }
    }

    resp
}

/// An internal caller (agent or gateway), from the shared internal token.
pub struct Internal;

impl FromRequestParts<State> for Internal {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &State) -> ApiResult<Self> {
        let ok = parts
            .headers
            .get(http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| crate::constant_time_eq(t.as_bytes(), state.internal_token.as_bytes()));
        if ok { Ok(Internal) } else { Err(ApiError::unauthorized()) }
    }
}

pub type AccountPath = Path<String>;

/// The dashboard user making the request, if any.
pub fn dash_user(parts: &axum::http::Extensions) -> Option<&selvedge_store::dash::User> {
    parts.get::<DashCaller>().and_then(|d| d.user.as_ref())
}

/// Refuses anyone but a platform admin.
pub fn require_admin(caller: &Caller) -> ApiResult<()> {
    if caller.0 == Principal::Admin { Ok(()) } else { Err(ApiError::forbidden()) }
}

/// A JSON body, whatever its `Content-Type`: clients (wrangler among them)
/// do not always send one.
pub struct JsonBody<T>(pub T);

impl<T: serde::de::DeserializeOwned, S: Send + Sync> axum::extract::FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;
    async fn from_request(req: axum::extract::Request, state: &S) -> ApiResult<Self> {
        let bytes = axum::body::Bytes::from_request(req, state)
            .await
            .map_err(|e| ApiError::bad_request(format!("reading the request body: {e}")))?;
        serde_json::from_slice(&bytes)
            .map(JsonBody)
            .map_err(|e| ApiError::bad_request(format!("invalid JSON body: {e}")))
    }
}
