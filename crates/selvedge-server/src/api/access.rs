//! Selvedge Access v2 API endpoints (`/client/v4/accounts/{account}/access/...`,
//! RFC 0005, RFC 0009).

use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use selvedge_core::HexId;
use selvedge_store::access::{
    AccessRule, AppInput, GroupInput, IdpConfig, IdpInput, IdpType, PolicyDecision, PolicyInput,
    normalize_domain,
};
use serde::Deserialize;
use serde_json::json;

use super::{Caller, JsonBody, State, account_access};
use crate::access::{
    EvalContext, SigningAlg, UserIdentity, evaluate_app, idp_secret_aad, public_jwks,
    rotate_signing_key_with_alg, validate_idp_config, validate_rules,
};
use crate::error::{ApiError, ApiResult, ok};

pub fn routes() -> Router<State> {
    Router::new()
        // Applications & Available Owned Domains
        .route("/client/v4/accounts/{account}/access/available_domains", get(list_available_domains))
        .route("/client/v4/accounts/{account}/access/apps", get(list_apps).post(create_app))
        .route(
            "/client/v4/accounts/{account}/access/apps/{app}",
            get(get_app).put(update_app).delete(delete_app),
        )
        .route(
            "/client/v4/accounts/{account}/access/apps/{app}/policies",
            get(list_app_policies).post(create_app_policy).put(set_app_policies),
        )
        .route(
            "/client/v4/accounts/{account}/access/apps/{app}/policies/{policy}",
            put(update_app_policy).delete(detach_app_policy),
        )
        .route("/client/v4/accounts/{account}/access/apps/{app}/test", post(test_app_policies))
        // Cloudflare One Users, Devices & Active Sessions
        .route("/client/v4/accounts/{account}/access/users", get(list_users))
        .route("/client/v4/accounts/{account}/access/users/sessions", get(list_user_sessions))
        .route("/client/v4/accounts/{account}/access/users/revoke", post(revoke_user_sessions))
        .route("/client/v4/accounts/{account}/access/sessions/{sid}/revoke", post(revoke_session))
        // Reusable account-level policies
        .route(
            "/client/v4/accounts/{account}/access/policies",
            get(list_reusable_policies).post(create_reusable_policy),
        )
        .route(
            "/client/v4/accounts/{account}/access/policies/{policy}",
            get(get_reusable_policy).put(update_reusable_policy).delete(delete_reusable_policy),
        )
        // Reusable Access Groups
        .route("/client/v4/accounts/{account}/access/groups", get(list_groups).post(create_group))
        .route(
            "/client/v4/accounts/{account}/access/groups/{group}",
            get(get_group).put(update_group).delete(delete_group),
        )
        // Tenant-managed Identity Providers (Custom OAuth / OIDC clients)
        .route("/client/v4/accounts/{account}/access/identity_providers", get(list_idps).post(create_idp))
        .route(
            "/client/v4/accounts/{account}/access/identity_providers/{idp}",
            get(get_idp).put(update_idp).delete(delete_idp),
        )
        // Service Tokens
        .route(
            "/client/v4/accounts/{account}/access/service_tokens",
            get(list_service_tokens).post(create_service_token),
        )
        .route("/client/v4/accounts/{account}/access/service_tokens/{token}", delete(delete_service_token))
        // Certificates, Key Rotation & Auth Logs
        .route("/client/v4/accounts/{account}/access/certs", get(get_certs))
        .route("/client/v4/accounts/{account}/access/keys/rotate", post(rotate_keys))
        .route("/client/v4/accounts/{account}/access/logs", get(list_auth_logs))
}

// ---- Applications ----

#[derive(Deserialize)]
#[serde(untagged)]
enum AppPolicyRef {
    Id(String),
    Obj { id: String, precedence: Option<i32> },
}

fn normalize_policy_refs(refs: &[AppPolicyRef]) -> Vec<(String, i32)> {
    refs.iter()
        .enumerate()
        .filter_map(|(idx, r)| match r {
            AppPolicyRef::Id(id) => {
                let id = id.trim();
                (!id.is_empty()).then(|| (id.to_owned(), (idx as i32) + 1))
            }
            AppPolicyRef::Obj { id, precedence } => {
                let id = id.trim();
                (!id.is_empty()).then(|| (id.to_owned(), precedence.unwrap_or((idx as i32) + 1)))
            }
        })
        .collect()
}

#[derive(Deserialize)]
struct AppBody {
    name: String,
    domain: String,
    #[serde(default)]
    self_hosted_domains: Vec<String>,
    #[serde(default = "default_session_duration")]
    session_duration: i32,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    allowed_idps: Vec<String>,
    #[serde(default)]
    auto_redirect_to_identity: bool,
    #[serde(default = "default_true")]
    http_only_cookie_attribute: bool,
    #[serde(default = "default_same_site")]
    same_site_cookie_attribute: String,
    #[serde(default = "default_true")]
    app_launcher_visible: bool,
    #[serde(default)]
    policies: Option<Vec<AppPolicyRef>>,
}

fn default_session_duration() -> i32 {
    86_400
}
fn default_true() -> bool {
    true
}
fn default_same_site() -> String {
    "lax".into()
}

fn check_app_body(b: &AppBody) -> ApiResult<(String, String)> {
    let name = b.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("Application name must be 1 to 128 characters"));
    }
    normalize_domain(&b.domain).map_err(|e| ApiError::bad_request(e.to_string()))?;
    for extra in &b.self_hosted_domains {
        if !extra.trim().is_empty() {
            normalize_domain(extra).map_err(|e| ApiError::bad_request(e.to_string()))?;
        }
    }
    if b.session_duration < 60 || b.session_duration > 30 * 86_400 {
        return Err(ApiError::bad_request("session_duration must be between 60 and 2592000 seconds"));
    }
    let same_site = b.same_site_cookie_attribute.trim().to_ascii_lowercase();
    if !matches!(same_site.as_str(), "lax" | "strict" | "none") {
        return Err(ApiError::bad_request("same_site_cookie_attribute must be lax, strict, or none"));
    }
    Ok((name.to_owned(), same_site))
}

fn actor_label(caller: &Caller) -> String {
    match &caller.0 {
        selvedge_store::Principal::Admin => "admin".into(),
        selvedge_store::Principal::Account { .. } => "api-token".into(),
        selvedge_store::Principal::User { id, .. } => format!("user:{id}"),
    }
}

async fn verify_owned_domains_and_uniqueness(
    state: &State,
    account: &selvedge_core::AccountId,
    primary: &str,
    extras: &[String],
    exclude_app_id: Option<&str>,
) -> ApiResult<()> {
    let owned = state
        .db
        .list_account_owned_domains(
            account,
            state.workers_dev_zone.as_deref(),
            state.r2_dev_zone.as_deref(),
            state.ai_gateway_host.as_deref(),
        )
        .await?;
    let mut domains = vec![normalize_domain(primary).map_err(|e| ApiError::bad_request(e.to_string()))?];
    for extra in extras {
        if !extra.trim().is_empty() {
            let norm = normalize_domain(extra).map_err(|e| ApiError::bad_request(e.to_string()))?;
            if !domains.contains(&norm) {
                domains.push(norm);
            }
        }
    }
    for d in &domains {
        if !owned.owns_domain(d) {
            return Err(ApiError::new(
                http::StatusCode::FORBIDDEN,
                10012,
                format!(
                    "Domain `{d}` is not owned by this account. Select a domain from your account's Zones, Workers, R2 custom domains, or AI Gateways."
                ),
            ));
        }
        if state.db.access_domain_conflict(d, exclude_app_id).await?.is_some() {
            return Err(ApiError::new(
                http::StatusCode::CONFLICT,
                10013,
                format!("Domain `{d}` is already protected by another Access application."),
            ));
        }
    }
    Ok(())
}

async fn list_available_domains(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let owned = state
        .db
        .list_account_owned_domains(
            &account,
            state.workers_dev_zone.as_deref(),
            state.r2_dev_zone.as_deref(),
            state.ai_gateway_host.as_deref(),
        )
        .await?;
    Ok(ok(json!(owned)))
}

async fn list_apps(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let apps = state.db.list_access_apps(&account).await?;
    Ok(ok(json!(apps)))
}

async fn create_app(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<AppBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let (name, same_site) = check_app_body(&body)?;
    verify_owned_domains_and_uniqueness(&state, &account, &body.domain, &body.self_hosted_domains, None)
        .await?;
    super::enforce_quota(&state, &account, super::QuotaResource::AccessApps).await?;
    let _ = crate::access::ensure_active_key(&state.db, &state.secrets).await?;
    let policy_refs = body.policies.as_deref().map(normalize_policy_refs);
    let app = state
        .db
        .create_access_app(
            &account,
            AppInput {
                name: &name,
                app_type: "self_hosted",
                managed_resource_id: None,
                domain: &body.domain,
                self_hosted_domains: &body.self_hosted_domains,
                session_duration: body.session_duration,
                enabled: body.enabled,
                allowed_idps: &body.allowed_idps,
                auto_redirect_to_identity: body.auto_redirect_to_identity,
                http_only_cookie_attribute: body.http_only_cookie_attribute,
                same_site_cookie_attribute: &same_site,
                app_launcher_visible: body.app_launcher_visible,
                policies: policy_refs.as_deref(),
            },
        )
        .await?;
    Ok(ok(json!(app)))
}

async fn get_app(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let app = state
        .db
        .get_access_app(&account, &app_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    Ok(ok(json!(app)))
}

async fn update_app(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<AppBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let existing = state
        .db
        .get_access_app(&account, &app_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    let (name, same_site) = check_app_body(&body)?;
    let is_managed_aig = existing.app_type == "ai_gateway";
    let effective_domain = if is_managed_aig { existing.domain.as_str() } else { body.domain.as_str() };
    let empty_extras: Vec<String> = Vec::new();
    let effective_extras: &[String] = if is_managed_aig { &empty_extras } else { &body.self_hosted_domains };
    if !is_managed_aig {
        verify_owned_domains_and_uniqueness(
            &state,
            &account,
            effective_domain,
            effective_extras,
            Some(&app_id),
        )
        .await?;
    }
    let policy_refs = body.policies.as_deref().map(normalize_policy_refs);
    let app = state
        .db
        .update_access_app(
            &account,
            &app_id,
            AppInput {
                name: &name,
                app_type: existing.app_type.as_str(),
                managed_resource_id: existing.managed_resource_id.as_deref(),
                domain: effective_domain,
                self_hosted_domains: effective_extras,
                session_duration: body.session_duration,
                enabled: body.enabled,
                allowed_idps: &body.allowed_idps,
                auto_redirect_to_identity: body.auto_redirect_to_identity,
                http_only_cookie_attribute: body.http_only_cookie_attribute,
                same_site_cookie_attribute: &same_site,
                app_launcher_visible: body.app_launcher_visible,
                policies: policy_refs.as_deref(),
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    Ok(ok(json!(app)))
}

async fn delete_app(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.delete_access_app(&account, &app_id).await? {
        return Err(ApiError::not_found("Access application not found"));
    }
    Ok(ok(json!({ "id": app_id })))
}

// ---- Policies (Reusable & App-Attached) ----

#[derive(Deserialize)]
struct PolicyBody {
    name: String,
    decision: PolicyDecision,
    #[serde(default = "default_precedence")]
    precedence: i32,
    #[serde(default)]
    session_duration: Option<i32>,
    #[serde(default)]
    include: Vec<AccessRule>,
    #[serde(default)]
    exclude: Vec<AccessRule>,
    #[serde(default)]
    require: Vec<AccessRule>,
}

fn default_precedence() -> i32 {
    1
}

fn check_policy_body(b: &PolicyBody) -> ApiResult<String> {
    let name = b.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("Policy name must be 1 to 128 characters"));
    }
    if let Some(dur) = b.session_duration
        && !(60..=30 * 86_400).contains(&dur)
    {
        return Err(ApiError::bad_request("session_duration must be between 60 and 2592000 seconds"));
    }
    if b.include.is_empty() {
        return Err(ApiError::bad_request("Policy must have at least one include rule"));
    }
    validate_rules(&b.include).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_rules(&b.exclude).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_rules(&b.require).map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(name.to_owned())
}

async fn list_reusable_policies(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let policies = state.db.list_reusable_policies(&account).await?;
    Ok(ok(json!(policies)))
}

async fn get_reusable_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, policy_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let policy = state
        .db
        .get_reusable_policy(&account, &policy_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Access policy not found"))?;
    Ok(ok(json!(policy)))
}

async fn create_reusable_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<PolicyBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = check_policy_body(&body)?;
    let policy = state
        .db
        .create_reusable_policy(
            &account,
            PolicyInput {
                name: &name,
                decision: body.decision,
                precedence: body.precedence,
                session_duration: body.session_duration,
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?;
    Ok(ok(json!(policy)))
}

async fn update_reusable_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, policy_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<PolicyBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = check_policy_body(&body)?;
    let policy = state
        .db
        .update_reusable_policy(
            &account,
            &policy_id,
            PolicyInput {
                name: &name,
                decision: body.decision,
                precedence: body.precedence,
                session_duration: body.session_duration,
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access policy not found"))?;
    Ok(ok(json!(policy)))
}

async fn delete_reusable_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, policy_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.delete_reusable_policy(&account, &policy_id).await? {
        return Err(ApiError::not_found("Access policy not found"));
    }
    Ok(ok(json!({ "id": policy_id })))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SetAppPoliciesBody {
    Wrapped { policies: Vec<AppPolicyRef> },
    List(Vec<AppPolicyRef>),
}

async fn set_app_policies(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<SetAppPoliciesBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let refs = match body {
        SetAppPoliciesBody::Wrapped { policies } => normalize_policy_refs(&policies),
        SetAppPoliciesBody::List(policies) => normalize_policy_refs(&policies),
    };
    let policies = state
        .db
        .set_app_policies(&account, &app_id, &refs)
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    Ok(ok(json!(policies)))
}

async fn list_app_policies(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let app = state
        .db
        .get_access_app(&account, &app_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    Ok(ok(json!(app.policies)))
}

async fn create_app_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<PolicyBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = check_policy_body(&body)?;
    let policy = state
        .db
        .create_access_policy(
            &account,
            &app_id,
            PolicyInput {
                name: &name,
                decision: body.decision,
                precedence: body.precedence,
                session_duration: body.session_duration,
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    Ok(ok(json!(policy)))
}

async fn update_app_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id, policy_id)): Path<(String, String, String)>,
    JsonBody(body): JsonBody<PolicyBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = check_policy_body(&body)?;
    let policy = state
        .db
        .update_access_policy(
            &account,
            &app_id,
            &policy_id,
            PolicyInput {
                name: &name,
                decision: body.decision,
                precedence: body.precedence,
                session_duration: body.session_duration,
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access policy not found"))?;
    Ok(ok(json!(policy)))
}

async fn detach_app_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id, policy_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.detach_access_policy(&account, &app_id, &policy_id).await? {
        return Err(ApiError::not_found("Access policy not attached to this application"));
    }
    Ok(ok(json!({ "id": policy_id })))
}

// ---- Policy Simulator ----

#[derive(Deserialize)]
struct TestPolicyBody {
    email: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
    ip: Option<String>,
    country: Option<String>,
    service_token_id: Option<String>,
    idp_id: Option<String>,
}

async fn test_app_policies(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<TestPolicyBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let app = state
        .db
        .get_access_app(&account, &app_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    let groups_table = state.db.list_access_groups(&account).await?;
    let client_ip = match body.ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(s.parse::<IpAddr>().map_err(|_| ApiError::bad_request("Invalid IP address"))?),
        None => None,
    };
    let email = body.email.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let country = body.country.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let service_token_id = body.service_token_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let idp_id = body.idp_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let identity = if email.is_some() || !body.groups.is_empty() || idp_id.is_some() {
        Some(UserIdentity { email, groups: &body.groups, idp_id })
    } else {
        None
    };
    let outcome = evaluate_app(
        &app,
        &EvalContext { client_ip, country, identity, service_token_id, groups_table: &groups_table },
    );
    Ok(ok(json!(outcome)))
}

// ---- Access Groups ----

#[derive(Deserialize)]
struct GroupBody {
    name: String,
    #[serde(default)]
    include: Vec<AccessRule>,
    #[serde(default)]
    exclude: Vec<AccessRule>,
    #[serde(default)]
    require: Vec<AccessRule>,
}

fn check_group_body(b: &GroupBody) -> ApiResult<String> {
    let name = b.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("Access group name must be 1 to 128 characters"));
    }
    if b.include.is_empty() {
        return Err(ApiError::bad_request("Access group must have at least one include rule"));
    }
    validate_rules(&b.include).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_rules(&b.exclude).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_rules(&b.require).map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(name.to_owned())
}

async fn list_groups(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let groups = state.db.list_access_groups(&account).await?;
    Ok(ok(json!(groups)))
}

async fn get_group(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, group_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let group = state
        .db
        .get_access_group(&account, &group_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Access group not found"))?;
    Ok(ok(json!(group)))
}

async fn create_group(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<GroupBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = check_group_body(&body)?;
    let group = state
        .db
        .create_access_group(
            &account,
            GroupInput {
                name: &name,
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?;
    Ok(ok(json!(group)))
}

async fn update_group(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, group_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<GroupBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = check_group_body(&body)?;
    let group = state
        .db
        .update_access_group(
            &account,
            &group_id,
            GroupInput {
                name: &name,
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access group not found"))?;
    Ok(ok(json!(group)))
}

async fn delete_group(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, group_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.delete_access_group(&account, &group_id).await? {
        return Err(ApiError::not_found("Access group not found"));
    }
    Ok(ok(json!({ "id": group_id })))
}

// ---- Identity Providers (Custom OAuth / OIDC Clients) ----

#[derive(Deserialize)]
struct IdpBody {
    name: String,
    #[serde(rename = "type")]
    provider_type: IdpType,
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    clear_client_secret: bool,
    #[serde(default)]
    config: IdpConfig,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn check_idp_body(b: &IdpBody) -> ApiResult<(String, String)> {
    let name = b.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("Identity provider name must be 1 to 128 characters"));
    }
    let client_id = b.client_id.trim();
    if client_id.is_empty() || client_id.len() > 256 {
        return Err(ApiError::bad_request("client_id must be 1 to 256 characters"));
    }
    validate_idp_config(b.provider_type, &b.config).map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok((name.to_owned(), client_id.to_owned()))
}

async fn list_idps(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let idps = state.db.list_access_idps(&account).await?;
    Ok(ok(json!(idps)))
}

async fn get_idp(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, idp_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let idp = state
        .db
        .get_access_idp(&account, &idp_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Identity provider not found"))?;
    Ok(ok(json!(idp)))
}

async fn create_idp(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<IdpBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let (name, client_id) = check_idp_body(&body)?;
    let idp_id = HexId::random().as_str().to_owned();
    let sealed_secret = match body.client_secret.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(secret) => {
            let aad = idp_secret_aad(account.as_str(), &idp_id);
            Some(state.secrets.seal(secret.as_bytes(), &aad)?)
        }
        None => None,
    };
    let idp = state
        .db
        .create_access_idp(
            &account,
            &idp_id,
            IdpInput {
                name: &name,
                provider_type: body.provider_type,
                client_id: &client_id,
                client_secret_sealed: Some(sealed_secret.as_deref()),
                config: &body.config,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok(ok(json!(idp)))
}

async fn update_idp(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, idp_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<IdpBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let (name, client_id) = check_idp_body(&body)?;
    let sealed_buf: Option<Vec<u8>>;
    let secret_change: Option<Option<&[u8]>> = if body.clear_client_secret {
        Some(None)
    } else if let Some(secret) = body.client_secret.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let aad = idp_secret_aad(account.as_str(), &idp_id);
        sealed_buf = Some(state.secrets.seal(secret.as_bytes(), &aad)?);
        Some(sealed_buf.as_deref())
    } else {
        None
    };
    let idp = state
        .db
        .update_access_idp(
            &account,
            &idp_id,
            IdpInput {
                name: &name,
                provider_type: body.provider_type,
                client_id: &client_id,
                client_secret_sealed: secret_change,
                config: &body.config,
                enabled: body.enabled,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Identity provider not found"))?;
    Ok(ok(json!(idp)))
}

async fn delete_idp(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, idp_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.delete_access_idp(&account, &idp_id).await? {
        return Err(ApiError::not_found("Identity provider not found"));
    }
    Ok(ok(json!({ "id": idp_id })))
}

// ---- Service Tokens ----

#[derive(Deserialize)]
struct CreateServiceTokenBody {
    name: String,
    expires_in_days: Option<i64>,
}

async fn list_service_tokens(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let tokens = state.db.list_access_service_tokens(&account).await?;
    Ok(ok(json!(tokens)))
}

async fn create_service_token(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<CreateServiceTokenBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("Service token name must be 1 to 128 characters"));
    }
    let expires_at = match body.expires_in_days {
        Some(days) if days <= 0 || days > 3650 => {
            return Err(ApiError::bad_request("expires_in_days must be between 1 and 3650"));
        }
        Some(days) => Some(SystemTime::now() + Duration::from_secs(days as u64 * 86_400)),
        None => None,
    };
    let created = state.db.create_access_service_token(&account, name, expires_at).await?;
    Ok(ok(json!(created)))
}

async fn delete_service_token(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, token_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.delete_access_service_token(&account, &token_id).await? {
        return Err(ApiError::not_found("Access service token not found"));
    }
    Ok(ok(json!({ "id": token_id })))
}

// ---- Certificates & Key Rotation ----

async fn get_certs(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let _ = account_access(&state, &caller, &account).await?;
    let keys = public_jwks(&state.db, &state.secrets).await?;
    Ok(ok(json!({ "keys": keys })))
}

#[derive(Deserialize, Default)]
struct RotateKeysBody {
    #[serde(default)]
    alg: Option<String>,
}

async fn rotate_keys(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    let _ = account_access(&state, &caller, &account).await?;
    let req: RotateKeysBody = if body.is_empty() {
        RotateKeysBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(format!("invalid JSON body: {e}")))?
    };
    let alg = match req.alg.as_deref() {
        Some(a) => SigningAlg::parse(a).map_err(|e| ApiError::bad_request(e.to_string()))?,
        None => SigningAlg::Rs256,
    };
    let active = rotate_signing_key_with_alg(&state.db, &state.secrets, alg).await?;
    let keys = public_jwks(&state.db, &state.secrets).await?;
    Ok(ok(json!({ "rotated_kid": active.kid, "alg": active.alg.as_str(), "keys": keys })))
}

// ---- Cloudflare One Users, Devices & Active Sessions ----

#[derive(Deserialize)]
struct UsersQuery {
    search: Option<String>,
}

async fn list_users(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<UsersQuery>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let users = state.db.list_access_users(&account, q.search.as_deref()).await?;
    Ok(ok(json!(users)))
}

#[derive(Deserialize)]
struct UserSessionsQuery {
    email: Option<String>,
    app_id: Option<String>,
    #[serde(default)]
    active_only: bool,
    limit: Option<i64>,
}

async fn list_user_sessions(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<UserSessionsQuery>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let email = q.email.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let app_id = q.app_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(100).clamp(1, 200);
    let sessions = state.db.list_access_sessions(&account, email, app_id, q.active_only, limit).await?;
    Ok(ok(json!(sessions)))
}

async fn revoke_session(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, sid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let actor = actor_label(&caller);
    if !state.db.revoke_access_session(&account, &sid, Some(&actor)).await? {
        return Err(ApiError::not_found("Access session not found"));
    }
    Ok(ok(json!({ "id": sid, "revoked": true })))
}

#[derive(Deserialize)]
struct RevokeUserBody {
    email: String,
}

async fn revoke_user_sessions(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<RevokeUserBody>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let email = body.email.trim();
    if email.is_empty() {
        return Err(ApiError::bad_request("email is required"));
    }
    let actor = actor_label(&caller);
    let revoked = state.db.revoke_user_access_sessions(&account, email, Some(&actor)).await?;
    Ok(ok(json!({ "email": email, "revoked_count": revoked })))
}

// ---- Access Authentication Logs (RFC 0010) ----

#[derive(Deserialize)]
struct AuthLogsQuery {
    app_id: Option<String>,
    outcome: Option<String>,
    email: Option<String>,
    limit: Option<i64>,
}

async fn list_auth_logs(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<AuthLogsQuery>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    let app_id = q.app_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let outcome = q.outcome.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let email = q.email.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let logs = state.db.list_access_auth_logs(&account, app_id, outcome, email, limit).await?;
    Ok(ok(json!(logs)))
}
