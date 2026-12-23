//! Workers Observability runtime engine (RFC 0013):
//! - W3C `traceparent` parsing, generation, and deterministic head-based sampling.
//! - Automatic sensitive header and secret-pattern redaction + 64 KiB truncation.
//! - `workerd` `TraceItem` conversion to partitioned `WorkerInvocationLogInput`.
//! - Issue fingerprinting + regression webhook alerting.
//! - In-memory per-account daily persisted log quota enforcement.
//! - Standard OTLP/HTTP JSON exporter for Logs (`/v1/logs`) and Traces (`/v1/traces`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Utc;
use selvedge_core::{AccountId, ObservabilityConfig, new_uuid_v7_at, sha256_hex};
use selvedge_store::quotas::{DefaultQuotas, EffectiveQuotas};
use selvedge_store::workers_obs::{
    ObservabilityDestinationWithHeaders, WorkerInvocationLogInput, WorkerIssueUpsert, WorkerTraceSpanInput,
};
use selvedge_store::{Blobs, Db, SecretBox};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Internal header carrying W3C `traceparent` from Gateway to Runner Agent.
pub const TRACEPARENT_HEADER: &str = "x-selvedge-traceparent";

/// Maximum serialized byte size for `logs_json` and `exceptions_json` per invocation.
const MAX_JSON_PAYLOAD_BYTES: usize = 64 * 1024;

/// Sensitive HTTP headers redacted automatically from invocation logs.
const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "cf-access-jwt-assertion",
    "cf-aig-authorization",
];

// ---- W3C Trace Context ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: String,
    pub parent_span_id: Option<String>,
    pub span_id: String,
    pub sampled: bool,
}

impl TraceContext {
    /// Formats a valid W3C `traceparent` header value (`00-<trace_id>-<span_id>-<flags>`).
    pub fn to_header(&self) -> String {
        let flags = if self.sampled { "01" } else { "00" };
        format!("00-{}-{}-{flags}", self.trace_id, self.span_id)
    }
}

pub fn random_trace_id() -> String {
    let mut b: [u8; 16] = rand::random();
    if b.iter().all(|&x| x == 0) {
        b[15] = 1;
    }
    hex::encode(b)
}

pub fn random_span_id() -> String {
    let mut b: [u8; 8] = rand::random();
    if b.iter().all(|&x| x == 0) {
        b[7] = 1;
    }
    hex::encode(b)
}

/// Parses a W3C `traceparent` header (`00-<32 hex>-<16 hex>-<2 hex>`).
pub fn parse_traceparent(raw: &str) -> Option<(String, String, bool)> {
    let parts: Vec<&str> = raw.trim().split('-').collect();
    if parts.len() < 4 || parts[0] != "00" {
        return None;
    }
    let trace_id = parts[1].to_ascii_lowercase();
    let span_id = parts[2].to_ascii_lowercase();
    let flags = parts[3];
    if trace_id.len() != 32
        || span_id.len() != 16
        || flags.len() != 2
        || !trace_id.bytes().all(|b| b.is_ascii_hexdigit())
        || !span_id.bytes().all(|b| b.is_ascii_hexdigit())
        || trace_id.bytes().all(|b| b == b'0')
        || span_id.bytes().all(|b| b == b'0')
    {
        return None;
    }
    let flag_byte = u8::from_str_radix(flags, 16).ok()?;
    Some((trace_id, span_id, (flag_byte & 0x01) == 1))
}

/// Deterministic head-based sampling ratio in `[0.0, 1.0]` derived from a 32-hex `trace_id`.
pub fn trace_sample_ratio(trace_id: &str) -> f64 {
    if trace_id.len() < 8 {
        return rand::random::<f64>();
    }
    let head = u32::from_str_radix(&trace_id[..8], 16).unwrap_or(0);
    (head as f64) / (u32::MAX as f64)
}

/// Starts or continues a W3C trace context at the gateway edge.
pub fn start_gateway_trace(incoming: Option<&str>, trace_sample_rate: Option<f64>) -> TraceContext {
    let (trace_id, parent_span_id, incoming_sampled) = match incoming.and_then(parse_traceparent) {
        Some((tid, pid, sampled)) => (tid, Some(pid), sampled),
        None => (random_trace_id(), None, false),
    };
    let sampled = match trace_sample_rate {
        None => false,
        Some(rate) if rate <= 0.0 => false,
        Some(rate) if rate >= 1.0 => true,
        Some(rate) => incoming_sampled || trace_sample_ratio(&trace_id) < rate,
    };
    TraceContext { trace_id, parent_span_id, span_id: random_span_id(), sampled }
}

/// Derives a child span context inside the runner agent from gateway's `x-selvedge-traceparent`.
pub fn continue_agent_trace(incoming: Option<&str>) -> Option<TraceContext> {
    let (trace_id, parent_span_id, sampled) = parse_traceparent(incoming?)?;
    Some(TraceContext { trace_id, parent_span_id: Some(parent_span_id), span_id: random_span_id(), sampled })
}

pub fn now_unix_us() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as i64).unwrap_or(0)
}

// ---- Redaction & Payload Conversion ----

fn is_sensitive_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SENSITIVE_HEADERS.contains(&lower.as_str()) || lower.starts_with("x-selvedge-")
}

/// Masks common credential prefixes (`sk-`, `ghp_`, `AKIA`, `Bearer <token>`) in text.
pub fn redact_secrets_in_str(input: &str) -> String {
    let mut out = input.to_owned();
    // Redact `Bearer <token>` tokens.
    let mut result = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(pos) = rest.to_ascii_lowercase().find("bearer ") {
        result.push_str(&rest[..pos + 7]);
        let after = &rest[pos + 7..];
        let tok_len = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']'))
            .unwrap_or(after.len());
        if tok_len >= 8 {
            result.push_str("[REDACTED]");
        } else {
            result.push_str(&after[..tok_len]);
        }
        rest = &after[tok_len..];
    }
    result.push_str(rest);
    out = result;

    // Redact known secret key prefixes (`sk-`, `ghp_`, `github_pat_`, `AKIA`).
    for prefix in ["sk-proj-", "sk-ant-", "sk-", "ghp_", "github_pat_", "AKIA"] {
        let mut buf = String::with_capacity(out.len());
        let mut cur = out.as_str();
        while let Some(pos) = cur.find(prefix) {
            buf.push_str(&cur[..pos]);
            let after = &cur[pos..];
            let tok_len = after
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']' | ';'))
                .unwrap_or(after.len());
            if tok_len >= prefix.len() + 8 {
                buf.push_str(prefix);
                buf.push_str("[REDACTED]");
            } else {
                buf.push_str(&after[..tok_len]);
            }
            cur = &after[tok_len..];
        }
        buf.push_str(cur);
        out = buf;
    }
    out
}

fn redact_value(v: &mut Value) {
    match v {
        Value::String(s) => {
            if s.len() >= 12 {
                let red = redact_secrets_in_str(s);
                if red != *s {
                    *s = red;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                redact_value(item);
            }
        }
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if is_sensitive_header(k) {
                    *val = Value::String("[REDACTED]".into());
                } else {
                    redact_value(val);
                }
            }
        }
        _ => {}
    }
}

fn truncate_json_array(mut val: Value, max_bytes: usize) -> (Value, bool) {
    let encoded = serde_json::to_vec(&val).unwrap_or_default();
    if encoded.len() <= max_bytes {
        return (val, false);
    }
    if let Value::Array(ref mut arr) = val {
        let mut kept = Vec::new();
        let mut total = 2usize;
        for item in arr.drain(..) {
            let len = serde_json::to_vec(&item).map(|b| b.len() + 1).unwrap_or(0);
            if total + len > max_bytes {
                break;
            }
            total += len;
            kept.push(item);
        }
        return (Value::Array(kept), true);
    }
    (json!([]), true)
}

fn severity_rank(level: &str) -> u8 {
    match level.to_ascii_lowercase().as_str() {
        "debug" => 1,
        "info" => 2,
        "log" => 3,
        "warn" | "warning" => 4,
        "error" => 5,
        _ => 0,
    }
}

/// Raw tail event batch sent from runner agents to `/internal/v1/observability/ingest-logs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestLogBatchItem {
    pub account_id: String,
    pub script: String,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default = "default_true")]
    pub invocation_logs: bool,
    pub event: Value,
}

fn default_true() -> bool {
    true
}

/// Converts a workerd `TraceItem` into a sanitized, truncated `WorkerInvocationLogInput`.
pub fn parse_trace_item(item: &IngestLogBatchItem) -> WorkerInvocationLogInput {
    let ev = &item.event;
    let occurred_at_ms = ev
        .get("eventTimestamp")
        .and_then(Value::as_i64)
        .filter(|&ms| ms > 0)
        .unwrap_or_else(|| Utc::now().timestamp_millis());
    let id = new_uuid_v7_at(occurred_at_ms.max(0) as u64);

    let outcome = ev.get("outcome").and_then(Value::as_str).unwrap_or("ok").to_owned();

    let mut event_type = "fetch".to_owned();
    let mut method = None;
    let mut host = None;
    let mut path = None;
    let mut status: Option<i16> = None;
    let mut trace_id: Option<String> = None;
    let mut span_id: Option<String> = None;
    let mut req_meta = Map::new();

    if let Some(event_obj) = ev.get("event").and_then(Value::as_object) {
        if let Some(req) = event_obj.get("request").and_then(Value::as_object) {
            event_type = "fetch".into();
            method = req.get("method").and_then(Value::as_str).map(str::to_owned);
            if let Some(raw_url) = req.get("url").and_then(Value::as_str) {
                if let Ok(parsed) = url::Url::parse(raw_url) {
                    host = parsed.host_str().map(str::to_owned);
                    path = Some(parsed.path().to_owned());
                } else {
                    path = Some(raw_url.chars().take(512).collect());
                }
            }
            if let Some(hdrs) = req.get("headers").and_then(Value::as_object) {
                if let Some(tp) = hdrs.get("traceparent").and_then(Value::as_str)
                    && let Some((tid, sid, _)) = parse_traceparent(tp)
                {
                    trace_id = Some(tid);
                    span_id = Some(sid);
                }
                let mut clean_headers = Map::new();
                for (k, v) in hdrs {
                    if is_sensitive_header(k) {
                        clean_headers.insert(k.clone(), Value::String("[REDACTED]".into()));
                    } else if let Some(s) = v.as_str() {
                        clean_headers.insert(k.clone(), Value::String(redact_secrets_in_str(s)));
                    }
                }
                req_meta.insert("headers".into(), Value::Object(clean_headers));
            }
            if let Some(cf) = req.get("cf") {
                req_meta.insert("cf".into(), cf.clone());
            }
        } else if event_obj.contains_key("scheduledTime") || event_obj.contains_key("cron") {
            event_type = "scheduled".into();
            if let Some(cron) = event_obj.get("cron") {
                req_meta.insert("cron".into(), cron.clone());
            }
        } else if event_obj.contains_key("queue") {
            event_type = "queue".into();
            if let Some(q) = event_obj.get("queue") {
                req_meta.insert("queue".into(), q.clone());
            }
        } else if event_obj.contains_key("rc") || event_obj.contains_key("rpcMethod") {
            event_type = "rpc".into();
        }
        if let Some(resp) = event_obj.get("response").and_then(Value::as_object) {
            status = resp.get("status").and_then(Value::as_i64).and_then(|s| i16::try_from(s).ok());
        }
    }

    let mut logs_val = ev.get("logs").cloned().unwrap_or_else(|| json!([]));
    let mut exc_val = ev.get("exceptions").cloned().unwrap_or_else(|| json!([]));
    redact_value(&mut logs_val);
    redact_value(&mut exc_val);

    let mut max_log_level: Option<String> = None;
    let mut max_rank = 0u8;
    let mut max_ts_ms = occurred_at_ms;
    if let Some(arr) = logs_val.as_array() {
        for entry in arr {
            if let Some(lvl) = entry.get("level").and_then(Value::as_str) {
                let r = severity_rank(lvl);
                if r > max_rank {
                    max_rank = r;
                    max_log_level = Some(lvl.to_ascii_lowercase());
                }
            }
            if let Some(ts) = entry.get("timestamp").and_then(Value::as_i64)
                && ts > max_ts_ms
            {
                max_ts_ms = ts;
            }
        }
    }

    let has_exception = exc_val.as_array().is_some_and(|a| !a.is_empty())
        || matches!(outcome.as_str(), "exception" | "exceededCpu" | "exceededMemory");
    if has_exception && max_rank < 5 {
        max_log_level = Some("error".into());
    }
    if let Some(arr) = exc_val.as_array() {
        for entry in arr {
            if let Some(ts) = entry.get("timestamp").and_then(Value::as_i64)
                && ts > max_ts_ms
            {
                max_ts_ms = ts;
            }
        }
    }

    let duration_ms = ev
        .get("wallTime")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| (max_ts_ms - occurred_at_ms).max(0))
        .clamp(0, i32::MAX as i64) as i32;

    let (logs_json, trunc_logs) = truncate_json_array(logs_val, MAX_JSON_PAYLOAD_BYTES);
    let (exceptions_json, trunc_excs) = truncate_json_array(exc_val, MAX_JSON_PAYLOAD_BYTES);

    WorkerInvocationLogInput {
        id,
        account_id: item.account_id.clone(),
        script_name: item.script.clone(),
        version_id: item.version_id.clone(),
        trace_id,
        span_id,
        event_type,
        outcome,
        method,
        host,
        path,
        status,
        duration_ms,
        cold_start: false,
        has_exception,
        max_log_level,
        request_meta: Value::Object(req_meta),
        logs_json,
        exceptions_json,
        truncated: trunc_logs || trunc_excs,
        occurred_at_ms,
    }
}

/// Computes a stable issue fingerprint from script name, exception name, and top stack frame / message.
pub fn compute_issue_fingerprint(
    script_name: &str,
    exception_name: &str,
    message: &str,
    stack: Option<&str>,
) -> String {
    let top_frame = stack
        .and_then(|s| s.lines().find(|l| l.trim_start().starts_with("at ")))
        .map(str::trim)
        .unwrap_or_else(|| message.lines().next().unwrap_or(message).trim());
    let raw = format!("{script_name}\0{exception_name}\0{top_frame}");
    sha256_hex(raw.as_bytes())
}

pub fn extract_issue_upsert(log: &WorkerInvocationLogInput) -> Option<WorkerIssueUpsert> {
    if !log.has_exception {
        return None;
    }
    let first = log.exceptions_json.as_array().and_then(|a| a.first());
    let (exc_name, message, stack) = match first {
        Some(obj) => {
            let name = obj.get("name").and_then(Value::as_str).unwrap_or("Error").to_owned();
            let msg = obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Uncaught exception")
                .chars()
                .take(1024)
                .collect::<String>();
            let stack =
                obj.get("stack").and_then(Value::as_str).map(|s| s.chars().take(8192).collect::<String>());
            (name, msg, stack)
        }
        None => (
            format!("WorkerOutcome:{}", log.outcome),
            format!("Worker invocation ended with outcome `{}`", log.outcome),
            None,
        ),
    };
    let fingerprint = compute_issue_fingerprint(&log.script_name, &exc_name, &message, stack.as_deref());
    Some(WorkerIssueUpsert {
        account_id: log.account_id.clone(),
        script_name: log.script_name.clone(),
        fingerprint,
        exception_name: exc_name,
        message_sample: message,
        stack_sample: stack,
        occurred_at_ms: log.occurred_at_ms,
        invocation_id: log.id.clone(),
    })
}

// ---- Per-Account Daily Log Quota Tracker ----

#[derive(Default)]
pub struct DailyLogQuotaTracker {
    /// `(account_id, utc_day_ymd) -> persisted_count_today`
    counts: Mutex<HashMap<(String, String), u64>>,
}

impl DailyLogQuotaTracker {
    /// Reserves up to `requested` persisted log slots for `account_id` under `limit`.
    /// Returns the number of slots allowed (`0` when the daily quota is exhausted).
    pub async fn reserve(&self, db: &Db, account_id: &str, limit: Option<u32>, requested: usize) -> usize {
        let Some(limit) = limit.map(u64::from) else {
            return requested;
        };
        if requested == 0 {
            return 0;
        }
        let today = Utc::now().format("%Y-%m-%d").to_string();
        let key = (account_id.to_owned(), today.clone());

        let needs_init = {
            let map = self.counts.lock().expect("poisoned");
            !map.contains_key(&key)
        };
        if needs_init {
            let existing = db.count_account_logs_today(account_id).await.unwrap_or(0).max(0) as u64;
            let mut map = self.counts.lock().expect("poisoned");
            // Evict stale days so map stays tiny.
            map.retain(|(_, d), _| *d == today);
            map.entry(key.clone()).or_insert(existing);
        }

        let mut map = self.counts.lock().expect("poisoned");
        let cur = map.entry(key).or_insert(0);
        if *cur >= limit {
            return 0;
        }
        let avail = (limit - *cur).min(requested as u64);
        *cur += avail;
        avail as usize
    }
}

// ---- OTLP/HTTP JSON Exporter ----

fn otlp_url(base: &str, signal_path: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with(signal_path) { trimmed.to_owned() } else { format!("{trimmed}{signal_path}") }
}

fn otlp_string_attr(key: &str, val: &str) -> Value {
    json!({ "key": key, "value": { "stringValue": val } })
}

fn otlp_int_attr(key: &str, val: i64) -> Value {
    json!({ "key": key, "value": { "intValue": val.to_string() } })
}

/// Builds a standard OpenTelemetry OTLP/HTTP JSON payload for `POST /v1/logs`.
pub fn build_otlp_logs_payload(logs: &[&WorkerInvocationLogInput]) -> Value {
    let mut by_script: HashMap<(&str, &str), Vec<&WorkerInvocationLogInput>> = HashMap::new();
    for l in logs {
        by_script.entry((l.account_id.as_str(), l.script_name.as_str())).or_default().push(*l);
    }
    let mut resource_logs = Vec::with_capacity(by_script.len());
    for ((account_id, script_name), group) in by_script {
        let mut records = Vec::new();
        for inv in group {
            let ts_ns = inv.occurred_at_ms.max(0).saturating_mul(1_000_000);
            let mut base_attrs = vec![
                otlp_string_attr("selvedge.invocation_id", &inv.id),
                otlp_string_attr("selvedge.event_type", &inv.event_type),
                otlp_string_attr("selvedge.outcome", &inv.outcome),
                otlp_int_attr("selvedge.duration_ms", i64::from(inv.duration_ms)),
            ];
            if let Some(m) = &inv.method {
                base_attrs.push(otlp_string_attr("http.request.method", m));
            }
            if let Some(p) = &inv.path {
                base_attrs.push(otlp_string_attr("url.path", p));
            }
            if let Some(st) = inv.status {
                base_attrs.push(otlp_int_attr("http.response.status_code", i64::from(st)));
            }
            let severity_text = inv.max_log_level.as_deref().unwrap_or("info").to_ascii_uppercase();
            let summary_body = format!(
                "{} {} -> {} ({}ms, outcome={})",
                inv.method.as_deref().unwrap_or(&inv.event_type),
                inv.path.as_deref().unwrap_or("/"),
                inv.status.map(|s| s.to_string()).unwrap_or_else(|| "-".into()),
                inv.duration_ms,
                inv.outcome
            );
            let mut rec = json!({
                "timeUnixNano": ts_ns.to_string(),
                "observedTimeUnixNano": ts_ns.to_string(),
                "severityText": severity_text,
                "body": { "stringValue": summary_body },
                "attributes": base_attrs,
            });
            if let Some(tid) = &inv.trace_id {
                rec["traceId"] = json!(tid);
            }
            if let Some(sid) = &inv.span_id {
                rec["spanId"] = json!(sid);
            }
            records.push(rec);

            if let Some(arr) = inv.logs_json.as_array() {
                for entry in arr {
                    let msg = entry.get("message").map(|m| m.to_string()).unwrap_or_default();
                    let lvl =
                        entry.get("level").and_then(Value::as_str).unwrap_or("log").to_ascii_uppercase();
                    let log_ts_ns = entry
                        .get("timestamp")
                        .and_then(Value::as_i64)
                        .unwrap_or(inv.occurred_at_ms)
                        .max(0)
                        .saturating_mul(1_000_000);
                    let mut log_rec = json!({
                        "timeUnixNano": log_ts_ns.to_string(),
                        "severityText": lvl,
                        "body": { "stringValue": msg },
                        "attributes": [otlp_string_attr("selvedge.invocation_id", &inv.id)],
                    });
                    if let Some(tid) = &inv.trace_id {
                        log_rec["traceId"] = json!(tid);
                    }
                    if let Some(sid) = &inv.span_id {
                        log_rec["spanId"] = json!(sid);
                    }
                    records.push(log_rec);
                }
            }
        }
        resource_logs.push(json!({
            "resource": {
                "attributes": [
                    otlp_string_attr("service.name", script_name),
                    otlp_string_attr("selvedge.account_id", account_id),
                ]
            },
            "scopeLogs": [{
                "scope": { "name": "selvedge.workers.observability", "version": env!("CARGO_PKG_VERSION") },
                "logRecords": records,
            }]
        }));
    }
    json!({ "resourceLogs": resource_logs })
}

/// Builds a standard OpenTelemetry OTLP/HTTP JSON payload for `POST /v1/traces`.
pub fn build_otlp_traces_payload(spans: &[&WorkerTraceSpanInput]) -> Value {
    let mut by_script: HashMap<(&str, &str), Vec<&WorkerTraceSpanInput>> = HashMap::new();
    for s in spans {
        by_script.entry((s.account_id.as_str(), s.script_name.as_str())).or_default().push(*s);
    }
    let mut resource_spans = Vec::with_capacity(by_script.len());
    for ((account_id, script_name), group) in by_script {
        let otlp_spans: Vec<Value> = group
            .into_iter()
            .map(|s| {
                let start_ns = s.start_time_us.max(0).saturating_mul(1000);
                let end_ns = start_ns.saturating_add(s.duration_us.max(0).saturating_mul(1000));
                let mut attrs = vec![otlp_string_attr("selvedge.component", &s.service_name)];
                if let Some(obj) = s.attributes.as_object() {
                    for (k, v) in obj {
                        if let Some(sv) = v.as_str() {
                            attrs.push(otlp_string_attr(k, sv));
                        } else if let Some(iv) = v.as_i64() {
                            attrs.push(otlp_int_attr(k, iv));
                        }
                    }
                }
                let status_code = if s.status_code == "error" { 2 } else { 1 };
                let mut sp = json!({
                    "traceId": s.trace_id,
                    "spanId": s.span_id,
                    "name": format!("{} {}", s.service_name, s.operation),
                    "kind": if s.service_name == "gateway" { 2 } else { 1 },
                    "startTimeUnixNano": start_ns.to_string(),
                    "endTimeUnixNano": end_ns.to_string(),
                    "attributes": attrs,
                    "status": { "code": status_code },
                });
                if let Some(p) = &s.parent_span_id {
                    sp["parentSpanId"] = json!(p);
                }
                sp
            })
            .collect();
        resource_spans.push(json!({
            "resource": {
                "attributes": [
                    otlp_string_attr("service.name", script_name),
                    otlp_string_attr("selvedge.account_id", account_id),
                ]
            },
            "scopeSpans": [{
                "scope": { "name": "selvedge.workers.observability", "version": env!("CARGO_PKG_VERSION") },
                "spans": otlp_spans,
            }]
        }));
    }
    json!({ "resourceSpans": resource_spans })
}

/// Sends an OTLP/HTTP JSON payload to a destination with 3-attempt exponential backoff.
pub async fn send_otlp_payload(
    db: &Db,
    http: &reqwest::Client,
    dest: &ObservabilityDestinationWithHeaders,
    signal: &str,
    payload: &Value,
    item_count: i64,
) -> Result<(), String> {
    let path = if signal == "traces" { "/v1/traces" } else { "/v1/logs" };
    let url = otlp_url(&dest.destination.endpoint, path);
    let url = crate::observability::validate_webhook_url(&url)?;
    let body = serde_json::to_vec(payload).map_err(|e| e.to_string())?;

    let mut last_err = String::new();
    for attempt in 0..3u32 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(200 * (1u64 << attempt))).await;
        }
        let mut req = http
            .post(&url)
            .timeout(Duration::from_secs(10))
            .header(http::header::CONTENT_TYPE, "application/json");
        for (k, v) in &dest.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        match req.body(body.clone()).send().await {
            Ok(resp) if resp.status().is_success() => {
                crate::metrics::OTLP_EXPORTS.inc(&[signal, "ok"]);
                let _ = db
                    .record_observability_destination_delivery(&dest.destination.id, item_count, None)
                    .await;
                return Ok(());
            }
            Ok(resp) => {
                let code = resp.status().as_u16();
                last_err = format!("HTTP {code}");
                if (400..500).contains(&code) && code != 429 {
                    break;
                }
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
    }
    crate::metrics::OTLP_EXPORTS.inc(&[signal, "error"]);
    let _ = db.record_observability_destination_delivery(&dest.destination.id, 0, Some(&last_err)).await;
    Err(last_err)
}

// ---- End-to-End Ingestion Orchestrators ----

/// Processes a batch of raw tail events from runner agents:
/// 1. Converts & redacts events.
/// 2. Checks per-script `observability.logs` settings (`persist`, `destinations`, `issues`).
/// 3. Persists to partitioned PG (respecting per-account daily quota).
/// 4. Clusters exceptions into `worker_issues` and fires regression alert webhooks.
/// 5. Exports asynchronously to configured OTLP Destinations and `workers_trace_events` Logpush jobs.
pub async fn process_ingested_logs(
    db: Db,
    blobs: Blobs,
    secrets: SecretBox,
    http: reqwest::Client,
    default_quotas: DefaultQuotas,
    quota_tracker: std::sync::Arc<DailyLogQuotaTracker>,
    batch: Vec<IngestLogBatchItem>,
) {
    if batch.is_empty() {
        return;
    }
    let parsed: Vec<WorkerInvocationLogInput> = batch.iter().map(parse_trace_item).collect();
    crate::metrics::OBSERVABILITY_INGESTED.inc_by(&["logs"], parsed.len() as u64);

    // Group by (account_id, script_name) to fetch current observability settings once per script.
    let mut by_script: HashMap<(String, String), Vec<WorkerInvocationLogInput>> = HashMap::new();
    for log in parsed {
        by_script.entry((log.account_id.clone(), log.script_name.clone())).or_default().push(log);
    }

    let mut to_persist_by_account: HashMap<String, Vec<WorkerInvocationLogInput>> = HashMap::new();
    let mut otlp_by_account_slug: HashMap<(String, String), Vec<WorkerInvocationLogInput>> = HashMap::new();
    let mut logpush_by_account: HashMap<String, Vec<WorkerInvocationLogInput>> = HashMap::new();
    let mut issues_to_upsert: Vec<WorkerIssueUpsert> = Vec::new();

    for ((account_str, script_name), logs) in by_script {
        let obs = match account_str.parse::<AccountId>() {
            Ok(acct_id) => {
                db.current_observability(&acct_id, &script_name).await.ok().flatten().unwrap_or_default()
            }
            Err(_) => ObservabilityConfig::default(),
        };
        if !obs.logs_enabled() {
            continue;
        }
        let persist = obs.logs_persist();
        let issues_on = obs.issues_enabled();
        let dest_slugs = obs.logs_destinations().to_vec();

        for log in logs {
            if issues_on && let Some(upsert) = extract_issue_upsert(&log) {
                issues_to_upsert.push(upsert);
            }
            for slug in &dest_slugs {
                otlp_by_account_slug
                    .entry((account_str.clone(), slug.clone()))
                    .or_default()
                    .push(log.clone());
            }
            logpush_by_account.entry(account_str.clone()).or_default().push(log.clone());
            if persist {
                to_persist_by_account.entry(account_str.clone()).or_default().push(log);
            }
        }
    }

    // 1. Persist to PostgreSQL daily partitions (enforcing per-account daily quota).
    let mut final_persist: Vec<WorkerInvocationLogInput> = Vec::new();
    for (account_str, mut logs) in to_persist_by_account {
        let limit = match account_str.parse::<AccountId>() {
            Ok(acct_id) => {
                let overrides = db.account_quota_overrides(&acct_id).await.unwrap_or_default();
                EffectiveQuotas::resolve(&overrides, &default_quotas).max_log_events_per_day
            }
            Err(_) => None,
        };
        let allowed = quota_tracker.reserve(&db, &account_str, limit, logs.len()).await;
        if allowed < logs.len() {
            let dropped = (logs.len() - allowed) as u64;
            crate::metrics::OBSERVABILITY_DROPPED.inc_by(&["quota"], dropped);
            logs.truncate(allowed);
        }
        final_persist.extend(logs);
    }
    if !final_persist.is_empty()
        && let Err(e) = db.insert_worker_invocation_logs(&final_persist).await
    {
        tracing::warn!(error = %e, count = final_persist.len(), "failed to persist worker invocation logs");
    }

    // 2. Upsert Issues & trigger regression webhooks.
    for upsert in issues_to_upsert {
        match db.upsert_worker_issue(&upsert).await {
            Ok(outcome) if outcome.regressed => {
                fire_issue_regression_webhooks(&db, &secrets, &http, &outcome.issue).await;
            }
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %e, "failed to upsert worker issue"),
        }
    }

    // 3. Deliver to configured OTLP Destinations (works even when persist == false!).
    let mut slugs_by_account: HashMap<String, Vec<String>> = HashMap::new();
    for (acct, slug) in otlp_by_account_slug.keys() {
        slugs_by_account.entry(acct.clone()).or_default().push(slug.clone());
    }
    for (acct, slugs) in slugs_by_account {
        let Ok(dests) =
            db.list_enabled_observability_destinations_by_slugs(&secrets, &acct, &slugs, "logs").await
        else {
            continue;
        };
        for dest in dests {
            if let Some(items) = otlp_by_account_slug.get(&(acct.clone(), dest.destination.slug.clone())) {
                let refs: Vec<&WorkerInvocationLogInput> = items.iter().collect();
                let payload = build_otlp_logs_payload(&refs);
                let _ = send_otlp_payload(&db, &http, &dest, "logs", &payload, items.len() as i64).await;
            }
        }
    }

    // 4. Deliver to `workers_trace_events` Logpush jobs if any are configured.
    for (acct, items) in logpush_by_account {
        let Ok(jobs) =
            db.list_enabled_logpush_jobs_for_account(&secrets, &acct, "workers_trace_events").await
        else {
            continue;
        };
        for job in jobs {
            let mut ndjson = Vec::new();
            let mut count = 0i64;
            for item in &items {
                if job.job.sample_rate < 0.999 && rand::random::<f64>() >= job.job.sample_rate {
                    continue;
                }
                if let Ok(line) = serde_json::to_vec(item) {
                    ndjson.extend_from_slice(&line);
                    ndjson.push(b'\n');
                    count += 1;
                }
            }
            if count > 0 {
                let _ =
                    crate::observability::deliver_logpush_payload(&db, &blobs, &http, &job, ndjson, count)
                        .await;
            }
        }
    }
}

/// Processes a batch of distributed trace spans from gateways & runner agents.
pub async fn process_ingested_spans(
    db: Db,
    secrets: SecretBox,
    http: reqwest::Client,
    spans: Vec<WorkerTraceSpanInput>,
) {
    if spans.is_empty() {
        return;
    }
    crate::metrics::OBSERVABILITY_INGESTED.inc_by(&["traces"], spans.len() as u64);

    let mut by_script: HashMap<(String, String), Vec<WorkerTraceSpanInput>> = HashMap::new();
    for s in spans {
        by_script.entry((s.account_id.clone(), s.script_name.clone())).or_default().push(s);
    }

    let mut to_persist: Vec<WorkerTraceSpanInput> = Vec::new();
    let mut otlp_by_account_slug: HashMap<(String, String), Vec<WorkerTraceSpanInput>> = HashMap::new();

    for ((account_str, script_name), group) in by_script {
        let obs = match account_str.parse::<AccountId>() {
            Ok(acct_id) => {
                db.current_observability(&acct_id, &script_name).await.ok().flatten().unwrap_or_default()
            }
            Err(_) => ObservabilityConfig::default(),
        };
        if !obs.traces_enabled() {
            continue;
        }
        let persist = obs.traces_persist();
        let dest_slugs = obs.traces_destinations().to_vec();
        for sp in group {
            for slug in &dest_slugs {
                otlp_by_account_slug.entry((account_str.clone(), slug.clone())).or_default().push(sp.clone());
            }
            if persist {
                to_persist.push(sp);
            }
        }
    }

    if !to_persist.is_empty()
        && let Err(e) = db.insert_worker_trace_spans(&to_persist).await
    {
        tracing::warn!(error = %e, count = to_persist.len(), "failed to persist trace spans");
    }

    let mut slugs_by_account: HashMap<String, Vec<String>> = HashMap::new();
    for (acct, slug) in otlp_by_account_slug.keys() {
        slugs_by_account.entry(acct.clone()).or_default().push(slug.clone());
    }
    for (acct, slugs) in slugs_by_account {
        let Ok(dests) =
            db.list_enabled_observability_destinations_by_slugs(&secrets, &acct, &slugs, "traces").await
        else {
            continue;
        };
        for dest in dests {
            if let Some(items) = otlp_by_account_slug.get(&(acct.clone(), dest.destination.slug.clone())) {
                let refs: Vec<&WorkerTraceSpanInput> = items.iter().collect();
                let payload = build_otlp_traces_payload(&refs);
                let _ = send_otlp_payload(&db, &http, &dest, "traces", &payload, items.len() as i64).await;
            }
        }
    }
}

async fn fire_issue_regression_webhooks(
    db: &Db,
    secrets: &SecretBox,
    http: &reqwest::Client,
    issue: &selvedge_store::workers_obs::WorkerIssue,
) {
    let Ok(webhooks) = db.list_alert_webhooks(&issue.account_id).await else { return };
    let payload = json!({
        "event": "selvedge.issue.regressed",
        "timestamp": Utc::now().to_rfc3339(),
        "account_id": issue.account_id,
        "script_name": issue.script_name,
        "issue_id": issue.id,
        "exception_name": issue.exception_name,
        "message": issue.message_sample,
        "occurrences": issue.occurrences,
    });
    for wh in webhooks {
        if let Ok(Some(full)) = db.get_alert_webhook_with_secret(secrets, &issue.account_id, &wh.id).await {
            let _ = crate::observability::send_alert_webhook(http, &full, &payload).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traceparent_round_trip_and_sampling() {
        let tid = "4bf92f3577b34da6a3ce929d0e0e4736";
        let sid = "00f067aa0ba902b7";
        let parsed = parse_traceparent(&format!("00-{tid}-{sid}-01")).unwrap();
        assert_eq!(parsed, (tid.to_owned(), sid.to_owned(), true));
        assert!(parse_traceparent("00-00000000000000000000000000000000-00f067aa0ba902b7-01").is_none());

        let gw = start_gateway_trace(Some(&format!("00-{tid}-{sid}-00")), Some(1.0));
        assert_eq!(gw.trace_id, tid);
        assert_eq!(gw.parent_span_id.as_deref(), Some(sid));
        assert!(gw.sampled);
        let child = continue_agent_trace(Some(&gw.to_header())).unwrap();
        assert_eq!(child.trace_id, tid);
        assert_eq!(child.parent_span_id.as_deref(), Some(gw.span_id.as_str()));
        assert!(child.sampled);
    }

    #[test]
    fn redacts_sensitive_headers_and_secrets() {
        let s = "failed auth: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig key=sk-1234567890abcdef";
        let out = redact_secrets_in_str(s);
        assert!(!out.contains("eyJhbGci"));
        assert!(!out.contains("1234567890abcdef"));
        assert!(out.contains("Bearer [REDACTED]"));
        assert!(out.contains("sk-[REDACTED]"));

        let item = IngestLogBatchItem {
            account_id: "0123456789abcdef0123456789abcdef".into(),
            script: "api".into(),
            version_id: Some("v1".into()),
            invocation_logs: true,
            event: json!({
                "eventTimestamp": 1_766_500_000_000i64,
                "outcome": "exception",
                "event": {
                    "request": {
                        "method": "POST",
                        "url": "https://example.com/v1/chat?k=1",
                        "headers": {
                            "authorization": "Bearer super-secret-token-value",
                            "x-api-key": "sk-secret123456789",
                            "traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                            "user-agent": "test-client"
                        }
                    },
                    "response": { "status": 500 }
                },
                "logs": [{ "level": "warn", "message": ["token ghp_1234567890abcdef123456"], "timestamp": 1_766_500_000_025i64 }],
                "exceptions": [{ "name": "TypeError", "message": "boom", "stack": "TypeError: boom\n  at fetch (index.js:12:5)" }]
            }),
        };
        let inv = parse_trace_item(&item);
        assert_eq!(inv.trace_id.as_deref(), Some("4bf92f3577b34da6a3ce929d0e0e4736"));
        assert_eq!(inv.request_meta["headers"]["authorization"], "[REDACTED]");
        assert_eq!(inv.request_meta["headers"]["x-api-key"], "[REDACTED]");
        assert_eq!(inv.request_meta["headers"]["user-agent"], "test-client");
        assert!(inv.has_exception);
        assert_eq!(inv.max_log_level.as_deref(), Some("error"));
        assert_eq!(inv.duration_ms, 25);
        assert!(!inv.logs_json.to_string().contains("1234567890abcdef"));

        let issue = extract_issue_upsert(&inv).unwrap();
        assert_eq!(issue.exception_name, "TypeError");
        assert_eq!(issue.message_sample, "boom");
    }

    #[test]
    fn builds_valid_otlp_payloads() {
        let log = WorkerInvocationLogInput {
            id: selvedge_core::new_uuid_v7(),
            account_id: "acct1".into(),
            script_name: "demo".into(),
            version_id: None,
            trace_id: Some("4bf92f3577b34da6a3ce929d0e0e4736".into()),
            span_id: Some("00f067aa0ba902b7".into()),
            event_type: "fetch".into(),
            outcome: "ok".into(),
            method: Some("GET".into()),
            host: Some("demo.example.com".into()),
            path: Some("/hi".into()),
            status: Some(200),
            duration_ms: 12,
            cold_start: false,
            has_exception: false,
            max_log_level: Some("info".into()),
            request_meta: json!({}),
            logs_json: json!([{ "level": "info", "message": ["hello"], "timestamp": 1_766_500_000_000i64 }]),
            exceptions_json: json!([]),
            truncated: false,
            occurred_at_ms: 1_766_500_000_000,
        };
        let payload = build_otlp_logs_payload(&[&log]);
        assert_eq!(payload["resourceLogs"][0]["scopeLogs"][0]["logRecords"].as_array().unwrap().len(), 2);

        let span = WorkerTraceSpanInput {
            trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".into(),
            span_id: "00f067aa0ba902b7".into(),
            parent_span_id: None,
            account_id: "acct1".into(),
            script_name: "demo".into(),
            service_name: "gateway".into(),
            operation: "GET /hi".into(),
            status_code: "ok".into(),
            start_time_us: 1_766_500_000_000_000,
            duration_us: 12_000,
            attributes: json!({ "http.status_code": 200 }),
        };
        let tp = build_otlp_traces_payload(&[&span]);
        assert_eq!(tp["resourceSpans"][0]["scopeSpans"][0]["spans"].as_array().unwrap().len(), 1);
    }
}
