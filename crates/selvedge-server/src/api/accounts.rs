//! Accounts, tokens and the user endpoints clients call on login.

use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::response::Response;
use axum::routing::{get, post};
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
}

async fn user(caller: Caller, ext: axum::http::Extensions) -> Response {
    if let Some(u) = super::dash_user(&ext) {
        return ok(json!({ "id": u.id, "email": u.email, "first_name": u.name }));
    }
    let id = match &caller.0 {
        Principal::Admin => "admin".to_owned(),
        Principal::Account(a) => a.to_string(),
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
            .map(|a| json!({ "id": a.id, "name": a.name, "type": "standard" }))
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
    Ok(ok(json!({ "id": a.id, "name": a.name, "type": "standard" })))
}

async fn update(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    super::JsonBody(body): super::JsonBody<CreateAccount>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 255 {
        return Err(ApiError::bad_request("account name must be 1-255 characters"));
    }
    let a =
        state.db.rename_account(&id, name).await?.ok_or_else(|| ApiError::not_found("Account not found"))?;
    Ok(ok(json!({ "id": a.id, "name": a.name, "type": "standard" })))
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
/// admins and the account's dashboard users may; an account token may not
/// make more of itself.
async fn create_token(
    AxState(state): AxState<State>,
    caller: Caller,
    ext: axum::http::Extensions,
    Path(account): Path<String>,
    super::JsonBody(body): super::JsonBody<CreateToken>,
) -> ApiResult<Response> {
    if matches!(caller.0, Principal::Account(_)) {
        return Err(ApiError::forbidden());
    }
    let id = account_access(&state, &caller, &account).await?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 255 {
        return Err(ApiError::bad_request("token name must be 1-255 characters"));
    }
    let creator = super::dash_user(&ext).map(|u| u.id.as_str());
    let (token_id, token) = state.db.create_token(Some(&id), name, creator).await?;
    // R2's S3 API: access key id = the token's id, secret = SHA-256 of its value.
    Ok(ok(json!({
        "id": token_id,
        "name": name,
        "value": token,
        "s3": { "access_key_id": token_id, "secret_access_key": selvedge_core::sha256_hex(token.as_bytes()) },
    })))
}
