//! Control-plane API for Logpush Jobs, Alert Webhooks, Alert Rules & Delivery History (RFC 0011).

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::response::Response;
use axum::routing::{delete, get, patch, post, put};
use chrono::Utc;
use selvedge_store::observability::{AlertRuleInput, LogpushJobInput};
use selvedge_store::workers_obs::{ObservabilityDestinationInput, TelemetryQuery};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{Caller, JsonBody, State, account_access};
use crate::error::{ApiError, ApiResult, ok};

pub fn routes() -> Router<State> {
    Router::new()
        .route("/client/v4/accounts/{account}/logpush/jobs", get(list_logpush).post(create_logpush))
        .route("/client/v4/accounts/{account}/logpush/jobs/{id}", put(update_logpush).delete(delete_logpush))
        .route("/client/v4/accounts/{account}/logpush/jobs/{id}/test", post(test_logpush))
        .route(
            "/client/v4/accounts/{account}/selvedge/alerts/webhooks",
            get(list_webhooks).post(create_webhook),
        )
        .route("/client/v4/accounts/{account}/selvedge/alerts/webhooks/{id}", delete(delete_webhook))
        .route("/client/v4/accounts/{account}/selvedge/alerts/webhooks/{id}/test", post(test_webhook))
        .route("/client/v4/accounts/{account}/selvedge/alerts/rules", get(list_rules).post(create_rule))
        .route(
            "/client/v4/accounts/{account}/selvedge/alerts/rules/{id}",
            put(update_rule).delete(delete_rule),
        )
        .route("/client/v4/accounts/{account}/selvedge/alerts/deliveries", get(list_deliveries))
        // RFC 0013: Workers Observability (Logs, Traces, Issues, OTLP Destinations, Query Builder)
        .route(
            "/client/v4/accounts/{account}/workers/observability/destinations",
            get(list_destinations).post(create_destination),
        )
        .route(
            "/client/v4/accounts/{account}/workers/observability/destinations/{slug}",
            get(get_destination).patch(update_destination).delete(delete_destination),
        )
        .route(
            "/client/v4/accounts/{account}/workers/observability/destinations/{slug}/test",
            post(test_destination),
        )
        .route("/client/v4/accounts/{account}/workers/observability/telemetry/query", post(query_telemetry))
        .route("/client/v4/accounts/{account}/workers/observability/invocations/{id}", get(get_invocation))
        .route(
            "/client/v4/accounts/{account}/workers/observability/queries",
            get(list_saved_queries).post(create_saved_query),
        )
        .route("/client/v4/accounts/{account}/workers/observability/queries/{id}", delete(delete_saved_query))
        .route("/client/v4/accounts/{account}/workers/observability/traces", get(list_traces))
        .route("/client/v4/accounts/{account}/workers/observability/traces/{trace_id}", get(get_trace))
        .route("/client/v4/accounts/{account}/workers/observability/issues", get(list_issues))
        .route("/client/v4/accounts/{account}/workers/observability/issues/{id}", patch(update_issue))
}

#[derive(Deserialize)]
struct LogpushBody {
    name: String,
    dataset: String,
    destination_type: String,
    destination_conf: Value,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default = "default_sample_rate")]
    sample_rate: f64,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_sample_rate() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}

fn validate_logpush(body: LogpushBody) -> ApiResult<LogpushJobInput> {
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("job name must be 1..=128 characters"));
    }
    let dataset = body.dataset.trim().to_ascii_lowercase();
    if !matches!(dataset.as_str(), "http_requests" | "access_events" | "workers_trace_events") {
        return Err(ApiError::bad_request(
            "dataset must be `http_requests`, `access_events`, or `workers_trace_events`",
        ));
    }
    let dest_type = body.destination_type.trim().to_ascii_lowercase();
    match dest_type.as_str() {
        "http" => {
            let url = body
                .destination_conf
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::bad_request("destination_conf.url is required"))?;
            crate::observability::validate_webhook_url(url).map_err(ApiError::bad_request)?;
        }
        "r2" => {
            let bucket = body
                .destination_conf
                .get("bucket")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| ApiError::bad_request("destination_conf.bucket is required"))?;
            if !super::valid_bucket_name(bucket) {
                return Err(ApiError::bad_request(format!("invalid R2 bucket name: {bucket}")));
            }
        }
        _ => return Err(ApiError::bad_request("destination_type must be `http` or `r2`")),
    }
    if !(0.01..=1.0).contains(&body.sample_rate) {
        return Err(ApiError::bad_request("sample_rate must be between 0.01 and 1.0"));
    }
    Ok(LogpushJobInput {
        name,
        dataset,
        destination_type: dest_type,
        destination_conf: body.destination_conf,
        secret: body.secret,
        sample_rate: body.sample_rate,
        enabled: body.enabled,
    })
}

async fn list_logpush(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let jobs = state.db.list_logpush_jobs(account_id.as_str()).await?;
    Ok(ok(json!(jobs)))
}

async fn create_logpush(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<LogpushBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let input = validate_logpush(body)?;
    if input.destination_type == "r2" {
        let bucket = input.destination_conf["bucket"].as_str().unwrap_or("");
        if state.db.r2_bucket(&account_id, bucket).await?.is_none() {
            return Err(ApiError::bad_request(format!("R2 bucket `{bucket}` does not exist")));
        }
    }
    let job = state.db.create_logpush_job(&state.secrets, account_id.as_str(), &input).await?;
    Ok(ok(json!(job)))
}

async fn update_logpush(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
    JsonBody(body): JsonBody<LogpushBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let input = validate_logpush(body)?;
    let job = state
        .db
        .update_logpush_job(&state.secrets, account_id.as_str(), &id, &input)
        .await?
        .ok_or_else(|| ApiError::not_found("Logpush job not found"))?;
    Ok(ok(json!(job)))
}

async fn delete_logpush(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_logpush_job(account_id.as_str(), &id).await? {
        return Err(ApiError::not_found("Logpush job not found"));
    }
    Ok(ok(json!({ "id": id })))
}

async fn test_logpush(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let job = state
        .db
        .get_logpush_job_with_secret(&state.secrets, account_id.as_str(), &id)
        .await?
        .ok_or_else(|| ApiError::not_found("Logpush job not found"))?;
    let sample = json!({
        "timestamp": Utc::now().to_rfc3339(),
        "account_id": account_id.as_str(),
        "dataset": job.job.dataset,
        "test": true,
        "message": "Selvedge Logpush test event",
    });
    let mut payload = serde_json::to_vec(&sample).map_err(anyhow::Error::from)?;
    payload.push(b'\n');
    match crate::observability::deliver_logpush_payload(
        &state.db,
        &state.blobs,
        &state.http,
        &job,
        payload,
        1,
    )
    .await
    {
        Ok(()) => Ok(ok(json!({ "ok": true }))),
        Err(e) => Ok(ok(json!({ "ok": false, "error": e }))),
    }
}

// ---- Alert Webhooks ----

#[derive(Deserialize)]
struct WebhookBody {
    name: String,
    url: String,
    #[serde(default)]
    secret: Option<String>,
}

async fn list_webhooks(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_alert_webhooks(account_id.as_str()).await?;
    Ok(ok(json!(list)))
}

async fn create_webhook(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<WebhookBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("webhook name must be 1..=128 characters"));
    }
    let url = crate::observability::validate_webhook_url(&body.url).map_err(ApiError::bad_request)?;
    let wh = state
        .db
        .create_alert_webhook(&state.secrets, account_id.as_str(), name, &url, body.secret.as_deref())
        .await?;
    Ok(ok(json!(wh)))
}

async fn delete_webhook(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_alert_webhook(account_id.as_str(), &id).await? {
        return Err(ApiError::not_found("Alert webhook not found"));
    }
    Ok(ok(json!({ "id": id })))
}

async fn test_webhook(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let wh = state
        .db
        .get_alert_webhook_with_secret(&state.secrets, account_id.as_str(), &id)
        .await?
        .ok_or_else(|| ApiError::not_found("Alert webhook not found"))?;
    let payload = json!({
        "event": "selvedge.alert.test",
        "account_id": account_id.as_str(),
        "webhook": { "id": wh.webhook.id, "name": wh.webhook.name },
        "sent_at": Utc::now().to_rfc3339(),
    });
    let (status_code, delivered, error) =
        crate::observability::send_alert_webhook(&state.http, &wh, &payload).await;
    Ok(ok(json!({
        "ok": delivered,
        "status_code": status_code,
        "error": error,
    })))
}

// ---- Alert Rules & Deliveries ----

#[derive(Deserialize)]
struct AlertRuleBody {
    name: String,
    metric: String,
    threshold: f64,
    #[serde(default = "default_window")]
    window_minutes: i32,
    #[serde(default = "default_cooldown")]
    cooldown_minutes: i32,
    #[serde(default)]
    script_name: Option<String>,
    webhook_id: String,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_window() -> i32 {
    5
}
fn default_cooldown() -> i32 {
    15
}

fn validate_alert_rule(body: AlertRuleBody) -> ApiResult<AlertRuleInput> {
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("alert rule name must be 1..=128 characters"));
    }
    let metric = body.metric.trim().to_ascii_lowercase();
    if !matches!(
        metric.as_str(),
        "error_5xx_count"
            | "error_5xx_rate"
            | "rate_limited_count"
            | "access_denied_count"
            | "avg_latency_ms"
    ) {
        return Err(ApiError::bad_request(
            "metric must be one of: error_5xx_count, error_5xx_rate, rate_limited_count, access_denied_count, avg_latency_ms",
        ));
    }
    if !body.threshold.is_finite() || body.threshold < 0.0 {
        return Err(ApiError::bad_request("threshold must be a non-negative finite number"));
    }
    if !(1..=1440).contains(&body.window_minutes) {
        return Err(ApiError::bad_request("window_minutes must be 1..=1440"));
    }
    if !(1..=1440).contains(&body.cooldown_minutes) {
        return Err(ApiError::bad_request("cooldown_minutes must be 1..=1440"));
    }
    Ok(AlertRuleInput {
        name,
        metric,
        threshold: body.threshold,
        window_minutes: body.window_minutes,
        cooldown_minutes: body.cooldown_minutes,
        script_name: body.script_name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
        webhook_id: body.webhook_id.trim().to_owned(),
        enabled: body.enabled,
    })
}

async fn list_rules(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_alert_rules(account_id.as_str()).await?;
    Ok(ok(json!(list)))
}

async fn create_rule(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<AlertRuleBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let input = validate_alert_rule(body)?;
    if state
        .db
        .get_alert_webhook_with_secret(&state.secrets, account_id.as_str(), &input.webhook_id)
        .await?
        .is_none()
    {
        return Err(ApiError::bad_request("webhook_id not found in this account"));
    }
    let rule = state.db.create_alert_rule(account_id.as_str(), &input).await?;
    Ok(ok(json!(rule)))
}

async fn update_rule(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
    JsonBody(body): JsonBody<AlertRuleBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let input = validate_alert_rule(body)?;
    if state
        .db
        .get_alert_webhook_with_secret(&state.secrets, account_id.as_str(), &input.webhook_id)
        .await?
        .is_none()
    {
        return Err(ApiError::bad_request("webhook_id not found in this account"));
    }
    let rule = state
        .db
        .update_alert_rule(account_id.as_str(), &id, &input)
        .await?
        .ok_or_else(|| ApiError::not_found("Alert rule not found"))?;
    Ok(ok(json!(rule)))
}

async fn delete_rule(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_alert_rule(account_id.as_str(), &id).await? {
        return Err(ApiError::not_found("Alert rule not found"));
    }
    Ok(ok(json!({ "id": id })))
}

#[derive(Deserialize)]
struct DeliveryQuery {
    limit: Option<i64>,
}

async fn list_deliveries(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<DeliveryQuery>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_alert_deliveries(account_id.as_str(), q.limit.unwrap_or(50)).await?;
    Ok(ok(json!(list)))
}

// ---- RFC 0013: OTLP Destinations ----

#[derive(Deserialize)]
struct DestinationBody {
    #[serde(default)]
    slug: Option<String>,
    #[serde(default = "default_otlp_kind")]
    kind: String,
    #[serde(default = "default_signals")]
    signals: Vec<String>,
    endpoint: String,
    #[serde(default = "default_protocol")]
    protocol: String,
    #[serde(default)]
    headers: Option<BTreeMap<String, String>>,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_otlp_kind() -> String {
    "otlp".into()
}
fn default_signals() -> Vec<String> {
    vec!["logs".into(), "traces".into()]
}
fn default_protocol() -> String {
    "http/json".into()
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 64
        && slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn validate_destination(slug_raw: &str, body: DestinationBody) -> ApiResult<ObservabilityDestinationInput> {
    let slug = slug_raw.trim().to_ascii_lowercase();
    if !valid_slug(&slug) {
        return Err(ApiError::bad_request("slug must be 1..=64 chars of a-z, 0-9, '-' or '_'"));
    }
    let kind = body.kind.trim().to_ascii_lowercase();
    if kind != "otlp" {
        return Err(ApiError::bad_request("kind must be `otlp`"));
    }
    let protocol = body.protocol.trim().to_ascii_lowercase();
    if protocol != "http/json" {
        return Err(ApiError::bad_request("protocol must be `http/json`"));
    }
    let mut signals = Vec::new();
    for s in body.signals {
        let s = s.trim().to_ascii_lowercase();
        if !matches!(s.as_str(), "logs" | "traces") {
            return Err(ApiError::bad_request("signals entries must be `logs` or `traces`"));
        }
        if !signals.contains(&s) {
            signals.push(s);
        }
    }
    if signals.is_empty() {
        return Err(ApiError::bad_request("signals must contain at least one of `logs`, `traces`"));
    }
    let endpoint =
        crate::observability::validate_webhook_url(&body.endpoint).map_err(ApiError::bad_request)?;
    Ok(ObservabilityDestinationInput {
        slug,
        kind,
        signals,
        endpoint,
        protocol,
        headers: body.headers,
        enabled: body.enabled,
    })
}

async fn list_destinations(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_observability_destinations(&state.secrets, account_id.as_str()).await?;
    Ok(ok(json!(list)))
}

async fn get_destination(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, slug)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let dest = state
        .db
        .get_observability_destination_by_slug(&state.secrets, account_id.as_str(), &slug)
        .await?
        .ok_or_else(|| ApiError::not_found("Observability destination not found"))?;
    Ok(ok(json!(dest.destination)))
}

async fn create_destination(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<DestinationBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let slug = body.slug.clone().unwrap_or_default();
    let input = validate_destination(&slug, body)?;
    let dest = state
        .db
        .create_observability_destination(&state.secrets, account_id.as_str(), &input)
        .await
        .map_err(|e| {
        if e.to_string().contains("unique") || e.to_string().contains("duplicate") {
            ApiError::new(
                http::StatusCode::CONFLICT,
                10009,
                format!("destination `{}` already exists", input.slug),
            )
        } else {
            ApiError::from(e)
        }
    })?;
    Ok(ok(json!(dest)))
}

async fn update_destination(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, slug)): Path<(String, String)>,
    JsonBody(body): JsonBody<DestinationBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let input = validate_destination(&slug, body)?;
    let dest = state
        .db
        .update_observability_destination(&state.secrets, account_id.as_str(), &slug, &input)
        .await?
        .ok_or_else(|| ApiError::not_found("Observability destination not found"))?;
    Ok(ok(json!(dest)))
}

async fn delete_destination(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, slug)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_observability_destination(account_id.as_str(), &slug).await? {
        return Err(ApiError::not_found("Observability destination not found"));
    }
    Ok(ok(json!({ "slug": slug })))
}

async fn test_destination(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, slug)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let dest = state
        .db
        .get_observability_destination_by_slug(&state.secrets, account_id.as_str(), &slug)
        .await?
        .ok_or_else(|| ApiError::not_found("Observability destination not found"))?;
    let signal = if dest.destination.signals.iter().any(|s| s == "logs") { "logs" } else { "traces" };
    let payload = if signal == "traces" {
        let sample = selvedge_store::workers_obs::WorkerTraceSpanInput {
            trace_id: crate::workers_obs::random_trace_id(),
            span_id: crate::workers_obs::random_span_id(),
            parent_span_id: None,
            account_id: account_id.as_str().to_owned(),
            script_name: "selvedge-test".into(),
            service_name: "gateway".into(),
            operation: "GET /__selvedge/otlp-test".into(),
            status_code: "ok".into(),
            start_time_us: crate::workers_obs::now_unix_us(),
            duration_us: 1_000,
            attributes: json!({ "selvedge.test": "true" }),
        };
        crate::workers_obs::build_otlp_traces_payload(&[&sample])
    } else {
        let sample = selvedge_store::workers_obs::WorkerInvocationLogInput {
            id: selvedge_core::new_uuid_v7(),
            account_id: account_id.as_str().to_owned(),
            script_name: "selvedge-test".into(),
            version_id: None,
            trace_id: Some(crate::workers_obs::random_trace_id()),
            span_id: Some(crate::workers_obs::random_span_id()),
            event_type: "fetch".into(),
            outcome: "ok".into(),
            method: Some("GET".into()),
            host: Some("selvedge.local".into()),
            path: Some("/__selvedge/otlp-test".into()),
            status: Some(200),
            duration_ms: 1,
            cold_start: false,
            has_exception: false,
            max_log_level: Some("info".into()),
            request_meta: json!({}),
            logs_json: json!([{ "level": "info", "message": ["Selvedge OTLP test log"], "timestamp": Utc::now().timestamp_millis() }]),
            exceptions_json: json!([]),
            truncated: false,
            occurred_at_ms: Utc::now().timestamp_millis(),
        };
        crate::workers_obs::build_otlp_logs_payload(&[&sample])
    };
    match crate::workers_obs::send_otlp_payload(&state.db, &state.http, &dest, signal, &payload, 1).await {
        Ok(()) => Ok(ok(json!({ "ok": true, "signal": signal }))),
        Err(e) => Ok(ok(json!({ "ok": false, "signal": signal, "error": e }))),
    }
}

// ---- RFC 0013: Query Builder, Invocations, Saved Queries ----

async fn query_telemetry(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(q): JsonBody<TelemetryQuery>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let res = state.db.query_worker_logs(account_id.as_str(), &q).await?;
    Ok(ok(json!(res)))
}

async fn get_invocation(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let inv = state
        .db
        .get_worker_invocation_log(account_id.as_str(), &id)
        .await?
        .ok_or_else(|| ApiError::not_found("Invocation log not found"))?;
    Ok(ok(json!(inv)))
}

async fn list_saved_queries(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_saved_observability_queries(account_id.as_str()).await?;
    Ok(ok(json!(list)))
}

#[derive(Deserialize)]
struct SavedQueryBody {
    name: String,
    query: Value,
}

async fn create_saved_query(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<SavedQueryBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("query name must be 1..=128 characters"));
    }
    let saved =
        state.db.create_saved_observability_query(account_id.as_str(), name, &body.query, None).await?;
    Ok(ok(json!(saved)))
}

async fn delete_saved_query(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_saved_observability_query(account_id.as_str(), &id).await? {
        return Err(ApiError::not_found("Saved query not found"));
    }
    Ok(ok(json!({ "id": id })))
}

// ---- RFC 0013: Distributed Traces ----

#[derive(Deserialize)]
struct TraceListQuery {
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    script: Option<String>,
    limit: Option<i64>,
}

async fn list_traces(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<TraceListQuery>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state
        .db
        .list_trace_summaries(
            account_id.as_str(),
            q.from_ms,
            q.to_ms,
            q.script.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await?;
    Ok(ok(json!(list)))
}

async fn get_trace(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, trace_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let detail = state.db.get_trace_detail(account_id.as_str(), &trace_id).await?;
    Ok(ok(json!(detail)))
}

// ---- RFC 0013: Issues ----

#[derive(Deserialize)]
struct IssueListQuery {
    status: Option<String>,
    script: Option<String>,
    limit: Option<i64>,
}

async fn list_issues(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<IssueListQuery>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state
        .db
        .list_worker_issues(
            account_id.as_str(),
            q.status.as_deref(),
            q.script.as_deref(),
            q.limit.unwrap_or(100),
        )
        .await?;
    Ok(ok(json!(list)))
}

#[derive(Deserialize)]
struct UpdateIssueBody {
    status: String,
}

async fn update_issue(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
    JsonBody(body): JsonBody<UpdateIssueBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let status = body.status.trim().to_ascii_lowercase();
    if !matches!(status.as_str(), "open" | "resolved" | "ignored") {
        return Err(ApiError::bad_request("status must be `open`, `resolved`, or `ignored`"));
    }
    let issue = state
        .db
        .update_worker_issue_status(account_id.as_str(), &id, &status)
        .await?
        .ok_or_else(|| ApiError::not_found("Issue not found"))?;
    Ok(ok(json!(issue)))
}
