//! Accounts, tokens and the user endpoints clients call on login.

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::response::Response;
use axum::routing::{get, post, put};
use selvedge_store::Principal;
use serde::Deserialize;
use serde_json::json;

use super::{Caller, State, account_access};
use crate::error::{ApiError, ApiResult, ok};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/client/v4/user", get(user))
        .route("/client/v4/user/tokens/verify", get(verify))
        .route("/client/v4/memberships", get(memberships))
        .route("/client/v4/accounts", get(list).post(create))
        .route("/client/v4/accounts/{account}", get(account).put(update).patch(update).delete(delete))
        .route("/client/v4/accounts/{account}/tokens/verify", get(verify))
        .route("/client/v4/accounts/{account}/selvedge/tokens", post(create_token))
        .route("/client/v4/accounts/{account}/selvedge/workers-tls", get(workers_tls))
        .route("/client/v4/accounts/{account}/selvedge/quotas", get(get_quotas).put(put_quotas))
        .route("/client/v4/accounts/{account}/selvedge/suspend", put(put_suspend))
        .route("/client/v4/accounts/{account}/selvedge/analytics", get(get_analytics))
}

async fn user(caller: Caller, ext: axum::http::Extensions) -> Response {
    if let Some(u) = super::dash_user(&ext) {
        return ok(json!({ "id": u.id, "email": u.email, "first_name": u.name }));
    }
    let id = match &caller.0 {
        Principal::Admin => "admin".to_owned(),
        Principal::Account { id, .. } => id.to_string(),
        Principal::User { id, .. } => id.clone(),
    };
    ok(json!({ "id": id, "email": format!("{id}@selvedge.invalid") }))
}

async fn verify(_caller: Caller) -> Response {
    ok(json!({ "id": "token", "status": "active" }))
}

async fn list(AxState(state): AxState<State>, caller: Caller) -> ApiResult<Response> {
    let accounts = state.db.accounts(&caller.0).await?;
    Ok(ok(json!(
        accounts
            .iter()
            .map(|a| json!({
                "id": a.id,
                "name": a.name,
                "type": "standard",
                "suspended": a.suspended,
                "suspended_reason": a.suspended_reason,
                "suspended_at": a.suspended_at,
            }))
            .collect::<Vec<_>>()
    )))
}

async fn memberships(AxState(state): AxState<State>, caller: Caller) -> ApiResult<Response> {
    let accounts = state.db.accounts(&caller.0).await?;
    Ok(ok(json!(
        accounts
            .iter()
            .map(|a| json!({
                "id": a.id,
                "account": { "id": a.id, "name": a.name },
                "status": "accepted",
                "roles": ["Administrator"],
            }))
            .collect::<Vec<_>>()
    )))
}

async fn account(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let a = state.db.account(&id).await?.ok_or_else(|| ApiError::not_found("Account not found"))?;
    Ok(ok(json!({
        "id": a.id,
        "name": a.name,
        "type": "standard",
        "suspended": a.suspended,
        "suspended_reason": a.suspended_reason,
        "suspended_at": a.suspended_at,
    })))
}

async fn update(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    super::JsonBody(body): super::JsonBody<CreateAccount>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    if !caller.0.may_manage_account(&id) {
        return Err(ApiError::forbidden());
    }
    let name = body.name.trim();
    if name.is_empty() || name.len() > 255 {
        return Err(ApiError::bad_request("account name must be 1-255 characters"));
    }
    let a =
        state.db.rename_account(&id, name).await?.ok_or_else(|| ApiError::not_found("Account not found"))?;
    Ok(ok(json!({
        "id": a.id,
        "name": a.name,
        "type": "standard",
        "suspended": a.suspended,
        "suspended_reason": a.suspended_reason,
        "suspended_at": a.suspended_at,
    })))
}

#[derive(Deserialize)]
struct CreateAccount {
    name: String,
}

/// Creates an account. Platform admins only.
async fn create(
    AxState(state): AxState<State>,
    caller: Caller,
    super::JsonBody(body): super::JsonBody<CreateAccount>,
) -> ApiResult<Response> {
    if caller.0 != Principal::Admin {
        return Err(ApiError::forbidden());
    }
    if body.name.trim().is_empty() || body.name.len() > 255 {
        return Err(ApiError::bad_request("account name must be 1-255 characters"));
    }
    let a = state.db.create_account(body.name.trim()).await?;
    Ok(ok(json!({ "id": a.id, "name": a.name, "type": "standard" })))
}

#[derive(Deserialize)]
struct CreateToken {
    name: String,
    #[serde(default)]
    scope: Option<selvedge_store::TokenScope>,
    #[serde(default)]
    permissions: Option<selvedge_store::TokenPermissions>,
    #[serde(default)]
    expires_in_days: Option<u32>,
}

/// Deletes an account and everything in it. Platform admins only.
async fn delete(
    AxState(state): AxState<State>,
    caller: Caller,
    ext: axum::http::Extensions,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    super::require_admin(&caller)?;
    let id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_account(&id).await? {
        return Err(ApiError::not_found("Account not found"));
    }
    state.notify_workers_ingress();
    tracing::info!(account = %id, by = super::dash_user(&ext).map(|u| u.id.as_str()), "account deleted");
    Ok(ok(json!({ "id": id })))
}

/// HTTPS readiness for this account's `*.<subdomain>.<workersDevZone>` Ingress
/// when Kubernetes auto-provisioning (RFC 0004) is enabled.
async fn workers_tls(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    if state.workers_ingress.is_none() {
        return Ok(ok(json!({
            "enabled": false,
            "status": "disabled",
            "host": null,
            "message": null,
            "updated_on": null,
        })));
    }
    match state.db.workers_tls(&id).await? {
        Some(rec) => Ok(ok(json!({
            "enabled": true,
            "status": rec.status,
            "host": rec.host,
            "message": rec.message,
            "updated_on": rec.updated_on,
        }))),
        None => Ok(ok(json!({
            "enabled": true,
            "status": "idle",
            "host": null,
            "message": null,
            "updated_on": null,
        }))),
    }
}

/// Creates an API token scoped to one account. A Selvedge extension. Platform
/// admins and account owners/developers may; account tokens and viewers may not.
/// Developers cannot mint `full` scope tokens to avoid privilege escalation.
async fn create_token(
    AxState(state): AxState<State>,
    caller: Caller,
    ext: axum::http::Extensions,
    Path(account): Path<String>,
    super::JsonBody(body): super::JsonBody<CreateToken>,
) -> ApiResult<Response> {
    if matches!(caller.0, Principal::Account { .. }) {
        return Err(ApiError::forbidden());
    }
    let id = account_access(&state, &caller, &account).await?;
    if !caller.0.may_write(&id) {
        return Err(ApiError::forbidden());
    }
    let (scope, perms) = match body.permissions {
        Some(mut p) => {
            p.normalize();
            if p.is_empty() {
                return Err(ApiError::bad_request(
                    "Token must grant at least one resource permission or AI Gateway inference access",
                ));
            }
            let inferred = p.infer_scope();
            (inferred, p)
        }
        None => {
            let s = body.scope.unwrap_or_default();
            let p = selvedge_store::TokenPermissions::from_legacy_scope(s);
            if p.is_empty() {
                return Err(ApiError::bad_request(
                    "Custom scope requires an explicit non-empty `permissions` object",
                ));
            }
            (s, p)
        }
    };
    if perms.requires_owner() && !caller.0.may_manage_account(&id) {
        return Err(ApiError::new(
            http::StatusCode::FORBIDDEN,
            10044,
            "Only account owners and platform admins may create tokens with account-management write access",
        ));
    }
    if let Some(days) = body.expires_in_days
        && !(1..=3650).contains(&days)
    {
        return Err(ApiError::bad_request("expires_in_days must be between 1 and 3650"));
    }
    let name = body.name.trim();
    if name.is_empty() || name.len() > 255 {
        return Err(ApiError::bad_request("token name must be 1-255 characters"));
    }
    let creator = super::dash_user(&ext).map(|u| u.id.as_str());
    let (token_id, token, expires_at) = state
        .db
        .create_token_scoped(Some(&id), name, creator, scope, Some(&perms), body.expires_in_days)
        .await?;
    // R2's S3 API: access key id = the token's id, secret = SHA-256 of its value.
    Ok(ok(json!({
        "id": token_id,
        "name": name,
        "scope": scope,
        "permissions": perms,
        "expires_at": expires_at,
        "value": token,
        "s3": { "access_key_id": token_id, "secret_access_key": selvedge_core::sha256_hex(token.as_bytes()) },
    })))
}

async fn get_quotas(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let a = state.db.account(&id).await?.ok_or_else(|| ApiError::not_found("Account not found"))?;
    let usage = state.db.account_usage(&id).await?;
    let overrides = state.db.account_quota_overrides(&id).await?;
    let effective = selvedge_store::quotas::EffectiveQuotas::resolve(&overrides, &state.default_quotas);
    Ok(ok(json!({
        "usage": usage,
        "effective": effective,
        "overrides": overrides,
        "defaults": state.default_quotas,
        "suspended": a.suspended,
        "suspended_reason": a.suspended_reason,
        "suspended_at": a.suspended_at,
    })))
}

async fn put_quotas(
    AxState(state): AxState<State>,
    caller: Caller,
    ext: axum::http::Extensions,
    Path(account): Path<String>,
    super::JsonBody(body): super::JsonBody<selvedge_store::quotas::QuotaOverrides>,
) -> ApiResult<Response> {
    super::require_admin(&caller)?;
    let id = account_access(&state, &caller, &account).await?;
    let vals = [
        body.max_scripts,
        body.max_kv_namespaces,
        body.max_d1_databases,
        body.max_r2_buckets,
        body.max_queues,
        body.max_access_apps,
        body.requests_per_minute,
    ];
    if vals.iter().any(|v| v.is_some_and(|n| n < 0)) {
        return Err(ApiError::bad_request("quota values must be >= 0 or null"));
    }
    let overrides = state.db.set_account_quotas(&id, &body).await?;
    let a = state.db.account(&id).await?.ok_or_else(|| ApiError::not_found("Account not found"))?;
    let usage = state.db.account_usage(&id).await?;
    let effective = selvedge_store::quotas::EffectiveQuotas::resolve(&overrides, &state.default_quotas);
    tracing::info!(account = %id, by = super::dash_user(&ext).map(|u| u.id.as_str()), "account quotas updated");
    Ok(ok(json!({
        "usage": usage,
        "effective": effective,
        "overrides": overrides,
        "defaults": state.default_quotas,
        "suspended": a.suspended,
        "suspended_reason": a.suspended_reason,
        "suspended_at": a.suspended_at,
    })))
}

#[derive(Deserialize)]
struct SuspendBody {
    suspended: bool,
    #[serde(default)]
    reason: Option<String>,
}

async fn put_suspend(
    AxState(state): AxState<State>,
    caller: Caller,
    ext: axum::http::Extensions,
    Path(account): Path<String>,
    super::JsonBody(body): super::JsonBody<SuspendBody>,
) -> ApiResult<Response> {
    super::require_admin(&caller)?;
    let id = account_access(&state, &caller, &account).await?;
    let reason = body.reason.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if reason.is_some_and(|r| r.len() > 500) {
        return Err(ApiError::bad_request("suspension reason must be at most 500 characters"));
    }
    let res = state
        .db
        .set_account_suspended(&id, body.suspended, reason)
        .await?
        .ok_or_else(|| ApiError::not_found("Account not found"))?;
    tracing::info!(
        account = %id,
        suspended = res.suspended,
        by = super::dash_user(&ext).map(|u| u.id.as_str()),
        "account suspension updated"
    );
    Ok(ok(json!(res)))
}

#[derive(Deserialize)]
struct AnalyticsQuery {
    hours: Option<u32>,
    script: Option<String>,
}

async fn get_analytics(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<AnalyticsQuery>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let report = state
        .db
        .account_analytics(&id, q.script.as_deref().filter(|s| !s.is_empty()), q.hours.unwrap_or(24))
        .await?;
    Ok(ok(json!(report)))
}
