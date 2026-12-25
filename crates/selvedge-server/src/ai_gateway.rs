//! Selvedge AI Gateway data plane (RFC 0014):
//! - Four Cloudflare-compatible endpoints: Provider Native pass-through, OpenAI Compat
//!   (`/compat/chat/completions`, `/compat/responses`, `/compat/embeddings`), Universal Endpoint
//!   (JSON array fallback with `cf-aig-step`), and Realtime/Universal WebSockets.
//! - Full `cf-aig-*` header parsing & upstream stripping + Access `cf.user_id` injection.
//! - Three-tier credential resolution: Request key > BYOK (`default` / `cf-aig-byok-alias`) >
//!   Platform Wholesale (`byok_only` / `cf-aig-no-wholesale` -> `400 / 2044`; credits exhausted -> `402`).
//! - Dynamic Routing declarative DAG evaluator (`start`, `conditional`, `percentage`,
//!   `rate_limit`, `budget_limit`, `model`, `end`).
//! - Three-layer pluggable Guardrails & DLP (Regex DLP + External Moderation + Worker Hook;
//!   strict Cloudflare error codes `2016` / `2017`).
//! - Zero-buffer SSE `StreamTap` (TTFT + multi-provider token usage + micro-dollar cost).
//! - 100M+ scale batched credit settlement, hourly analytics, and partitioned log/OTLP export.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use selvedge_core::{new_uuid_v7, sha256_hex};
use selvedge_store::ai_gateway::{
    AiAnalyticsDelta, AiCreditSettlementDelta, AiDynamicRoute, AiGateway, AiGatewayLogInput, AiGatewayPolicy,
    AiModelPrice, AiPolicyIdentityRule, AiPolicySpendEntry, GatewayAiSnapshot, GatewayByokKey,
    GatewayPlatformProvider, GatewayTokenEntry, policy_spend_bucket,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::edge_cache::{CacheKey, EdgeCache};
use crate::proxy::{self, Body};

pub const AI_INTERNAL_HEADER: &str = "x-selvedge-ai-internal";
const MAX_AI_BODY_BYTES: usize = 16 << 20;
const MAX_LOGS_BUFFERED: usize = 4_000;
const MAX_ANALYTICS_KEYS: usize = 10_000;
const MAX_PREVIEW_CHARS: usize = 16_384;

/// Built-in default upstream base URLs for known Cloudflare AI Gateway providers.
pub fn builtin_provider_base_url(provider: &str) -> Option<&'static str> {
    match provider {
        "openai" => Some("https://api.openai.com/v1"),
        "anthropic" => Some("https://api.anthropic.com"),
        "google-ai-studio" => Some("https://generativelanguage.googleapis.com"),
        "deepseek" => Some("https://api.deepseek.com/v1"),
        "groq" => Some("https://api.groq.com/openai/v1"),
        "mistral" => Some("https://api.mistral.ai/v1"),
        "openrouter" => Some("https://openrouter.ai/api/v1"),
        "xai" => Some("https://api.x.ai/v1"),
        "perplexity" => Some("https://api.perplexity.ai"),
        "cohere" => Some("https://api.cohere.ai/compatibility/v1"),
        "together" => Some("https://api.together.xyz/v1"),
        "fireworks" => Some("https://api.fireworks.ai/inference/v1"),
        "cerebras" => Some("https://api.cerebras.ai/v1"),
        "huggingface" => Some("https://router.huggingface.co/v1"),
        _ => None,
    }
}

fn provider_auth_header(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "x-api-key",
        "google-ai-studio" => "x-goog-api-key",
        "azure-openai" => "api-key",
        _ => "authorization",
    }
}

fn protocol_auth_header(provider: &str, api_protocol: &str) -> &'static str {
    match api_protocol {
        "anthropic-messages" => "x-api-key",
        "gemini" => "x-goog-api-key",
        _ => provider_auth_header(provider),
    }
}

fn format_protocol_auth_value(provider: &str, api_protocol: &str, secret: &str) -> String {
    if protocol_auth_header(provider, api_protocol) == "authorization" && !secret.contains(' ') {
        format!("Bearer {secret}")
    } else {
        secret.to_owned()
    }
}

fn resolve_upstream_protocol<'a>(
    snap: &'a GatewayAiSnapshot,
    account_id: &str,
    gw_id: &str,
    provider: &str,
) -> &'a str {
    if let Some(k) = snap
        .byok_keys
        .iter()
        .find(|k| k.account_id == account_id && k.gateway_id == gw_id && k.provider == provider)
    {
        return k.api_protocol.as_str();
    }
    if let Some(pp) = snap.platform_providers.iter().find(|p| p.provider == provider) {
        return pp.api_protocol.as_str();
    }
    match provider {
        "anthropic" => "anthropic-messages",
        "google-ai-studio" => "gemini",
        _ => "openai-chat",
    }
}

/// Strict SSRF check for tenant-configured custom provider base URLs.
pub fn validate_public_provider_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = url::Url::parse(trimmed).map_err(|_| "invalid provider base_url".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("provider base_url must use http or https".into());
    }
    let Some(host) = parsed.host_str() else {
        return Err("provider base_url must include a host".into());
    };
    let allow_priv = std::env::var("SELVEDGE_ALLOW_PRIVATE_WEBHOOKS")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    if !allow_priv {
        let lower = host.to_ascii_lowercase();
        if lower == "localhost"
            || lower.ends_with(".localhost")
            || lower.ends_with(".local")
            || lower.ends_with(".internal")
            || lower.ends_with(".svc.cluster.local")
        {
            return Err(
                "private or cluster-internal provider hosts require a Platform Wholesale provider".into()
            );
        }
        if let Ok(ip) = host.trim_matches(|c| c == '[' || c == ']').parse::<IpAddr>()
            && is_private_ip(ip)
        {
            return Err("private/loopback provider IPs are prohibited for tenant providers".into());
        }
    }
    Ok(trimmed.to_owned())
}

fn is_private_ip(ip: IpAddr) -> bool {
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

// ---- Runtime State & Token Buckets ----

struct RateBucket {
    limit_per_min: u64,
    tokens: f64,
    last: Instant,
}

impl RateBucket {
    fn new(limit_per_min: u64, now: Instant) -> Self {
        Self { limit_per_min, tokens: limit_per_min as f64, last: now }
    }

    fn take(&mut self, limit_per_min: u64, amount: u64, now: Instant) -> Result<(), u64> {
        if self.limit_per_min != limit_per_min {
            *self = Self::new(limit_per_min, now);
        }
        let rate_per_sec = (limit_per_min as f64) / 60.0;
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate_per_sec).min(limit_per_min as f64);
        self.last = now;
        let need = amount.max(1) as f64;
        if self.tokens >= need {
            self.tokens -= need;
            Ok(())
        } else {
            let wait = ((need - self.tokens) / rate_per_sec.max(0.001)).ceil().max(1.0) as u64;
            Err(wait)
        }
    }
}

type AnalyticsKey = (String, String, i64, String, String, String);

/// Selvedge Access evaluation context passed from the HTTP gateway into AI Gateway.
pub struct AiAccessContext {
    pub table: crate::access::GatewayAccessTable,
    pub host: Option<String>,
    pub client_ip: std::net::IpAddr,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub jwt_presented: Option<String>,
}

/// Verified caller identity attached to every AI Gateway request (from Selvedge Access
/// or a scoped Selvedge API Token) and evaluated by AI Gateway Policies (Beta).
#[derive(Debug, Clone, Default)]
struct CallerIdentity {
    email: Option<String>,
    groups: Vec<String>,
    token_id: Option<String>,
    token_name: Option<String>,
    service_token_id: Option<String>,
    service_client_id: Option<String>,
}

impl CallerIdentity {
    fn canonical_key(&self) -> String {
        if let Some(ref email) = self.email {
            format!("email:{}", email.to_ascii_lowercase())
        } else if let Some(ref svc) = self.service_token_id {
            format!("svc:{svc}")
        } else if let Some(ref tok) = self.token_id {
            format!("token:{tok}")
        } else {
            "anonymous".into()
        }
    }
}

pub struct AiGatewayState {
    pub host: Option<String>,
    pub snapshot: RwLock<GatewayAiSnapshot>,
    pub llm_http: reqwest::Client,
    rpm_buckets: Mutex<HashMap<String, RateBucket>>,
    tpm_buckets: Mutex<HashMap<String, RateBucket>>,
    /// Per-account pending Wholesale spend (`(cost_micros, requests)`) flushed every 5s.
    pending_spend: Mutex<HashMap<String, (i64, i64)>>,
    /// Per-policy-window-identity pending spend (`(policy_id, bucket, identity_key) -> micros`) flushed every 5s.
    pending_policy_spend: Mutex<HashMap<(String, String, String), i64>>,
    /// Per-dynamic-route accumulated spend (micros) for `budget_limit` nodes.
    route_spend: Mutex<HashMap<String, i64>>,
    logs_buf: Mutex<Vec<AiGatewayLogInput>>,
    analytics_buf: Mutex<HashMap<AnalyticsKey, AiAnalyticsDelta>>,
    gateway_instance_id: String,
    settle_seq: std::sync::atomic::AtomicU64,
    key_rr: std::sync::atomic::AtomicUsize,
    key_cooldowns: Mutex<HashMap<String, Instant>>,
}

impl Default for AiGatewayState {
    fn default() -> Self {
        Self::new(None, Duration::from_secs(120))
    }
}

impl AiGatewayState {
    pub fn new(host: Option<String>, idle_read_timeout: Duration) -> Self {
        let llm_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(idle_read_timeout)
            .build()
            .expect("LLM HTTP client");
        Self {
            host: host.map(|h| h.trim().to_ascii_lowercase()).filter(|h| !h.is_empty()),
            snapshot: RwLock::new(GatewayAiSnapshot::default()),
            llm_http,
            rpm_buckets: Mutex::new(HashMap::new()),
            tpm_buckets: Mutex::new(HashMap::new()),
            pending_spend: Mutex::new(HashMap::new()),
            pending_policy_spend: Mutex::new(HashMap::new()),
            route_spend: Mutex::new(HashMap::new()),
            logs_buf: Mutex::new(Vec::new()),
            analytics_buf: Mutex::new(HashMap::new()),
            gateway_instance_id: hex::encode(rand::random::<[u8; 4]>()),
            settle_seq: std::sync::atomic::AtomicU64::new(0),
            key_rr: std::sync::atomic::AtomicUsize::new(0),
            key_cooldowns: Mutex::new(HashMap::new()),
        }
    }

    fn order_key_pool(
        &self,
        scope: &str,
        provider: &str,
        proto: &str,
        raw_secrets: &[String],
    ) -> Vec<(String, String, Option<String>)> {
        let valid: Vec<&str> =
            raw_secrets.iter().map(String::as_str).filter(|s| !s.trim().is_empty()).collect();
        if valid.is_empty() {
            return Vec::new();
        }
        let hdr_name = protocol_auth_header(provider, proto);
        let start = self.key_rr.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % valid.len();
        let now = Instant::now();
        let cooldowns = self.key_cooldowns.lock().expect("poisoned");
        let mut healthy = Vec::with_capacity(valid.len());
        let mut cooling = Vec::new();
        for offset in 0..valid.len() {
            let sec = valid[(start + offset) % valid.len()];
            let fp = &sha256_hex(sec.as_bytes())[..16];
            let ckey = format!("{scope}:{provider}:{fp}");
            let entry =
                (hdr_name.to_owned(), format_protocol_auth_value(provider, proto, sec), Some(ckey.clone()));
            if cooldowns.get(&ckey).is_some_and(|until| *until > now) {
                cooling.push(entry);
            } else {
                healthy.push(entry);
            }
        }
        healthy.extend(cooling);
        healthy
    }

    fn mark_key_cooldown(&self, cooldown_key: &str, ttl: Duration) {
        let now = Instant::now();
        let mut map = self.key_cooldowns.lock().expect("poisoned");
        if map.len() > 1024 {
            map.retain(|_, until| *until > now);
        }
        map.insert(cooldown_key.to_owned(), now + ttl);
    }

    pub fn matches_host(&self, req_host: Option<&str>) -> bool {
        match (&self.host, req_host) {
            (Some(cfg_host), Some(h)) => cfg_host.eq_ignore_ascii_case(h),
            _ => false,
        }
    }

    pub async fn refresh_snapshot(
        &self,
        api_http: &reqwest::Client,
        api_url: &str,
        internal_token: &str,
        etag: &mut Option<String>,
    ) -> anyhow::Result<()> {
        let mut req =
            api_http.get(format!("{api_url}/internal/v1/ai-gateway/snapshot")).bearer_auth(internal_token);
        if let Some(e) = etag.as_ref() {
            req = req.header("if-none-match", e);
        }
        let resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(());
        }
        let resp = resp.error_for_status()?;
        let new_etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let snap: GatewayAiSnapshot = resp.json().await?;
        *self.snapshot.write().expect("poisoned") = snap;
        *etag = new_etag;
        Ok(())
    }

    pub async fn flush_all(&self, api_http: &reqwest::Client, api_url: &str, internal_token: &str) {
        // 1. Flush AI logs
        let logs = {
            let mut buf = self.logs_buf.lock().expect("poisoned");
            if buf.is_empty() { Vec::new() } else { std::mem::take(&mut *buf) }
        };
        if !logs.is_empty() {
            let _ = api_http
                .post(format!("{api_url}/internal/v1/ai-gateway/ingest-logs"))
                .bearer_auth(internal_token)
                .json(&logs)
                .send()
                .await
                .and_then(|r| r.error_for_status());
        }
        // 2. Flush hourly analytics
        let analytics: Vec<AiAnalyticsDelta> = {
            let mut map = self.analytics_buf.lock().expect("poisoned");
            if map.is_empty() { Vec::new() } else { std::mem::take(&mut *map).into_values().collect() }
        };
        if !analytics.is_empty() {
            let _ = api_http
                .post(format!("{api_url}/internal/v1/ai-gateway/ingest-analytics"))
                .bearer_auth(internal_token)
                .json(&analytics)
                .send()
                .await
                .and_then(|r| r.error_for_status());
        }
        // 3. Batch-settle Wholesale credits (1 atomic UPDATE + 1 ledger row per active account per window)
        let pending = {
            let mut map = self.pending_spend.lock().expect("poisoned");
            if map.is_empty() { HashMap::new() } else { std::mem::take(&mut *map) }
        };
        if !pending.is_empty() {
            let epoch = chrono::Utc::now().timestamp();
            let seq = self.settle_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let deltas: Vec<AiCreditSettlementDelta> = pending
                .iter()
                .filter(|(_, (cost, _))| *cost > 0)
                .map(|(acct, (cost, reqs))| AiCreditSettlementDelta {
                    account_id: acct.clone(),
                    cost_micros: *cost,
                    requests: *reqs,
                    reference_id: format!("settle:{}:{epoch}:{seq}", self.gateway_instance_id),
                })
                .collect();
            if !deltas.is_empty() {
                let res = api_http
                    .post(format!("{api_url}/internal/v1/ai-gateway/settle-credits"))
                    .bearer_auth(internal_token)
                    .json(&deltas)
                    .send()
                    .await
                    .and_then(|r| r.error_for_status());
                if let Err(e) = res {
                    tracing::warn!(error = %e, count = deltas.len(), "settling AI credits failed; retaining pending spend");
                    let mut map = self.pending_spend.lock().expect("poisoned");
                    for (acct, (cost, reqs)) in pending {
                        let e = map.entry(acct).or_default();
                        e.0 += cost;
                        e.1 += reqs;
                    }
                }
            }
        }
        // 4. Batch-flush per-policy spend deltas
        let policy_pending = {
            let mut map = self.pending_policy_spend.lock().expect("poisoned");
            if map.is_empty() { HashMap::new() } else { std::mem::take(&mut *map) }
        };
        if !policy_pending.is_empty() {
            let batch: Vec<AiPolicySpendEntry> = policy_pending
                .iter()
                .filter(|(_, cost)| **cost > 0)
                .map(|((policy_id, bucket, identity_key), spent_micros)| AiPolicySpendEntry {
                    policy_id: policy_id.clone(),
                    bucket: bucket.clone(),
                    identity_key: identity_key.clone(),
                    spent_micros: *spent_micros,
                })
                .collect();
            if !batch.is_empty() {
                let res = api_http
                    .post(format!("{api_url}/internal/v1/ai-gateway/settle-policy-spend"))
                    .bearer_auth(internal_token)
                    .json(&batch)
                    .send()
                    .await
                    .and_then(|r| r.error_for_status());
                if let Err(e) = res {
                    tracing::warn!(error = %e, count = batch.len(), "settling AI policy spend failed; retaining batch");
                    let mut map = self.pending_policy_spend.lock().expect("poisoned");
                    for (k, cost) in policy_pending {
                        *map.entry(k).or_default() += cost;
                    }
                }
            }
        }
    }

    fn record_usage_and_log(
        &self,
        log: AiGatewayLogInput,
        collect_log: bool,
        route_key: Option<&str>,
        policy_spend_key: Option<&(String, String, String)>,
    ) {
        if log.credential_tier == "wholesale" && log.cost_micros > 0 {
            let mut map = self.pending_spend.lock().expect("poisoned");
            let e = map.entry(log.account_id.clone()).or_default();
            e.0 = e.0.saturating_add(log.cost_micros);
            e.1 = e.1.saturating_add(1);
        }
        if let Some(pk) = policy_spend_key
            && log.cost_micros > 0
        {
            let mut map = self.pending_policy_spend.lock().expect("poisoned");
            *map.entry(pk.clone()).or_default() += log.cost_micros;
        }
        if let Some(rk) = route_key
            && log.cost_micros > 0
        {
            let mut map = self.route_spend.lock().expect("poisoned");
            *map.entry(rk.to_owned()).or_default() += log.cost_micros;
        }
        // Record hourly analytics delta
        let hour = selvedge_store::analytics::floor_hour_unix(log.occurred_at_ms / 1000);
        let model = log.model.clone().unwrap_or_else(|| "unknown".into());
        let akey = (
            log.account_id.clone(),
            log.gateway_id.clone(),
            hour,
            log.provider.clone(),
            model.clone(),
            log.credential_tier.clone(),
        );
        {
            let mut map = self.analytics_buf.lock().expect("poisoned");
            if map.contains_key(&akey) || map.len() < MAX_ANALYTICS_KEYS {
                let entry = map.entry(akey).or_insert_with(|| AiAnalyticsDelta {
                    account_id: log.account_id.clone(),
                    gateway_id: log.gateway_id.clone(),
                    hour_bucket: hour,
                    provider: log.provider.clone(),
                    model,
                    credential_tier: log.credential_tier.clone(),
                    ..Default::default()
                });
                entry.requests += 1;
                if log.status >= 400 {
                    entry.errors += 1;
                }
                if log.cached {
                    entry.cached_requests += 1;
                }
                entry.input_tokens += i64::from(log.input_tokens);
                entry.output_tokens += i64::from(log.output_tokens);
                entry.cost_micros += log.cost_micros;
                entry.ttft_ms_sum += i64::from(log.ttft_ms.unwrap_or(0));
                entry.duration_ms_sum += i64::from(log.duration_ms);
            }
        }
        if collect_log {
            let mut buf = self.logs_buf.lock().expect("poisoned");
            if buf.len() >= MAX_LOGS_BUFFERED {
                crate::metrics::OBSERVABILITY_DROPPED.inc(&["queue_full"]);
            } else {
                buf.push(log);
            }
        }
    }
}

// ---- Error Helpers (Exact Cloudflare AI Gateway Error Codes) ----

fn aig_error(status: StatusCode, code: u32, message: impl Into<String>) -> Response<Body> {
    let body = json!({
        "success": false,
        "errors": [{ "code": code, "message": message.into() }],
    });
    let mut r = proxy::full(status, body.to_string());
    r.headers_mut().insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

fn attach_aig_response_headers(headers: &mut HeaderMap, log_id: &str, cache_status: &str, step: i16) {
    if let Ok(v) = HeaderValue::from_str(log_id) {
        headers.insert("cf-aig-log-id", v);
    }
    if let Ok(v) = HeaderValue::from_str(cache_status) {
        headers.insert("cf-aig-cache-status", v);
    }
    if let Ok(v) = HeaderValue::from_str(&step.to_string()) {
        headers.insert("cf-aig-step", v);
    }
}

// ---- `cf-aig-*` Header Parsing ----

#[derive(Debug, Clone)]
struct AigRequestOptions {
    authorization: Option<String>,
    byok_alias: Option<String>,
    no_wholesale: bool,
    metadata: Map<String, Value>,
    cf_user_id: Option<String>,
    cache_ttl: Option<u64>,
    cache_key: Option<String>,
    skip_cache: bool,
    collect_log: Option<bool>,
    max_attempts: usize,
    retry_delay_ms: u64,
    backoff: String,
    allowed_providers: Option<Vec<String>>,
    provider_order: Option<Vec<String>>,
    trace_id: Option<String>,
    identity: CallerIdentity,
}

fn parse_aig_options(headers: &HeaderMap) -> Result<AigRequestOptions, Response<Body>> {
    let h = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim).map(str::to_owned);
    let mut metadata = Map::new();
    if let Some(raw_meta) = h("cf-aig-metadata")
        && !raw_meta.is_empty()
    {
        let parsed: Value = serde_json::from_str(&raw_meta)
            .map_err(|_| aig_error(StatusCode::BAD_REQUEST, 2001, "cf-aig-metadata must be a JSON object"))?;
        let Some(obj) = parsed.as_object() else {
            return Err(aig_error(StatusCode::BAD_REQUEST, 2001, "cf-aig-metadata must be a JSON object"));
        };
        if obj.len() > 10 {
            return Err(aig_error(
                StatusCode::BAD_REQUEST,
                2001,
                "cf-aig-metadata supports at most 10 entries",
            ));
        }
        for (k, v) in obj {
            // Strip reserved `cf.*` prefix from client-supplied metadata.
            if k.starts_with("cf.") {
                continue;
            }
            if matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                metadata.insert(k.clone(), v.clone());
            }
        }
    }
    // Auto-inject Access identity into `cf.user_id` & `cf.email`.
    let cf_user_id = h("cf-access-authenticated-user-email").filter(|s| !s.is_empty());
    if let Some(ref email) = cf_user_id {
        metadata.insert("cf.user_id".into(), Value::String(email.clone()));
        metadata.insert("cf.email".into(), Value::String(email.clone()));
    }
    let split_list = |opt: Option<String>| -> Option<Vec<String>> {
        let v: Vec<String> =
            opt?.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
        (!v.is_empty()).then_some(v)
    };
    let trace_id =
        h("traceparent").and_then(|tp| crate::workers_obs::parse_traceparent(&tp).map(|(t, _, _)| t));
    Ok(AigRequestOptions {
        authorization: h("cf-aig-authorization"),
        byok_alias: h("cf-aig-byok-alias").filter(|s| !s.is_empty()),
        no_wholesale: h("cf-aig-no-wholesale").is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
        metadata,
        cf_user_id,
        cache_ttl: h("cf-aig-cache-ttl").and_then(|v| v.parse::<u64>().ok()),
        cache_key: h("cf-aig-cache-key").filter(|s| !s.is_empty()),
        skip_cache: h("cf-aig-skip-cache").is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
        collect_log: h("cf-aig-collect-log").and_then(|v| match v.to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }),
        max_attempts: h("cf-aig-max-attempts").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 5),
        retry_delay_ms: h("cf-aig-retry-delay")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(500)
            .min(10_000),
        backoff: h("cf-aig-backoff").unwrap_or_else(|| "exponential".into()).to_ascii_lowercase(),
        allowed_providers: split_list(h("cf-aig-allowed-providers")),
        provider_order: split_list(h("cf-aig-provider-order")),
        trace_id,
        identity: CallerIdentity::default(),
    })
}

fn strip_bearer(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.strip_prefix("Bearer ").or_else(|| trimmed.strip_prefix("bearer ")).unwrap_or(trimmed).trim()
}

fn find_matching_token<'a>(
    snap: &'a GatewayAiSnapshot,
    account_id: &str,
    gateway_id: &str,
    raw: &str,
) -> Option<&'a GatewayTokenEntry> {
    let tok = strip_bearer(raw);
    if tok.is_empty() {
        return None;
    }
    let hash = sha256_hex(tok.as_bytes());
    snap.token_hashes.iter().find(|entry| {
        entry.token_sha256 == hash
            && (entry.account_id.is_none()
                || (entry.account_id.as_deref() == Some(account_id)
                    && (entry.ai_gateway_ids.is_empty()
                        || entry.ai_gateway_ids.iter().any(|g| g == gateway_id))))
    })
}

fn is_known_platform_token(snap: &GatewayAiSnapshot, account_id: &str, raw: &str) -> bool {
    let tok = strip_bearer(raw);
    if tok.is_empty() {
        return false;
    }
    let hash = sha256_hex(tok.as_bytes());
    snap.token_hashes.iter().any(|entry| {
        entry.token_sha256 == hash
            && (entry.account_id.is_none() || entry.account_id.as_deref() == Some(account_id))
    })
}

fn is_placeholder_api_key(raw: &str) -> bool {
    let tok = strip_bearer(raw);
    tok.eq_ignore_ascii_case("byok")
        || tok.eq_ignore_ascii_case("cf-aig")
        || tok.eq_ignore_ascii_case("selvedge")
        || tok.eq_ignore_ascii_case("managed")
}

/// Evaluates Selvedge Access credentials (Service Token or Access JWT) when the gateway has
/// `access_mode` set to `"optional"` or `"required"`. Returns:
/// - `Ok(Some(identity))` when Access authenticated & allowed the caller
/// - `Ok(None)` when no Access credentials were presented (or no bound Access app exists in optional mode)
/// - `Err(resp)` when Access explicitly denied the request or is required and missing
fn try_verify_access_identity(
    account_id: &str,
    gw: &AiGateway,
    req_path: &str,
    access_ctx: Option<&AiAccessContext>,
) -> Result<Option<CallerIdentity>, Response<Body>> {
    if gw.access_mode == "disabled" {
        return Ok(None);
    }
    let required = gw.access_mode == "required";
    let Some(ctx) = access_ctx else {
        if required {
            return Err(aig_error(
                StatusCode::FORBIDDEN,
                2003,
                "Selvedge Access authentication is required for this AI Gateway",
            ));
        }
        return Ok(None);
    };
    let app = if let Some(app_id) = gw.access_app_id.as_deref() {
        ctx.table.apps.iter().find(|a| a.id == app_id && a.account_id == account_id)
    } else if let Some(host) = ctx.host.as_deref() {
        crate::access::match_app(&ctx.table.apps, host, req_path).filter(|a| a.account_id == account_id)
    } else {
        None
    };
    let Some(app) = app else {
        if required {
            return Err(aig_error(
                StatusCode::FORBIDDEN,
                2003,
                "Selvedge Access is required on this gateway, but no Access application is bound",
            ));
        }
        return Ok(None);
    };

    let now = crate::access::unix_now();
    let client_ip = Some(ctx.client_ip);

    // 1. Access Service Token (`CF-Access-Client-Id` + `CF-Access-Client-Secret`)
    if let (Some(cid), Some(csec)) = (ctx.client_id.as_deref(), ctx.client_secret.as_deref()) {
        let Some(tok) =
            crate::access::verify_service_token(&ctx.table.service_tokens, &app.account_id, cid, csec, now)
        else {
            return Err(aig_error(
                StatusCode::FORBIDDEN,
                2003,
                "Invalid or expired Selvedge Access service token",
            ));
        };
        return match crate::access::evaluate_app(
            app,
            &crate::access::EvalContext {
                client_ip,
                country: None,
                identity: None,
                service_token_id: Some(&tok.id),
                groups_table: &ctx.table.groups,
            },
        ) {
            crate::access::EvalOutcome::AllowServiceToken { .. }
            | crate::access::EvalOutcome::Bypass { .. } => Ok(Some(CallerIdentity {
                service_token_id: Some(tok.id.clone()),
                service_client_id: Some(tok.client_id.clone()),
                ..CallerIdentity::default()
            })),
            crate::access::EvalOutcome::Deny { reason, .. } => {
                Err(aig_error(StatusCode::FORBIDDEN, 2003, format!("Access policy denied: {reason}")))
            }
            _ => Err(aig_error(
                StatusCode::FORBIDDEN,
                2003,
                "Access service token is not permitted by bound Access policies",
            )),
        };
    }

    // 2. Access User JWT (`CF_Authorization` cookie or `Cf-Access-Jwt-Assertion` header)
    if let Some(raw_jwt) = ctx.jwt_presented.as_deref() {
        let Ok(claims) = crate::access::verify_jwt(raw_jwt, &ctx.table.jwks, &app.aud, now) else {
            return Err(aig_error(StatusCode::UNAUTHORIZED, 2003, "Invalid or expired Selvedge Access JWT"));
        };
        if crate::access::is_session_revoked(&ctx.table, &claims) {
            return Err(aig_error(
                StatusCode::UNAUTHORIZED,
                2003,
                "Selvedge Access session has been revoked",
            ));
        }
        return match crate::access::evaluate_app(
            app,
            &crate::access::EvalContext {
                client_ip,
                country: None,
                identity: Some(crate::access::UserIdentity {
                    email: claims.email.as_deref(),
                    groups: &claims.groups,
                    idp_id: claims.idp_id.as_deref(),
                }),
                service_token_id: None,
                groups_table: &ctx.table.groups,
            },
        ) {
            crate::access::EvalOutcome::AllowUser { .. } | crate::access::EvalOutcome::Bypass { .. } => {
                Ok(Some(CallerIdentity {
                    email: claims.email.clone(),
                    groups: claims.groups.clone(),
                    ..CallerIdentity::default()
                }))
            }
            crate::access::EvalOutcome::Deny { reason, .. } => {
                Err(aig_error(StatusCode::FORBIDDEN, 2003, format!("Access policy denied: {reason}")))
            }
            _ => Err(aig_error(
                StatusCode::FORBIDDEN,
                2003,
                "User identity is not permitted by bound Selvedge Access policies",
            )),
        };
    }

    // 3. No Access credentials presented — check Bypass policies, otherwise require if strict.
    if matches!(
        crate::access::evaluate_app(
            app,
            &crate::access::EvalContext {
                client_ip,
                country: None,
                identity: None,
                service_token_id: None,
                groups_table: &ctx.table.groups,
            },
        ),
        crate::access::EvalOutcome::Bypass { .. }
    ) {
        return Ok(Some(CallerIdentity::default()));
    }

    if required {
        return Err(aig_error(
            StatusCode::UNAUTHORIZED,
            2003,
            "Selvedge Access credentials (CF_Authorization / Cf-Access-Jwt-Assertion / Service Token) are required",
        ));
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn verify_gateway_auth(
    snap: &GatewayAiSnapshot,
    account_id: &str,
    gw: &AiGateway,
    opts: &mut AigRequestOptions,
    req_headers: &HeaderMap,
    req_path: &str,
    access_ctx: Option<&AiAccessContext>,
    internal_binding: bool,
) -> Result<(), Response<Body>> {
    if internal_binding {
        return Ok(());
    }

    // Step 1: Try Selvedge Access identity verification if Access integration is enabled.
    if let Some(access_id) = try_verify_access_identity(account_id, gw, req_path, access_ctx)? {
        if let Some(ref email) = access_id.email {
            opts.cf_user_id = Some(email.clone());
            opts.metadata.insert("cf.user_id".into(), Value::String(email.clone()));
            opts.metadata.insert("cf.email".into(), Value::String(email.clone()));
        } else if let Some(ref cid) = access_id.service_client_id {
            opts.cf_user_id = Some(format!("svc:{cid}"));
            opts.metadata.insert("cf.user_id".into(), Value::String(format!("svc:{cid}")));
        }
        opts.identity = access_id;
        return Ok(());
    }

    // Step 2: Check Selvedge API Token across standard & CF headers (even when `auth_required == false`,
    // if a valid token is presented we still attach its identity for Policies & Analytics).
    let header_str = |name: &str| req_headers.get(name).and_then(|v| v.to_str().ok());
    let candidates = [
        opts.authorization.as_deref(),
        header_str("authorization"),
        header_str("x-api-key"),
        header_str("x-goog-api-key"),
    ];
    let mut saw_any = false;
    for raw in candidates.into_iter().flatten() {
        if strip_bearer(raw).is_empty() {
            continue;
        }
        saw_any = true;
        if let Some(entry) = find_matching_token(snap, account_id, &gw.id, raw) {
            if !entry.token_id.is_empty() {
                opts.identity.token_id = Some(entry.token_id.clone());
                opts.identity.token_name = Some(entry.token_name.clone());
                opts.metadata.insert("cf.token_id".into(), Value::String(entry.token_id.clone()));
                if opts.cf_user_id.is_none() {
                    opts.cf_user_id = Some(format!("token:{}", entry.token_name));
                }
            }
            return Ok(());
        }
    }
    if !gw.auth_required {
        return Ok(());
    }
    let msg = if saw_any {
        "Unauthorized AI Gateway token (expected account API token in Authorization, x-api-key, or cf-aig-authorization)"
    } else {
        "Missing AI Gateway authorization token (pass Authorization: Bearer <token>, x-api-key, or cf-aig-authorization)"
    };
    Err(aig_error(StatusCode::UNAUTHORIZED, 2003, msg))
}

// ---- AI Gateway Policies (Beta: Model Access Control & Identity Spend Caps) ----

fn policy_matches_identity(
    rule: &AiPolicyIdentityRule,
    id: &CallerIdentity,
    meta: &Map<String, Value>,
) -> bool {
    match rule.kind.as_str() {
        "everyone" => true,
        "email" => id.email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(&rule.value)),
        "email_domain" => {
            let want = rule.value.trim_start_matches('@');
            id.email
                .as_deref()
                .and_then(|e| e.rsplit_once('@'))
                .is_some_and(|(_, dom)| dom.eq_ignore_ascii_case(want))
        }
        "group" => id.groups.iter().any(|g| g.eq_ignore_ascii_case(&rule.value)),
        "api_token" => {
            id.token_id.as_deref() == Some(rule.value.as_str())
                || id.token_name.as_deref() == Some(rule.value.as_str())
        }
        "service_token" => {
            id.service_token_id.as_deref() == Some(rule.value.as_str())
                || id.service_client_id.as_deref() == Some(rule.value.as_str())
        }
        "metadata" => {
            if let Some((k, v)) = rule.value.split_once('=') {
                meta.get(k.trim()).is_some_and(|mv| match mv {
                    Value::String(s) => s == v.trim(),
                    Value::Bool(b) => (if *b { "true" } else { "false" }) == v.trim(),
                    Value::Number(n) => n.to_string().as_str() == v.trim(),
                    _ => false,
                })
            } else {
                meta.contains_key(rule.value.trim())
            }
        }
        _ => false,
    }
}

fn policy_matches_model(pattern: &str, provider: &str, model: Option<&str>) -> bool {
    let pat = pattern.trim();
    if pat == "*" || pat.is_empty() {
        return true;
    }
    let full = match model {
        Some(m) if !m.is_empty() => format!("{provider}/{m}"),
        _ => provider.to_owned(),
    };
    if let Some(prefix) = pat.strip_suffix('*') {
        full.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase())
            || provider.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase())
    } else {
        full.eq_ignore_ascii_case(pat)
            || provider.eq_ignore_ascii_case(pat)
            || model.is_some_and(|m| m.eq_ignore_ascii_case(pat))
    }
}

/// Evaluates Cloudflare-style AI Gateway Policies (Deny-by-Default when ≥ 1 enabled policy exists).
/// Returns `Ok(Some((policy_id, bucket, identity_key)))` if the matched allow policy has a spend cap.
fn evaluate_policies(
    state: &AiGatewayState,
    snap: &GatewayAiSnapshot,
    gw: &AiGateway,
    provider: &str,
    model: Option<&str>,
    opts: &AigRequestOptions,
) -> Result<Option<(String, String, String)>, Response<Body>> {
    let active: Vec<&AiGatewayPolicy> = snap
        .policies
        .iter()
        .filter(|p| p.enabled && p.account_id == gw.account_id && p.gateway_id == gw.id)
        .collect();
    if active.is_empty() {
        return Ok(None);
    }

    for policy in active {
        let id_ok = policy.identities.is_empty()
            || policy.identities.iter().any(|r| policy_matches_identity(r, &opts.identity, &opts.metadata));
        if !id_ok {
            continue;
        }
        let model_ok = policy.models.is_empty()
            || policy.models.iter().any(|pat| policy_matches_model(pat, provider, model));
        if !model_ok {
            continue;
        }

        // First matching policy wins.
        if policy.action == "deny" {
            return Err(aig_error(
                StatusCode::FORBIDDEN,
                2046,
                format!("Request blocked by AI Gateway policy `{}`", policy.name),
            ));
        }

        if let Some(limit) = policy.spend_limit_micros {
            let bucket = policy_spend_bucket(&policy.spend_window);
            let identity_key = if policy.spend_scope == "shared" {
                "__shared__".to_owned()
            } else {
                opts.identity.canonical_key()
            };
            let persisted: i64 = snap
                .policy_spend
                .iter()
                .find(|s| s.policy_id == policy.id && s.bucket == bucket && s.identity_key == identity_key)
                .map_or(0, |s| s.spent_micros);
            let key = (policy.id.clone(), bucket, identity_key);
            let local_pending =
                state.pending_policy_spend.lock().expect("poisoned").get(&key).copied().unwrap_or(0);
            if persisted.saturating_add(local_pending) >= limit {
                return Err(aig_error(
                    StatusCode::TOO_MANY_REQUESTS,
                    2047,
                    format!("Spend limit exceeded for AI Gateway policy `{}`", policy.name),
                ));
            }
            return Ok(Some(key));
        }

        return Ok(None);
    }

    Err(aig_error(
        StatusCode::FORBIDDEN,
        2046,
        "Request did not match any AI Gateway allow policy (deny-by-default)",
    ))
}

// ---- Three-Tier Credential Resolution ----

#[derive(Debug, Clone)]
struct ResolvedUpstream {
    tier: &'static str, // "request" | "byok" | "wholesale"
    base_url: String,
    /// Ordered candidate `(header_name, header_value, optional_cooldown_key)` for Round-Robin & 429/401 failover.
    auth_candidates: Vec<(String, String, Option<String>)>,
    extra_headers: BTreeMap<String, String>,
}

#[allow(clippy::too_many_arguments)]
fn resolve_credentials(
    state: &AiGatewayState,
    snap: &GatewayAiSnapshot,
    account_id: &str,
    gw: &AiGateway,
    provider: &str,
    req_headers: &HeaderMap,
    opts: &AigRequestOptions,
    allow_custom_alias: bool,
) -> Result<ResolvedUpstream, Response<Body>> {
    let auth_name = provider_auth_header(provider);

    // Tier 1: Request-supplied upstream credential header.
    // Skip if the header carries a Selvedge account API token (standard SDK single-apiKey mode)
    // or a dummy BYOK placeholder alongside `cf-aig-authorization`, so we never leak platform
    // tokens upstream and instead resolve through BYOK / Platform Wholesale key pools.
    if let Some(val) =
        req_headers.get(auth_name).and_then(|v| v.to_str().ok()).filter(|s| !s.trim().is_empty()).filter(
            |s| {
                !is_known_platform_token(snap, account_id, s)
                    && !(opts.authorization.is_some() && is_placeholder_api_key(s))
            },
        )
    {
        // Resolve base URL: built-in, tenant BYOK custom base_url, or allowed Platform Wholesale base_url
        let base_url = if let Some(u) = builtin_provider_base_url(provider) {
            u.to_owned()
        } else if let Some(byok) = snap.byok_keys.iter().find(|k| {
            k.account_id == account_id
                && k.gateway_id == gw.id
                && k.provider == provider
                && k.base_url.is_some()
        }) {
            let url = byok.base_url.as_deref().unwrap_or("");
            validate_public_provider_url(url).map_err(|e| aig_error(StatusCode::BAD_REQUEST, 2004, e))?
        } else if let Some(pp) = snap.platform_providers.iter().find(|p| {
            p.provider == provider
                && (p.default_allowed || p.allowed_accounts.iter().any(|a| a == account_id))
        }) {
            if !pp.allow_private_network {
                validate_public_provider_url(&pp.base_url)
                    .map_err(|e| aig_error(StatusCode::BAD_REQUEST, 2004, e))?
            } else {
                pp.base_url.trim_end_matches('/').to_owned()
            }
        } else {
            return Err(aig_error(
                StatusCode::BAD_REQUEST,
                2004,
                format!("Unknown provider `{provider}` without configured base_url"),
            ));
        };
        return Ok(ResolvedUpstream {
            tier: "request",
            base_url,
            auth_candidates: vec![(auth_name.to_owned(), val.to_owned(), None)],
            extra_headers: BTreeMap::new(),
        });
    }

    // Tier 2: Account / Gateway BYOK stored key(s) — supports explicit `cf-aig-byok-alias`
    // or automatic multi-key Round-Robin pool across all enabled keys for this provider.
    let explicit_alias = if allow_custom_alias { opts.byok_alias.as_deref() } else { None };
    let matching_rows: Vec<&GatewayByokKey> = if let Some(alias) = explicit_alias {
        snap.byok_keys
            .iter()
            .filter(|k| {
                k.account_id == account_id
                    && k.gateway_id == gw.id
                    && k.provider == provider
                    && k.alias == alias
            })
            .collect()
    } else {
        let mut rows: Vec<&GatewayByokKey> = snap
            .byok_keys
            .iter()
            .filter(|k| k.account_id == account_id && k.gateway_id == gw.id && k.provider == provider)
            .collect();
        rows.sort_by_key(|k| if k.alias == "default" { 0 } else { 1 });
        rows
    };
    if let Some(primary_row) = matching_rows.first().copied() {
        let base_url = match primary_row.base_url.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(u) => {
                validate_public_provider_url(u).map_err(|e| aig_error(StatusCode::BAD_REQUEST, 2004, e))?
            }
            None => builtin_provider_base_url(provider)
                .ok_or_else(|| {
                    aig_error(
                        StatusCode::BAD_REQUEST,
                        2004,
                        format!("Custom provider `{provider}` requires base_url"),
                    )
                })?
                .to_owned(),
        };
        let proto = primary_row.api_protocol.as_str();
        let mut extra_headers = primary_row.extra_headers.clone();
        if proto == "anthropic-messages"
            && !extra_headers.keys().any(|h| h.eq_ignore_ascii_case("anthropic-version"))
        {
            extra_headers.insert("anthropic-version".into(), "2023-06-01".into());
        }
        let mut raw_secrets = Vec::new();
        for row in &matching_rows {
            if !row.secrets.is_empty() {
                raw_secrets.extend(row.secrets.iter().cloned());
            } else if !row.secret.trim().is_empty() {
                raw_secrets.push(row.secret.clone());
            }
        }
        let scope = format!("byok:{account_id}:{}", gw.id);
        let auth_candidates = state.order_key_pool(&scope, provider, proto, &raw_secrets);
        return Ok(ResolvedUpstream { tier: "byok", base_url, auth_candidates, extra_headers });
    }

    // Tier 3: Platform Wholesale (admin shared provider)
    if gw.byok_only || opts.no_wholesale {
        return Err(aig_error(
            StatusCode::BAD_REQUEST,
            2044,
            "Customer-provided provider credentials are required for this request",
        ));
    }

    let pp: Option<&GatewayPlatformProvider> =
        snap.platform_providers.iter().find(|p| p.provider == provider);
    let Some(pp) = pp else {
        return Err(aig_error(
            StatusCode::BAD_REQUEST,
            2044,
            format!(
                "No request credentials, BYOK key, or Platform Wholesale provider available for `{provider}`"
            ),
        ));
    };
    let allowed = pp.default_allowed || pp.allowed_accounts.iter().any(|a| a == account_id);
    if !allowed {
        return Err(aig_error(
            StatusCode::FORBIDDEN,
            2045,
            format!("Account is not enabled for Platform Wholesale provider `{provider}`"),
        ));
    }
    if !pp.allow_private_network {
        validate_public_provider_url(&pp.base_url)
            .map_err(|e| aig_error(StatusCode::BAD_REQUEST, 2004, e))?;
    }

    // Check Wholesale Credits / Monthly Budget (fast in-memory check with pending spend subtracted)
    let pending_cost = state.pending_spend.lock().expect("poisoned").get(account_id).map_or(0, |(c, _)| *c);
    if let Some(cred) = snap.credits.iter().find(|c| c.account_id == account_id) {
        let cur_month = chrono::Utc::now().format("%Y-%m").to_string();
        let month_spent = if cred.month_bucket == cur_month {
            cred.month_spent_micros.saturating_add(pending_cost)
        } else {
            pending_cost
        };
        if cred.billing_mode == "prepaid" && cred.balance_micros.saturating_sub(pending_cost) <= 0 {
            return Err(aig_error(
                StatusCode::PAYMENT_REQUIRED,
                2042,
                "Insufficient AI Wholesale prepaid credits balance",
            ));
        }
        if cred.monthly_limit_micros > 0
            && (cred.billing_mode == "monthly_budget" || cred.billing_mode == "prepaid")
            && month_spent >= cred.monthly_limit_micros
        {
            return Err(aig_error(
                StatusCode::PAYMENT_REQUIRED,
                2042,
                "AI Wholesale monthly budget limit exceeded",
            ));
        }
    }

    let proto = pp.api_protocol.as_str();
    let mut extra_headers = pp.extra_headers.clone();
    if proto == "anthropic-messages"
        && !extra_headers.keys().any(|h| h.eq_ignore_ascii_case("anthropic-version"))
    {
        extra_headers.insert("anthropic-version".into(), "2023-06-01".into());
    }
    let raw_secrets: Vec<String> = if !pp.secrets.is_empty() {
        pp.secrets.clone()
    } else {
        pp.secret.iter().filter(|s| !s.trim().is_empty()).cloned().collect()
    };
    let auth_candidates = state.order_key_pool("wholesale", provider, proto, &raw_secrets);
    Ok(ResolvedUpstream {
        tier: "wholesale",
        base_url: pp.base_url.trim_end_matches('/').to_owned(),
        auth_candidates,
        extra_headers,
    })
}

// ---- Cost Pricing ----

#[allow(clippy::too_many_arguments)]
pub fn compute_cost_micros(
    prices: &[AiModelPrice],
    account_id: &str,
    provider: &str,
    model: &str,
    input_tokens: i32,
    output_tokens: i32,
    cache_read_tokens: i32,
    cache_write_tokens: i32,
) -> i64 {
    let find = |acct: Option<&str>| {
        prices.iter().find(|p| p.account_id.as_deref() == acct && p.provider == provider && p.model == model)
    };
    let Some(p) = find(Some(account_id)).or_else(|| find(None)) else {
        return 0;
    };
    let mul = |tokens: i32, per_1m: i64| -> i128 { i128::from(tokens.max(0)) * i128::from(per_1m.max(0)) };
    let total = mul(input_tokens, p.input_per_1m_micros)
        + mul(output_tokens, p.output_per_1m_micros)
        + mul(cache_read_tokens, p.cache_read_per_1m_micros)
        + mul(cache_write_tokens, p.cache_write_per_1m_micros);
    // Round up to nearest micro-dollar when non-zero tokens were billed.
    if total == 0 { 0 } else { ((total + 999_999) / 1_000_000) as i64 }
}

// ---- Three-Layer Pluggable Guardrails & DLP ----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuardrailsConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Per-category action: `"ignore"` | `"flag"` | `"block"` | `"redact"`.
    #[serde(default)]
    pub categories: BTreeMap<String, String>,
    /// Tenant custom blocked/flagged keywords.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Optional Layer 2 external OpenAI-compatible moderation URL.
    #[serde(default)]
    pub moderation_url: Option<String>,
    /// Optional Layer 3 same-account Worker script name for custom guardrail hook (`POST /guardrail`).
    #[serde(default)]
    pub worker_script: Option<String>,
    /// Also evaluate non-streaming responses (`block` returns 400 / 2017).
    #[serde(default)]
    pub check_response: bool,
}

#[derive(Debug, Clone)]
pub struct GuardrailOutcome {
    pub action: &'static str, // "passed" | "flagged" | "blocked" | "redacted"
    pub categories: Vec<String>,
    pub rewritten_body: Option<Vec<u8>>,
}

fn luhn_valid(digits: &str) -> bool {
    let bytes: Vec<u8> = digits.bytes().filter(|b| b.is_ascii_digit()).collect();
    if !(13..=19).contains(&bytes.len()) {
        return false;
    }
    let mut sum = 0u32;
    let mut dbl = false;
    for &b in bytes.iter().rev() {
        let mut d = u32::from(b - b'0');
        if dbl {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        dbl = !dbl;
    }
    sum.is_multiple_of(10)
}

fn detect_dlp_matches(text: &str, cfg: &GuardrailsConfig) -> Vec<&'static str> {
    let mut hits: Vec<&'static str> = Vec::new();
    // Secrets detection
    if text.contains("sk-")
        || text.contains("AKIA")
        || text.contains("ghp_")
        || text.contains("BEGIN PRIVATE KEY")
        || text.contains("BEGIN RSA PRIVATE KEY")
    {
        hits.push("secrets");
    }
    // Simple email pattern
    if text.split_whitespace().any(|tok| {
        let t = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '<' | '>' | '(' | ')'));
        if let Some((local, dom)) = t.split_once('@') {
            !local.is_empty()
                && dom.contains('.')
                && dom.len() >= 4
                && !dom.starts_with('.')
                && !dom.ends_with('.')
        } else {
            false
        }
    }) {
        hits.push("pii_email");
    }
    // Luhn credit card scan
    let mut run = String::new();
    let mut found_cc = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() || ch == '-' || ch == ' ' {
            if ch.is_ascii_digit() {
                run.push(ch);
            }
        } else {
            if run.len() >= 13 && run.len() <= 19 && luhn_valid(&run) {
                found_cc = true;
                break;
            }
            run.clear();
        }
    }
    if !found_cc && run.len() >= 13 && run.len() <= 19 && luhn_valid(&run) {
        found_cc = true;
    }
    if found_cc {
        hits.push("pii_credit_card");
    }
    // Custom keywords
    if !cfg.keywords.is_empty() {
        let lower = text.to_ascii_lowercase();
        if cfg
            .keywords
            .iter()
            .any(|kw| !kw.trim().is_empty() && lower.contains(&kw.trim().to_ascii_lowercase()))
        {
            hits.push("custom_keyword");
        }
    }
    hits
}

pub fn evaluate_dlp_layer(body_text: &str, cfg: &GuardrailsConfig) -> GuardrailOutcome {
    if !cfg.enabled {
        return GuardrailOutcome { action: "passed", categories: Vec::new(), rewritten_body: None };
    }
    let hits = detect_dlp_matches(body_text, cfg);
    if hits.is_empty() {
        return GuardrailOutcome { action: "passed", categories: Vec::new(), rewritten_body: None };
    }
    let mut blocked = false;
    let mut flagged = false;
    let mut redact = false;
    let mut active_cats = Vec::new();
    for cat in hits {
        let policy = cfg
            .categories
            .get(cat)
            .or_else(|| cfg.categories.get("pii").filter(|_| cat.starts_with("pii_")))
            .or_else(|| cfg.categories.get("default"))
            .map(String::as_str)
            .unwrap_or("flag");
        match policy {
            "block" => {
                blocked = true;
                active_cats.push(cat.to_owned());
            }
            "redact" => {
                redact = true;
                active_cats.push(cat.to_owned());
            }
            "flag" => {
                flagged = true;
                active_cats.push(cat.to_owned());
            }
            _ => {}
        }
    }
    if blocked {
        return GuardrailOutcome { action: "blocked", categories: active_cats, rewritten_body: None };
    }
    if redact {
        let mut cleaned = crate::workers_obs::redact_secrets_in_str(body_text);
        for kw in &cfg.keywords {
            let k = kw.trim();
            if !k.is_empty() {
                cleaned = cleaned.replace(k, "[REDACTED]");
            }
        }
        return GuardrailOutcome {
            action: "redacted",
            categories: active_cats,
            rewritten_body: Some(cleaned.into_bytes()),
        };
    }
    if flagged {
        return GuardrailOutcome { action: "flagged", categories: active_cats, rewritten_body: None };
    }
    GuardrailOutcome { action: "passed", categories: Vec::new(), rewritten_body: None }
}

async fn evaluate_guardrails(
    state: &AiGatewayState,
    gw: &AiGateway,
    phase: &str,
    model: Option<&str>,
    metadata: &Map<String, Value>,
    body: &[u8],
) -> GuardrailOutcome {
    let cfg: GuardrailsConfig = match serde_json::from_value(gw.guardrails_json.clone()) {
        Ok(c) => c,
        Err(_) => return GuardrailOutcome { action: "passed", categories: Vec::new(), rewritten_body: None },
    };
    if !cfg.enabled || (phase == "response" && !cfg.check_response) {
        return GuardrailOutcome { action: "passed", categories: Vec::new(), rewritten_body: None };
    }
    let text = String::from_utf8_lossy(body);
    // Layer 1: Built-in zero-dependency Regex/Pattern DLP
    let mut outcome = evaluate_dlp_layer(&text, &cfg);
    if outcome.action == "blocked" {
        return outcome;
    }

    // Layer 2: Optional external OpenAI-compatible moderation endpoint (3s timeout)
    if let Some(mod_url) = cfg.moderation_url.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && validate_public_provider_url(mod_url).is_ok()
    {
        let snippet: String = text.chars().take(8192).collect();
        let req_res = state
            .llm_http
            .post(mod_url)
            .timeout(Duration::from_secs(3))
            .json(&json!({ "input": snippet, "phase": phase, "model": model, "metadata": metadata }))
            .send()
            .await;
        if let Ok(resp) = req_res
            && resp.status().is_success()
            && let Ok(val) = resp.json::<Value>().await
        {
            let flagged = val
                .get("results")
                .and_then(|r| r.get(0))
                .and_then(|r| r.get("flagged"))
                .and_then(Value::as_bool)
                .or_else(|| val.get("flagged").and_then(Value::as_bool))
                .unwrap_or(false);
            if flagged {
                let policy = cfg.categories.get("moderation").map(String::as_str).unwrap_or("block");
                outcome.categories.push("moderation".into());
                if policy == "block" {
                    outcome.action = "blocked";
                    return outcome;
                } else if outcome.action == "passed" {
                    outcome.action = "flagged";
                }
            }
        }
    }
    outcome
}

// ---- Dynamic Routing DAG Validator & Evaluator ----

#[derive(Debug, Clone)]
pub struct DynamicTarget {
    pub provider: String,
    pub model: String,
    pub extra_params: Map<String, Value>,
}

/// Validates a Dynamic Routing DAG (`elements[]` Cloudflare schema: max 32 nodes, acyclic).
pub fn validate_dynamic_route_graph(graph: &Value) -> Result<(), String> {
    let elements = graph
        .get("elements")
        .and_then(Value::as_array)
        .ok_or_else(|| "graph_json must contain an `elements` array".to_owned())?;
    if elements.is_empty() || elements.len() > 64 {
        return Err("graph_json.elements must contain 1..=64 entries".into());
    }
    let mut nodes: HashSet<String> = HashSet::new();
    let mut edges: Vec<(String, String)> = Vec::new();
    let mut starts = 0usize;
    for el in elements {
        let ty = el.get("type").and_then(Value::as_str).unwrap_or("");
        if let (Some(src), Some(dst)) =
            (el.get("source").and_then(Value::as_str), el.get("target").and_then(Value::as_str))
        {
            edges.push((src.to_owned(), dst.to_owned()));
            continue;
        }
        let Some(id) = el.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return Err("every node in elements must have a non-empty `id`".into());
        };
        if !matches!(
            ty,
            "start" | "conditional" | "percentage" | "rate_limit" | "budget_limit" | "model" | "end"
        ) {
            return Err(format!("unsupported dynamic route node type `{ty}`"));
        }
        if ty == "start" {
            starts += 1;
        }
        if !nodes.insert(id.to_owned()) {
            return Err(format!("duplicate node id `{id}`"));
        }
    }
    if nodes.len() > 32 {
        return Err("dynamic route supports at most 32 nodes".into());
    }
    if starts != 1 {
        return Err("dynamic route must have exactly one `start` node".into());
    }
    // Topological / cycle check (Kahn's algorithm)
    let mut indeg: HashMap<String, usize> = nodes.iter().map(|n| (n.clone(), 0)).collect();
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for (s, t) in edges {
        if !nodes.contains(&s) || !nodes.contains(&t) {
            return Err(format!("edge `{s} -> {t}` references unknown node"));
        }
        *indeg.entry(t.clone()).or_default() += 1;
        adj.entry(s).or_default().push(t);
    }
    let mut q: Vec<String> = indeg.iter().filter(|&(_, &d)| d == 0).map(|(k, _)| k.clone()).collect();
    let mut visited = 0usize;
    while let Some(u) = q.pop() {
        visited += 1;
        if let Some(nbrs) = adj.get(&u) {
            for v in nbrs {
                if let Some(d) = indeg.get_mut(v) {
                    *d -= 1;
                    if *d == 0 {
                        q.push(v.clone());
                    }
                }
            }
        }
    }
    if visited != nodes.len() {
        return Err("dynamic route graph contains a cycle".into());
    }
    Ok(())
}

/// Safe metadata expression evaluator (`metadata.tier == "pro" && metadata.priority > 5`).
fn eval_condition(expr: &str, metadata: &Map<String, Value>) -> bool {
    let expr = expr.trim();
    if expr.is_empty() {
        return true;
    }
    if expr.contains("||") {
        return expr.split("||").any(|part| eval_condition(part, metadata));
    }
    if expr.contains("&&") {
        return expr.split("&&").all(|part| eval_condition(part, metadata));
    }
    for op in ["==", "!=", ">=", "<=", ">", "<", " in "] {
        if let Some((lhs, rhs)) = expr.split_once(op) {
            let key = lhs.trim().strip_prefix("metadata.").unwrap_or(lhs.trim());
            let val = metadata.get(key);
            let rhs_trim = rhs.trim();
            let rhs_str = rhs_trim.trim_matches(|c| c == '"' || c == '\'');
            return match op {
                "==" => val.is_some_and(|v| value_as_str(v) == rhs_str),
                "!=" => val.is_none_or(|v| value_as_str(v) != rhs_str),
                ">" => {
                    val.and_then(Value::as_f64).zip(rhs_str.parse::<f64>().ok()).is_some_and(|(a, b)| a > b)
                }
                "<" => {
                    val.and_then(Value::as_f64).zip(rhs_str.parse::<f64>().ok()).is_some_and(|(a, b)| a < b)
                }
                ">=" => {
                    val.and_then(Value::as_f64).zip(rhs_str.parse::<f64>().ok()).is_some_and(|(a, b)| a >= b)
                }
                "<=" => {
                    val.and_then(Value::as_f64).zip(rhs_str.parse::<f64>().ok()).is_some_and(|(a, b)| a <= b)
                }
                " in " => {
                    let list: Vec<&str> = rhs_trim
                        .trim_matches(|c| c == '[' || c == ']')
                        .split(',')
                        .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\''))
                        .collect();
                    val.is_some_and(|v| list.contains(&value_as_str(v).as_str()))
                }
                _ => false,
            };
        }
    }
    false
}

fn value_as_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => v.to_string(),
    }
}

/// Evaluates a Dynamic Routing DAG into an ordered list of candidate `(provider, model)` targets.
pub fn evaluate_dynamic_route(
    state: &AiGatewayState,
    route: &AiDynamicRoute,
    metadata: &Map<String, Value>,
) -> Vec<DynamicTarget> {
    let Some(elements) = route.graph_json.get("elements").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut nodes: HashMap<&str, &Value> = HashMap::new();
    let mut outgoing: HashMap<&str, Vec<(&str, Option<&str>)>> = HashMap::new();
    let mut start_id: Option<&str> = None;

    for el in elements {
        if let (Some(src), Some(dst)) =
            (el.get("source").and_then(Value::as_str), el.get("target").and_then(Value::as_str))
        {
            let handle = el.get("sourceHandle").or_else(|| el.get("label")).and_then(Value::as_str);
            outgoing.entry(src).or_default().push((dst, handle));
        } else if let Some(id) = el.get("id").and_then(Value::as_str) {
            nodes.insert(id, el);
            if el.get("type").and_then(Value::as_str) == Some("start") {
                start_id = Some(id);
            }
        }
    }

    let mut targets = Vec::new();
    let mut cur = start_id;
    let mut hops = 0usize;

    while let Some(node_id) = cur {
        if hops >= 16 {
            break;
        }
        hops += 1;
        let Some(node) = nodes.get(node_id).copied() else { break };
        let ty = node.get("type").and_then(Value::as_str).unwrap_or("");
        let data = node.get("data").unwrap_or(node);
        let outs = outgoing.get(node_id).map(Vec::as_slice).unwrap_or(&[]);

        match ty {
            "start" => {
                cur = outs.first().map(|(t, _)| *t);
            }
            "conditional" => {
                let expr = data
                    .get("condition")
                    .or_else(|| data.get("expression"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let matched = eval_condition(expr, metadata);
                let want = if matched { "true" } else { "false" };
                cur = outs
                    .iter()
                    .find(|(_, h)| h.is_some_and(|s| s.eq_ignore_ascii_case(want)))
                    .or_else(|| if matched { outs.first() } else { outs.get(1) })
                    .map(|(t, _)| *t);
            }
            "percentage" => {
                let weights: Vec<f64> = data
                    .get("weights")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_f64).collect())
                    .unwrap_or_default();
                let roll = if let Some(uid) = metadata.get("cf.user_id").and_then(Value::as_str) {
                    let digest = sha256_hex(format!("{}\0{node_id}\0{uid}", route.id).as_bytes());
                    (u64::from_str_radix(&digest[..8], 16).unwrap_or(0) % 10_000) as f64 / 100.0
                } else {
                    rand::random::<f64>() * 100.0
                };
                let mut acc = 0.0;
                let mut picked = outs.last().map(|(t, _)| *t);
                for (i, (t, _)) in outs.iter().enumerate() {
                    let w = weights.get(i).copied().unwrap_or(100.0 / (outs.len().max(1) as f64));
                    acc += w;
                    if roll < acc {
                        picked = Some(*t);
                        break;
                    }
                }
                cur = picked;
            }
            "rate_limit" => {
                let rpm = data.get("limit").or_else(|| data.get("rpm")).and_then(Value::as_u64).unwrap_or(60);
                let key_dim = data.get("key").and_then(Value::as_str).unwrap_or("gateway");
                let dim_val = metadata.get(key_dim).map(value_as_str).unwrap_or_else(|| "global".into());
                let bkey = format!("dr:{}:{node_id}:{dim_val}", route.id);
                let allowed = {
                    let mut map = state.rpm_buckets.lock().expect("poisoned");
                    let now = Instant::now();
                    map.entry(bkey).or_insert_with(|| RateBucket::new(rpm, now)).take(rpm, 1, now).is_ok()
                };
                let want = if allowed { "next" } else { "fallback" };
                cur = outs
                    .iter()
                    .find(|(_, h)| h.is_some_and(|s| s.eq_ignore_ascii_case(want)))
                    .or_else(|| if allowed { outs.first() } else { outs.get(1) })
                    .map(|(t, _)| *t);
            }
            "budget_limit" => {
                let max_cost_usd = data.get("max_cost").and_then(Value::as_f64).unwrap_or(10.0);
                let max_micros = (max_cost_usd * 1_000_000.0) as i64;
                let rkey = format!("{}:{}:{}", route.account_id, route.gateway_id, route.name);
                let spent = state.route_spend.lock().expect("poisoned").get(&rkey).copied().unwrap_or(0);
                let within = spent < max_micros;
                let want = if within { "next" } else { "fallback" };
                cur = outs
                    .iter()
                    .find(|(_, h)| h.is_some_and(|s| s.eq_ignore_ascii_case(want)))
                    .or_else(|| if within { outs.first() } else { outs.get(1) })
                    .map(|(t, _)| *t);
            }
            "model" => {
                let provider = data.get("provider").and_then(Value::as_str).unwrap_or("").to_owned();
                let model = data.get("model").and_then(Value::as_str).unwrap_or("").to_owned();
                let extra_params =
                    data.get("extra_params").and_then(Value::as_object).cloned().unwrap_or_default();
                if !provider.is_empty() && !model.is_empty() {
                    targets.push(DynamicTarget { provider, model, extra_params });
                }
                // Follow fallback edge if present to build ordered fallback candidates.
                cur = outs
                    .iter()
                    .find(|(_, h)| h.is_some_and(|s| s.eq_ignore_ascii_case("fallback")))
                    .or_else(|| outs.first())
                    .map(|(t, _)| *t);
            }
            "end" => break,
            _ => break,
        }
    }
    targets
}

// ---- OpenAI Compat ↔ Anthropic / Gemini Translators ----

fn translate_openai_to_anthropic(body: &Value, model: &str) -> Value {
    let mut system_parts = Vec::new();
    let mut messages = Vec::new();
    if let Some(arr) = body.get("messages").and_then(Value::as_array) {
        for m in arr {
            let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
            let content = m.get("content").cloned().unwrap_or(Value::String(String::new()));
            if role == "system" {
                if let Some(s) = content.as_str() {
                    system_parts.push(s.to_owned());
                }
            } else {
                let mapped_role = if role == "assistant" { "assistant" } else { "user" };
                messages.push(json!({ "role": mapped_role, "content": content }));
            }
        }
    }
    let max_tokens = body
        .get("max_completion_tokens")
        .or_else(|| body.get("max_tokens"))
        .and_then(Value::as_i64)
        .unwrap_or(4096);
    let mut out = json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": messages,
    });
    if !system_parts.is_empty() {
        out["system"] = Value::String(system_parts.join("\n"));
    }
    if let Some(t) = body.get("temperature") {
        out["temperature"] = t.clone();
    }
    if let Some(s) = body.get("stream") {
        out["stream"] = s.clone();
    }
    out
}

fn translate_anthropic_to_openai(resp: &Value, model: &str) -> Value {
    let text = resp
        .get("content")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter().filter_map(|c| c.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("")
        })
        .unwrap_or_default();
    let in_toks = resp.get("usage").and_then(|u| u.get("input_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let out_toks =
        resp.get("usage").and_then(|u| u.get("output_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let cache_read =
        resp.get("usage").and_then(|u| u.get("cache_read_input_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let id = resp.get("id").and_then(Value::as_str).unwrap_or("chatcmpl-anthropic");
    json!({
        "id": id,
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": text },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": in_toks,
            "completion_tokens": out_toks,
            "total_tokens": in_toks + out_toks,
            "prompt_tokens_details": { "cached_tokens": cache_read }
        }
    })
}

fn translate_openai_to_gemini(body: &Value) -> Value {
    let mut contents = Vec::new();
    let mut system_text = Vec::new();
    if let Some(arr) = body.get("messages").and_then(Value::as_array) {
        for m in arr {
            let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
            let text = m.get("content").and_then(Value::as_str).unwrap_or("");
            if role == "system" {
                system_text.push(text.to_owned());
            } else {
                let g_role = if role == "assistant" { "model" } else { "user" };
                contents.push(json!({ "role": g_role, "parts": [{ "text": text }] }));
            }
        }
    }
    let mut out = json!({ "contents": contents });
    if !system_text.is_empty() {
        out["systemInstruction"] = json!({ "parts": [{ "text": system_text.join("\n") }] });
    }
    out
}

fn translate_gemini_to_openai(resp: &Value, model: &str) -> Value {
    let text = resp
        .get("candidates")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("")
        })
        .unwrap_or_default();
    let in_toks = resp
        .get("usageMetadata")
        .and_then(|u| u.get("promptTokenCount"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let out_toks = resp
        .get("usageMetadata")
        .and_then(|u| u.get("candidatesTokenCount"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    json!({
        "id": format!("chatcmpl-{}", new_uuid_v7()),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": text },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": in_toks,
            "completion_tokens": out_toks,
            "total_tokens": in_toks + out_toks
        }
    })
}

fn flatten_anthropic_content(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_owned();
    }
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

fn translate_anthropic_to_openai_req(body: &Value, model: &str) -> Value {
    let mut messages = Vec::new();
    if let Some(sys) = body.get("system") {
        let sys_text = flatten_anthropic_content(sys);
        if !sys_text.is_empty() {
            messages.push(json!({ "role": "system", "content": sys_text }));
        }
    }
    if let Some(arr) = body.get("messages").and_then(Value::as_array) {
        for m in arr {
            let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
            let content = m.get("content").map(flatten_anthropic_content).unwrap_or_default();
            messages.push(json!({ "role": role, "content": content }));
        }
    }
    let mut out = json!({
        "model": model,
        "messages": messages,
    });
    if let Some(mt) = body.get("max_tokens") {
        out["max_tokens"] = mt.clone();
    }
    if let Some(t) = body.get("temperature") {
        out["temperature"] = t.clone();
    }
    if let Some(s) = body.get("stream") {
        out["stream"] = s.clone();
        if s.as_bool() == Some(true) {
            out["stream_options"] = json!({ "include_usage": true });
        }
    }
    out
}

fn translate_openai_to_anthropic_resp(resp: &Value, model: &str) -> Value {
    let text = resp
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let in_toks = resp.get("usage").and_then(|u| u.get("prompt_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let out_toks =
        resp.get("usage").and_then(|u| u.get("completion_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let id = resp.get("id").and_then(Value::as_str).unwrap_or("msg_selvedge");
    json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [{ "type": "text", "text": text }],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {
            "input_tokens": in_toks,
            "output_tokens": out_toks
        }
    })
}

fn translate_responses_to_chat_req(body: &Value, model: &str) -> Value {
    let mut messages = Vec::new();
    if let Some(instr) = body.get("instructions").and_then(Value::as_str)
        && !instr.is_empty()
    {
        messages.push(json!({ "role": "system", "content": instr }));
    }
    match body.get("input") {
        Some(Value::String(s)) => {
            messages.push(json!({ "role": "user", "content": s }));
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    messages.push(json!({ "role": "user", "content": s }));
                } else if let Some(obj) = item.as_object() {
                    let role = obj.get("role").and_then(Value::as_str).unwrap_or("user");
                    let content = obj.get("content").map(flatten_anthropic_content).unwrap_or_default();
                    messages.push(json!({ "role": role, "content": content }));
                }
            }
        }
        _ => {}
    }
    let mut out = json!({
        "model": model,
        "messages": messages,
    });
    if let Some(mt) = body.get("max_output_tokens") {
        out["max_tokens"] = mt.clone();
    }
    if let Some(t) = body.get("temperature") {
        out["temperature"] = t.clone();
    }
    if let Some(s) = body.get("stream") {
        out["stream"] = s.clone();
    }
    out
}

fn translate_chat_to_responses_resp(resp: &Value, model: &str) -> Value {
    let text = resp
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let in_toks = resp.get("usage").and_then(|u| u.get("prompt_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let out_toks =
        resp.get("usage").and_then(|u| u.get("completion_tokens")).and_then(Value::as_i64).unwrap_or(0);
    let resp_id = format!("resp_{}", new_uuid_v7());
    let msg_id = format!("msg_{}", new_uuid_v7());
    json!({
        "id": resp_id,
        "object": "response",
        "created_at": chrono::Utc::now().timestamp(),
        "status": "completed",
        "model": model,
        "output": [{
            "id": msg_id,
            "type": "message",
            "status": "completed",
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": text,
                "annotations": []
            }]
        }],
        "output_text": text,
        "usage": {
            "input_tokens": in_toks,
            "output_tokens": out_toks,
            "total_tokens": in_toks + out_toks
        }
    })
}

/// Parses `<provider>/<model>` or `custom/<slug>/<model>` for unified `/compat/*` endpoints.
pub fn parse_compat_model(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("custom/") {
        let (slug, model) = rest.split_once('/')?;
        if slug.is_empty() || model.is_empty() {
            return None;
        }
        return Some((format!("custom/{}", slug.to_ascii_lowercase()), model.to_owned()));
    }
    let (prov, model) = trimmed.split_once('/')?;
    if prov.is_empty() || model.is_empty() {
        return None;
    }
    Some((prov.to_ascii_lowercase(), model.to_owned()))
}

// ---- Usage Extraction (OpenAI / Anthropic / Gemini + Estimation Fallback) ----

#[derive(Debug, Default, Clone)]
struct UsageStats {
    input_tokens: i32,
    output_tokens: i32,
    cache_read_tokens: i32,
    cache_write_tokens: i32,
    estimated: bool,
}

fn extract_usage_from_json(val: &Value, req_bytes: usize, resp_bytes: usize) -> UsageStats {
    if let Some(u) = val.get("usage").and_then(Value::as_object) {
        let in_t =
            u.get("prompt_tokens").or_else(|| u.get("input_tokens")).and_then(Value::as_i64).unwrap_or(0)
                as i32;
        let out_t = u
            .get("completion_tokens")
            .or_else(|| u.get("output_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let cr = u
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .or_else(|| u.get("cache_read_input_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let cw = u.get("cache_creation_input_tokens").and_then(Value::as_i64).unwrap_or(0) as i32;
        if in_t > 0 || out_t > 0 {
            return UsageStats {
                input_tokens: in_t,
                output_tokens: out_t,
                cache_read_tokens: cr,
                cache_write_tokens: cw,
                estimated: false,
            };
        }
    }
    if let Some(u) = val.get("usageMetadata").and_then(Value::as_object) {
        let in_t = u.get("promptTokenCount").and_then(Value::as_i64).unwrap_or(0) as i32;
        let out_t = u.get("candidatesTokenCount").and_then(Value::as_i64).unwrap_or(0) as i32;
        let cr = u.get("cachedContentTokenCount").and_then(Value::as_i64).unwrap_or(0) as i32;
        if in_t > 0 || out_t > 0 {
            return UsageStats {
                input_tokens: in_t,
                output_tokens: out_t,
                cache_read_tokens: cr,
                cache_write_tokens: 0,
                estimated: false,
            };
        }
    }
    // Fallback estimation (~4 bytes per token)
    UsageStats {
        input_tokens: req_bytes.div_ceil(4) as i32,
        output_tokens: resp_bytes.div_ceil(4) as i32,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        estimated: true,
    }
}

fn scan_sse_line_for_usage(line: &str, usage: &mut UsageStats) {
    let Some(data) = line.strip_prefix("data:") else { return };
    let data = data.trim();
    if data.is_empty() || data == "[DONE]" {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(data) else { return };
    if let Some(u) = val.get("usage").or_else(|| val.get("message").and_then(|m| m.get("usage"))) {
        let in_t =
            u.get("prompt_tokens").or_else(|| u.get("input_tokens")).and_then(Value::as_i64).unwrap_or(0)
                as i32;
        let out_t = u
            .get("completion_tokens")
            .or_else(|| u.get("output_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        if in_t > 0 {
            usage.input_tokens = in_t;
            usage.estimated = false;
        }
        if out_t > 0 {
            usage.output_tokens = out_t;
            usage.estimated = false;
        }
        if let Some(cr) = u
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .or_else(|| u.get("cache_read_input_tokens"))
            .and_then(Value::as_i64)
        {
            usage.cache_read_tokens = cr as i32;
        }
        if let Some(cw) = u.get("cache_creation_input_tokens").and_then(Value::as_i64) {
            usage.cache_write_tokens = cw as i32;
        }
    }
    if let Some(u) = val.get("usageMetadata") {
        let in_t = u.get("promptTokenCount").and_then(Value::as_i64).unwrap_or(0) as i32;
        let out_t = u.get("candidatesTokenCount").and_then(Value::as_i64).unwrap_or(0) as i32;
        if in_t > 0 || out_t > 0 {
            usage.input_tokens = in_t;
            usage.output_tokens = out_t;
            usage.estimated = false;
        }
    }
}

fn preview_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let s = String::from_utf8_lossy(bytes);
    let redacted = crate::workers_obs::redact_secrets_in_str(&s);
    Some(redacted.chars().take(MAX_PREVIEW_CHARS).collect())
}

// ---- Main Entry Point ----

/// Handles every request dispatched to the AI Gateway host (`SELVEDGE_AI_GATEWAY_HOST`)
/// or internal `env.AI` binding (`x-selvedge-ai-internal: 1`).
pub async fn handle(
    state: Arc<AiGatewayState>,
    edge_cache: &EdgeCache,
    req: Request<Incoming>,
    internal_binding: bool,
    access_ctx: Option<AiAccessContext>,
) -> Response<Body> {
    let path = req.uri().path().to_owned();
    let query_str = req.uri().query().map(str::to_owned);

    // Internal helper for `env.AI.gateway(id).getUrl(provider?)`
    if internal_binding && let Some(rest) = path.strip_prefix("/_selvedge_ai/url/") {
        let mut parts = rest.splitn(2, '/');
        let (Some(acct), Some(gw)) = (parts.next(), parts.next()) else {
            return aig_error(StatusCode::BAD_REQUEST, 2001, "invalid getUrl path");
        };
        let provider = query_str.as_deref().and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "provider")
                .map(|(_, v)| v.into_owned())
        });
        let host = state.host.as_deref().unwrap_or("ai.selvedge.local");
        let url = match provider.as_deref().filter(|s| !s.is_empty()) {
            Some(p) => format!("https://{host}/v1/{acct}/{gw}/{p}"),
            None => format!("https://{host}/v1/{acct}/{gw}"),
        };
        let mut r = proxy::full(StatusCode::OK, json!({ "url": url }).to_string());
        r.headers_mut().insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        return r;
    }

    // Parse `/v1/{account}/{gateway}[/{rest...}]`
    let Some(v1_rest) = path.strip_prefix("/v1/") else {
        return aig_error(
            StatusCode::NOT_FOUND,
            2000,
            "AI Gateway path must start with /v1/{account}/{gateway}",
        );
    };
    let mut segs = v1_rest.splitn(3, '/');
    let (Some(account_id), Some(gateway_id)) = (segs.next(), segs.next()) else {
        return aig_error(StatusCode::NOT_FOUND, 2000, "AI Gateway path requires /v1/{account}/{gateway}");
    };
    let sub_path = segs.next().unwrap_or("");
    let account_id = account_id.to_owned();
    let gateway_id = gateway_id.to_owned();
    let sub_path = sub_path.to_owned();

    // WebSocket upgrade check (Realtime & Non-realtime Universal WS)
    let is_ws = req
        .headers()
        .get(http::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if is_ws {
        return handle_websocket(
            state,
            &account_id,
            &gateway_id,
            &sub_path,
            req,
            internal_binding,
            access_ctx,
        )
        .await;
    }

    let snap = state.snapshot.read().expect("poisoned").clone();
    let Some(gw) = snap.gateways.iter().find(|g| g.account_id == account_id && g.id == gateway_id).cloned()
    else {
        return aig_error(StatusCode::NOT_FOUND, 2002, format!("AI Gateway `{gateway_id}` not found"));
    };

    let mut opts = match parse_aig_options(req.headers()) {
        Ok(o) => o,
        Err(resp) => return resp,
    };
    if let Err(resp) = verify_gateway_auth(
        &snap,
        &account_id,
        &gw,
        &mut opts,
        req.headers(),
        &path,
        access_ctx.as_ref(),
        internal_binding,
    ) {
        return resp;
    }

    // Gateway-level RPM rate limiting
    if gw.rate_limit_rpm > 0 {
        let key = format!("gw-rpm:{account_id}:{gateway_id}");
        let res = {
            let mut map = state.rpm_buckets.lock().expect("poisoned");
            let now = Instant::now();
            map.entry(key).or_insert_with(|| RateBucket::new(gw.rate_limit_rpm as u64, now)).take(
                gw.rate_limit_rpm as u64,
                1,
                now,
            )
        };
        if let Err(retry_after) = res {
            let mut r = aig_error(StatusCode::TOO_MANY_REQUESTS, 2005, "AI Gateway RPM rate limit exceeded");
            if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
                r.headers_mut().insert(http::header::RETRY_AFTER, v);
            }
            return r;
        }
    }

    let method = req.method().clone();
    let req_headers = req.headers().clone();
    let body_bytes = match http_body_util::Limited::new(req.into_body(), MAX_AI_BODY_BYTES).collect().await {
        Ok(c) => c.to_bytes(),
        Err(_) => return aig_error(StatusCode::PAYLOAD_TOO_LARGE, 2001, "AI request body exceeds 16 MiB"),
    };

    // Gateway-level TPM pre-check (using rough byte/4 estimate)
    if gw.rate_limit_tpm > 0 {
        let est_toks = body_bytes.len().div_ceil(4).max(1) as u64;
        let key = format!("gw-tpm:{account_id}:{gateway_id}");
        let res = {
            let mut map = state.tpm_buckets.lock().expect("poisoned");
            let now = Instant::now();
            map.entry(key).or_insert_with(|| RateBucket::new(gw.rate_limit_tpm as u64, now)).take(
                gw.rate_limit_tpm as u64,
                est_toks,
                now,
            )
        };
        if let Err(retry_after) = res {
            let mut r = aig_error(StatusCode::TOO_MANY_REQUESTS, 2005, "AI Gateway TPM rate limit exceeded");
            if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
                r.headers_mut().insert(http::header::RETRY_AFTER, v);
            }
            return r;
        }
    }

    // Dispatch across the 3 HTTP endpoints
    if sub_path.is_empty() {
        return handle_universal(state, &snap, &gw, edge_cache, &req_headers, &opts, body_bytes).await;
    }
    if let Some(compat_ep) = sub_path.strip_prefix("compat/") {
        return handle_compat(state, &snap, &gw, edge_cache, compat_ep, &req_headers, &opts, body_bytes)
            .await;
    }
    handle_native(
        state,
        &snap,
        &gw,
        edge_cache,
        method,
        &sub_path,
        query_str.as_deref(),
        &req_headers,
        &opts,
        body_bytes,
    )
    .await
}

// ---- Endpoint 1: Provider Native Pass-Through ----

#[allow(clippy::too_many_arguments)]
async fn handle_native(
    state: Arc<AiGatewayState>,
    snap: &GatewayAiSnapshot,
    gw: &AiGateway,
    edge_cache: &EdgeCache,
    method: Method,
    sub_path: &str,
    query_str: Option<&str>,
    req_headers: &HeaderMap,
    opts: &AigRequestOptions,
    body_bytes: Bytes,
) -> Response<Body> {
    // Support `custom/{slug}/...` as provider `custom/{slug}`
    let (provider, rest_path) = if let Some(after_custom) = sub_path.strip_prefix("custom/") {
        let mut p = after_custom.splitn(2, '/');
        let slug = p.next().unwrap_or("");
        let rest = p.next().unwrap_or("");
        (format!("custom/{slug}"), rest.to_owned())
    } else {
        let mut p = sub_path.splitn(2, '/');
        (p.next().unwrap_or("").to_ascii_lowercase(), p.next().unwrap_or("").to_owned())
    };
    let parsed_body: Option<Value> = serde_json::from_slice(&body_bytes).ok();
    let model = parsed_body.as_ref().and_then(|v| v.get("model")).and_then(Value::as_str).map(str::to_owned);
    let stream_req =
        parsed_body.as_ref().and_then(|v| v.get("stream")).and_then(Value::as_bool).unwrap_or(false);

    execute_single_attempt(
        state,
        snap,
        gw,
        edge_cache,
        SingleCall {
            method,
            provider,
            upstream_path: rest_path,
            query_str: query_str.map(str::to_owned),
            model,
            route_name: None,
            body_bytes,
            stream_req,
            req_headers: req_headers.clone(),
            opts: opts.clone(),
            allow_custom_alias: true,
            step: 0,
            translate_mode: TranslateMode::None,
        },
    )
    .await
}

// ---- Endpoint 2: Unified Compat Endpoints (OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, Embeddings) ----

#[allow(clippy::too_many_arguments)]
async fn handle_compat(
    state: Arc<AiGatewayState>,
    snap: &GatewayAiSnapshot,
    gw: &AiGateway,
    edge_cache: &EdgeCache,
    compat_ep: &str,
    req_headers: &HeaderMap,
    opts: &AigRequestOptions,
    body_bytes: Bytes,
) -> Response<Body> {
    let norm_ep = match compat_ep {
        "chat/completions" => "chat/completions",
        "responses" => "responses",
        "messages" | "v1/messages" => "messages",
        "embeddings" => "embeddings",
        _ => {
            return aig_error(
                StatusCode::NOT_FOUND,
                2000,
                format!(
                    "Unsupported compat endpoint `{compat_ep}` (expected chat/completions, responses, messages, or embeddings)"
                ),
            );
        }
    };
    let Ok(mut body_json) = serde_json::from_slice::<Value>(&body_bytes) else {
        return aig_error(StatusCode::BAD_REQUEST, 2001, "Compat endpoint requires a JSON body");
    };
    let Some(raw_model) = body_json.get("model").and_then(Value::as_str).map(str::to_owned) else {
        return aig_error(StatusCode::BAD_REQUEST, 2001, "Compat request is missing `model`");
    };
    let stream_req = body_json.get("stream").and_then(Value::as_bool).unwrap_or(false);

    // Resolve either `dynamic/<route>`, `custom/<slug>/<model>`, or `<provider>/<model>`
    let (route_name, mut candidates): (Option<String>, Vec<DynamicTarget>) =
        if let Some(rname) = raw_model.strip_prefix("dynamic/") {
            let Some(route) = snap
                .routes
                .iter()
                .find(|r| r.account_id == gw.account_id && r.gateway_id == gw.id && r.name == rname)
            else {
                return aig_error(StatusCode::NOT_FOUND, 2008, format!("Dynamic route `{rname}` not found"));
            };
            let targets = evaluate_dynamic_route(&state, route, &opts.metadata);
            if targets.is_empty() {
                return aig_error(
                    StatusCode::BAD_REQUEST,
                    2008,
                    format!("Dynamic route `{rname}` produced no model targets"),
                );
            }
            (Some(rname.to_owned()), targets)
        } else if let Some((prov, mdl)) = parse_compat_model(&raw_model) {
            (None, vec![DynamicTarget { provider: prov, model: mdl, extra_params: Map::new() }])
        } else {
            return aig_error(
                StatusCode::BAD_REQUEST,
                2001,
                "Compat `model` must be `<provider>/<model>`, `custom/<slug>/<model>`, or `dynamic/<route>`",
            );
        };

    // Apply `cf-aig-allowed-providers` and `cf-aig-provider-order` overrides
    if let Some(ref allowed) = opts.allowed_providers {
        candidates.retain(|c| allowed.iter().any(|a| a == &c.provider));
    }
    if let Some(ref order) = opts.provider_order {
        candidates.sort_by_key(|c| order.iter().position(|p| p == &c.provider).unwrap_or(usize::MAX));
    }
    if candidates.is_empty() {
        return aig_error(StatusCode::BAD_REQUEST, 2008, "No allowed provider candidates remaining");
    }

    let mut last_resp: Option<Response<Body>> = None;
    for (idx, cand) in candidates.into_iter().enumerate() {
        let mut payload = body_json.clone();
        let upstream_proto = resolve_upstream_protocol(snap, &gw.account_id, &gw.id, &cand.provider);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("model".into(), Value::String(cand.model.clone()));
            for (k, v) in &cand.extra_params {
                obj.insert(k.clone(), v.clone());
            }
            // Auto-inject `stream_options.include_usage` for OpenAI-compatible streaming usage accounting
            if stream_req
                && norm_ep == "chat/completions"
                && !matches!(upstream_proto, "anthropic-messages" | "gemini")
                && !obj.contains_key("stream_options")
            {
                obj.insert("stream_options".into(), json!({ "include_usage": true }));
            }
        }
        let (upstream_path, query_str, final_body, translate_mode) = match (norm_ep, upstream_proto) {
            ("chat/completions", "anthropic-messages") => {
                let anth = translate_openai_to_anthropic(&payload, &cand.model);
                (
                    "v1/messages".to_owned(),
                    None,
                    Bytes::from(serde_json::to_vec(&anth).unwrap_or_default()),
                    TranslateMode::AnthropicToOpenAi(cand.model.clone()),
                )
            }
            ("chat/completions", "gemini") => {
                let gem = translate_openai_to_gemini(&payload);
                let ep = if stream_req {
                    format!("v1beta/models/{}:streamGenerateContent", cand.model)
                } else {
                    format!("v1beta/models/{}:generateContent", cand.model)
                };
                (
                    ep,
                    stream_req.then(|| "alt=sse".to_owned()),
                    Bytes::from(serde_json::to_vec(&gem).unwrap_or_default()),
                    TranslateMode::GeminiToOpenAi(cand.model.clone()),
                )
            }
            ("messages", "anthropic-messages") => (
                "v1/messages".to_owned(),
                None,
                Bytes::from(serde_json::to_vec(&payload).unwrap_or_default()),
                TranslateMode::None,
            ),
            ("messages", "gemini") => {
                let openai_req = translate_anthropic_to_openai_req(&payload, &cand.model);
                let gem = translate_openai_to_gemini(&openai_req);
                let ep = if stream_req {
                    format!("v1beta/models/{}:streamGenerateContent", cand.model)
                } else {
                    format!("v1beta/models/{}:generateContent", cand.model)
                };
                (
                    ep,
                    stream_req.then(|| "alt=sse".to_owned()),
                    Bytes::from(serde_json::to_vec(&gem).unwrap_or_default()),
                    TranslateMode::GeminiToAnthropic(cand.model.clone()),
                )
            }
            ("messages", _) => {
                let openai_req = translate_anthropic_to_openai_req(&payload, &cand.model);
                (
                    "chat/completions".to_owned(),
                    None,
                    Bytes::from(serde_json::to_vec(&openai_req).unwrap_or_default()),
                    TranslateMode::OpenAiToAnthropic(cand.model.clone()),
                )
            }
            ("responses", "anthropic-messages") => {
                let chat_req = translate_responses_to_chat_req(&payload, &cand.model);
                let anth = translate_openai_to_anthropic(&chat_req, &cand.model);
                (
                    "v1/messages".to_owned(),
                    None,
                    Bytes::from(serde_json::to_vec(&anth).unwrap_or_default()),
                    TranslateMode::AnthropicToResponses(cand.model.clone()),
                )
            }
            ("responses", "gemini") => {
                let chat_req = translate_responses_to_chat_req(&payload, &cand.model);
                let gem = translate_openai_to_gemini(&chat_req);
                let ep = if stream_req {
                    format!("v1beta/models/{}:streamGenerateContent", cand.model)
                } else {
                    format!("v1beta/models/{}:generateContent", cand.model)
                };
                (
                    ep,
                    stream_req.then(|| "alt=sse".to_owned()),
                    Bytes::from(serde_json::to_vec(&gem).unwrap_or_default()),
                    TranslateMode::GeminiToResponses(cand.model.clone()),
                )
            }
            ("responses", "openai-responses") => (
                "responses".to_owned(),
                None,
                Bytes::from(serde_json::to_vec(&payload).unwrap_or_default()),
                TranslateMode::None,
            ),
            ("responses", _) if cand.provider == "openai" || cand.provider.starts_with("custom/") => (
                "responses".to_owned(),
                None,
                Bytes::from(serde_json::to_vec(&payload).unwrap_or_default()),
                TranslateMode::None,
            ),
            ("responses", _) => {
                let chat_req = translate_responses_to_chat_req(&payload, &cand.model);
                (
                    "chat/completions".to_owned(),
                    None,
                    Bytes::from(serde_json::to_vec(&chat_req).unwrap_or_default()),
                    TranslateMode::ChatToResponses(cand.model.clone()),
                )
            }
            _ => (
                norm_ep.to_owned(),
                None,
                Bytes::from(serde_json::to_vec(&payload).unwrap_or_default()),
                TranslateMode::None,
            ),
        };

        let resp = execute_single_attempt(
            state.clone(),
            snap,
            gw,
            edge_cache,
            SingleCall {
                method: Method::POST,
                provider: cand.provider,
                upstream_path,
                query_str,
                model: Some(cand.model),
                route_name: route_name.clone(),
                body_bytes: final_body,
                stream_req,
                req_headers: req_headers.clone(),
                opts: opts.clone(),
                allow_custom_alias: false,
                step: idx as i16,
                translate_mode,
            },
        )
        .await;

        let st = resp.status();
        // Pre-first-byte fallback on 429 / 5xx / 402 (when dynamic route has a fallback)
        if st.is_success()
            || (st.is_client_error()
                && st != StatusCode::TOO_MANY_REQUESTS
                && st != StatusCode::PAYMENT_REQUIRED)
        {
            return resp;
        }
        last_resp = Some(resp);
        body_json = body_json.clone();
    }
    last_resp.unwrap_or_else(|| aig_error(StatusCode::BAD_GATEWAY, 2006, "All AI Gateway candidates failed"))
}

// ---- Endpoint 3: Universal Endpoint (JSON array fallback) ----

#[derive(Deserialize)]
struct UniversalStep {
    provider: String,
    endpoint: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    query: Value,
}

#[allow(clippy::too_many_arguments)]
async fn handle_universal(
    state: Arc<AiGatewayState>,
    snap: &GatewayAiSnapshot,
    gw: &AiGateway,
    edge_cache: &EdgeCache,
    req_headers: &HeaderMap,
    opts: &AigRequestOptions,
    body_bytes: Bytes,
) -> Response<Body> {
    let steps: Vec<UniversalStep> = match serde_json::from_slice::<Value>(&body_bytes) {
        Ok(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match serde_json::from_value::<UniversalStep>(item) {
                    Ok(s) => out.push(s),
                    Err(e) => {
                        return aig_error(
                            StatusCode::BAD_REQUEST,
                            2001,
                            format!("Invalid universal step: {e}"),
                        );
                    }
                }
            }
            out
        }
        Ok(obj @ Value::Object(_)) => match serde_json::from_value::<UniversalStep>(obj) {
            Ok(s) => vec![s],
            Err(e) => {
                return aig_error(StatusCode::BAD_REQUEST, 2001, format!("Invalid universal request: {e}"));
            }
        },
        _ => {
            return aig_error(
                StatusCode::BAD_REQUEST,
                2001,
                "Universal endpoint expects a JSON array of steps",
            );
        }
    };
    if steps.is_empty() || steps.len() > 10 {
        return aig_error(StatusCode::BAD_REQUEST, 2001, "Universal endpoint requires 1..=10 steps");
    }

    let mut last_resp: Option<Response<Body>> = None;
    for (idx, step) in steps.into_iter().enumerate() {
        let mut merged_headers = req_headers.clone();
        for (k, v) in step.headers {
            if let (Ok(hn), Ok(hv)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v)) {
                merged_headers.insert(hn, hv);
            }
        }
        let body = Bytes::from(serde_json::to_vec(&step.query).unwrap_or_default());
        let model = step.query.get("model").and_then(Value::as_str).map(str::to_owned);
        let stream_req = step.query.get("stream").and_then(Value::as_bool).unwrap_or(false);
        let resp = execute_single_attempt(
            state.clone(),
            snap,
            gw,
            edge_cache,
            SingleCall {
                method: Method::POST,
                provider: step.provider.to_ascii_lowercase(),
                upstream_path: step.endpoint.trim_start_matches('/').to_owned(),
                query_str: None,
                model,
                route_name: None,
                body_bytes: body,
                stream_req,
                req_headers: merged_headers,
                opts: opts.clone(),
                allow_custom_alias: true,
                step: idx as i16,
                translate_mode: TranslateMode::None,
            },
        )
        .await;
        let st = resp.status();
        if st.is_success() || (st.is_client_error() && st != StatusCode::TOO_MANY_REQUESTS) {
            return resp;
        }
        last_resp = Some(resp);
    }
    last_resp.unwrap_or_else(|| aig_error(StatusCode::BAD_GATEWAY, 2006, "All Universal steps failed"))
}

// ---- Core Single-Attempt Upstream Executor (Guardrails + Cache + Retries + StreamTap) ----

#[derive(Clone)]
enum TranslateMode {
    None,
    AnthropicToOpenAi(String),
    GeminiToOpenAi(String),
    OpenAiToAnthropic(String),
    GeminiToAnthropic(String),
    ChatToResponses(String),
    AnthropicToResponses(String),
    GeminiToResponses(String),
}

struct SingleCall {
    method: Method,
    provider: String,
    upstream_path: String,
    query_str: Option<String>,
    model: Option<String>,
    route_name: Option<String>,
    body_bytes: Bytes,
    stream_req: bool,
    req_headers: HeaderMap,
    opts: AigRequestOptions,
    allow_custom_alias: bool,
    step: i16,
    translate_mode: TranslateMode,
}

async fn execute_single_attempt(
    state: Arc<AiGatewayState>,
    snap: &GatewayAiSnapshot,
    gw: &AiGateway,
    edge_cache: &EdgeCache,
    mut call: SingleCall,
) -> Response<Body> {
    let start = Instant::now();
    let occurred_at_ms = chrono::Utc::now().timestamp_millis();
    let log_id = new_uuid_v7();
    let collect_log = call.opts.collect_log.unwrap_or(gw.collect_logs);
    let route_key = call.route_name.as_ref().map(|r| format!("{}:{}:{}", gw.account_id, gw.id, r));

    // 0. AI Gateway Policies (Beta): identity-aware model access & per-window spend limits
    let policy_spend_key =
        match evaluate_policies(&state, snap, gw, &call.provider, call.model.as_deref(), &call.opts) {
            Ok(k) => k,
            Err(mut resp) => {
                attach_aig_response_headers(resp.headers_mut(), &log_id, "MISS", call.step);
                return resp;
            }
        };

    // 1. Prompt Guardrails & DLP (strict CF error code 2016 on block)
    let prompt_gr = evaluate_guardrails(
        &state,
        gw,
        "prompt",
        call.model.as_deref(),
        &call.opts.metadata,
        &call.body_bytes,
    )
    .await;
    if prompt_gr.action == "blocked" {
        let mut resp = aig_error(
            StatusCode::BAD_REQUEST,
            2016,
            format!("Prompt blocked by AI Gateway guardrails ({})", prompt_gr.categories.join(", ")),
        );
        attach_aig_response_headers(resp.headers_mut(), &log_id, "MISS", call.step);
        state.record_usage_and_log(
            AiGatewayLogInput {
                id: log_id,
                account_id: gw.account_id.clone(),
                gateway_id: gw.id.clone(),
                trace_id: call.opts.trace_id.clone(),
                provider: call.provider,
                model: call.model,
                route_name: call.route_name,
                credential_tier: "none".into(),
                step: call.step,
                cached: false,
                status: 400,
                ttft_ms: None,
                duration_ms: start.elapsed().as_millis() as i32,
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                usage_estimated: false,
                cost_micros: 0,
                metadata_json: Value::Object(call.opts.metadata),
                cf_user_id: call.opts.cf_user_id,
                score: None,
                guardrail_status: Some("blocked_prompt".into()),
                guardrail_detail: Some(json!({ "categories": prompt_gr.categories })),
                request_preview: preview_text(&call.body_bytes),
                response_preview: None,
                payload_blob_key: None,
                occurred_at_ms,
            },
            collect_log,
            route_key.as_deref(),
            None,
        );
        return resp;
    }
    if let Some(rewritten) = prompt_gr.rewritten_body {
        call.body_bytes = Bytes::from(rewritten);
    }

    // 2. Non-streaming deterministic EdgeCache lookup
    let cache_ttl =
        call.opts.cache_ttl.or_else(|| gw.cache_enabled.then_some(gw.cache_ttl_secs.max(1) as u64));
    let cache_enabled = !call.stream_req && !call.opts.skip_cache && cache_ttl.is_some();
    let cache_key = cache_enabled.then(|| {
        let digest = match &call.opts.cache_key {
            Some(custom) => custom.clone(),
            None => {
                let mut raw = format!(
                    "{}:{}:{}",
                    call.provider,
                    call.upstream_path,
                    call.model.as_deref().unwrap_or("")
                );
                raw.push('\0');
                let mut bytes = raw.into_bytes();
                bytes.extend_from_slice(&call.body_bytes);
                sha256_hex(&bytes)
            }
        };
        CacheKey {
            account: gw.account_id.clone(),
            namespace: format!("aig:{}", gw.id),
            host: call.provider.clone(),
            path_and_query: digest,
        }
    });
    if let Some(ref key) = cache_key
        && let Some((status, cached_headers, body, _age)) = edge_cache.get(key, None)
    {
        let mut resp = proxy::full(StatusCode::from_u16(status).unwrap_or(StatusCode::OK), body.clone());
        for (k, v) in cached_headers {
            if let (Ok(hn), Ok(hv)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v)) {
                resp.headers_mut().insert(hn, hv);
            }
        }
        attach_aig_response_headers(resp.headers_mut(), &log_id, "HIT", call.step);
        state.record_usage_and_log(
            AiGatewayLogInput {
                id: log_id,
                account_id: gw.account_id.clone(),
                gateway_id: gw.id.clone(),
                trace_id: call.opts.trace_id.clone(),
                provider: call.provider,
                model: call.model,
                route_name: call.route_name,
                credential_tier: "cache".into(),
                step: call.step,
                cached: true,
                status: status as i16,
                ttft_ms: Some(start.elapsed().as_millis() as i32),
                duration_ms: start.elapsed().as_millis() as i32,
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                usage_estimated: false,
                cost_micros: 0,
                metadata_json: Value::Object(call.opts.metadata),
                cf_user_id: call.opts.cf_user_id,
                score: None,
                guardrail_status: Some(prompt_gr.action.to_owned()),
                guardrail_detail: (!prompt_gr.categories.is_empty())
                    .then(|| json!({ "categories": prompt_gr.categories })),
                request_preview: preview_text(&call.body_bytes),
                response_preview: preview_text(&body),
                payload_blob_key: None,
                occurred_at_ms,
            },
            collect_log,
            route_key.as_deref(),
            None,
        );
        return resp;
    }

    // 3. Resolve 3-tier credentials (Request > BYOK > Platform Wholesale)
    let resolved = match resolve_credentials(
        &state,
        snap,
        &gw.account_id,
        gw,
        &call.provider,
        &call.req_headers,
        &call.opts,
        call.allow_custom_alias,
    ) {
        Ok(r) => r,
        Err(mut resp) => {
            attach_aig_response_headers(resp.headers_mut(), &log_id, "MISS", call.step);
            return resp;
        }
    };

    let upstream_url = {
        let base = resolved.base_url.trim_end_matches('/');
        let raw_path = call.upstream_path.trim_start_matches('/');
        let path = if base.ends_with("/v1") && raw_path.starts_with("v1/") {
            raw_path.strip_prefix("v1/").unwrap_or(raw_path)
        } else {
            raw_path
        };
        let mut u = if path.is_empty() { base.to_owned() } else { format!("{base}/{path}") };
        if let Some(q) = &call.query_str {
            u.push('?');
            u.push_str(q);
        }
        u
    };

    // 4. Send to upstream with pre-first-byte retries (`cf-aig-max-attempts`) and
    // automatic multi-key pool failover on 429 / 401 / 403.
    let key_count = resolved.auth_candidates.len();
    let total_attempts = call.opts.max_attempts.max(key_count.min(5));
    let mut upstream_resp = None;
    let mut last_err_msg = String::new();
    let mut rotated_immediately = false;
    for attempt in 0..total_attempts {
        if attempt > 0 && !rotated_immediately {
            let delay_ms = match call.opts.backoff.as_str() {
                "constant" => call.opts.retry_delay_ms,
                "linear" => call.opts.retry_delay_ms.saturating_mul((attempt + 1) as u64),
                _ => call.opts.retry_delay_ms.saturating_mul(1u64 << attempt.min(5)),
            };
            tokio::time::sleep(Duration::from_millis(delay_ms.min(10_000))).await;
        }
        rotated_immediately = false;
        let active_auth =
            if key_count > 0 { Some(&resolved.auth_candidates[attempt % key_count]) } else { None };
        let mut req_builder = state.llm_http.request(call.method.clone(), &upstream_url);
        // Forward safe non-internal, non-`cf-aig-*` headers
        for (name, val) in &call.req_headers {
            let n = name.as_str().to_ascii_lowercase();
            if n == "host"
                || n == "content-length"
                || n == "connection"
                || n == "transfer-encoding"
                || n == "accept-encoding"
                || n.starts_with("cf-aig-")
                || n.starts_with("x-selvedge-")
                || n.starts_with("cf-access-")
                || n == "authorization"
                || n == "x-api-key"
                || n == "x-goog-api-key"
                || n == provider_auth_header(&call.provider)
                || active_auth.is_some_and(|(h, _, _)| n == h.as_str())
            {
                continue;
            }
            req_builder = req_builder.header(name, val);
        }
        if !call.req_headers.contains_key(http::header::CONTENT_TYPE) {
            req_builder = req_builder.header(http::header::CONTENT_TYPE, "application/json");
        }
        if call.provider == "anthropic" && !call.req_headers.contains_key("anthropic-version") {
            req_builder = req_builder.header("anthropic-version", "2023-06-01");
        }
        if let Some((k, v, _)) = active_auth {
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }
        for (k, v) in &resolved.extra_headers {
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }
        if !call.body_bytes.is_empty() {
            req_builder = req_builder.body(call.body_bytes.clone());
        }
        match req_builder.send().await {
            Ok(r) => {
                let st = r.status();
                let is_key_err = st == StatusCode::TOO_MANY_REQUESTS
                    || st == StatusCode::UNAUTHORIZED
                    || st == StatusCode::FORBIDDEN;
                if is_key_err && let Some((_, _, Some(ckey))) = active_auth {
                    let ttl = if st == StatusCode::TOO_MANY_REQUESTS {
                        Duration::from_secs(30)
                    } else {
                        Duration::from_secs(120)
                    };
                    state.mark_key_cooldown(ckey, ttl);
                    if key_count > 1 && attempt + 1 < total_attempts {
                        last_err_msg = format!("upstream HTTP {} (rotating key)", st.as_u16());
                        rotated_immediately = true;
                        continue;
                    }
                }
                if (st == StatusCode::TOO_MANY_REQUESTS || st.is_server_error())
                    && attempt + 1 < call.opts.max_attempts
                {
                    last_err_msg = format!("upstream HTTP {}", st.as_u16());
                    continue;
                }
                upstream_resp = Some(r);
                break;
            }
            Err(e) => {
                last_err_msg = e.to_string();
                if attempt + 1 < call.opts.max_attempts {
                    continue;
                }
            }
        }
    }

    let Some(resp) = upstream_resp else {
        let mut r =
            aig_error(StatusCode::BAD_GATEWAY, 2006, format!("Upstream AI provider failed: {last_err_msg}"));
        attach_aig_response_headers(r.headers_mut(), &log_id, "MISS", call.step);
        return r;
    };

    let status = resp.status();
    let resp_headers = resp.headers().clone();
    let is_sse = resp_headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

    // 5A. Zero-Buffer SSE Streaming Path (`StreamTap`)
    if is_sse && status.is_success() {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, std::convert::Infallible>>(32);
        let state_bg = state.clone();
        let prices = snap.prices.clone();
        let account_id = gw.account_id.clone();
        let gateway_id = gw.id.clone();
        let log_id_bg = log_id.clone();
        let provider_bg = call.provider.clone();
        let model_bg = call.model.clone();
        let route_name_bg = call.route_name.clone();
        let route_key_bg = route_key.clone();
        let tier_bg = resolved.tier;
        let req_len = call.body_bytes.len();
        let req_preview = preview_text(&call.body_bytes);
        let opts_bg = call.opts.clone();
        let step_bg = call.step;
        let gr_action = prompt_gr.action;
        let gr_cats = prompt_gr.categories;
        let translate_mode = call.translate_mode;
        let policy_spend_key_bg = policy_spend_key.clone();

        tokio::spawn(async move {
            let mut stream = resp.bytes_stream();
            let mut ttft_ms: Option<i32> = None;
            let mut usage = UsageStats { estimated: true, ..Default::default() };
            let mut resp_bytes = 0usize;
            let mut preview_buf = Vec::new();
            let mut line_carry = String::new();

            while let Some(chunk_res) = stream.next().await {
                match chunk_res {
                    Ok(chunk) => {
                        if !chunk.is_empty() && ttft_ms.is_none() {
                            ttft_ms = Some(start.elapsed().as_millis() as i32);
                        }
                        resp_bytes += chunk.len();
                        if preview_buf.len() < MAX_PREVIEW_CHARS {
                            let take = (MAX_PREVIEW_CHARS - preview_buf.len()).min(chunk.len());
                            preview_buf.extend_from_slice(&chunk[..take]);
                        }
                        // Scan SSE lines for token usage without delaying forwarding
                        line_carry.push_str(&String::from_utf8_lossy(&chunk));
                        while let Some(pos) = line_carry.find('\n') {
                            let line = line_carry[..pos].trim_end_matches('\r').to_owned();
                            line_carry.drain(..=pos);
                            scan_sse_line_for_usage(&line, &mut usage);
                        }
                        let out_chunk = match &translate_mode {
                            TranslateMode::None => chunk,
                            TranslateMode::AnthropicToOpenAi(mdl) => {
                                translate_anthropic_sse_chunk(&chunk, mdl)
                            }
                            TranslateMode::GeminiToOpenAi(mdl) => translate_gemini_sse_chunk(&chunk, mdl),
                            TranslateMode::OpenAiToAnthropic(_) => translate_openai_sse_to_anthropic(&chunk),
                            TranslateMode::GeminiToAnthropic(_) => translate_gemini_sse_to_anthropic(&chunk),
                            TranslateMode::ChatToResponses(_)
                            | TranslateMode::AnthropicToResponses(_)
                            | TranslateMode::GeminiToResponses(_) => chunk,
                        };
                        if !out_chunk.is_empty() && tx.send(Ok(Frame::data(out_chunk))).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "AI Gateway SSE upstream stream error");
                        break;
                    }
                }
            }
            if usage.estimated && usage.input_tokens == 0 && usage.output_tokens == 0 {
                usage.input_tokens = req_len.div_ceil(4) as i32;
                usage.output_tokens = resp_bytes.div_ceil(4) as i32;
            }
            let cost_micros = compute_cost_micros(
                &prices,
                &account_id,
                &provider_bg,
                model_bg.as_deref().unwrap_or(""),
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_write_tokens,
            );
            state_bg.record_usage_and_log(
                AiGatewayLogInput {
                    id: log_id_bg,
                    account_id,
                    gateway_id,
                    trace_id: opts_bg.trace_id,
                    provider: provider_bg,
                    model: model_bg,
                    route_name: route_name_bg,
                    credential_tier: tier_bg.to_owned(),
                    step: step_bg,
                    cached: false,
                    status: status.as_u16() as i16,
                    ttft_ms,
                    duration_ms: start.elapsed().as_millis() as i32,
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cache_read_tokens: usage.cache_read_tokens,
                    cache_write_tokens: usage.cache_write_tokens,
                    usage_estimated: usage.estimated,
                    cost_micros,
                    metadata_json: Value::Object(opts_bg.metadata),
                    cf_user_id: opts_bg.cf_user_id,
                    score: None,
                    guardrail_status: Some(gr_action.to_owned()),
                    guardrail_detail: (!gr_cats.is_empty()).then(|| json!({ "categories": gr_cats })),
                    request_preview: req_preview,
                    response_preview: preview_text(&preview_buf),
                    payload_blob_key: None,
                    occurred_at_ms,
                },
                collect_log,
                route_key_bg.as_deref(),
                policy_spend_key_bg.as_ref(),
            );
        });

        let out_stream =
            futures::stream::unfold(rx, |mut rx| async { rx.recv().await.map(|item| (item, rx)) });
        let body: Body = http_body_util::BodyExt::boxed(http_body_util::BodyExt::map_err(
            StreamBody::new(out_stream),
            |e| match e {},
        ));
        let mut builder = Response::builder().status(status);
        builder = builder.header(http::header::CONTENT_TYPE, "text/event-stream");
        builder = builder.header(http::header::CACHE_CONTROL, "no-cache");
        let mut out_resp = builder
            .body(body)
            .unwrap_or_else(|_| aig_error(StatusCode::INTERNAL_SERVER_ERROR, 2009, "SSE build error"));
        attach_aig_response_headers(out_resp.headers_mut(), &log_id, "MISS", call.step);
        return out_resp;
    }

    // 5B. Non-Streaming Path
    let ttft_ms = start.elapsed().as_millis() as i32;
    let raw_resp_bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            let mut r = aig_error(StatusCode::BAD_GATEWAY, 2006, format!("Reading AI response failed: {e}"));
            attach_aig_response_headers(r.headers_mut(), &log_id, "MISS", call.step);
            return r;
        }
    };

    let final_bytes = if status.is_success() {
        match &call.translate_mode {
            TranslateMode::None => raw_resp_bytes,
            TranslateMode::AnthropicToOpenAi(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    Bytes::from(
                        serde_json::to_vec(&translate_anthropic_to_openai(&v, mdl)).unwrap_or_default(),
                    )
                })
                .unwrap_or(raw_resp_bytes),
            TranslateMode::GeminiToOpenAi(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    Bytes::from(serde_json::to_vec(&translate_gemini_to_openai(&v, mdl)).unwrap_or_default())
                })
                .unwrap_or(raw_resp_bytes),
            TranslateMode::OpenAiToAnthropic(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    Bytes::from(
                        serde_json::to_vec(&translate_openai_to_anthropic_resp(&v, mdl)).unwrap_or_default(),
                    )
                })
                .unwrap_or(raw_resp_bytes),
            TranslateMode::GeminiToAnthropic(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    let openai = translate_gemini_to_openai(&v, mdl);
                    Bytes::from(
                        serde_json::to_vec(&translate_openai_to_anthropic_resp(&openai, mdl))
                            .unwrap_or_default(),
                    )
                })
                .unwrap_or(raw_resp_bytes),
            TranslateMode::ChatToResponses(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    Bytes::from(
                        serde_json::to_vec(&translate_chat_to_responses_resp(&v, mdl)).unwrap_or_default(),
                    )
                })
                .unwrap_or(raw_resp_bytes),
            TranslateMode::AnthropicToResponses(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    let openai = translate_anthropic_to_openai(&v, mdl);
                    Bytes::from(
                        serde_json::to_vec(&translate_chat_to_responses_resp(&openai, mdl))
                            .unwrap_or_default(),
                    )
                })
                .unwrap_or(raw_resp_bytes),
            TranslateMode::GeminiToResponses(mdl) => serde_json::from_slice::<Value>(&raw_resp_bytes)
                .map(|v| {
                    let openai = translate_gemini_to_openai(&v, mdl);
                    Bytes::from(
                        serde_json::to_vec(&translate_chat_to_responses_resp(&openai, mdl))
                            .unwrap_or_default(),
                    )
                })
                .unwrap_or(raw_resp_bytes),
        }
    } else {
        raw_resp_bytes
    };

    // Response Guardrails & DLP (strict CF error code 2017 on block)
    let resp_gr =
        evaluate_guardrails(&state, gw, "response", call.model.as_deref(), &call.opts.metadata, &final_bytes)
            .await;
    let usage = serde_json::from_slice::<Value>(&final_bytes)
        .map(|v| extract_usage_from_json(&v, call.body_bytes.len(), final_bytes.len()))
        .unwrap_or_else(|_| UsageStats {
            input_tokens: call.body_bytes.len().div_ceil(4) as i32,
            output_tokens: final_bytes.len().div_ceil(4) as i32,
            estimated: true,
            ..Default::default()
        });
    let cost_micros = if status.is_success() {
        compute_cost_micros(
            &snap.prices,
            &gw.account_id,
            &call.provider,
            call.model.as_deref().unwrap_or(""),
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
        )
    } else {
        0
    };

    if resp_gr.action == "blocked" {
        let mut r = aig_error(
            StatusCode::BAD_REQUEST,
            2017,
            format!("Response blocked by AI Gateway guardrails ({})", resp_gr.categories.join(", ")),
        );
        attach_aig_response_headers(r.headers_mut(), &log_id, "MISS", call.step);
        state.record_usage_and_log(
            AiGatewayLogInput {
                id: log_id,
                account_id: gw.account_id.clone(),
                gateway_id: gw.id.clone(),
                trace_id: call.opts.trace_id,
                provider: call.provider,
                model: call.model,
                route_name: call.route_name,
                credential_tier: resolved.tier.to_owned(),
                step: call.step,
                cached: false,
                status: 400,
                ttft_ms: Some(ttft_ms),
                duration_ms: start.elapsed().as_millis() as i32,
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_tokens,
                cache_write_tokens: usage.cache_write_tokens,
                usage_estimated: usage.estimated,
                cost_micros,
                metadata_json: Value::Object(call.opts.metadata),
                cf_user_id: call.opts.cf_user_id,
                score: None,
                guardrail_status: Some("blocked_response".into()),
                guardrail_detail: Some(json!({ "categories": resp_gr.categories })),
                request_preview: preview_text(&call.body_bytes),
                response_preview: preview_text(&final_bytes),
                payload_blob_key: None,
                occurred_at_ms,
            },
            collect_log,
            route_key.as_deref(),
            policy_spend_key.as_ref(),
        );
        return r;
    }

    let final_bytes = match resp_gr.rewritten_body {
        Some(rewritten) => Bytes::from(rewritten),
        None => final_bytes,
    };

    let ct = resp_headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();

    // Populate EdgeCache for cacheable non-streaming 200 responses
    if status == StatusCode::OK
        && let (Some(key), Some(ttl)) = (cache_key, cache_ttl)
        && final_bytes.len() <= crate::edge_cache::MAX_CACHE_OBJECT_BYTES
    {
        edge_cache.put(
            key,
            status.as_u16(),
            vec![("content-type".into(), ct.clone())],
            final_bytes.clone(),
            Duration::from_secs(ttl),
            0,
        );
    }

    let gr_status =
        if resp_gr.action != "passed" { resp_gr.action.to_owned() } else { prompt_gr.action.to_owned() };
    let mut gr_cats = prompt_gr.categories;
    gr_cats.extend(resp_gr.categories);

    state.record_usage_and_log(
        AiGatewayLogInput {
            id: log_id.clone(),
            account_id: gw.account_id.clone(),
            gateway_id: gw.id.clone(),
            trace_id: call.opts.trace_id,
            provider: call.provider,
            model: call.model,
            route_name: call.route_name,
            credential_tier: resolved.tier.to_owned(),
            step: call.step,
            cached: false,
            status: status.as_u16() as i16,
            ttft_ms: Some(ttft_ms),
            duration_ms: start.elapsed().as_millis() as i32,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            usage_estimated: usage.estimated,
            cost_micros,
            metadata_json: Value::Object(call.opts.metadata),
            cf_user_id: call.opts.cf_user_id,
            score: None,
            guardrail_status: Some(gr_status),
            guardrail_detail: (!gr_cats.is_empty()).then(|| json!({ "categories": gr_cats })),
            request_preview: preview_text(&call.body_bytes),
            response_preview: preview_text(&final_bytes),
            payload_blob_key: None,
            occurred_at_ms,
        },
        collect_log,
        route_key.as_deref(),
        policy_spend_key.as_ref(),
    );

    let mut out = proxy::full(status, final_bytes);
    if let Ok(v) = HeaderValue::from_str(&ct) {
        out.headers_mut().insert(http::header::CONTENT_TYPE, v);
    }
    attach_aig_response_headers(out.headers_mut(), &log_id, "MISS", call.step);
    out
}

fn translate_anthropic_sse_chunk(chunk: &Bytes, model: &str) -> Bytes {
    let text = String::from_utf8_lossy(chunk);
    let mut out = String::new();
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else { continue };
        let Ok(val) = serde_json::from_str::<Value>(data.trim()) else { continue };
        match val.get("type").and_then(Value::as_str) {
            Some("content_block_delta") => {
                if let Some(delta_text) = val.get("delta").and_then(|d| d.get("text")).and_then(Value::as_str)
                {
                    let ev = json!({
                        "id": "chatcmpl-anthropic",
                        "object": "chat.completion.chunk",
                        "model": model,
                        "choices": [{ "index": 0, "delta": { "content": delta_text }, "finish_reason": null }]
                    });
                    out.push_str(&format!("data: {ev}\n\n"));
                }
            }
            Some("message_stop") => {
                out.push_str("data: [DONE]\n\n");
            }
            _ => {}
        }
    }
    Bytes::from(out)
}

fn translate_gemini_sse_chunk(chunk: &Bytes, model: &str) -> Bytes {
    let text = String::from_utf8_lossy(chunk);
    let mut out = String::new();
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else { continue };
        let Ok(val) = serde_json::from_str::<Value>(data.trim()) else { continue };
        if let Some(t) = val
            .get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.get(0))
            .and_then(|p| p.get("text"))
            .and_then(Value::as_str)
        {
            let ev = json!({
                "id": "chatcmpl-gemini",
                "object": "chat.completion.chunk",
                "model": model,
                "choices": [{ "index": 0, "delta": { "content": t }, "finish_reason": null }]
            });
            out.push_str(&format!("data: {ev}\n\n"));
        }
    }
    Bytes::from(out)
}

fn translate_openai_sse_to_anthropic(chunk: &Bytes) -> Bytes {
    let text = String::from_utf8_lossy(chunk);
    let mut out = String::new();
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else { continue };
        let trimmed = data.trim();
        if trimmed == "[DONE]" {
            out.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else { continue };
        if let Some(delta_text) = val
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(Value::as_str)
            && !delta_text.is_empty()
        {
            let ev = json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": delta_text }
            });
            out.push_str(&format!("event: content_block_delta\ndata: {ev}\n\n"));
        }
    }
    Bytes::from(out)
}

fn translate_gemini_sse_to_anthropic(chunk: &Bytes) -> Bytes {
    let text = String::from_utf8_lossy(chunk);
    let mut out = String::new();
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else { continue };
        let Ok(val) = serde_json::from_str::<Value>(data.trim()) else { continue };
        if let Some(t) = val
            .get("candidates")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(|p| p.get(0))
            .and_then(|p| p.get("text"))
            .and_then(Value::as_str)
            && !t.is_empty()
        {
            let ev = json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": t }
            });
            out.push_str(&format!("event: content_block_delta\ndata: {ev}\n\n"));
        }
    }
    Bytes::from(out)
}

// ---- Endpoint 4: WebSockets (Non-Realtime Universal WS + Realtime WS Relay) ----

async fn handle_websocket(
    state: Arc<AiGatewayState>,
    account_id: &str,
    gateway_id: &str,
    sub_path: &str,
    req: Request<Incoming>,
    internal_binding: bool,
    access_ctx: Option<AiAccessContext>,
) -> Response<Body> {
    let snap = state.snapshot.read().expect("poisoned").clone();
    let Some(gw) = snap.gateways.iter().find(|g| g.account_id == account_id && g.id == gateway_id).cloned()
    else {
        return aig_error(StatusCode::NOT_FOUND, 2002, format!("AI Gateway `{gateway_id}` not found"));
    };
    let mut opts = match parse_aig_options(req.headers()) {
        Ok(o) => o,
        Err(resp) => return resp,
    };
    let req_path = req.uri().path().to_owned();
    if let Err(resp) = verify_gateway_auth(
        &snap,
        account_id,
        &gw,
        &mut opts,
        req.headers(),
        &req_path,
        access_ctx.as_ref(),
        internal_binding,
    ) {
        return resp;
    }
    let Some(ws_key) =
        req.headers().get("sec-websocket-key").and_then(|v| v.to_str().ok()).map(str::to_owned)
    else {
        return aig_error(StatusCode::BAD_REQUEST, 2001, "Missing Sec-WebSocket-Key");
    };
    let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(ws_key.as_bytes());
    let req_headers = req.headers().clone();
    let sub_path = sub_path.to_owned();
    let on_upgrade = hyper::upgrade::on(req);

    tokio::spawn(async move {
        let Ok(upgraded) = on_upgrade.await else { return };
        let io = hyper_util::rt::TokioIo::new(upgraded);
        let ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
            io,
            tokio_tungstenite::tungstenite::protocol::Role::Server,
            None,
        )
        .await;
        if sub_path.is_empty() {
            // Non-realtime Universal WebSocket: each text message is a Universal JSON payload.
            let (mut sink, mut stream) = ws.split();
            let cache = EdgeCache::new(0);
            while let Some(Ok(msg)) = stream.next().await {
                if let tokio_tungstenite::tungstenite::Message::Text(txt) = msg {
                    let event_id = serde_json::from_str::<Value>(&txt)
                        .ok()
                        .and_then(|v| v.get("eventId").and_then(Value::as_str).map(str::to_owned));
                    let resp = handle_universal(
                        state.clone(),
                        &snap,
                        &gw,
                        &cache,
                        &req_headers,
                        &opts,
                        Bytes::from(txt.as_bytes().to_vec()),
                    )
                    .await;
                    let log_id = resp
                        .headers()
                        .get("cf-aig-log-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    let cache_status = resp
                        .headers()
                        .get("cf-aig-cache-status")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("MISS")
                        .to_owned();
                    let step: i16 = resp
                        .headers()
                        .get("cf-aig-step")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    let ct = resp
                        .headers()
                        .get(http::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("application/json")
                        .to_owned();
                    let body = resp.into_body().collect().await.map(|c| c.to_bytes()).unwrap_or_default();
                    let body_json: Value = serde_json::from_slice(&body)
                        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
                    let envelope = json!({
                        "type": "universal.created",
                        "metadata": {
                            "cacheStatus": cache_status,
                            "eventId": event_id,
                            "logId": log_id,
                            "step": step,
                            "contentType": ct,
                        },
                        "response": body_json,
                    });
                    if sink
                        .send(tokio_tungstenite::tungstenite::Message::Text(envelope.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(http::header::UPGRADE, "websocket")
        .header(http::header::CONNECTION, "Upgrade")
        .header("sec-websocket-accept", accept)
        .body(Full::new(Bytes::new()).map_err(|e| match e {}).boxed())
        .unwrap_or_else(|_| aig_error(StatusCode::INTERNAL_SERVER_ERROR, 2009, "WS upgrade failed"))
}

// ---- Unit Tests ----

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dlp_guardrails_block_and_redact() {
        let mut cats = BTreeMap::new();
        cats.insert("secrets".into(), "block".into());
        cats.insert("custom_keyword".into(), "redact".into());
        let cfg = GuardrailsConfig {
            enabled: true,
            categories: cats,
            keywords: vec!["ProjectOmega".into()],
            moderation_url: None,
            worker_script: None,
            check_response: true,
        };
        let blocked = evaluate_dlp_layer("my key is sk-1234567890abcdef1234", &cfg);
        assert_eq!(blocked.action, "blocked");
        assert!(blocked.categories.contains(&"secrets".to_owned()));

        let redacted = evaluate_dlp_layer("Discuss ProjectOmega launch", &cfg);
        assert_eq!(redacted.action, "redacted");
        let rewritten = String::from_utf8(redacted.rewritten_body.unwrap()).unwrap();
        assert!(!rewritten.contains("ProjectOmega"));
        assert!(rewritten.contains("[REDACTED]"));
    }

    #[test]
    fn dynamic_route_validation_and_evaluation() {
        let graph = json!({
            "elements": [
                { "id": "n0", "type": "start" },
                { "id": "n1", "type": "conditional", "data": { "condition": "metadata.tier == \"pro\"" } },
                { "id": "n2", "type": "model", "data": { "provider": "openai", "model": "gpt-4.1" } },
                { "id": "n3", "type": "model", "data": { "provider": "deepseek", "model": "deepseek-chat" } },
                { "id": "n4", "type": "end" },
                { "source": "n0", "target": "n1" },
                { "source": "n1", "target": "n2", "sourceHandle": "true" },
                { "source": "n1", "target": "n3", "sourceHandle": "false" },
                { "source": "n2", "target": "n3", "sourceHandle": "fallback" },
                { "source": "n3", "target": "n4" }
            ]
        });
        assert!(validate_dynamic_route_graph(&graph).is_ok());

        // Cycle rejected
        let cyclic = json!({
            "elements": [
                { "id": "a", "type": "start" },
                { "id": "b", "type": "model" },
                { "source": "a", "target": "b" },
                { "source": "b", "target": "a" }
            ]
        });
        assert!(validate_dynamic_route_graph(&cyclic).is_err());

        let state = AiGatewayState::new(None, Duration::from_secs(30));
        let route = AiDynamicRoute {
            id: "r1".into(),
            account_id: "acct1".into(),
            gateway_id: "gw1".into(),
            name: "smart".into(),
            version: 1,
            graph_json: graph,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let mut pro_meta = Map::new();
        pro_meta.insert("tier".into(), Value::String("pro".into()));
        let targets = evaluate_dynamic_route(&state, &route, &pro_meta);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].provider, "openai");
        assert_eq!(targets[1].provider, "deepseek");
    }

    #[test]
    fn pricing_and_ssrf_checks() {
        let prices = vec![AiModelPrice {
            id: "p1".into(),
            account_id: None,
            provider: "openai".into(),
            model: "gpt-4o-mini".into(),
            input_per_1m_micros: 150_000,
            output_per_1m_micros: 600_000,
            cache_read_per_1m_micros: 75_000,
            cache_write_per_1m_micros: 0,
            updated_at: String::new(),
        }];
        let cost = compute_cost_micros(&prices, "acct1", "openai", "gpt-4o-mini", 1_000_000, 1_000_000, 0, 0);
        assert_eq!(cost, 750_000);
        assert!(validate_public_provider_url("http://127.0.0.1:8000/v1").is_err());
        assert!(validate_public_provider_url("http://10.0.0.5:8000/v1").is_err());
        assert!(validate_public_provider_url("https://api.openai.com/v1").is_ok());
    }

    #[test]
    fn compat_model_parsing_and_protocol_translators() {
        assert_eq!(parse_compat_model("openai/gpt-4o-mini"), Some(("openai".into(), "gpt-4o-mini".into())));
        assert_eq!(
            parse_compat_model("custom/my-vllm/Qwen/Qwen2.5-72B"),
            Some(("custom/my-vllm".into(), "Qwen/Qwen2.5-72B".into()))
        );
        assert_eq!(parse_compat_model("invalid"), None);

        let anth_req = json!({
            "model": "openai/gpt-4o-mini",
            "system": "Be concise",
            "max_tokens": 128,
            "messages": [{ "role": "user", "content": "Hello" }]
        });
        let oai_req = translate_anthropic_to_openai_req(&anth_req, "gpt-4o-mini");
        assert_eq!(oai_req["messages"][0]["role"], "system");
        assert_eq!(oai_req["messages"][1]["content"], "Hello");

        let oai_resp = json!({
            "id": "chatcmpl-1",
            "choices": [{ "message": { "role": "assistant", "content": "Hi!" } }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let anth_resp = translate_openai_to_anthropic_resp(&oai_resp, "gpt-4o-mini");
        assert_eq!(anth_resp["type"], "message");
        assert_eq!(anth_resp["content"][0]["text"], "Hi!");
        assert_eq!(anth_resp["usage"]["output_tokens"], 5);

        let resp_req = json!({
            "model": "deepseek/deepseek-chat",
            "instructions": "You are helpful",
            "input": "Ping",
            "max_output_tokens": 64
        });
        let chat_req = translate_responses_to_chat_req(&resp_req, "deepseek-chat");
        assert_eq!(chat_req["messages"][0]["role"], "system");
        assert_eq!(chat_req["messages"][1]["content"], "Ping");
        let responses_out = translate_chat_to_responses_resp(&oai_resp, "deepseek-chat");
        assert_eq!(responses_out["object"], "response");
        assert_eq!(responses_out["output_text"], "Hi!");

        // Multi-key Round-Robin + Cooldown failover
        let st = AiGatewayState::new(None, Duration::from_secs(30));
        let keys = vec!["sk-key-1".into(), "sk-key-2".into(), "sk-key-3".into()];
        let r1 = st.order_key_pool("test", "openai", "openai-chat", &keys);
        let r2 = st.order_key_pool("test", "openai", "openai-chat", &keys);
        assert_eq!(r1[0].1, "Bearer sk-key-1");
        assert_eq!(r2[0].1, "Bearer sk-key-2");
        // Cool down sk-key-3 -> next request (which would start at sk-key-3) skips it!
        let ckey3 = r1[2].2.clone().unwrap();
        st.mark_key_cooldown(&ckey3, Duration::from_secs(60));
        let r3 = st.order_key_pool("test", "openai", "openai-chat", &keys);
        assert_ne!(r3[0].1, "Bearer sk-key-3");
        assert_eq!(r3[2].1, "Bearer sk-key-3");

        // Standard SDK single-apiKey auth (Authorization: Bearer / x-api-key) + zero-leak BYOK resolution
        let tok = "slv-test-account-token";
        let gw = AiGateway {
            id: "default".into(),
            account_id: "acct-1".into(),
            auth_required: true,
            byok_only: false,
            collect_logs: true,
            log_retention_days: 7,
            cache_enabled: false,
            cache_ttl_secs: 60,
            rate_limit_rpm: 0,
            rate_limit_tpm: 0,
            rate_limit_technique: "fixed".into(),
            guardrails_json: json!({}),
            otlp_destinations: vec![],
            access_mode: "disabled".into(),
            access_app_id: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let snap = GatewayAiSnapshot {
            gateways: vec![gw.clone()],
            byok_keys: vec![GatewayByokKey {
                account_id: "acct-1".into(),
                gateway_id: "default".into(),
                provider: "openai".into(),
                alias: "default".into(),
                api_protocol: "openai-chat".into(),
                base_url: None,
                secret: "sk-real-upstream".into(),
                secrets: vec!["sk-real-upstream".into()],
                extra_headers: BTreeMap::new(),
            }],
            token_hashes: vec![
                GatewayTokenEntry {
                    token_id: "tok-1".into(),
                    token_name: "ci-bot".into(),
                    token_sha256: sha256_hex(tok.as_bytes()),
                    account_id: Some("acct-1".into()),
                    ai_gateway_ids: vec![],
                },
                GatewayTokenEntry {
                    token_id: "tok-prod".into(),
                    token_name: "prod-bot".into(),
                    token_sha256: sha256_hex(b"slv-prod-only-token"),
                    account_id: Some("acct-1".into()),
                    ai_gateway_ids: vec!["prod".into()],
                },
            ],
            ..GatewayAiSnapshot::default()
        };
        // 1) OpenAI SDK: standard Authorization: Bearer <selvedge-token>
        let mut h_oai = HeaderMap::new();
        h_oai.insert("authorization", format!("Bearer {tok}").parse().unwrap());
        let mut o_oai = parse_aig_options(&h_oai).unwrap();
        assert!(
            verify_gateway_auth(
                &snap,
                "acct-1",
                &gw,
                &mut o_oai,
                &h_oai,
                "/v1/acct-1/default/compat/chat/completions",
                None,
                false
            )
            .is_ok()
        );
        assert_eq!(o_oai.identity.token_id.as_deref(), Some("tok-1"));
        let res_oai = resolve_credentials(&st, &snap, "acct-1", &gw, "openai", &h_oai, &o_oai, true).unwrap();
        assert_eq!(res_oai.tier, "byok");
        assert_eq!(res_oai.auth_candidates[0].1, "Bearer sk-real-upstream");

        // 1b) Gateway-restricted token (`ai_gateway_ids: ["prod"]`) is rejected on `default`
        let mut h_prod = HeaderMap::new();
        h_prod.insert("authorization", "Bearer slv-prod-only-token".parse().unwrap());
        let mut o_prod = parse_aig_options(&h_prod).unwrap();
        assert!(
            verify_gateway_auth(
                &snap,
                "acct-1",
                &gw,
                &mut o_prod,
                &h_prod,
                "/v1/acct-1/default/compat/chat/completions",
                None,
                false
            )
            .is_err()
        );
        let mut gw_prod = gw.clone();
        gw_prod.id = "prod".into();
        assert!(
            verify_gateway_auth(
                &snap,
                "acct-1",
                &gw_prod,
                &mut o_prod,
                &h_prod,
                "/v1/acct-1/prod/compat/chat/completions",
                None,
                false
            )
            .is_ok()
        );

        // 2) Anthropic SDK: standard x-api-key: <selvedge-token>
        let mut h_anth = HeaderMap::new();
        h_anth.insert("x-api-key", tok.parse().unwrap());
        let mut o_anth = parse_aig_options(&h_anth).unwrap();
        assert!(
            verify_gateway_auth(
                &snap,
                "acct-1",
                &gw,
                &mut o_anth,
                &h_anth,
                "/v1/acct-1/default/compat/messages",
                None,
                false
            )
            .is_ok()
        );
        let res_anth =
            resolve_credentials(&st, &snap, "acct-1", &gw, "openai", &h_anth, &o_anth, true).unwrap();
        assert_eq!(res_anth.tier, "byok");

        // 3) Dual-header passthrough: cf-aig-authorization + real upstream Authorization
        let mut h_dual = HeaderMap::new();
        h_dual.insert("cf-aig-authorization", format!("Bearer {tok}").parse().unwrap());
        h_dual.insert("authorization", "Bearer sk-user-direct".parse().unwrap());
        let mut o_dual = parse_aig_options(&h_dual).unwrap();
        assert!(
            verify_gateway_auth(
                &snap,
                "acct-1",
                &gw,
                &mut o_dual,
                &h_dual,
                "/v1/acct-1/default/compat/chat/completions",
                None,
                false
            )
            .is_ok()
        );
        let res_dual =
            resolve_credentials(&st, &snap, "acct-1", &gw, "openai", &h_dual, &o_dual, true).unwrap();
        assert_eq!(res_dual.tier, "request");
        assert_eq!(res_dual.auth_candidates[0].1, "Bearer sk-user-direct");

        // 4) AI Gateway Policies (Beta): Deny-by-default (403), model globs, identity match, spend cap (429)
        let mut snap_pol = snap.clone();
        snap_pol.policies = vec![
            AiGatewayPolicy {
                id: "pol-deny-opus".into(),
                account_id: "acct-1".into(),
                gateway_id: "default".into(),
                name: "Block expensive opus for bots".into(),
                priority: 10,
                action: "deny".into(),
                enabled: true,
                identities: vec![AiPolicyIdentityRule { kind: "api_token".into(), value: "tok-1".into() }],
                models: vec!["anthropic/claude-opus-*".into()],
                spend_limit_micros: None,
                spend_window: "daily".into(),
                spend_scope: "per_identity".into(),
                current_spent_micros: 0,
                created_at: String::new(),
                updated_at: String::new(),
            },
            AiGatewayPolicy {
                id: "pol-allow-eng".into(),
                account_id: "acct-1".into(),
                gateway_id: "default".into(),
                name: "Allow engineering with $1/day".into(),
                priority: 20,
                action: "allow".into(),
                enabled: true,
                identities: vec![AiPolicyIdentityRule { kind: "group".into(), value: "engineering".into() }],
                models: vec!["*".into()],
                spend_limit_micros: Some(1_000_000),
                spend_window: "daily".into(),
                spend_scope: "per_identity".into(),
                current_spent_micros: 0,
                created_at: String::new(),
                updated_at: String::new(),
            },
        ];
        // tok-1 calling anthropic/claude-opus-4 -> blocked 403 by priority 10 deny rule
        let err_deny =
            evaluate_policies(&st, &snap_pol, &gw, "anthropic", Some("claude-opus-4"), &o_oai).unwrap_err();
        assert_eq!(err_deny.status(), StatusCode::FORBIDDEN);
        // tok-1 calling openai/gpt-4o-mini -> deny-by-default 403 (not in engineering group)
        let err_default =
            evaluate_policies(&st, &snap_pol, &gw, "openai", Some("gpt-4o-mini"), &o_oai).unwrap_err();
        assert_eq!(err_default.status(), StatusCode::FORBIDDEN);
        // Access user in engineering group -> allowed + returns spend key
        let mut o_eng = o_oai.clone();
        o_eng.identity = CallerIdentity {
            email: Some("alice@co.com".into()),
            groups: vec!["engineering".into()],
            ..CallerIdentity::default()
        };
        let spend_key = evaluate_policies(&st, &snap_pol, &gw, "anthropic", Some("claude-opus-4"), &o_eng)
            .unwrap()
            .unwrap();
        assert_eq!(spend_key.0, "pol-allow-eng");
        assert_eq!(spend_key.2, "email:alice@co.com");
        // Exceed spend cap -> 429 Too Many Requests
        snap_pol.policy_spend.push(AiPolicySpendEntry {
            policy_id: "pol-allow-eng".into(),
            bucket: spend_key.1.clone(),
            identity_key: "email:alice@co.com".into(),
            spent_micros: 1_000_000,
        });
        let err_cap =
            evaluate_policies(&st, &snap_pol, &gw, "openai", Some("gpt-4o-mini"), &o_eng).unwrap_err();
        assert_eq!(err_cap.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}
