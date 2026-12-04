//! Selvedge Access API endpoints (`/client/v4/accounts/{account}/access/...`, RFC 0005).

use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use selvedge_store::access::{
    AccessRule, CreateApp, PolicyDecision, PolicyInput, UpdateApp, normalize_domain,
};
use serde::Deserialize;
use serde_json::json;

use super::{Caller, JsonBody, State, account_access};
use crate::access::{EvalContext, UserIdentity, evaluate_app, public_jwks, validate_rules};
use crate::error::{ApiError, ApiResult, ok};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/client/v4/accounts/{account}/access/apps", get(list_apps).post(create_app))
        .route(
            "/client/v4/accounts/{account}/access/apps/{app}",
            get(get_app).put(update_app).delete(delete_app),
        )
        .route(
            "/client/v4/accounts/{account}/access/apps/{app}/policies",
            get(list_policies).post(create_policy),
        )
        .route(
            "/client/v4/accounts/{account}/access/apps/{app}/policies/{policy}",
            put(update_policy).delete(delete_policy),
        )
        .route("/client/v4/accounts/{account}/access/apps/{app}/test", post(test_app_policies))
        .route(
            "/client/v4/accounts/{account}/access/service_tokens",
            get(list_service_tokens).post(create_service_token),
        )
        .route("/client/v4/accounts/{account}/access/service_tokens/{token}", delete(delete_service_token))
        .route("/client/v4/accounts/{account}/access/certs", get(get_certs))
}

#[derive(Deserialize)]
struct AppBody {
    name: String,
    domain: String,
    #[serde(default = "default_session_duration")]
    session_duration: i32,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_session_duration() -> i32 {
    86_400
}
fn default_true() -> bool {
    true
}

fn check_app_body(b: &AppBody) -> ApiResult<String> {
    let name = b.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("Application name must be 1 to 128 characters"));
    }
    normalize_domain(&b.domain).map_err(|e| ApiError::bad_request(e.to_string()))?;
    if b.session_duration < 60 || b.session_duration > 30 * 86_400 {
        return Err(ApiError::bad_request("session_duration must be between 60 and 2592000 seconds"));
    }
    Ok(name.to_owned())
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
    let name = check_app_body(&body)?;
    super::enforce_quota(&state, &account, super::QuotaResource::AccessApps).await?;
    // Ensure a signing key exists once the platform uses Access.
    let _ = crate::access::ensure_active_key(&state.db, &state.secrets).await?;
    let app = state
        .db
        .create_access_app(
            &account,
            CreateApp {
                name: &name,
                domain: &body.domain,
                session_duration: body.session_duration,
                enabled: body.enabled,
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
    let name = check_app_body(&body)?;
    let app = state
        .db
        .update_access_app(
            &account,
            &app_id,
            UpdateApp {
                name: &name,
                domain: &body.domain,
                session_duration: body.session_duration,
                enabled: body.enabled,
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

#[derive(Deserialize)]
struct PolicyBody {
    name: String,
    decision: PolicyDecision,
    #[serde(default = "default_precedence")]
    precedence: i32,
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
    if b.include.is_empty() {
        return Err(ApiError::bad_request("Policy must have at least one include rule"));
    }
    validate_rules(&b.include).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_rules(&b.exclude).map_err(|e| ApiError::bad_request(e.to_string()))?;
    validate_rules(&b.require).map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(name.to_owned())
}

async fn list_policies(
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

async fn create_policy(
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
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    Ok(ok(json!(policy)))
}

async fn update_policy(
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
                include: &body.include,
                exclude: &body.exclude,
                require: &body.require,
            },
        )
        .await?
        .ok_or_else(|| ApiError::not_found("Access policy not found"))?;
    Ok(ok(json!(policy)))
}

async fn delete_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app_id, policy_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account = account_access(&state, &caller, &account).await?;
    if !state.db.delete_access_policy(&account, &app_id, &policy_id).await? {
        return Err(ApiError::not_found("Access policy not found"));
    }
    Ok(ok(json!({ "id": policy_id })))
}

#[derive(Deserialize)]
struct TestPolicyBody {
    email: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
    ip: Option<String>,
    country: Option<String>,
    service_token_id: Option<String>,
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
    let client_ip = match body.ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(s.parse::<IpAddr>().map_err(|_| ApiError::bad_request("Invalid IP address"))?),
        None => None,
    };
    let email = body.email.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let country = body.country.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let service_token_id = body.service_token_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let identity = if email.is_some() || !body.groups.is_empty() {
        Some(UserIdentity { email, groups: &body.groups })
    } else {
        None
    };
    let outcome = evaluate_app(&app, &EvalContext { client_ip, country, identity, service_token_id });
    Ok(ok(json!(outcome)))
}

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

async fn get_certs(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let _ = account_access(&state, &caller, &account).await?;
    let keys = public_jwks(&state.db, &state.secrets).await?;
    Ok(ok(json!({ "keys": keys })))
}
