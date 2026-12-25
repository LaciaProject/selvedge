//! Selvedge AI Gateway persistence (RFC 0014):
//! - Gateways, BYOK encrypted keys, Platform Wholesale shared providers.
//! - Micro-dollar account Credits & immutable ledger with batched settlement.
//! - Global & per-account model pricing table.
//! - Dynamic Routing declarative DAGs.
//! - Daily range-partitioned `ai_gateway_logs` (UNNEST bulk insert, UUIDv7 pruning, O(1) DROP TABLE).
//! - Hourly aggregated analytics (`ai_analytics_hourly`) & Datasets (`ai_datasets`).
//! - Compact Gateway runtime snapshot synced via `/internal/v1/ai-gateway/snapshot`.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use chrono::Utc;
use selvedge_core::{HexId, new_uuid_v7, uuid_v7_timestamp_ms};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::repo::rfc3339;
use crate::{Db, SecretBox};

fn system_time_from_ms(ms: i64) -> SystemTime {
    if ms <= 0 { UNIX_EPOCH } else { UNIX_EPOCH + Duration::from_millis(ms as u64) }
}

fn system_time_to_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn clamp_occurred_at(ms: i64) -> SystemTime {
    let now_ms = system_time_to_ms(SystemTime::now());
    let min_ms = now_ms.saturating_sub(24 * 3600 * 1000);
    let max_ms = now_ms.saturating_add(3600 * 1000);
    system_time_from_ms(ms.clamp(min_ms, max_ms))
}

// ---- Data Models ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiGateway {
    pub id: String,
    pub account_id: String,
    pub auth_required: bool,
    pub byok_only: bool,
    pub collect_logs: bool,
    pub log_retention_days: i32,
    pub cache_enabled: bool,
    pub cache_ttl_secs: i32,
    pub rate_limit_rpm: i32,
    pub rate_limit_tpm: i32,
    pub rate_limit_technique: String,
    pub guardrails_json: Value,
    pub otlp_destinations: Vec<String>,
    /// Selvedge Access integration mode: `"disabled"` | `"optional"` (hybrid) | `"required"`.
    #[serde(default = "default_access_mode")]
    pub access_mode: String,
    /// Optional bound Selvedge Access application ID for this gateway.
    #[serde(default)]
    pub access_app_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn default_access_mode() -> String {
    "disabled".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiGatewayInput {
    pub id: String,
    pub auth_required: bool,
    pub byok_only: bool,
    pub collect_logs: bool,
    pub log_retention_days: i32,
    pub cache_enabled: bool,
    pub cache_ttl_secs: i32,
    pub rate_limit_rpm: i32,
    pub rate_limit_tpm: i32,
    pub rate_limit_technique: String,
    pub guardrails_json: Value,
    pub otlp_destinations: Vec<String>,
    #[serde(default = "default_access_mode")]
    pub access_mode: String,
    #[serde(default)]
    pub access_app_id: Option<String>,
}

/// One identity matcher inside an AI Gateway Policy rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiPolicyIdentityRule {
    /// `"everyone"` | `"email"` | `"email_domain"` | `"group"` | `"api_token"` | `"service_token"` | `"metadata"`
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiGatewayPolicy {
    pub id: String,
    pub account_id: String,
    pub gateway_id: String,
    pub name: String,
    pub priority: i32,
    /// `"allow"` | `"deny"`
    pub action: String,
    pub enabled: bool,
    pub identities: Vec<AiPolicyIdentityRule>,
    pub models: Vec<String>,
    pub spend_limit_micros: Option<i64>,
    /// `"hourly"` | `"daily"` | `"weekly"` | `"monthly"`
    pub spend_window: String,
    /// `"per_identity"` | `"shared"`
    pub spend_scope: String,
    /// Aggregated spend in the active window (populated by control-plane list).
    #[serde(default)]
    pub current_spent_micros: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiGatewayPolicyInput {
    pub name: String,
    #[serde(default = "default_policy_priority")]
    pub priority: i32,
    #[serde(default = "default_policy_action")]
    pub action: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub identities: Vec<AiPolicyIdentityRule>,
    #[serde(default = "default_policy_models")]
    pub models: Vec<String>,
    #[serde(default)]
    pub spend_limit_micros: Option<i64>,
    #[serde(default = "default_spend_window")]
    pub spend_window: String,
    #[serde(default = "default_spend_scope")]
    pub spend_scope: String,
}

fn default_policy_priority() -> i32 {
    100
}
fn default_policy_action() -> String {
    "allow".into()
}
fn default_policy_models() -> Vec<String> {
    vec!["*".into()]
}
fn default_spend_window() -> String {
    "daily".into()
}
fn default_spend_scope() -> String {
    "per_identity".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiPolicySpendEntry {
    pub policy_id: String,
    pub bucket: String,
    pub identity_key: String,
    pub spent_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredApiKey {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub secret: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiKeySlotInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeySlotSummary {
    pub id: String,
    pub label: String,
    pub masked: String,
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 8 {
        return "••••••••".into();
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{suffix}")
}

fn pool_aad(base_aad: &str) -> String {
    format!("{base_aad}:pool")
}

fn open_stored_pool(
    secrets: &SecretBox,
    pool_enc: Option<&[u8]>,
    legacy_enc: Option<&[u8]>,
    base_aad: &str,
) -> Vec<StoredApiKey> {
    if let Some(ct) = pool_enc
        && let Ok(plain) = secrets.open(ct, &pool_aad(base_aad))
        && let Ok(list) = serde_json::from_slice::<Vec<StoredApiKey>>(&plain)
    {
        return list;
    }
    if let Some(ct) = legacy_enc
        && let Ok(plain) = secrets.open(ct, base_aad)
    {
        let s = String::from_utf8_lossy(&plain).into_owned();
        if !s.trim().is_empty() {
            return vec![StoredApiKey {
                id: "primary".into(),
                label: "Primary".into(),
                secret: s,
                enabled: true,
            }];
        }
    }
    Vec::new()
}

fn summarize_pool(pool: &[StoredApiKey]) -> Vec<ApiKeySlotSummary> {
    pool.iter()
        .map(|k| ApiKeySlotSummary {
            id: k.id.clone(),
            label: k.label.clone(),
            masked: mask_secret(&k.secret),
            enabled: k.enabled,
        })
        .collect()
}

fn resolve_pool_update(
    existing: Vec<StoredApiKey>,
    api_keys: Option<&[ApiKeySlotInput]>,
    single_secret: Option<&str>,
) -> Vec<StoredApiKey> {
    if let Some(inputs) = api_keys {
        let mut out = Vec::with_capacity(inputs.len());
        for (idx, item) in inputs.iter().enumerate() {
            let new_sec = item.secret.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let prev = item.id.as_deref().and_then(|id| existing.iter().find(|e| e.id == id));
            let resolved_sec = match (new_sec, prev) {
                (Some(s), _) => s.to_owned(),
                (None, Some(e)) => e.secret.clone(),
                (None, None) => continue,
            };
            let id = item
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| HexId::random().to_string());
            let label = item.label.trim();
            let label = if label.is_empty() { format!("Key #{}", idx + 1) } else { label.to_owned() };
            out.push(StoredApiKey { id, label, secret: resolved_sec, enabled: item.enabled });
        }
        return out;
    }
    match single_secret {
        Some(s) if s.trim().is_empty() => Vec::new(),
        Some(s) => {
            let mut pool = existing;
            if let Some(first) = pool.first_mut() {
                first.secret = s.trim().to_owned();
                first.enabled = true;
            } else {
                pool.push(StoredApiKey {
                    id: "primary".into(),
                    label: "Primary".into(),
                    secret: s.trim().to_owned(),
                    enabled: true,
                });
            }
            pool
        }
        None => existing,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderKey {
    pub id: String,
    pub account_id: String,
    pub gateway_id: String,
    pub provider: String,
    pub alias: String,
    pub display_name: Option<String>,
    pub api_protocol: String,
    pub models: Vec<String>,
    pub api_keys: Vec<ApiKeySlotSummary>,
    pub key_count: usize,
    pub base_url: Option<String>,
    pub extra_headers: BTreeMap<String, String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct AiProviderKeyInput {
    pub provider: String,
    pub alias: String,
    pub display_name: Option<String>,
    pub api_protocol: String,
    pub models: Vec<String>,
    pub base_url: Option<String>,
    /// `None` on update keeps existing secret when a key already exists.
    pub secret: Option<String>,
    /// Optional multi-key pool update (overrides single `secret` when `Some`).
    pub api_keys: Option<Vec<ApiKeySlotInput>>,
    pub extra_headers: BTreeMap<String, String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiPlatformProvider {
    pub id: String,
    pub provider: String,
    pub display_name: String,
    pub api_protocol: String,
    pub models: Vec<String>,
    pub api_keys: Vec<ApiKeySlotSummary>,
    pub key_count: usize,
    pub base_url: String,
    pub allow_private_network: bool,
    pub has_secret: bool,
    pub extra_headers: BTreeMap<String, String>,
    pub default_allowed: bool,
    pub allowed_accounts: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct AiPlatformProviderInput {
    pub provider: String,
    pub display_name: String,
    pub api_protocol: String,
    pub models: Vec<String>,
    pub base_url: String,
    pub allow_private_network: bool,
    /// `None` keeps existing secret on update; `Some("")` clears secret (for keyless internal vLLM).
    pub secret: Option<String>,
    /// Optional multi-key pool update (overrides single `secret` when `Some`).
    pub api_keys: Option<Vec<ApiKeySlotInput>>,
    pub extra_headers: BTreeMap<String, String>,
    pub default_allowed: bool,
    pub allowed_accounts: Vec<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAccountCredits {
    pub account_id: String,
    pub billing_mode: String,
    pub balance_micros: i64,
    pub monthly_limit_micros: i64,
    pub month_spent_micros: i64,
    pub month_bucket: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiCreditLedgerEntry {
    pub id: String,
    pub account_id: String,
    pub entry_type: String,
    pub delta_micros: i64,
    pub balance_after: i64,
    pub reference_id: Option<String>,
    pub note: Option<String>,
    pub created_by: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiCreditSettlementDelta {
    pub account_id: String,
    pub cost_micros: i64,
    pub requests: i64,
    pub reference_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiModelPrice {
    pub id: String,
    pub account_id: Option<String>,
    pub provider: String,
    pub model: String,
    pub input_per_1m_micros: i64,
    pub output_per_1m_micros: i64,
    pub cache_read_per_1m_micros: i64,
    pub cache_write_per_1m_micros: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiModelPriceInput {
    #[serde(default)]
    pub account_id: Option<String>,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub input_per_1m_micros: i64,
    #[serde(default)]
    pub output_per_1m_micros: i64,
    #[serde(default)]
    pub cache_read_per_1m_micros: i64,
    #[serde(default)]
    pub cache_write_per_1m_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiDynamicRoute {
    pub id: String,
    pub account_id: String,
    pub gateway_id: String,
    pub name: String,
    pub version: i32,
    pub graph_json: Value,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiGatewayLogInput {
    pub id: String,
    pub account_id: String,
    pub gateway_id: String,
    pub trace_id: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub route_name: Option<String>,
    pub credential_tier: String,
    pub step: i16,
    pub cached: bool,
    pub status: i16,
    pub ttft_ms: Option<i32>,
    pub duration_ms: i32,
    pub input_tokens: i32,
    pub output_tokens: i32,
    pub cache_read_tokens: i32,
    pub cache_write_tokens: i32,
    pub usage_estimated: bool,
    pub cost_micros: i64,
    pub metadata_json: Value,
    pub cf_user_id: Option<String>,
    pub score: Option<i16>,
    pub guardrail_status: Option<String>,
    pub guardrail_detail: Option<Value>,
    pub request_preview: Option<String>,
    pub response_preview: Option<String>,
    pub payload_blob_key: Option<String>,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiGatewayLog {
    pub id: String,
    pub account_id: String,
    pub gateway_id: String,
    pub trace_id: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub route_name: Option<String>,
    pub credential_tier: String,
    pub step: i16,
    pub cached: bool,
    pub status: i16,
    pub ttft_ms: Option<i32>,
    pub duration_ms: i32,
    pub input_tokens: i32,
    pub output_tokens: i32,
    pub cache_read_tokens: i32,
    pub cache_write_tokens: i32,
    pub usage_estimated: bool,
    pub cost_micros: i64,
    pub metadata_json: Value,
    pub cf_user_id: Option<String>,
    pub score: Option<i16>,
    pub guardrail_status: Option<String>,
    pub guardrail_detail: Option<Value>,
    pub request_preview: Option<String>,
    pub response_preview: Option<String>,
    pub payload_blob_key: Option<String>,
    pub occurred_at: String,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiLogFilter {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub credential_tier: Option<String>,
    pub cf_user_id: Option<String>,
    pub guardrail_status: Option<String>,
    pub search: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiAnalyticsDelta {
    pub account_id: String,
    pub gateway_id: String,
    pub hour_bucket: i64,
    pub provider: String,
    pub model: String,
    pub credential_tier: String,
    pub requests: i64,
    pub errors: i64,
    pub cached_requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_micros: i64,
    pub ttft_ms_sum: i64,
    pub duration_ms_sum: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAnalyticsSeriesPoint {
    pub hour_bucket: i64,
    pub requests: i64,
    pub errors: i64,
    pub cached_requests: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_micros: i64,
    pub avg_ttft_ms: f64,
    pub avg_duration_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAnalyticsBreakdown {
    pub key: String,
    pub requests: i64,
    pub errors: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAnalyticsReport {
    pub hours: i64,
    pub total_requests: i64,
    pub total_errors: i64,
    pub cached_requests: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cost_micros: i64,
    pub avg_ttft_ms: f64,
    pub avg_duration_ms: f64,
    pub series: Vec<AiAnalyticsSeriesPoint>,
    pub by_model: Vec<AiAnalyticsBreakdown>,
    pub by_provider: Vec<AiAnalyticsBreakdown>,
    pub by_tier: Vec<AiAnalyticsBreakdown>,
    pub by_user: Vec<AiAnalyticsBreakdown>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiWholesaleUsageByModel {
    pub provider: String,
    pub model: String,
    pub requests: i64,
    pub errors: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiDataset {
    pub id: String,
    pub account_id: String,
    pub gateway_id: String,
    pub name: String,
    pub filter_json: Value,
    pub created_at: String,
}

// ---- Gateway Hot-Path Snapshot (synced via /internal/v1/ai-gateway/snapshot) ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayByokKey {
    pub account_id: String,
    pub gateway_id: String,
    pub provider: String,
    pub alias: String,
    pub api_protocol: String,
    pub base_url: Option<String>,
    pub secret: String,
    #[serde(default)]
    pub secrets: Vec<String>,
    pub extra_headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayPlatformProvider {
    pub provider: String,
    pub display_name: String,
    pub api_protocol: String,
    pub base_url: String,
    pub allow_private_network: bool,
    pub secret: Option<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    pub extra_headers: BTreeMap<String, String>,
    pub default_allowed: bool,
    pub allowed_accounts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayTokenEntry {
    #[serde(default)]
    pub token_id: String,
    #[serde(default)]
    pub token_name: String,
    pub token_sha256: String,
    pub account_id: Option<String>,
    /// Empty means all gateways in the account; non-empty restricts inference to listed gateway IDs.
    #[serde(default)]
    pub ai_gateway_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GatewayAiSnapshot {
    pub gateways: Vec<AiGateway>,
    pub byok_keys: Vec<GatewayByokKey>,
    pub platform_providers: Vec<GatewayPlatformProvider>,
    pub credits: Vec<AiAccountCredits>,
    pub prices: Vec<AiModelPrice>,
    pub routes: Vec<AiDynamicRoute>,
    /// Enabled AI Gateway Policies sorted by `(priority ASC, created_at ASC)`.
    #[serde(default)]
    pub policies: Vec<AiGatewayPolicy>,
    /// Active-window spend totals for policies with `spend_limit_micros`.
    #[serde(default)]
    pub policy_spend: Vec<AiPolicySpendEntry>,
    /// Valid API token hashes authorized for AI Gateway inference (`account_id = None` for admin)
    /// so data-plane requests authenticate in-memory with zero DB round-trips.
    pub token_hashes: Vec<GatewayTokenEntry>,
}

// ---- Row Decoders ----

fn byok_aad(account_id: &str, gateway_id: &str, provider: &str, alias: &str) -> String {
    format!("aig-byok:{account_id}:{gateway_id}:{provider}:{alias}")
}

fn platform_aad(provider: &str) -> String {
    format!("aig-platform:{provider}")
}

fn row_to_gateway(r: &tokio_postgres::Row) -> AiGateway {
    let created: SystemTime = r.get(13);
    let updated: SystemTime = r.get(14);
    let otlp: Vec<String> = serde_json::from_value(r.get(12)).unwrap_or_default();
    AiGateway {
        id: r.get(0),
        account_id: r.get(1),
        auth_required: r.get(2),
        byok_only: r.get(3),
        collect_logs: r.get(4),
        log_retention_days: r.get(5),
        cache_enabled: r.get(6),
        cache_ttl_secs: r.get(7),
        rate_limit_rpm: r.get(8),
        rate_limit_tpm: r.get(9),
        rate_limit_technique: r.get(10),
        guardrails_json: r.get(11),
        otlp_destinations: otlp,
        access_mode: r.get(15),
        access_app_id: r.get(16),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    }
}

fn row_to_policy(r: &tokio_postgres::Row, current_spent_micros: i64) -> AiGatewayPolicy {
    let created: SystemTime = r.get(12);
    let updated: SystemTime = r.get(13);
    AiGatewayPolicy {
        id: r.get(0),
        account_id: r.get(1),
        gateway_id: r.get(2),
        name: r.get(3),
        priority: r.get(4),
        action: r.get(5),
        enabled: r.get(6),
        identities: serde_json::from_value(r.get(7)).unwrap_or_default(),
        models: serde_json::from_value(r.get(8)).unwrap_or_default(),
        spend_limit_micros: r.get(9),
        spend_window: r.get(10),
        spend_scope: r.get(11),
        current_spent_micros,
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    }
}

pub fn policy_spend_bucket(window: &str) -> String {
    let now = chrono::Utc::now();
    match window {
        "hourly" => now.format("%Y-%m-%dT%H").to_string(),
        "weekly" => now.format("%G-W%V").to_string(),
        "monthly" => now.format("%Y-%m").to_string(),
        _ => now.format("%Y-%m-%d").to_string(),
    }
}

fn row_to_provider_key(r: &tokio_postgres::Row, secrets: &SecretBox) -> AiProviderKey {
    let created: SystemTime = r.get(8);
    let updated: SystemTime = r.get(9);
    let account_id: String = r.get(1);
    let gateway_id: String = r.get(2);
    let provider: String = r.get(3);
    let alias: String = r.get(4);
    let extra_headers: BTreeMap<String, String> = serde_json::from_value(r.get(6)).unwrap_or_default();
    let models: Vec<String> = serde_json::from_value(r.get(12)).unwrap_or_default();
    let secret_enc: Vec<u8> = r.get(13);
    let pool_enc: Option<Vec<u8>> = r.get(14);
    let aad = byok_aad(&account_id, &gateway_id, &provider, &alias);
    let pool = open_stored_pool(secrets, pool_enc.as_deref(), Some(&secret_enc), &aad);
    let api_keys = summarize_pool(&pool);
    let key_count = api_keys.iter().filter(|k| k.enabled).count();
    AiProviderKey {
        id: r.get(0),
        account_id,
        gateway_id,
        provider,
        alias,
        base_url: r.get(5),
        extra_headers,
        enabled: r.get(7),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
        display_name: r.get(10),
        api_protocol: r.get(11),
        models,
        api_keys,
        key_count,
    }
}

fn row_to_platform_provider(r: &tokio_postgres::Row, secrets: &SecretBox) -> AiPlatformProvider {
    let provider: String = r.get(1);
    let secret_enc: Option<Vec<u8>> = r.get(5);
    let pool_enc: Option<Vec<u8>> = r.get(14);
    let extra_headers: BTreeMap<String, String> = serde_json::from_value(r.get(6)).unwrap_or_default();
    let allowed_accounts: Vec<String> = serde_json::from_value(r.get(8)).unwrap_or_default();
    let created: SystemTime = r.get(10);
    let updated: SystemTime = r.get(11);
    let models: Vec<String> = serde_json::from_value(r.get(13)).unwrap_or_default();
    let aad = platform_aad(&provider);
    let pool = open_stored_pool(secrets, pool_enc.as_deref(), secret_enc.as_deref(), &aad);
    let api_keys = summarize_pool(&pool);
    let key_count = api_keys.iter().filter(|k| k.enabled).count();
    AiPlatformProvider {
        id: r.get(0),
        provider,
        display_name: r.get(2),
        base_url: r.get(3),
        allow_private_network: r.get(4),
        has_secret: secret_enc.is_some() || key_count > 0,
        extra_headers,
        default_allowed: r.get(7),
        allowed_accounts,
        enabled: r.get(9),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
        api_protocol: r.get(12),
        models,
        api_keys,
        key_count,
    }
}

fn row_to_credits(r: &tokio_postgres::Row) -> AiAccountCredits {
    let updated: SystemTime = r.get(6);
    AiAccountCredits {
        account_id: r.get(0),
        billing_mode: r.get(1),
        balance_micros: r.get(2),
        monthly_limit_micros: r.get(3),
        month_spent_micros: r.get(4),
        month_bucket: r.get(5),
        updated_at: rfc3339(updated),
    }
}

fn row_to_ledger(r: &tokio_postgres::Row) -> AiCreditLedgerEntry {
    let created: SystemTime = r.get(8);
    AiCreditLedgerEntry {
        id: r.get(0),
        account_id: r.get(1),
        entry_type: r.get(2),
        delta_micros: r.get(3),
        balance_after: r.get(4),
        reference_id: r.get(5),
        note: r.get(6),
        created_by: r.get(7),
        created_at: rfc3339(created),
    }
}

fn row_to_price(r: &tokio_postgres::Row) -> AiModelPrice {
    let updated: SystemTime = r.get(8);
    AiModelPrice {
        id: r.get(0),
        account_id: r.get(1),
        provider: r.get(2),
        model: r.get(3),
        input_per_1m_micros: r.get(4),
        output_per_1m_micros: r.get(5),
        cache_read_per_1m_micros: r.get(6),
        cache_write_per_1m_micros: r.get(7),
        updated_at: rfc3339(updated),
    }
}

fn row_to_route(r: &tokio_postgres::Row) -> AiDynamicRoute {
    let created: SystemTime = r.get(7);
    let updated: SystemTime = r.get(8);
    AiDynamicRoute {
        id: r.get(0),
        account_id: r.get(1),
        gateway_id: r.get(2),
        name: r.get(3),
        version: r.get(4),
        graph_json: r.get(5),
        enabled: r.get(6),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    }
}

fn row_to_ai_log(r: &tokio_postgres::Row) -> AiGatewayLog {
    let occurred: SystemTime = r.get(27);
    AiGatewayLog {
        id: r.get(0),
        account_id: r.get(1),
        gateway_id: r.get(2),
        trace_id: r.get(3),
        provider: r.get(4),
        model: r.get(5),
        route_name: r.get(6),
        credential_tier: r.get(7),
        step: r.get(8),
        cached: r.get(9),
        status: r.get(10),
        ttft_ms: r.get(11),
        duration_ms: r.get(12),
        input_tokens: r.get(13),
        output_tokens: r.get(14),
        cache_read_tokens: r.get(15),
        cache_write_tokens: r.get(16),
        usage_estimated: r.get(17),
        cost_micros: r.get(18),
        metadata_json: r.get(19),
        cf_user_id: r.get(20),
        score: r.get(21),
        guardrail_status: r.get(22),
        guardrail_detail: r.get(23),
        request_preview: r.get(24),
        response_preview: r.get(25),
        payload_blob_key: r.get(26),
        occurred_at: rfc3339(occurred),
        occurred_at_ms: system_time_to_ms(occurred),
    }
}

impl Db {
    // ---- Partition Maintenance ----

    pub async fn maintain_ai_gateway_partitions(&self, retention_days: i32) -> Result<i32> {
        let retention = retention_days.clamp(1, 365);
        let c = self.client().await?;
        c.execute("SELECT selvedge_ensure_daily_partitions('ai_gateway_logs', 1, 7)", &[]).await?;
        let dropped: i32 = c
            .query_one("SELECT selvedge_drop_expired_daily_partitions('ai_gateway_logs', $1)", &[&retention])
            .await?
            .get(0);
        Ok(dropped)
    }

    // ---- Gateways ----

    pub async fn list_ai_gateways(&self, account_id: &str) -> Result<Vec<AiGateway>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, auth_required, byok_only, collect_logs, log_retention_days,
                        cache_enabled, cache_ttl_secs, rate_limit_rpm, rate_limit_tpm,
                        rate_limit_technique, guardrails_json, otlp_destinations, created_at, updated_at,
                        access_mode, access_app_id
                 FROM ai_gateways WHERE account_id = $1 ORDER BY created_at DESC",
                &[&account_id],
            )
            .await?;
        Ok(rows.iter().map(row_to_gateway).collect())
    }

    pub async fn get_ai_gateway(&self, account_id: &str, id: &str) -> Result<Option<AiGateway>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT id, account_id, auth_required, byok_only, collect_logs, log_retention_days,
                        cache_enabled, cache_ttl_secs, rate_limit_rpm, rate_limit_tpm,
                        rate_limit_technique, guardrails_json, otlp_destinations, created_at, updated_at,
                        access_mode, access_app_id
                 FROM ai_gateways WHERE account_id = $1 AND id = $2",
                &[&account_id, &id],
            )
            .await?;
        Ok(row.as_ref().map(row_to_gateway))
    }

    pub async fn create_ai_gateway(&self, account_id: &str, input: &AiGatewayInput) -> Result<AiGateway> {
        let c = self.client().await?;
        let otlp = serde_json::to_value(&input.otlp_destinations)?;
        let row = c
            .query_one(
                "INSERT INTO ai_gateways (
                    id, account_id, auth_required, byok_only, collect_logs, log_retention_days,
                    cache_enabled, cache_ttl_secs, rate_limit_rpm, rate_limit_tpm,
                    rate_limit_technique, guardrails_json, otlp_destinations, access_mode, access_app_id
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
                 RETURNING id, account_id, auth_required, byok_only, collect_logs, log_retention_days,
                           cache_enabled, cache_ttl_secs, rate_limit_rpm, rate_limit_tpm,
                           rate_limit_technique, guardrails_json, otlp_destinations, created_at, updated_at,
                           access_mode, access_app_id",
                &[
                    &input.id,
                    &account_id,
                    &input.auth_required,
                    &input.byok_only,
                    &input.collect_logs,
                    &input.log_retention_days,
                    &input.cache_enabled,
                    &input.cache_ttl_secs,
                    &input.rate_limit_rpm,
                    &input.rate_limit_tpm,
                    &input.rate_limit_technique,
                    &input.guardrails_json,
                    &otlp,
                    &input.access_mode,
                    &input.access_app_id,
                ],
            )
            .await?;
        Ok(row_to_gateway(&row))
    }

    pub async fn update_ai_gateway(
        &self,
        account_id: &str,
        id: &str,
        input: &AiGatewayInput,
    ) -> Result<Option<AiGateway>> {
        let c = self.client().await?;
        let otlp = serde_json::to_value(&input.otlp_destinations)?;
        let row = c
            .query_opt(
                "UPDATE ai_gateways SET
                    auth_required = $3, byok_only = $4, collect_logs = $5, log_retention_days = $6,
                    cache_enabled = $7, cache_ttl_secs = $8, rate_limit_rpm = $9, rate_limit_tpm = $10,
                    rate_limit_technique = $11, guardrails_json = $12, otlp_destinations = $13,
                    access_mode = $14, access_app_id = $15, updated_at = now()
                 WHERE account_id = $1 AND id = $2
                 RETURNING id, account_id, auth_required, byok_only, collect_logs, log_retention_days,
                           cache_enabled, cache_ttl_secs, rate_limit_rpm, rate_limit_tpm,
                           rate_limit_technique, guardrails_json, otlp_destinations, created_at, updated_at,
                           access_mode, access_app_id",
                &[
                    &account_id,
                    &id,
                    &input.auth_required,
                    &input.byok_only,
                    &input.collect_logs,
                    &input.log_retention_days,
                    &input.cache_enabled,
                    &input.cache_ttl_secs,
                    &input.rate_limit_rpm,
                    &input.rate_limit_tpm,
                    &input.rate_limit_technique,
                    &input.guardrails_json,
                    &otlp,
                    &input.access_mode,
                    &input.access_app_id,
                ],
            )
            .await?;
        Ok(row.as_ref().map(row_to_gateway))
    }

    // ---- AI Gateway Policies (Beta) ----

    pub async fn list_ai_gateway_policies(
        &self,
        account_id: &str,
        gateway_id: &str,
    ) -> Result<Vec<AiGatewayPolicy>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, gateway_id, name, priority, action, enabled,
                        identities_json, models_json, spend_limit_micros, spend_window, spend_scope,
                        created_at, updated_at
                 FROM ai_gateway_policies
                 WHERE account_id = $1 AND gateway_id = $2
                 ORDER BY priority ASC, created_at ASC",
                &[&account_id, &gateway_id],
            )
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let pid: String = r.get(0);
            let win: String = r.get(10);
            let bucket = policy_spend_bucket(&win);
            let spent: i64 = c
                .query_one(
                    "SELECT COALESCE(SUM(spent_micros), 0)::bigint FROM ai_policy_spend
                     WHERE policy_id = $1 AND bucket = $2",
                    &[&pid, &bucket],
                )
                .await?
                .get(0);
            out.push(row_to_policy(r, spent));
        }
        Ok(out)
    }

    pub async fn create_ai_gateway_policy(
        &self,
        account_id: &str,
        gateway_id: &str,
        input: &AiGatewayPolicyInput,
    ) -> Result<AiGatewayPolicy> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let ids_json = serde_json::to_value(&input.identities)?;
        let models_json = serde_json::to_value(&input.models)?;
        let row = c
            .query_one(
                "INSERT INTO ai_gateway_policies (
                    id, account_id, gateway_id, name, priority, action, enabled,
                    identities_json, models_json, spend_limit_micros, spend_window, spend_scope
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
                 RETURNING id, account_id, gateway_id, name, priority, action, enabled,
                           identities_json, models_json, spend_limit_micros, spend_window, spend_scope,
                           created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &gateway_id,
                    &input.name,
                    &input.priority,
                    &input.action,
                    &input.enabled,
                    &ids_json,
                    &models_json,
                    &input.spend_limit_micros,
                    &input.spend_window,
                    &input.spend_scope,
                ],
            )
            .await?;
        Ok(row_to_policy(&row, 0))
    }

    pub async fn update_ai_gateway_policy(
        &self,
        account_id: &str,
        gateway_id: &str,
        policy_id: &str,
        input: &AiGatewayPolicyInput,
    ) -> Result<Option<AiGatewayPolicy>> {
        let c = self.client().await?;
        let ids_json = serde_json::to_value(&input.identities)?;
        let models_json = serde_json::to_value(&input.models)?;
        let row = c
            .query_opt(
                "UPDATE ai_gateway_policies SET
                    name = $4, priority = $5, action = $6, enabled = $7,
                    identities_json = $8, models_json = $9, spend_limit_micros = $10,
                    spend_window = $11, spend_scope = $12, updated_at = now()
                 WHERE account_id = $1 AND gateway_id = $2 AND id = $3
                 RETURNING id, account_id, gateway_id, name, priority, action, enabled,
                           identities_json, models_json, spend_limit_micros, spend_window, spend_scope,
                           created_at, updated_at",
                &[
                    &account_id,
                    &gateway_id,
                    &policy_id,
                    &input.name,
                    &input.priority,
                    &input.action,
                    &input.enabled,
                    &ids_json,
                    &models_json,
                    &input.spend_limit_micros,
                    &input.spend_window,
                    &input.spend_scope,
                ],
            )
            .await?;
        Ok(row.as_ref().map(|r| row_to_policy(r, 0)))
    }

    pub async fn delete_ai_gateway_policy(
        &self,
        account_id: &str,
        gateway_id: &str,
        policy_id: &str,
    ) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM ai_gateway_policies WHERE account_id = $1 AND gateway_id = $2 AND id = $3",
                &[&account_id, &gateway_id, &policy_id],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn flush_ai_policy_spend(&self, entries: &[AiPolicySpendEntry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut c = self.client().await?;
        let tx = c.transaction().await?;
        for e in entries {
            if e.spent_micros <= 0 {
                continue;
            }
            let _ = tx
                .execute(
                    "INSERT INTO ai_policy_spend (policy_id, bucket, identity_key, spent_micros, updated_at)
                     SELECT $1, $2, $3, $4, now()
                     WHERE EXISTS (SELECT 1 FROM ai_gateway_policies WHERE id = $1)
                     ON CONFLICT (policy_id, bucket, identity_key) DO UPDATE SET
                         spent_micros = ai_policy_spend.spent_micros + EXCLUDED.spent_micros,
                         updated_at = now()",
                    &[&e.policy_id, &e.bucket, &e.identity_key, &e.spent_micros],
                )
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_ai_gateway(&self, account_id: &str, id: &str) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute("DELETE FROM ai_gateways WHERE account_id = $1 AND id = $2", &[&account_id, &id])
            .await?;
        Ok(n > 0)
    }

    // ---- BYOK Provider Keys ----

    pub async fn list_ai_provider_keys(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        gateway_id: &str,
    ) -> Result<Vec<AiProviderKey>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, gateway_id, provider, alias, base_url, extra_headers, enabled,
                        created_at, updated_at, display_name, api_protocol, models_json,
                        secret_enc, key_pool_enc
                 FROM ai_provider_keys
                 WHERE account_id = $1 AND gateway_id = $2
                 ORDER BY provider ASC, alias ASC",
                &[&account_id, &gateway_id],
            )
            .await?;
        Ok(rows.iter().map(|r| row_to_provider_key(r, secrets)).collect())
    }

    pub async fn get_ai_provider_key_secret(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        gateway_id: &str,
        provider: &str,
        alias: &str,
    ) -> Result<Option<String>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT secret_enc, key_pool_enc FROM ai_provider_keys
                 WHERE account_id = $1 AND gateway_id = $2 AND provider = $3 AND alias = $4",
                &[&account_id, &gateway_id, &provider, &alias],
            )
            .await?;
        let Some(r) = row else { return Ok(None) };
        let enc: Vec<u8> = r.get(0);
        let pool_enc: Option<Vec<u8>> = r.get(1);
        let aad = byok_aad(account_id, gateway_id, provider, alias);
        let pool = open_stored_pool(secrets, pool_enc.as_deref(), Some(&enc), &aad);
        Ok(pool.into_iter().find(|k| k.enabled && !k.secret.trim().is_empty()).map(|k| k.secret))
    }

    pub async fn upsert_ai_provider_key(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        gateway_id: &str,
        input: &AiProviderKeyInput,
    ) -> Result<AiProviderKey> {
        let c = self.client().await?;
        let existing_row = c
            .query_opt(
                "SELECT secret_enc, key_pool_enc FROM ai_provider_keys
                 WHERE account_id = $1 AND gateway_id = $2 AND provider = $3 AND alias = $4",
                &[&account_id, &gateway_id, &input.provider, &input.alias],
            )
            .await?;
        let aad = byok_aad(account_id, gateway_id, &input.provider, &input.alias);
        let existing_pool = match existing_row {
            Some(ref r) => {
                let s_enc: Vec<u8> = r.get(0);
                let p_enc: Option<Vec<u8>> = r.get(1);
                open_stored_pool(secrets, p_enc.as_deref(), Some(&s_enc), &aad)
            }
            None => Vec::new(),
        };
        let next_pool =
            resolve_pool_update(existing_pool, input.api_keys.as_deref(), input.secret.as_deref());
        let primary_secret = next_pool
            .iter()
            .find(|k| k.enabled && !k.secret.trim().is_empty())
            .or_else(|| next_pool.first())
            .map(|k| k.secret.as_str())
            .unwrap_or("");
        if primary_secret.is_empty() && !input.provider.starts_with("custom/") {
            anyhow::bail!("At least one API key secret is required");
        }
        let secret_enc = secrets.seal(primary_secret.as_bytes(), &aad)?;
        let pool_enc: Option<Vec<u8>> = if next_pool.is_empty() {
            None
        } else {
            Some(secrets.seal(&serde_json::to_vec(&next_pool)?, &pool_aad(&aad))?)
        };
        let id = HexId::random().to_string();
        let headers = serde_json::to_value(&input.extra_headers)?;
        let models_json = serde_json::to_value(&input.models)?;
        let row = c
            .query_one(
                "INSERT INTO ai_provider_keys
                    (id, account_id, gateway_id, provider, alias, base_url, secret_enc, extra_headers,
                     enabled, display_name, api_protocol, models_json, key_pool_enc)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
                 ON CONFLICT (account_id, gateway_id, provider, alias) DO UPDATE SET
                    base_url = EXCLUDED.base_url,
                    secret_enc = EXCLUDED.secret_enc,
                    extra_headers = EXCLUDED.extra_headers,
                    enabled = EXCLUDED.enabled,
                    display_name = EXCLUDED.display_name,
                    api_protocol = EXCLUDED.api_protocol,
                    models_json = EXCLUDED.models_json,
                    key_pool_enc = EXCLUDED.key_pool_enc,
                    updated_at = now()
                 RETURNING id, account_id, gateway_id, provider, alias, base_url, extra_headers, enabled,
                           created_at, updated_at, display_name, api_protocol, models_json,
                           secret_enc, key_pool_enc",
                &[
                    &id,
                    &account_id,
                    &gateway_id,
                    &input.provider,
                    &input.alias,
                    &input.base_url,
                    &secret_enc,
                    &headers,
                    &input.enabled,
                    &input.display_name,
                    &input.api_protocol,
                    &models_json,
                    &pool_enc,
                ],
            )
            .await?;
        Ok(row_to_provider_key(&row, secrets))
    }

    pub async fn delete_ai_provider_key(&self, account_id: &str, gateway_id: &str, id: &str) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM ai_provider_keys WHERE account_id = $1 AND gateway_id = $2 AND id = $3",
                &[&account_id, &gateway_id, &id],
            )
            .await?;
        Ok(n > 0)
    }

    // ---- Platform Wholesale Providers (Admin) ----

    pub async fn list_ai_platform_providers(&self, secrets: &SecretBox) -> Result<Vec<AiPlatformProvider>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, provider, display_name, base_url, allow_private_network, secret_enc,
                        extra_headers, default_allowed, allowed_accounts, enabled, created_at, updated_at,
                        api_protocol, models_json, key_pool_enc
                 FROM ai_platform_providers ORDER BY provider ASC",
                &[],
            )
            .await?;
        Ok(rows.iter().map(|r| row_to_platform_provider(r, secrets)).collect())
    }

    pub async fn get_ai_platform_provider_secret(
        &self,
        secrets: &SecretBox,
        provider: &str,
    ) -> Result<Option<String>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT secret_enc, key_pool_enc FROM ai_platform_providers WHERE provider = $1",
                &[&provider],
            )
            .await?;
        let Some(r) = row else { return Ok(None) };
        let enc: Option<Vec<u8>> = r.get(0);
        let pool_enc: Option<Vec<u8>> = r.get(1);
        let aad = platform_aad(provider);
        let pool = open_stored_pool(secrets, pool_enc.as_deref(), enc.as_deref(), &aad);
        Ok(pool.into_iter().find(|k| k.enabled && !k.secret.trim().is_empty()).map(|k| k.secret))
    }

    pub async fn upsert_ai_platform_provider(
        &self,
        secrets: &SecretBox,
        input: &AiPlatformProviderInput,
    ) -> Result<AiPlatformProvider> {
        let c = self.client().await?;
        let existing_row = c
            .query_opt(
                "SELECT secret_enc, key_pool_enc FROM ai_platform_providers WHERE provider = $1",
                &[&input.provider],
            )
            .await?;
        let aad = platform_aad(&input.provider);
        let existing_pool = match existing_row {
            Some(ref r) => {
                let s_enc: Option<Vec<u8>> = r.get(0);
                let p_enc: Option<Vec<u8>> = r.get(1);
                open_stored_pool(secrets, p_enc.as_deref(), s_enc.as_deref(), &aad)
            }
            None => Vec::new(),
        };
        let next_pool =
            resolve_pool_update(existing_pool, input.api_keys.as_deref(), input.secret.as_deref());
        let primary_secret = next_pool
            .iter()
            .find(|k| k.enabled && !k.secret.trim().is_empty())
            .or_else(|| next_pool.first())
            .map(|k| k.secret.as_str())
            .filter(|s| !s.is_empty());
        let secret_enc: Option<Vec<u8>> = match primary_secret {
            Some(s) => Some(secrets.seal(s.as_bytes(), &aad)?),
            None => None,
        };
        let pool_enc: Option<Vec<u8>> = if next_pool.is_empty() {
            None
        } else {
            Some(secrets.seal(&serde_json::to_vec(&next_pool)?, &pool_aad(&aad))?)
        };
        let id = HexId::random().to_string();
        let headers = serde_json::to_value(&input.extra_headers)?;
        let allowed = serde_json::to_value(&input.allowed_accounts)?;
        let models_json = serde_json::to_value(&input.models)?;
        let row = c
            .query_one(
                "INSERT INTO ai_platform_providers (
                    id, provider, display_name, base_url, allow_private_network, secret_enc,
                    extra_headers, default_allowed, allowed_accounts, enabled, api_protocol,
                    models_json, key_pool_enc
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
                 ON CONFLICT (provider) DO UPDATE SET
                    display_name = EXCLUDED.display_name,
                    base_url = EXCLUDED.base_url,
                    allow_private_network = EXCLUDED.allow_private_network,
                    secret_enc = EXCLUDED.secret_enc,
                    extra_headers = EXCLUDED.extra_headers,
                    default_allowed = EXCLUDED.default_allowed,
                    allowed_accounts = EXCLUDED.allowed_accounts,
                    enabled = EXCLUDED.enabled,
                    api_protocol = EXCLUDED.api_protocol,
                    models_json = EXCLUDED.models_json,
                    key_pool_enc = EXCLUDED.key_pool_enc,
                    updated_at = now()
                 RETURNING id, provider, display_name, base_url, allow_private_network, secret_enc,
                           extra_headers, default_allowed, allowed_accounts, enabled, created_at, updated_at,
                           api_protocol, models_json, key_pool_enc",
                &[
                    &id,
                    &input.provider,
                    &input.display_name,
                    &input.base_url,
                    &input.allow_private_network,
                    &secret_enc,
                    &headers,
                    &input.default_allowed,
                    &allowed,
                    &input.enabled,
                    &input.api_protocol,
                    &models_json,
                    &pool_enc,
                ],
            )
            .await?;
        Ok(row_to_platform_provider(&row, secrets))
    }

    pub async fn delete_ai_platform_provider(&self, provider: &str) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute("DELETE FROM ai_platform_providers WHERE provider = $1", &[&provider])
            .await?;
        Ok(n > 0)
    }

    // ---- Account Credits & Ledger ----

    pub async fn get_ai_account_credits(&self, account_id: &str) -> Result<AiAccountCredits> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT account_id, billing_mode, balance_micros, monthly_limit_micros,
                        month_spent_micros, month_bucket, updated_at
                 FROM ai_account_credits WHERE account_id = $1",
                &[&account_id],
            )
            .await?;
        Ok(match row {
            Some(r) => row_to_credits(&r),
            None => AiAccountCredits {
                account_id: account_id.to_owned(),
                billing_mode: "unlimited".into(),
                balance_micros: 0,
                monthly_limit_micros: 0,
                month_spent_micros: 0,
                month_bucket: Utc::now().format("%Y-%m").to_string(),
                updated_at: rfc3339(SystemTime::now()),
            },
        })
    }

    pub async fn list_all_ai_account_credits(&self) -> Result<Vec<AiAccountCredits>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT account_id, billing_mode, balance_micros, monthly_limit_micros,
                        month_spent_micros, month_bucket, updated_at
                 FROM ai_account_credits ORDER BY account_id ASC",
                &[],
            )
            .await?;
        Ok(rows.iter().map(row_to_credits).collect())
    }

    pub async fn update_ai_account_credit_settings(
        &self,
        account_id: &str,
        billing_mode: &str,
        monthly_limit_micros: i64,
    ) -> Result<AiAccountCredits> {
        let c = self.client().await?;
        let month = Utc::now().format("%Y-%m").to_string();
        let row = c
            .query_one(
                "INSERT INTO ai_account_credits (account_id, billing_mode, monthly_limit_micros, month_bucket)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (account_id) DO UPDATE SET
                    billing_mode = EXCLUDED.billing_mode,
                    monthly_limit_micros = EXCLUDED.monthly_limit_micros,
                    updated_at = now()
                 RETURNING account_id, billing_mode, balance_micros, monthly_limit_micros,
                           month_spent_micros, month_bucket, updated_at",
                &[&account_id, &billing_mode, &monthly_limit_micros, &month],
            )
            .await?;
        Ok(row_to_credits(&row))
    }

    /// Atomically adjusts an account's prepaid credit balance and writes an immutable ledger row.
    /// Idempotent when `reference_id` is supplied and already exists for the account.
    pub async fn adjust_ai_account_credits(
        &self,
        account_id: &str,
        entry_type: &str,
        delta_micros: i64,
        reference_id: Option<&str>,
        note: Option<&str>,
        created_by: Option<&str>,
    ) -> Result<(AiAccountCredits, AiCreditLedgerEntry)> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let month = Utc::now().format("%Y-%m").to_string();
        tx.execute(
            "INSERT INTO ai_account_credits (account_id, month_bucket) VALUES ($1, $2)
             ON CONFLICT (account_id) DO NOTHING",
            &[&account_id, &month],
        )
        .await?;
        if let Some(ref_id) = reference_id {
            if let Some(existing) = tx
                .query_opt(
                    "SELECT id, account_id, entry_type, delta_micros, balance_after, reference_id, note, created_by, created_at
                     FROM ai_credit_ledger WHERE account_id = $1 AND reference_id = $2",
                    &[&account_id, &ref_id],
                )
                .await?
            {
                let cred_row = tx
                    .query_one(
                        "SELECT account_id, billing_mode, balance_micros, monthly_limit_micros,
                                month_spent_micros, month_bucket, updated_at
                         FROM ai_account_credits WHERE account_id = $1",
                        &[&account_id],
                    )
                    .await?;
                tx.commit().await?;
                return Ok((row_to_credits(&cred_row), row_to_ledger(&existing)));
            }
        }
        let cred_row = tx
            .query_one(
                "UPDATE ai_account_credits
                 SET balance_micros = balance_micros + $2, updated_at = now()
                 WHERE account_id = $1
                 RETURNING account_id, billing_mode, balance_micros, monthly_limit_micros,
                           month_spent_micros, month_bucket, updated_at",
                &[&account_id, &delta_micros],
            )
            .await?;
        let balance_after: i64 = cred_row.get(2);
        let ledger_id = new_uuid_v7();
        let ledger_row = tx
            .query_one(
                "INSERT INTO ai_credit_ledger
                    (id, account_id, entry_type, delta_micros, balance_after, reference_id, note, created_by)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                 RETURNING id, account_id, entry_type, delta_micros, balance_after, reference_id, note, created_by, created_at",
                &[&ledger_id, &account_id, &entry_type, &delta_micros, &balance_after, &reference_id, &note, &created_by],
            )
            .await?;
        tx.commit().await?;
        Ok((row_to_credits(&cred_row), row_to_ledger(&ledger_row)))
    }

    /// 100M+ scale batch settlement: settles aggregated Wholesale usage per account
    /// in one atomic UPDATE + one rolled-up ledger entry per active account per flush window.
    pub async fn settle_ai_usage_batch(&self, deltas: &[AiCreditSettlementDelta]) -> Result<()> {
        if deltas.is_empty() {
            return Ok(());
        }
        let month = Utc::now().format("%Y-%m").to_string();
        let mut client = self.client().await?;
        for d in deltas {
            if d.cost_micros <= 0 {
                continue;
            }
            let tx = client.transaction().await?;
            tx.execute(
                "INSERT INTO ai_account_credits (account_id, month_bucket) VALUES ($1, $2)
                 ON CONFLICT (account_id) DO NOTHING",
                &[&d.account_id, &month],
            )
            .await?;
            let dup = tx
                .query_opt(
                    "SELECT 1 FROM ai_credit_ledger WHERE account_id = $1 AND reference_id = $2",
                    &[&d.account_id, &d.reference_id],
                )
                .await?
                .is_some();
            if dup {
                tx.commit().await?;
                continue;
            }
            let row = tx
                .query_one(
                    "UPDATE ai_account_credits
                     SET balance_micros = CASE WHEN billing_mode = 'prepaid' THEN balance_micros - $2 ELSE balance_micros END,
                         month_spent_micros = CASE WHEN month_bucket = $3 THEN month_spent_micros + $2 ELSE $2 END,
                         month_bucket = $3,
                         updated_at = now()
                     WHERE account_id = $1
                     RETURNING balance_micros",
                    &[&d.account_id, &d.cost_micros, &month],
                )
                .await?;
            let balance_after: i64 = row.get(0);
            let ledger_id = new_uuid_v7();
            let neg = -d.cost_micros;
            let note = format!("Aggregated Wholesale usage ({} requests)", d.requests);
            tx.execute(
                "INSERT INTO ai_credit_ledger
                    (id, account_id, entry_type, delta_micros, balance_after, reference_id, note)
                 VALUES ($1, $2, 'usage', $3, $4, $5, $6)
                 ON CONFLICT (account_id, reference_id) DO NOTHING",
                &[&ledger_id, &d.account_id, &neg, &balance_after, &d.reference_id, &note],
            )
            .await?;
            tx.commit().await?;
        }
        Ok(())
    }

    pub async fn list_ai_credit_ledger(
        &self,
        account_id: &str,
        limit: i64,
    ) -> Result<Vec<AiCreditLedgerEntry>> {
        let limit = limit.clamp(1, 200);
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, entry_type, delta_micros, balance_after, reference_id, note, created_by, created_at
                 FROM ai_credit_ledger WHERE account_id = $1
                 ORDER BY created_at DESC, id DESC LIMIT $2",
                &[&account_id, &limit],
            )
            .await?;
        Ok(rows.iter().map(row_to_ledger).collect())
    }

    // ---- Model Prices ----

    pub async fn list_ai_model_prices(&self, account_id: Option<&str>) -> Result<Vec<AiModelPrice>> {
        let c = self.client().await?;
        let rows = match account_id {
            Some(acct) => {
                c.query(
                    "SELECT id, account_id, provider, model, input_per_1m_micros, output_per_1m_micros,
                            cache_read_per_1m_micros, cache_write_per_1m_micros, updated_at
                     FROM ai_model_prices
                     WHERE account_id IS NULL OR account_id = $1
                     ORDER BY provider ASC, model ASC, account_id NULLS LAST",
                    &[&acct],
                )
                .await?
            }
            None => {
                c.query(
                    "SELECT id, account_id, provider, model, input_per_1m_micros, output_per_1m_micros,
                            cache_read_per_1m_micros, cache_write_per_1m_micros, updated_at
                     FROM ai_model_prices
                     WHERE account_id IS NULL
                     ORDER BY provider ASC, model ASC",
                    &[],
                )
                .await?
            }
        };
        Ok(rows.iter().map(row_to_price).collect())
    }

    pub async fn upsert_ai_model_price(&self, input: &AiModelPriceInput) -> Result<AiModelPrice> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let row = c
            .query_one(
                "INSERT INTO ai_model_prices (
                    id, account_id, provider, model, input_per_1m_micros, output_per_1m_micros,
                    cache_read_per_1m_micros, cache_write_per_1m_micros
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                 ON CONFLICT (COALESCE(account_id, ''), provider, model) DO UPDATE SET
                    input_per_1m_micros = EXCLUDED.input_per_1m_micros,
                    output_per_1m_micros = EXCLUDED.output_per_1m_micros,
                    cache_read_per_1m_micros = EXCLUDED.cache_read_per_1m_micros,
                    cache_write_per_1m_micros = EXCLUDED.cache_write_per_1m_micros,
                    updated_at = now()
                 RETURNING id, account_id, provider, model, input_per_1m_micros, output_per_1m_micros,
                           cache_read_per_1m_micros, cache_write_per_1m_micros, updated_at",
                &[
                    &id,
                    &input.account_id,
                    &input.provider,
                    &input.model,
                    &input.input_per_1m_micros,
                    &input.output_per_1m_micros,
                    &input.cache_read_per_1m_micros,
                    &input.cache_write_per_1m_micros,
                ],
            )
            .await?;
        Ok(row_to_price(&row))
    }

    pub async fn delete_ai_model_price(&self, id: &str) -> Result<bool> {
        let n = self.client().await?.execute("DELETE FROM ai_model_prices WHERE id = $1", &[&id]).await?;
        Ok(n > 0)
    }

    // ---- Dynamic Routes ----

    pub async fn list_ai_dynamic_routes(
        &self,
        account_id: &str,
        gateway_id: &str,
    ) -> Result<Vec<AiDynamicRoute>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, gateway_id, name, version, graph_json, enabled, created_at, updated_at
                 FROM ai_dynamic_routes
                 WHERE account_id = $1 AND gateway_id = $2
                 ORDER BY name ASC",
                &[&account_id, &gateway_id],
            )
            .await?;
        Ok(rows.iter().map(row_to_route).collect())
    }

    pub async fn upsert_ai_dynamic_route(
        &self,
        account_id: &str,
        gateway_id: &str,
        name: &str,
        graph_json: &Value,
        enabled: bool,
    ) -> Result<AiDynamicRoute> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let row = c
            .query_one(
                "INSERT INTO ai_dynamic_routes (id, account_id, gateway_id, name, version, graph_json, enabled)
                 VALUES ($1,$2,$3,$4,1,$5,$6)
                 ON CONFLICT (account_id, gateway_id, name) DO UPDATE SET
                    version = ai_dynamic_routes.version + 1,
                    graph_json = EXCLUDED.graph_json,
                    enabled = EXCLUDED.enabled,
                    updated_at = now()
                 RETURNING id, account_id, gateway_id, name, version, graph_json, enabled, created_at, updated_at",
                &[&id, &account_id, &gateway_id, &name, graph_json, &enabled],
            )
            .await?;
        Ok(row_to_route(&row))
    }

    pub async fn delete_ai_dynamic_route(
        &self,
        account_id: &str,
        gateway_id: &str,
        name: &str,
    ) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM ai_dynamic_routes WHERE account_id = $1 AND gateway_id = $2 AND name = $3",
                &[&account_id, &gateway_id, &name],
            )
            .await?;
        Ok(n > 0)
    }

    // ---- Logs (UNNEST bulk insert + UUIDv7 partition pruning) ----

    pub async fn insert_ai_gateway_logs(&self, logs: &[AiGatewayLogInput]) -> Result<usize> {
        if logs.is_empty() {
            return Ok(0);
        }
        let n = logs.len();
        let mut ids = Vec::with_capacity(n);
        let mut account_ids = Vec::with_capacity(n);
        let mut gateway_ids = Vec::with_capacity(n);
        let mut trace_ids = Vec::with_capacity(n);
        let mut providers = Vec::with_capacity(n);
        let mut models = Vec::with_capacity(n);
        let mut route_names = Vec::with_capacity(n);
        let mut cred_tiers = Vec::with_capacity(n);
        let mut steps = Vec::with_capacity(n);
        let mut cacheds = Vec::with_capacity(n);
        let mut statuses = Vec::with_capacity(n);
        let mut ttfts = Vec::with_capacity(n);
        let mut durations = Vec::with_capacity(n);
        let mut in_toks = Vec::with_capacity(n);
        let mut out_toks = Vec::with_capacity(n);
        let mut cr_toks = Vec::with_capacity(n);
        let mut cw_toks = Vec::with_capacity(n);
        let mut ests = Vec::with_capacity(n);
        let mut costs = Vec::with_capacity(n);
        let mut metas = Vec::with_capacity(n);
        let mut cf_users = Vec::with_capacity(n);
        let mut scores = Vec::with_capacity(n);
        let mut gr_statuses = Vec::with_capacity(n);
        let mut gr_details = Vec::with_capacity(n);
        let mut req_previews = Vec::with_capacity(n);
        let mut resp_previews = Vec::with_capacity(n);
        let mut blob_keys = Vec::with_capacity(n);
        let mut occurred_ats = Vec::with_capacity(n);

        for l in logs {
            ids.push(l.id.as_str());
            account_ids.push(l.account_id.as_str());
            gateway_ids.push(l.gateway_id.as_str());
            trace_ids.push(l.trace_id.as_deref());
            providers.push(l.provider.as_str());
            models.push(l.model.as_deref());
            route_names.push(l.route_name.as_deref());
            cred_tiers.push(l.credential_tier.as_str());
            steps.push(l.step);
            cacheds.push(l.cached);
            statuses.push(l.status);
            ttfts.push(l.ttft_ms);
            durations.push(l.duration_ms);
            in_toks.push(l.input_tokens);
            out_toks.push(l.output_tokens);
            cr_toks.push(l.cache_read_tokens);
            cw_toks.push(l.cache_write_tokens);
            ests.push(l.usage_estimated);
            costs.push(l.cost_micros);
            metas.push(&l.metadata_json);
            cf_users.push(l.cf_user_id.as_deref());
            scores.push(l.score);
            gr_statuses.push(l.guardrail_status.as_deref());
            gr_details.push(l.guardrail_detail.as_ref());
            req_previews.push(l.request_preview.as_deref());
            resp_previews.push(l.response_preview.as_deref());
            blob_keys.push(l.payload_blob_key.as_deref());
            occurred_ats.push(clamp_occurred_at(l.occurred_at_ms));
        }

        let c = self.client().await?;
        let inserted = c
            .execute(
                "INSERT INTO ai_gateway_logs (
                    id, account_id, gateway_id, trace_id, provider, model, route_name,
                    credential_tier, step, cached, status, ttft_ms, duration_ms,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    usage_estimated, cost_micros, metadata_json, cf_user_id, score,
                    guardrail_status, guardrail_detail, request_preview, response_preview,
                    payload_blob_key, occurred_at
                 )
                 SELECT * FROM UNNEST(
                    $1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[], $7::text[],
                    $8::text[], $9::int2[], $10::bool[], $11::int2[], $12::int4[], $13::int4[],
                    $14::int4[], $15::int4[], $16::int4[], $17::int4[],
                    $18::bool[], $19::int8[], $20::jsonb[], $21::text[], $22::int2[],
                    $23::text[], $24::jsonb[], $25::text[], $26::text[],
                    $27::text[], $28::timestamptz[]
                 )
                 ON CONFLICT (id, occurred_at) DO NOTHING",
                &[
                    &ids,
                    &account_ids,
                    &gateway_ids,
                    &trace_ids,
                    &providers,
                    &models,
                    &route_names,
                    &cred_tiers,
                    &steps,
                    &cacheds,
                    &statuses,
                    &ttfts,
                    &durations,
                    &in_toks,
                    &out_toks,
                    &cr_toks,
                    &cw_toks,
                    &ests,
                    &costs,
                    &metas,
                    &cf_users,
                    &scores,
                    &gr_statuses,
                    &gr_details,
                    &req_previews,
                    &resp_previews,
                    &blob_keys,
                    &occurred_ats,
                ],
            )
            .await?;
        Ok(inserted as usize)
    }

    pub async fn list_ai_gateway_logs(
        &self,
        account_id: &str,
        gateway_id: &str,
        f: &AiLogFilter,
    ) -> Result<Vec<AiGatewayLog>> {
        let now_ms = system_time_to_ms(SystemTime::now());
        let from_ts = system_time_from_ms(f.from_ms.unwrap_or_else(|| now_ms - 7 * 24 * 3600 * 1000));
        let to_ts = system_time_from_ms(f.to_ms.unwrap_or(now_ms + 60_000));
        let limit = f.limit.unwrap_or(100).clamp(1, 500);
        let offset = f.offset.unwrap_or(0).max(0);
        let provider = f.provider.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let model = f.model.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let tier = f.credential_tier.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let cf_user = f.cf_user_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let gr_status = f.guardrail_status.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let search_pat = f
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, gateway_id, trace_id, provider, model, route_name,
                        credential_tier, step, cached, status, ttft_ms, duration_ms,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        usage_estimated, cost_micros, metadata_json, cf_user_id, score,
                        guardrail_status, guardrail_detail, request_preview, response_preview,
                        payload_blob_key, occurred_at
                 FROM ai_gateway_logs
                 WHERE account_id = $1 AND gateway_id = $2
                   AND occurred_at >= $3 AND occurred_at <= $4
                   AND ($5::text IS NULL OR provider = $5)
                   AND ($6::text IS NULL OR model = $6)
                   AND ($7::text IS NULL OR credential_tier = $7)
                   AND ($8::text IS NULL OR cf_user_id = $8)
                   AND ($9::text IS NULL OR guardrail_status = $9)
                   AND ($10::text IS NULL OR model ILIKE $10 ESCAPE '\\' OR request_preview ILIKE $10 ESCAPE '\\' OR response_preview ILIKE $10 ESCAPE '\\')
                 ORDER BY occurred_at DESC, id DESC
                 LIMIT $11 OFFSET $12",
                &[
                    &account_id,
                    &gateway_id,
                    &from_ts,
                    &to_ts,
                    &provider,
                    &model,
                    &tier,
                    &cf_user,
                    &gr_status,
                    &search_pat,
                    &limit,
                    &offset,
                ],
            )
            .await?;
        Ok(rows.iter().map(row_to_ai_log).collect())
    }

    pub async fn get_ai_gateway_log(
        &self,
        account_id: &str,
        gateway_id: &str,
        log_id: &str,
    ) -> Result<Option<AiGatewayLog>> {
        let c = self.client().await?;
        let row = if let Some(ts_ms) = uuid_v7_timestamp_ms(log_id) {
            let start = system_time_from_ms(ts_ms.saturating_sub(24 * 3600 * 1000));
            let end = system_time_from_ms(ts_ms.saturating_add(24 * 3600 * 1000));
            c.query_opt(
                "SELECT id, account_id, gateway_id, trace_id, provider, model, route_name,
                        credential_tier, step, cached, status, ttft_ms, duration_ms,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        usage_estimated, cost_micros, metadata_json, cf_user_id, score,
                        guardrail_status, guardrail_detail, request_preview, response_preview,
                        payload_blob_key, occurred_at
                 FROM ai_gateway_logs
                 WHERE account_id = $1 AND gateway_id = $2 AND id = $3
                   AND occurred_at >= $4 AND occurred_at <= $5
                 LIMIT 1",
                &[&account_id, &gateway_id, &log_id, &start, &end],
            )
            .await?
        } else {
            c.query_opt(
                "SELECT id, account_id, gateway_id, trace_id, provider, model, route_name,
                        credential_tier, step, cached, status, ttft_ms, duration_ms,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        usage_estimated, cost_micros, metadata_json, cf_user_id, score,
                        guardrail_status, guardrail_detail, request_preview, response_preview,
                        payload_blob_key, occurred_at
                 FROM ai_gateway_logs
                 WHERE account_id = $1 AND gateway_id = $2 AND id = $3
                 LIMIT 1",
                &[&account_id, &gateway_id, &log_id],
            )
            .await?
        };
        Ok(row.as_ref().map(row_to_ai_log))
    }

    pub async fn patch_ai_gateway_log(
        &self,
        account_id: &str,
        gateway_id: &str,
        log_id: &str,
        score: Option<i16>,
        metadata_merge: Option<&Value>,
    ) -> Result<Option<AiGatewayLog>> {
        let c = self.client().await?;
        let merge_obj = metadata_merge.cloned().unwrap_or_else(|| serde_json::json!({}));
        let row = if let Some(ts_ms) = uuid_v7_timestamp_ms(log_id) {
            let start = system_time_from_ms(ts_ms.saturating_sub(24 * 3600 * 1000));
            let end = system_time_from_ms(ts_ms.saturating_add(24 * 3600 * 1000));
            c.query_opt(
                "UPDATE ai_gateway_logs
                 SET score = COALESCE($4, score),
                     metadata_json = metadata_json || $5::jsonb
                 WHERE account_id = $1 AND gateway_id = $2 AND id = $3
                   AND occurred_at >= $6 AND occurred_at <= $7
                 RETURNING id, account_id, gateway_id, trace_id, provider, model, route_name,
                           credential_tier, step, cached, status, ttft_ms, duration_ms,
                           input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                           usage_estimated, cost_micros, metadata_json, cf_user_id, score,
                           guardrail_status, guardrail_detail, request_preview, response_preview,
                           payload_blob_key, occurred_at",
                &[&account_id, &gateway_id, &log_id, &score, &merge_obj, &start, &end],
            )
            .await?
        } else {
            c.query_opt(
                "UPDATE ai_gateway_logs
                 SET score = COALESCE($4, score),
                     metadata_json = metadata_json || $5::jsonb
                 WHERE account_id = $1 AND gateway_id = $2 AND id = $3
                 RETURNING id, account_id, gateway_id, trace_id, provider, model, route_name,
                           credential_tier, step, cached, status, ttft_ms, duration_ms,
                           input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                           usage_estimated, cost_micros, metadata_json, cf_user_id, score,
                           guardrail_status, guardrail_detail, request_preview, response_preview,
                           payload_blob_key, occurred_at",
                &[&account_id, &gateway_id, &log_id, &score, &merge_obj],
            )
            .await?
        };
        Ok(row.as_ref().map(row_to_ai_log))
    }

    pub async fn delete_ai_gateway_logs(&self, account_id: &str, gateway_id: &str) -> Result<u64> {
        let c = self.client().await?;
        let n = c
            .execute(
                "DELETE FROM ai_gateway_logs WHERE account_id = $1 AND gateway_id = $2",
                &[&account_id, &gateway_id],
            )
            .await?;
        Ok(n)
    }

    // ---- Hourly Analytics & User Insights ----

    pub async fn ingest_ai_analytics(&self, deltas: &[AiAnalyticsDelta]) -> Result<()> {
        if deltas.is_empty() {
            return Ok(());
        }
        let c = self.client().await?;
        for d in deltas {
            c.execute(
                "INSERT INTO ai_analytics_hourly (
                    account_id, gateway_id, hour_bucket, provider, model, credential_tier,
                    requests, errors, cached_requests, input_tokens, output_tokens,
                    cost_micros, ttft_ms_sum, duration_ms_sum
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
                 ON CONFLICT (account_id, gateway_id, hour_bucket, provider, model, credential_tier)
                 DO UPDATE SET
                    requests = ai_analytics_hourly.requests + EXCLUDED.requests,
                    errors = ai_analytics_hourly.errors + EXCLUDED.errors,
                    cached_requests = ai_analytics_hourly.cached_requests + EXCLUDED.cached_requests,
                    input_tokens = ai_analytics_hourly.input_tokens + EXCLUDED.input_tokens,
                    output_tokens = ai_analytics_hourly.output_tokens + EXCLUDED.output_tokens,
                    cost_micros = ai_analytics_hourly.cost_micros + EXCLUDED.cost_micros,
                    ttft_ms_sum = ai_analytics_hourly.ttft_ms_sum + EXCLUDED.ttft_ms_sum,
                    duration_ms_sum = ai_analytics_hourly.duration_ms_sum + EXCLUDED.duration_ms_sum",
                &[
                    &d.account_id,
                    &d.gateway_id,
                    &d.hour_bucket,
                    &d.provider,
                    &d.model,
                    &d.credential_tier,
                    &d.requests,
                    &d.errors,
                    &d.cached_requests,
                    &d.input_tokens,
                    &d.output_tokens,
                    &d.cost_micros,
                    &d.ttft_ms_sum,
                    &d.duration_ms_sum,
                ],
            )
            .await?;
        }
        Ok(())
    }

    pub async fn query_ai_analytics(
        &self,
        account_id: &str,
        gateway_id: &str,
        hours: i64,
    ) -> Result<AiAnalyticsReport> {
        let hours = hours.clamp(1, 720);
        let now_secs = Utc::now().timestamp();
        let since_bucket = now_secs - hours * 3600;
        let since_ts = system_time_from_ms(since_bucket * 1000);
        let c = self.client().await?;

        let series_rows = c
            .query(
                "SELECT hour_bucket,
                        SUM(requests)::int8, SUM(errors)::int8, SUM(cached_requests)::int8,
                        SUM(input_tokens)::int8, SUM(output_tokens)::int8, SUM(cost_micros)::int8,
                        SUM(ttft_ms_sum)::int8, SUM(duration_ms_sum)::int8
                 FROM ai_analytics_hourly
                 WHERE account_id = $1 AND gateway_id = $2 AND hour_bucket >= $3
                 GROUP BY hour_bucket ORDER BY hour_bucket ASC",
                &[&account_id, &gateway_id, &since_bucket],
            )
            .await?;

        let mut total_requests = 0i64;
        let mut total_errors = 0i64;
        let mut cached_requests = 0i64;
        let mut total_input_tokens = 0i64;
        let mut total_output_tokens = 0i64;
        let mut total_cost_micros = 0i64;
        let mut total_ttft = 0i64;
        let mut total_dur = 0i64;
        let mut series = Vec::with_capacity(series_rows.len());

        for r in series_rows {
            let reqs: i64 = r.get(1);
            let errs: i64 = r.get(2);
            let cached: i64 = r.get(3);
            let in_t: i64 = r.get(4);
            let out_t: i64 = r.get(5);
            let cost: i64 = r.get(6);
            let ttft: i64 = r.get(7);
            let dur: i64 = r.get(8);
            total_requests += reqs;
            total_errors += errs;
            cached_requests += cached;
            total_input_tokens += in_t;
            total_output_tokens += out_t;
            total_cost_micros += cost;
            total_ttft += ttft;
            total_dur += dur;
            series.push(AiAnalyticsSeriesPoint {
                hour_bucket: r.get(0),
                requests: reqs,
                errors: errs,
                cached_requests: cached,
                input_tokens: in_t,
                output_tokens: out_t,
                cost_micros: cost,
                avg_ttft_ms: if reqs > 0 { ttft as f64 / reqs as f64 } else { 0.0 },
                avg_duration_ms: if reqs > 0 { dur as f64 / reqs as f64 } else { 0.0 },
            });
        }

        let breakdown = |col: &str| {
            format!(
                "SELECT {col}, SUM(requests)::int8, SUM(errors)::int8,
                        SUM(input_tokens)::int8, SUM(output_tokens)::int8, SUM(cost_micros)::int8
                 FROM ai_analytics_hourly
                 WHERE account_id = $1 AND gateway_id = $2 AND hour_bucket >= $3
                 GROUP BY 1 ORDER BY 2 DESC LIMIT 50"
            )
        };
        let to_bd = |rows: Vec<tokio_postgres::Row>| -> Vec<AiAnalyticsBreakdown> {
            rows.into_iter()
                .map(|r| AiAnalyticsBreakdown {
                    key: r.get(0),
                    requests: r.get(1),
                    errors: r.get(2),
                    input_tokens: r.get(3),
                    output_tokens: r.get(4),
                    cost_micros: r.get(5),
                })
                .collect()
        };
        let by_model = to_bd(c.query(&breakdown("model"), &[&account_id, &gateway_id, &since_bucket]).await?);
        let by_provider =
            to_bd(c.query(&breakdown("provider"), &[&account_id, &gateway_id, &since_bucket]).await?);
        let by_tier =
            to_bd(c.query(&breakdown("credential_tier"), &[&account_id, &gateway_id, &since_bucket]).await?);
        let user_rows = c
            .query(
                "SELECT cf_user_id, COUNT(*)::int8, COUNT(*) FILTER (WHERE status >= 400)::int8,
                        COALESCE(SUM(input_tokens), 0)::int8, COALESCE(SUM(output_tokens), 0)::int8,
                        COALESCE(SUM(cost_micros), 0)::int8
                 FROM ai_gateway_logs
                 WHERE account_id = $1 AND gateway_id = $2 AND occurred_at >= $3 AND cf_user_id IS NOT NULL
                 GROUP BY cf_user_id ORDER BY 2 DESC LIMIT 50",
                &[&account_id, &gateway_id, &since_ts],
            )
            .await?;
        let by_user = to_bd(user_rows);

        Ok(AiAnalyticsReport {
            hours,
            total_requests,
            total_errors,
            cached_requests,
            total_input_tokens,
            total_output_tokens,
            total_cost_micros,
            avg_ttft_ms: if total_requests > 0 { total_ttft as f64 / total_requests as f64 } else { 0.0 },
            avg_duration_ms: if total_requests > 0 { total_dur as f64 / total_requests as f64 } else { 0.0 },
            series,
            by_model,
            by_provider,
            by_tier,
            by_user,
        })
    }

    /// Aggregates platform-billed (`credential_tier = 'wholesale'`) AI usage
    /// across all gateways in an account (Cloudflare `workers-ai/usage` model).
    pub async fn query_ai_wholesale_usage(
        &self,
        account_id: &str,
        hours: i64,
    ) -> Result<Vec<AiWholesaleUsageByModel>> {
        let hours = hours.clamp(1, 720);
        let since_bucket = Utc::now().timestamp() - hours * 3600;
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT provider, model,
                        SUM(requests)::int8, SUM(errors)::int8,
                        SUM(input_tokens)::int8, SUM(output_tokens)::int8,
                        SUM(cost_micros)::int8
                 FROM ai_analytics_hourly
                 WHERE account_id = $1 AND credential_tier = 'wholesale' AND hour_bucket >= $2
                 GROUP BY provider, model
                 ORDER BY SUM(cost_micros) DESC, SUM(requests) DESC
                 LIMIT 100",
                &[&account_id, &since_bucket],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| AiWholesaleUsageByModel {
                provider: r.get(0),
                model: r.get(1),
                requests: r.get(2),
                errors: r.get(3),
                input_tokens: r.get(4),
                output_tokens: r.get(5),
                cost_micros: r.get(6),
            })
            .collect())
    }

    /// Lists distinct provider slugs that have at least one enabled BYOK key
    /// configured in `gateway_id` (or across all gateways of the account when
    /// `gateway_id` is `None`).
    pub async fn list_account_byok_providers(
        &self,
        account_id: &str,
        gateway_id: Option<&str>,
    ) -> Result<Vec<String>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT DISTINCT provider
                 FROM ai_provider_keys
                 WHERE account_id = $1
                   AND enabled = TRUE
                   AND ($2::text IS NULL OR gateway_id = $2)
                 ORDER BY provider ASC",
                &[&account_id, &gateway_id],
            )
            .await?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    // ---- Datasets ----

    pub async fn list_ai_datasets(&self, account_id: &str, gateway_id: &str) -> Result<Vec<AiDataset>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, gateway_id, name, filter_json, created_at
                 FROM ai_datasets WHERE account_id = $1 AND gateway_id = $2 ORDER BY created_at DESC",
                &[&account_id, &gateway_id],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let ts: SystemTime = r.get(5);
                AiDataset {
                    id: r.get(0),
                    account_id: r.get(1),
                    gateway_id: r.get(2),
                    name: r.get(3),
                    filter_json: r.get(4),
                    created_at: rfc3339(ts),
                }
            })
            .collect())
    }

    pub async fn create_ai_dataset(
        &self,
        account_id: &str,
        gateway_id: &str,
        name: &str,
        filter_json: &Value,
    ) -> Result<AiDataset> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let row = c
            .query_one(
                "INSERT INTO ai_datasets (id, account_id, gateway_id, name, filter_json)
                 VALUES ($1,$2,$3,$4,$5)
                 ON CONFLICT (account_id, gateway_id, name) DO UPDATE SET filter_json = EXCLUDED.filter_json
                 RETURNING id, account_id, gateway_id, name, filter_json, created_at",
                &[&id, &account_id, &gateway_id, &name, filter_json],
            )
            .await?;
        let ts: SystemTime = row.get(5);
        Ok(AiDataset {
            id: row.get(0),
            account_id: row.get(1),
            gateway_id: row.get(2),
            name: row.get(3),
            filter_json: row.get(4),
            created_at: rfc3339(ts),
        })
    }

    pub async fn delete_ai_dataset(&self, account_id: &str, gateway_id: &str, id: &str) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM ai_datasets WHERE account_id = $1 AND gateway_id = $2 AND id = $3",
                &[&account_id, &gateway_id, &id],
            )
            .await?;
        Ok(n > 0)
    }

    // ---- Gateway Hot-Path Snapshot ----

    pub async fn gateway_ai_snapshot(&self, secrets: &SecretBox) -> Result<GatewayAiSnapshot> {
        let c = self.client().await?;
        let gw_rows = c
            .query(
                "SELECT id, account_id, auth_required, byok_only, collect_logs, log_retention_days,
                        cache_enabled, cache_ttl_secs, rate_limit_rpm, rate_limit_tpm,
                        rate_limit_technique, guardrails_json, otlp_destinations, created_at, updated_at,
                        access_mode, access_app_id
                 FROM ai_gateways",
                &[],
            )
            .await?;
        let gateways: Vec<AiGateway> = gw_rows.iter().map(row_to_gateway).collect();

        let key_rows = c
            .query(
                "SELECT account_id, gateway_id, provider, alias, base_url, secret_enc, extra_headers,
                        api_protocol, key_pool_enc
                 FROM ai_provider_keys WHERE enabled = TRUE",
                &[],
            )
            .await?;
        let mut byok_keys = Vec::with_capacity(key_rows.len());
        for r in key_rows {
            let account_id: String = r.get(0);
            let gateway_id: String = r.get(1);
            let provider: String = r.get(2);
            let alias: String = r.get(3);
            let base_url: Option<String> = r.get(4);
            let enc: Vec<u8> = r.get(5);
            let extra_headers: BTreeMap<String, String> =
                serde_json::from_value(r.get(6)).unwrap_or_default();
            let api_protocol: String = r.get(7);
            let pool_enc: Option<Vec<u8>> = r.get(8);
            let aad = byok_aad(&account_id, &gateway_id, &provider, &alias);
            let pool = open_stored_pool(secrets, pool_enc.as_deref(), Some(&enc), &aad);
            let enabled_secrets: Vec<String> = pool
                .into_iter()
                .filter(|k| k.enabled && !k.secret.trim().is_empty())
                .map(|k| k.secret)
                .collect();
            let primary = enabled_secrets.first().cloned().unwrap_or_default();
            byok_keys.push(GatewayByokKey {
                account_id,
                gateway_id,
                provider,
                alias,
                api_protocol,
                base_url,
                secret: primary,
                secrets: enabled_secrets,
                extra_headers,
            });
        }

        let pp_rows = c
            .query(
                "SELECT provider, display_name, base_url, allow_private_network, secret_enc,
                        extra_headers, default_allowed, allowed_accounts, api_protocol, key_pool_enc
                 FROM ai_platform_providers WHERE enabled = TRUE",
                &[],
            )
            .await?;
        let mut platform_providers = Vec::with_capacity(pp_rows.len());
        for r in pp_rows {
            let provider: String = r.get(0);
            let enc: Option<Vec<u8>> = r.get(4);
            let pool_enc: Option<Vec<u8>> = r.get(9);
            let aad = platform_aad(&provider);
            let pool = open_stored_pool(secrets, pool_enc.as_deref(), enc.as_deref(), &aad);
            let enabled_secrets: Vec<String> = pool
                .into_iter()
                .filter(|k| k.enabled && !k.secret.trim().is_empty())
                .map(|k| k.secret)
                .collect();
            let secret = enabled_secrets.first().cloned();
            platform_providers.push(GatewayPlatformProvider {
                provider,
                display_name: r.get(1),
                api_protocol: r.get(8),
                base_url: r.get(2),
                allow_private_network: r.get(3),
                secret,
                secrets: enabled_secrets,
                extra_headers: serde_json::from_value(r.get(5)).unwrap_or_default(),
                default_allowed: r.get(6),
                allowed_accounts: serde_json::from_value(r.get(7)).unwrap_or_default(),
            });
        }

        let credits = self.list_all_ai_account_credits().await?;
        let price_rows = c
            .query(
                "SELECT id, account_id, provider, model, input_per_1m_micros, output_per_1m_micros,
                        cache_read_per_1m_micros, cache_write_per_1m_micros, updated_at
                 FROM ai_model_prices",
                &[],
            )
            .await?;
        let prices = price_rows.iter().map(row_to_price).collect();

        let route_rows = c
            .query(
                "SELECT id, account_id, gateway_id, name, version, graph_json, enabled, created_at, updated_at
                 FROM ai_dynamic_routes WHERE enabled = TRUE",
                &[],
            )
            .await?;
        let routes = route_rows.iter().map(row_to_route).collect();

        let policy_rows = c
            .query(
                "SELECT id, account_id, gateway_id, name, priority, action, enabled,
                        identities_json, models_json, spend_limit_micros, spend_window, spend_scope,
                        created_at, updated_at
                 FROM ai_gateway_policies WHERE enabled = TRUE
                 ORDER BY priority ASC, created_at ASC",
                &[],
            )
            .await?;
        let policies: Vec<AiGatewayPolicy> = policy_rows.iter().map(|r| row_to_policy(r, 0)).collect();

        let active_buckets: Vec<String> =
            ["hourly", "daily", "weekly", "monthly"].iter().map(|w| policy_spend_bucket(w)).collect();
        let spend_rows = c
            .query(
                "SELECT policy_id, bucket, identity_key, spent_micros
                 FROM ai_policy_spend
                 WHERE bucket = ANY($1)",
                &[&active_buckets],
            )
            .await?;
        let policy_spend: Vec<AiPolicySpendEntry> = spend_rows
            .iter()
            .map(|r| AiPolicySpendEntry {
                policy_id: r.get(0),
                bucket: r.get(1),
                identity_key: r.get(2),
                spent_micros: r.get(3),
            })
            .collect();

        let token_rows = c
            .query(
                "SELECT id, name, token_sha256, account_id, scope, permissions_json FROM api_tokens
                 WHERE expires_at IS NULL OR expires_at > now()",
                &[],
            )
            .await?;
        let mut token_hashes = Vec::with_capacity(token_rows.len());
        for r in token_rows {
            let token_id: String = r.get(0);
            let token_name: String = r.get(1);
            let token_sha256: String = r.get(2);
            let account_id: Option<String> = r.get(3);
            if account_id.is_none() {
                token_hashes.push(GatewayTokenEntry {
                    token_id,
                    token_name,
                    token_sha256,
                    account_id: None,
                    ai_gateway_ids: Vec::new(),
                });
                continue;
            }
            let scope_str: String = r.get(4);
            let perms_raw: Option<Value> = r.get(5);
            let scope = crate::governance::TokenScope::parse(&scope_str).unwrap_or_default();
            let perms = crate::governance::TokenPermissions::from_db_json(scope, perms_raw);
            if perms.ai_gateway_run {
                token_hashes.push(GatewayTokenEntry {
                    token_id,
                    token_name,
                    token_sha256,
                    account_id,
                    ai_gateway_ids: perms.ai_gateway_ids,
                });
            }
        }

        Ok(GatewayAiSnapshot {
            gateways,
            byok_keys,
            platform_providers,
            credits,
            prices,
            routes,
            policies,
            policy_spend,
            token_hashes,
        })
    }
}
