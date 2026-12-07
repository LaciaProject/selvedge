//! Control-plane API for Gateway Edge Rules & Edge Cache Purge (RFC 0011).

use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::response::Response;
use axum::routing::{get, post, put};
use selvedge_store::edge::{EdgeRuleAction, EdgeRuleInput, EdgeRuleMatch, EdgeRulePhase};
use serde::Deserialize;
use serde_json::json;

use super::{Caller, JsonBody, State, account_access};
use crate::error::{ApiError, ApiResult, ok};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/client/v4/accounts/{account}/selvedge/edge-rules", get(list_rules).post(create_rule))
        .route("/client/v4/accounts/{account}/selvedge/edge-rules/{id}", put(update_rule).delete(delete_rule))
        .route("/client/v4/accounts/{account}/selvedge/cache/status", get(cache_status))
        .route("/client/v4/accounts/{account}/selvedge/cache/purge", post(purge_account_cache))
        .route("/client/v4/zones/{zone}/purge_cache", post(purge_zone_cache))
}

#[derive(Deserialize)]
struct EdgeRuleBody {
    name: String,
    phase: EdgeRulePhase,
    #[serde(default = "default_priority")]
    priority: i32,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    matcher: EdgeRuleMatch,
    action: EdgeRuleAction,
}

fn default_priority() -> i32 {
    100
}
fn default_true() -> bool {
    true
}

impl From<EdgeRuleBody> for EdgeRuleInput {
    fn from(b: EdgeRuleBody) -> Self {
        Self {
            name: b.name,
            phase: b.phase,
            priority: b.priority,
            enabled: b.enabled,
            matcher: b.matcher,
            action: b.action,
        }
    }
}

async fn list_rules(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let rules = state.db.list_edge_rules(account_id.as_str()).await?;
    Ok(ok(json!(rules)))
}

async fn create_rule(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<EdgeRuleBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let mut input: EdgeRuleInput = body.into();
    crate::edge_rules::validate_input(&mut input).map_err(ApiError::bad_request)?;
    let rule = state.db.create_edge_rule(account_id.as_str(), &input).await?;
    Ok(ok(json!(rule)))
}

async fn update_rule(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
    JsonBody(body): JsonBody<EdgeRuleBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let mut input: EdgeRuleInput = body.into();
    crate::edge_rules::validate_input(&mut input).map_err(ApiError::bad_request)?;
    let rule = state
        .db
        .update_edge_rule(account_id.as_str(), &id, &input)
        .await?
        .ok_or_else(|| ApiError::not_found("Edge rule not found"))?;
    Ok(ok(json!(rule)))
}

async fn delete_rule(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_edge_rule(account_id.as_str(), &id).await? {
        return Err(ApiError::not_found("Edge rule not found"));
    }
    Ok(ok(json!({ "id": id })))
}

async fn cache_status(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let st = state.db.edge_cache_purge_state(account_id.as_str()).await?;
    Ok(ok(json!(st)))
}

#[derive(Deserialize)]
struct PurgeBody {
    #[serde(default)]
    purge_everything: bool,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    prefixes: Vec<String>,
}

fn parse_purge_targets(files: &[String], prefixes: &[String]) -> ApiResult<Vec<(Option<String>, String)>> {
    let mut out = Vec::new();
    for raw in files.iter().chain(prefixes.iter()) {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        if s.starts_with('/') {
            out.push((None, s.to_owned()));
        } else if let Ok(u) = url::Url::parse(s) {
            let host = u.host_str().map(|h| h.to_ascii_lowercase());
            let mut p = u.path().to_owned();
            if let Some(q) = u.query() {
                p.push('?');
                p.push_str(q);
            }
            out.push((host, p));
        } else if let Some((h, rest)) = s.split_once('/') {
            out.push((Some(h.to_ascii_lowercase()), format!("/{rest}")));
        } else {
            return Err(ApiError::bad_request(format!("invalid purge target: {s}")));
        }
    }
    if out.len() > 30 {
        return Err(ApiError::bad_request("at most 30 files/prefixes per purge request"));
    }
    Ok(out)
}

async fn purge_account_cache(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<PurgeBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let targets = parse_purge_targets(&body.files, &body.prefixes)?;
    if !body.purge_everything && targets.is_empty() {
        return Err(ApiError::bad_request("set purge_everything=true or supply files/prefixes"));
    }
    let st = state.db.record_edge_cache_purge(account_id.as_str(), body.purge_everything, &targets).await?;
    Ok(ok(json!({
        "id": account_id.as_str(),
        "purge_epoch": st.purge_epoch,
        "last_purged_at": st.last_purged_at,
        "prefix_entries": st.prefix_entries,
    })))
}

async fn purge_zone_cache(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(zone): Path<String>,
    JsonBody(body): JsonBody<PurgeBody>,
) -> ApiResult<Response> {
    let z = state.db.zone(&zone).await?.ok_or_else(|| ApiError::not_found("Zone not found"))?;
    if !caller.0.may_access(&z.account_id) {
        return Err(ApiError::forbidden());
    }
    let targets = parse_purge_targets(&body.files, &body.prefixes)?;
    if !body.purge_everything && targets.is_empty() {
        return Err(ApiError::bad_request("set purge_everything=true or supply files/prefixes"));
    }
    let st = state.db.record_edge_cache_purge(z.account_id.as_str(), body.purge_everything, &targets).await?;
    Ok(ok(json!({
        "id": z.id,
        "purge_epoch": st.purge_epoch,
        "last_purged_at": st.last_purged_at,
    })))
}
