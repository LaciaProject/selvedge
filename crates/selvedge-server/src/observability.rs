//! Logpush dispatchers (HTTP NDJSON & R2 bucket archive) and Webhook Alert evaluator (RFC 0011).

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Duration;

use chrono::Utc;
use hmac::{Hmac, Mac};
use selvedge_core::{AccountId, HexId};
use selvedge_store::observability::{
    AlertDeliveryInput, AlertRule, AlertWebhookWithSecret, LogpushJobWithSecret,
};
use selvedge_store::{Blobs, Db, SecretBox};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// One structured HTTP request log record shipped by gateways to Logpush (`http_requests`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpRequestLog {
    pub timestamp: String,
    pub account_id: String,
    pub script: String,
    pub host: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub duration_ms: u64,
    pub client_ip: String,
    pub country: Option<String>,
    pub cache_status: Option<String>,
    pub waf_rule: Option<String>,
    pub rate_limited: bool,
    pub access_denied: bool,
}

pub fn allow_private_webhooks() -> bool {
    std::env::var("SELVEDGE_ALLOW_PRIVATE_WEBHOOKS")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local()
        }
    }
}

/// Validates an outbound HTTP/HTTPS Logpush or Alert Webhook URL against SSRF.
pub fn validate_webhook_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| "invalid webhook URL".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("webhook URL must use http or https".into());
    }
    let Some(host) = parsed.host_str() else {
        return Err("webhook URL must include a host".into());
    };
    if !allow_private_webhooks() {
        let lower = host.to_ascii_lowercase();
        if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
            return Err("private/loopback webhook hosts are disabled by default".into());
        }
        if let Ok(ip) = host.trim_matches(|c| c == '[' || c == ']').parse::<IpAddr>()
            && is_disallowed_ip(ip)
        {
            return Err("private/loopback webhook IPs are disabled by default".into());
        }
    }
    Ok(trimmed.to_owned())
}

/// Computes `sha256=<hex>` HMAC signature for Webhook payload verification.
pub fn sign_webhook_payload(secret: &str, payload: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(payload);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

fn to_ndjson<T: Serialize>(items: &[&T]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        if let Ok(line) = serde_json::to_vec(item) {
            out.extend_from_slice(&line);
            out.push(b'\n');
        }
    }
    out
}

/// Delivers one NDJSON payload to a single Logpush job (HTTP POST or R2 object archive).
pub async fn deliver_logpush_payload(
    db: &Db,
    blobs: &Blobs,
    http: &reqwest::Client,
    job: &LogpushJobWithSecret,
    ndjson: Vec<u8>,
    count: i64,
) -> Result<(), String> {
    if ndjson.is_empty() || count <= 0 {
        return Ok(());
    }
    let res = match job.job.destination_type.as_str() {
        "http" => deliver_logpush_http(http, job, ndjson).await,
        "r2" => deliver_logpush_r2(db, blobs, job, ndjson).await,
        other => Err(format!("unsupported destination_type: {other}")),
    };
    match &res {
        Ok(()) => {
            let _ = db.record_logpush_delivery(&job.job.id, count, None).await;
        }
        Err(err) => {
            let _ = db.record_logpush_delivery(&job.job.id, 0, Some(err)).await;
        }
    }
    res
}

async fn deliver_logpush_http(
    http: &reqwest::Client,
    job: &LogpushJobWithSecret,
    ndjson: Vec<u8>,
) -> Result<(), String> {
    let url = job
        .job
        .destination_conf
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing destination_conf.url".to_owned())?;
    let url = validate_webhook_url(url)?;
    let mut req = http
        .post(&url)
        .timeout(Duration::from_secs(10))
        .header(http::header::CONTENT_TYPE, "application/x-ndjson")
        .header("x-selvedge-logpush-dataset", &job.job.dataset)
        .header("x-selvedge-logpush-job", &job.job.id);
    if let Some(headers) = job.job.destination_conf.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in headers {
            if let Some(val) = v.as_str() {
                req = req.header(k.as_str(), val);
            }
        }
    }
    if let Some(secret) = job.secret.as_deref().filter(|s| !s.is_empty()) {
        let auth_header = job
            .job
            .destination_conf
            .get("auth_header")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("authorization");
        if auth_header.eq_ignore_ascii_case("authorization") && !secret.contains(' ') {
            req = req.header("authorization", format!("Bearer {secret}"));
        } else {
            req = req.header(auth_header, secret);
        }
    }
    let resp = req.body(ndjson).send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if status.is_success() { Ok(()) } else { Err(format!("HTTP {}", status.as_u16())) }
}

async fn deliver_logpush_r2(
    db: &Db,
    blobs: &Blobs,
    job: &LogpushJobWithSecret,
    ndjson: Vec<u8>,
) -> Result<(), String> {
    let bucket_name = job
        .job
        .destination_conf
        .get("bucket")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing destination_conf.bucket".to_owned())?;
    let prefix = job
        .job
        .destination_conf
        .get("prefix")
        .and_then(|v| v.as_str())
        .unwrap_or("logpush/")
        .trim_start_matches('/');
    let account_id: AccountId =
        job.job.account_id.parse().map_err(|_| "invalid account_id on logpush job".to_owned())?;
    let Some((bucket_id, _)) = db.r2_bucket(&account_id, bucket_name).await.map_err(|e| e.to_string())?
    else {
        return Err(format!("R2 bucket `{bucket_name}` not found"));
    };
    let now = Utc::now();
    let sep = if prefix.is_empty() || prefix.ends_with('/') { "" } else { "/" };
    let key = format!(
        "{prefix}{sep}{}/{}/{}.ndjson",
        job.job.dataset,
        now.format("%Y/%m/%d"),
        format_args!("{}-{}", now.format("%H%M%S"), &HexId::random().to_string()[..8])
    );
    let bucket = crate::r2::Bucket { db, blobs, id: bucket_id };
    let req = json!({ "httpFields": { "contentType": "application/x-ndjson" } });
    let stream = futures::stream::iter(vec![Ok::<bytes::Bytes, axum::Error>(bytes::Bytes::from(ndjson))]);
    bucket.put(&key, &req, stream).await.map_err(|e| format!("{e:?}"))?;
    Ok(())
}

/// Dispatches a batch of HTTP request logs to every matching enabled `http_requests` Logpush job.
pub async fn dispatch_http_logpush_batch(
    db: Db,
    blobs: Blobs,
    secrets: SecretBox,
    http: reqwest::Client,
    events: Vec<HttpRequestLog>,
) {
    let mut by_account: HashMap<String, Vec<&HttpRequestLog>> = HashMap::new();
    for ev in &events {
        by_account.entry(ev.account_id.clone()).or_default().push(ev);
    }
    for (account_id, list) in by_account {
        let Ok(jobs) = db.list_enabled_logpush_jobs_for_account(&secrets, &account_id, "http_requests").await
        else {
            continue;
        };
        for job in jobs {
            let sampled: Vec<&HttpRequestLog> = if job.job.sample_rate >= 0.999 {
                list.clone()
            } else {
                list.iter().copied().filter(|_| rand::random::<f64>() < job.job.sample_rate).collect()
            };
            if sampled.is_empty() {
                continue;
            }
            let payload = to_ndjson(&sampled);
            let _ = deliver_logpush_payload(&db, &blobs, &http, &job, payload, sampled.len() as i64).await;
        }
    }
}

/// Dispatches Access authentication/enforcement logs to every matching enabled `access_events` Logpush job.
pub async fn dispatch_access_logpush_batch(
    db: Db,
    blobs: Blobs,
    secrets: SecretBox,
    http: reqwest::Client,
    events: Vec<selvedge_store::access::AccessAuthLogInput>,
) {
    let mut by_account: HashMap<String, Vec<&selvedge_store::access::AccessAuthLogInput>> = HashMap::new();
    for ev in &events {
        by_account.entry(ev.account_id.clone()).or_default().push(ev);
    }
    for (account_id, list) in by_account {
        let Ok(jobs) = db.list_enabled_logpush_jobs_for_account(&secrets, &account_id, "access_events").await
        else {
            continue;
        };
        for job in jobs {
            let payload = to_ndjson(&list);
            let _ = deliver_logpush_payload(&db, &blobs, &http, &job, payload, list.len() as i64).await;
        }
    }
}

/// Sends a signed JSON alert webhook and returns `(status_code, ok, error)`.
pub async fn send_alert_webhook(
    http: &reqwest::Client,
    wh: &AlertWebhookWithSecret,
    payload: &serde_json::Value,
) -> (Option<i32>, bool, Option<String>) {
    let url = match validate_webhook_url(&wh.webhook.url) {
        Ok(u) => u,
        Err(e) => return (None, false, Some(e)),
    };
    let body = match serde_json::to_vec(payload) {
        Ok(b) => b,
        Err(e) => return (None, false, Some(e.to_string())),
    };
    let mut req = http
        .post(&url)
        .timeout(Duration::from_secs(10))
        .header(http::header::CONTENT_TYPE, "application/json")
        .header("x-selvedge-event", "alert");
    if let Some(secret) = wh.secret.as_deref().filter(|s| !s.is_empty()) {
        req = req.header("x-selvedge-signature-256", sign_webhook_payload(secret, &body));
    }
    match req.body(body).send().await {
        Ok(resp) => {
            let code = resp.status().as_u16() as i32;
            let ok = resp.status().is_success();
            let err = (!ok).then(|| format!("HTTP {code}"));
            (Some(code), ok, err)
        }
        Err(e) => (None, false, Some(e.to_string())),
    }
}

/// Evaluates one Alert Rule's metric value from the account's recent analytics window.
pub fn compute_metric_value(metric: &str, totals: &selvedge_store::analytics::AnalyticsTotals) -> f64 {
    match metric {
        "error_5xx_count" => totals.status_5xx as f64,
        "error_5xx_rate" => {
            if totals.requests == 0 {
                0.0
            } else {
                (totals.status_5xx as f64 / totals.requests as f64) * 100.0
            }
        }
        "rate_limited_count" => totals.rate_limited as f64,
        "access_denied_count" => totals.access_denied as f64,
        "avg_latency_ms" => totals.avg_duration_ms,
        _ => 0.0,
    }
}

/// Background evaluator loop that checks enabled Alert Rules every 30 seconds.
pub async fn run_alert_evaluator(db: Db, secrets: SecretBox, http: reqwest::Client) {
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let Ok(rules) = db.list_due_alert_rules().await else {
            continue;
        };
        for rule in rules {
            evaluate_single_rule(&db, &secrets, &http, &rule).await;
        }
    }
}

async fn evaluate_single_rule(db: &Db, secrets: &SecretBox, http: &reqwest::Client, rule: &AlertRule) {
    let hours = ((rule.window_minutes + 59) / 60).clamp(1, 24) as u32;
    let Ok(account_id) = rule.account_id.parse::<AccountId>() else {
        return;
    };
    let Ok(report) = db.account_analytics(&account_id, rule.script_name.as_deref(), hours).await else {
        return;
    };
    let observed = compute_metric_value(&rule.metric, &report.totals);
    if observed < rule.threshold || (observed == 0.0 && rule.threshold == 0.0) {
        return;
    }
    let Ok(Some(wh)) = db.get_alert_webhook_with_secret(secrets, &rule.account_id, &rule.webhook_id).await
    else {
        return;
    };
    let payload = json!({
        "event": "selvedge.alert.triggered",
        "account_id": rule.account_id,
        "rule": {
            "id": rule.id,
            "name": rule.name,
            "metric": rule.metric,
            "threshold": rule.threshold,
            "window_minutes": rule.window_minutes,
            "script_name": rule.script_name,
        },
        "observed_value": observed,
        "triggered_at": Utc::now().to_rfc3339(),
    });
    let (status_code, ok, error) = send_alert_webhook(http, &wh, &payload).await;
    let _ = db.mark_alert_rule_triggered(&rule.id).await;
    let _ = db
        .record_alert_delivery(&AlertDeliveryInput {
            account_id: rule.account_id.clone(),
            rule_id: Some(rule.id.clone()),
            rule_name: rule.name.clone(),
            webhook_id: Some(wh.webhook.id.clone()),
            webhook_name: wh.webhook.name.clone(),
            metric: rule.metric.clone(),
            observed_value: observed,
            threshold: rule.threshold,
            status_code,
            ok,
            error,
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_hmac_signature_and_metric_math() {
        let sig = sign_webhook_payload("super-secret", br#"{"ok":true}"#);
        assert!(sig.starts_with("sha256="));
        assert_eq!(sig.len(), 7 + 64);

        let totals = selvedge_store::analytics::AnalyticsTotals {
            requests: 200,
            status_2xx: 180,
            status_3xx: 0,
            status_4xx: 10,
            status_5xx: 10,
            rate_limited: 7,
            access_denied: 3,
            avg_duration_ms: 42.5,
            max_duration_ms: 120,
        };
        assert!((compute_metric_value("error_5xx_rate", &totals) - 5.0).abs() < 1e-6);
        assert_eq!(compute_metric_value("error_5xx_count", &totals), 10.0);
        assert_eq!(compute_metric_value("rate_limited_count", &totals), 7.0);
        assert_eq!(compute_metric_value("access_denied_count", &totals), 3.0);
        assert_eq!(compute_metric_value("avg_latency_ms", &totals), 42.5);
    }
}
