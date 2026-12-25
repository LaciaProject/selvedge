//! Internal endpoints for agents and gateways. Authenticated with the shared
//! internal token; never exposed outside the cluster.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use selvedge_core::AccountId;
use serde_json::json;

use super::{Internal, State};
use crate::error::{ApiError, ApiResult};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/internal/v1/routes", get(routes_table))
        .route("/internal/v1/analytics", post(ingest_analytics))
        .route("/internal/v1/access/logs", post(ingest_access_logs))
        .route("/internal/v1/logpush/http", post(ingest_http_logpush))
        .route("/internal/v1/observability/ingest-logs", post(ingest_worker_logs))
        .route("/internal/v1/observability/ingest-spans", post(ingest_worker_spans))
        .route("/internal/v1/ai-gateway/snapshot", get(ai_gateway_snapshot))
        .route("/internal/v1/ai-gateway/ingest-logs", post(ingest_ai_logs))
        .route("/internal/v1/ai-gateway/ingest-analytics", post(ingest_ai_analytics))
        .route("/internal/v1/ai-gateway/settle-credits", post(settle_ai_credits))
        .route("/internal/v1/ai-gateway/settle-policy-spend", post(settle_ai_policy_spend))
        .route(
            "/internal/v1/ai-gateway/accounts/{account}/gateways/{gateway}/logs/{log_id}",
            get(internal_get_ai_log).patch(internal_patch_ai_log),
        )
        .route("/internal/v1/ai-gateway/proxy/{*rest}", axum::routing::any(internal_proxy_ai_gateway))
        .route("/internal/v1/access/service-jwt", post(access_service_jwt))
        .route("/internal/v1/accounts/{account}/generation", get(generation))
        .route("/internal/v1/generations", get(generations))
        .route("/internal/v1/accounts/{account}/bundle", get(bundle))
        .route("/internal/v1/blobs/{sha}", get(blob))
        .route("/healthz", get(|| async { "ok" }))
}

/// The routing table, with an ETag so gateways can poll cheaply.
async fn routes_table(
    AxState(state): AxState<State>,
    _: Internal,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let mut routes = state.db.routes(state.workers_dev_zone.as_deref()).await?;
    routes.sort_by(|a, b| a.hostname.cmp(&b.hostname));
    // Zone route patterns; custom domains and workers.dev hostnames win.
    let patterns = state.db.pattern_routes().await?;
    // Access apps, reusable access groups, service tokens and public JWKS (RFC 0005, RFC 0009).
    let access_apps = state.db.list_all_enabled_access_apps().await?;
    let (access_groups, access_tokens, access_jwks, revoked_sessions) = if access_apps.is_empty() {
        (Vec::new(), Vec::new(), Vec::new(), std::collections::HashSet::new())
    } else {
        let groups = state.db.list_all_access_groups().await?;
        let tokens = state.db.list_all_gateway_service_tokens().await?;
        let jwks = crate::access::public_jwks(&state.db, &state.secrets).await?;
        let revoked: std::collections::HashSet<String> =
            state.db.list_active_revoked_access_sessions().await?.into_iter().collect();
        (groups, tokens, jwks, revoked)
    };
    let access = crate::access::GatewayAccessTable {
        dash_url: state.dash_url.clone(),
        jwks: access_jwks,
        apps: access_apps,
        groups: access_groups,
        service_tokens: access_tokens,
        revoked_sessions,
    };
    let governance = state.db.gateway_governance(&state.default_quotas).await?;
    let edge = state.db.gateway_edge_table().await?;
    let trace_configs: Vec<(String, String, f64)> = state
        .db
        .all_script_trace_configs()
        .await?
        .into_iter()
        .map(|(a, s, obs)| (a, s, obs.traces_sample_rate()))
        .collect();
    let body = serde_json::to_vec(&json!({
        "routes": routes,
        "patterns": patterns,
        "access": access,
        "governance": governance,
        "edge": edge,
        "trace_configs": trace_configs,
    }))
    .map_err(anyhow::Error::from)?;
    let etag = format!("\"{}\"", &selvedge_core::sha256_hex(&body)[..32]);
    if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return Ok((StatusCode::NOT_MODIFIED, [("etag", etag)]).into_response());
    }
    Ok(([("etag", etag), ("content-type", "application/json".to_owned())], body).into_response())
}

/// Receives periodic per-account, per-script rollup batches from gateways (RFC 0008).
async fn ingest_analytics(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::analytics::AnalyticsDelta>>,
) -> ApiResult<Response> {
    if batch.len() > 10_000 {
        return Err(ApiError::bad_request("analytics batch exceeds maximum size"));
    }
    state.db.ingest_analytics(&batch).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Receives periodic Access enforcement log batches from gateways (RFC 0010).
async fn ingest_access_logs(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::access::AccessAuthLogInput>>,
) -> ApiResult<Response> {
    if batch.len() > 2_000 {
        return Err(ApiError::bad_request("access log batch exceeds maximum size"));
    }
    state.db.insert_access_auth_logs(&batch).await?;
    if !batch.is_empty() {
        let db = state.db.clone();
        let blobs = state.blobs.clone();
        let secrets = state.secrets.clone();
        let http = state.http.clone();
        tokio::spawn(async move {
            crate::observability::dispatch_access_logpush_batch(db, blobs, secrets, http, batch).await;
        });
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Receives periodic sampled HTTP request log batches from gateways for Logpush (RFC 0011).
async fn ingest_http_logpush(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<crate::observability::HttpRequestLog>>,
) -> ApiResult<Response> {
    if batch.len() > 2_000 {
        return Err(ApiError::bad_request("http logpush batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        let db = state.db.clone();
        let blobs = state.blobs.clone();
        let secrets = state.secrets.clone();
        let http = state.http.clone();
        tokio::spawn(async move {
            crate::observability::dispatch_http_logpush_batch(db, blobs, secrets, http, batch).await;
        });
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Receives periodic Workers Logs batches from runner agents (RFC 0013).
async fn ingest_worker_logs(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<crate::workers_obs::IngestLogBatchItem>>,
) -> ApiResult<Response> {
    if batch.len() > 2_000 {
        return Err(ApiError::bad_request("observability log batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        let db = state.db.clone();
        let blobs = state.blobs.clone();
        let secrets = state.secrets.clone();
        let http = state.http.clone();
        let default_quotas = state.default_quotas.clone();
        let quota_tracker = state.observability_quota.clone();
        tokio::spawn(async move {
            crate::workers_obs::process_ingested_logs(
                db,
                blobs,
                secrets,
                http,
                default_quotas,
                quota_tracker,
                batch,
            )
            .await;
        });
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Receives periodic distributed trace span batches from gateways and runner agents (RFC 0013).
async fn ingest_worker_spans(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::workers_obs::WorkerTraceSpanInput>>,
) -> ApiResult<Response> {
    if batch.len() > 4_000 {
        return Err(ApiError::bad_request("observability span batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        let db = state.db.clone();
        let secrets = state.secrets.clone();
        let http = state.http.clone();
        tokio::spawn(async move {
            crate::workers_obs::process_ingested_spans(db, secrets, http, batch).await;
        });
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Syncs AI Gateway configuration, BYOK keys, Wholesale providers, credits, pricing & routes to gateways.
async fn ai_gateway_snapshot(
    AxState(state): AxState<State>,
    _: Internal,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let snap = state.db.gateway_ai_snapshot(&state.secrets).await?;
    let body = serde_json::to_vec(&snap).map_err(anyhow::Error::from)?;
    let etag = format!("\"{}\"", &selvedge_core::sha256_hex(&body)[..32]);
    if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return Ok((StatusCode::NOT_MODIFIED, [("etag", etag)]).into_response());
    }
    Ok(([("etag", etag), ("content-type", "application/json".to_owned())], body).into_response())
}

async fn ingest_ai_logs(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::ai_gateway::AiGatewayLogInput>>,
) -> ApiResult<Response> {
    if batch.len() > 4_000 {
        return Err(ApiError::bad_request("AI log batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        state.db.insert_ai_gateway_logs(&batch).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn ingest_ai_analytics(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::ai_gateway::AiAnalyticsDelta>>,
) -> ApiResult<Response> {
    if batch.len() > 10_000 {
        return Err(ApiError::bad_request("AI analytics batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        state.db.ingest_ai_analytics(&batch).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn settle_ai_credits(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::ai_gateway::AiCreditSettlementDelta>>,
) -> ApiResult<Response> {
    if batch.len() > 5_000 {
        return Err(ApiError::bad_request("AI credit settlement batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        state.db.settle_ai_usage_batch(&batch).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn settle_ai_policy_spend(
    AxState(state): AxState<State>,
    _: Internal,
    Json(batch): Json<Vec<selvedge_store::ai_gateway::AiPolicySpendEntry>>,
) -> ApiResult<Response> {
    if batch.len() > 10_000 {
        return Err(ApiError::bad_request("AI policy spend batch exceeds maximum size"));
    }
    if !batch.is_empty() {
        state.db.flush_ai_policy_spend(&batch).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn internal_get_ai_log(
    AxState(state): AxState<State>,
    _: Internal,
    Path((account, gateway, log_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let log = state
        .db
        .get_ai_gateway_log(&account, &gateway, &log_id)
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway log not found"))?;
    Ok(Json(log).into_response())
}

#[derive(serde::Deserialize)]
struct InternalPatchAiLog {
    score: Option<i16>,
    metadata: Option<serde_json::Value>,
}

async fn internal_patch_ai_log(
    AxState(state): AxState<State>,
    _: Internal,
    Path((account, gateway, log_id)): Path<(String, String, String)>,
    Json(body): Json<InternalPatchAiLog>,
) -> ApiResult<Response> {
    let log = state
        .db
        .patch_ai_gateway_log(&account, &gateway, &log_id, body.score, body.metadata.as_ref())
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway log not found"))?;
    Ok(Json(log).into_response())
}

/// Relays internal `env.AI` binding calls from runners over mTLS to `gateway-internal`
/// so runners never need direct `GATEWAY_INTERNAL_CLIENTS` access.
async fn internal_proxy_ai_gateway(
    AxState(state): AxState<State>,
    _: Internal,
    Path(rest): Path<String>,
    req: axum::extract::Request,
) -> ApiResult<Response> {
    let Some(gw) = state.gateway_url.as_deref().filter(|s| !s.is_empty()) else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            2006,
            "SELVEDGE_GATEWAY_URL is not configured on API",
        ));
    };
    let method = req.method().clone();
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let url = format!("{}/{rest}{query}", gw.trim_end_matches('/'));
    let headers = req.headers().clone();
    let body = axum::body::to_bytes(req.into_body(), 16 << 20)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;

    let mut out = state
        .http
        .request(method, url)
        .header(crate::agent::TOKEN_HEADER, &state.internal_token)
        .header(crate::ai_gateway::AI_INTERNAL_HEADER, "1");
    for (k, v) in &headers {
        let name = k.as_str().to_ascii_lowercase();
        if name == "content-type" || name.starts_with("cf-aig-") {
            out = out.header(k, v);
        }
    }
    if !body.is_empty() {
        out = out.body(body);
    }
    let resp = out
        .send()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, 2006, format!("AI Gateway relay failed: {e}")))?;
    let status = resp.status();
    let mut builder = Response::builder().status(status);
    for (k, v) in resp.headers() {
        let name = k.as_str().to_ascii_lowercase();
        if name == "content-type" || name.starts_with("cf-aig-") {
            builder = builder.header(k, v);
        }
    }
    let bytes = resp.bytes().await.unwrap_or_default();
    Ok(builder.body(axum::body::Body::from(bytes)).map_err(anyhow::Error::from)?)
}

#[derive(serde::Deserialize)]
struct ServiceJwtReq {
    app_id: String,
    account_id: String,
    token_id: String,
    client_id: String,
}

/// Mints a short-lived EdDSA `Cf-Access-Jwt-Assertion` for a Service Token
/// already validated by a gateway (private signing keys stay on the API).
async fn access_service_jwt(
    AxState(state): AxState<State>,
    _: Internal,
    Json(body): Json<ServiceJwtReq>,
) -> ApiResult<Response> {
    let app = state
        .db
        .get_access_app_by_id(&body.app_id)
        .await?
        .filter(|a| a.enabled && a.account_id == body.account_id)
        .ok_or_else(|| ApiError::not_found("Access application not found"))?;
    let _ = state.db.touch_access_service_token(&body.token_id).await;
    let key = crate::access::ensure_active_key(&state.db, &state.secrets).await?;
    let now = crate::access::unix_now();
    let exp = now + 300;
    let claims = crate::access::AccessClaims {
        aud: vec![app.aud],
        sub: body.token_id,
        sid: None,
        email: None,
        groups: Vec::new(),
        idp_id: None,
        common_name: Some(body.client_id),
        iss: state.dash_url.clone().unwrap_or_else(|| "selvedge".into()),
        iat: now,
        exp,
        token_type: "service".into(),
    };
    let jwt = crate::access::sign_jwt(&key, &claims)?;
    Ok(Json(json!({ "jwt": jwt, "expires_at": exp })).into_response())
}

fn account_id(raw: &str) -> ApiResult<AccountId> {
    raw.parse().map_err(|_| ApiError::not_found("Account not found"))
}

async fn generation(
    AxState(state): AxState<State>,
    _: Internal,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_id(&account)?;
    let generation =
        state.db.generation(&id).await?.ok_or_else(|| ApiError::not_found("Account not found"))?;
    Ok(Json(json!({ "generation": generation })).into_response())
}

#[derive(serde::Deserialize)]
struct After {
    after: Option<i64>,
}

/// Accounts that changed after a cursor: `{"changes": [[account, generation]], "cursor": n}`.
/// Without `after`, only the current cursor.
async fn generations(
    AxState(state): AxState<State>,
    _: Internal,
    axum::extract::Query(q): axum::extract::Query<After>,
) -> ApiResult<Response> {
    let Some(after) = q.after else {
        return Ok(Json(json!({
            "changes": [],
            "cursor": state.db.generation_head().await?,
            "tails": state.db.tailed_scripts().await?,
        }))
        .into_response());
    };
    let changes = state.db.generations_after(after, 1000).await?;
    let cursor = changes.last().map_or(after, |(_, g)| *g);
    // Scripts someone is tailing, so agents forward only their trace events.
    let tails = state.db.tailed_scripts().await?;
    Ok(Json(json!({ "changes": changes, "cursor": cursor, "tails": tails })).into_response())
}

async fn bundle(
    AxState(state): AxState<State>,
    _: Internal,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_id(&account)?;
    let bundle = state
        .db
        .bundle(&state.secrets, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("Account not found"))?;
    Ok(Json(bundle).into_response())
}

async fn blob(AxState(state): AxState<State>, _: Internal, Path(sha): Path<String>) -> ApiResult<Response> {
    let bytes = state
        .blobs
        .get(&sha)
        .await
        .map_err(|_| ApiError::not_found("Blob not found"))?
        .ok_or_else(|| ApiError::not_found("Blob not found"))?;
    Ok(([("content-type", "application/octet-stream")], bytes).into_response())
}
