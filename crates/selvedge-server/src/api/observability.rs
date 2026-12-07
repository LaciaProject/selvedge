//! Control-plane API for Logpush Jobs, Alert Webhooks, Alert Rules & Delivery History (RFC 0011).

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use chrono::Utc;
use selvedge_store::observability::{AlertRuleInput, LogpushJobInput};
use serde::Deserialize;
use serde_json::{Value, json};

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
    if !matches!(dataset.as_str(), "http_requests" | "access_events") {
        return Err(ApiError::bad_request("dataset must be `http_requests` or `access_events`"));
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
