//! Control-plane REST API & Platform Admin API for Selvedge AI Gateway (RFC 0014).

use std::collections::BTreeMap;

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use selvedge_store::Principal;
use selvedge_store::ai_gateway::{
    AiGatewayInput, AiGatewayPolicyInput, AiLogFilter, AiModelPriceInput, AiPlatformProviderInput,
    AiPolicyIdentityRule, AiProviderKeyInput, ApiKeySlotInput,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, JsonBody, State, account_access};
use crate::error::{ApiError, ApiResult, ok};

pub fn routes() -> Router<State> {
    Router::new()
        // Tenant AI Gateway CRUD
        .route("/client/v4/accounts/{account}/ai-gateway/gateways", get(list_gateways).post(create_gateway))
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}",
            get(get_gateway).put(update_gateway).delete(delete_gateway),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/access-app",
            post(provision_gateway_access_app),
        )
        // Tenant BYOK Provider Keys & Model Discovery
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/provider-keys",
            get(list_provider_keys).put(upsert_provider_key).post(upsert_provider_key),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/provider-keys/discover-models",
            post(discover_tenant_models),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/provider-keys/{key_id}",
            delete(delete_provider_key),
        )
        // Tenant Dynamic Routing DAGs
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/routes",
            get(list_routes).post(upsert_route),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/routes/{name}",
            put(upsert_route_by_name).delete(delete_route),
        )
        // Tenant AI Gateway Policies (Beta: identity-aware model access & spend caps)
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/policies",
            get(list_policies).post(create_policy),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/policies/{policy_id}",
            put(update_policy).delete(delete_policy),
        )
        // Tenant Logs, Feedback (`patchLog`), Analytics & Datasets
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/logs",
            get(list_logs).delete(delete_logs),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/logs/{log_id}",
            get(get_log).patch(patch_log),
        )
        .route("/client/v4/accounts/{account}/ai-gateway/gateways/{id}/analytics", get(get_analytics))
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/datasets",
            get(list_datasets).post(create_dataset),
        )
        .route(
            "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/datasets/{dataset_id}",
            delete(delete_dataset),
        )
        // Tenant read-only Wholesale Credits & available Platform Providers overview
        .route("/client/v4/accounts/{account}/ai-gateway/credits", get(get_account_credits))
        // Platform Admin: Wholesale Shared Providers, Global Pricing & Account Credits
        .route(
            "/client/v4/admin/ai-gateway/providers",
            get(admin_list_providers).post(admin_upsert_provider).put(admin_upsert_provider),
        )
        .route("/client/v4/admin/ai-gateway/providers/discover-models", post(admin_discover_models))
        .route("/client/v4/admin/ai-gateway/providers/{provider}", delete(admin_delete_provider))
        .route(
            "/client/v4/admin/ai-gateway/prices",
            get(admin_list_prices).post(admin_upsert_price).put(admin_upsert_price),
        )
        .route("/client/v4/admin/ai-gateway/prices/{id}", delete(admin_delete_price))
        .route("/client/v4/admin/ai-gateway/credits", get(admin_list_all_credits))
        .route(
            "/client/v4/admin/ai-gateway/accounts/{account}/credits",
            get(admin_get_credits).put(admin_update_credit_settings).post(admin_adjust_credits),
        )
}

fn require_admin(caller: &Caller) -> ApiResult<()> {
    if caller.0 != Principal::Admin {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn valid_provider_name(s: &str) -> bool {
    if let Some(slug) = s.strip_prefix("custom/") {
        return valid_slug(slug);
    }
    valid_slug(s)
}

fn default_true() -> bool {
    true
}
fn default_retention() -> i32 {
    7
}
fn default_cache_ttl() -> i32 {
    300
}
fn default_technique() -> String {
    "sliding".into()
}
fn default_empty_obj() -> Value {
    json!({})
}

fn default_access_mode() -> String {
    "disabled".into()
}

#[derive(Deserialize)]
struct GatewayBody {
    #[serde(default)]
    id: Option<String>,
    #[serde(default = "default_true")]
    auth_required: bool,
    #[serde(default)]
    byok_only: bool,
    #[serde(default = "default_true")]
    collect_logs: bool,
    #[serde(default = "default_retention")]
    log_retention_days: i32,
    #[serde(default)]
    cache_enabled: bool,
    #[serde(default = "default_cache_ttl")]
    cache_ttl_secs: i32,
    #[serde(default)]
    rate_limit_rpm: i32,
    #[serde(default)]
    rate_limit_tpm: i32,
    #[serde(default = "default_technique")]
    rate_limit_technique: String,
    #[serde(default = "default_empty_obj")]
    guardrails_json: Value,
    #[serde(default)]
    otlp_destinations: Vec<String>,
    #[serde(default = "default_access_mode")]
    access_mode: String,
    #[serde(default)]
    access_app_id: Option<String>,
    /// Optional reusable Access Policy IDs to sync onto the managed AI Gateway Access app.
    #[serde(default)]
    access_policy_ids: Option<Vec<String>>,
}

fn validate_gateway(id_raw: &str, body: GatewayBody) -> ApiResult<AiGatewayInput> {
    let id = id_raw.trim().to_ascii_lowercase();
    if !valid_slug(&id) {
        return Err(ApiError::bad_request("gateway id must be 1..=64 chars of a-z, 0-9, '-' or '_'"));
    }
    if !(1..=365).contains(&body.log_retention_days) {
        return Err(ApiError::bad_request("log_retention_days must be 1..=365"));
    }
    if body.cache_ttl_secs < 0 || body.rate_limit_rpm < 0 || body.rate_limit_tpm < 0 {
        return Err(ApiError::bad_request("cache_ttl_secs and rate limits must be non-negative"));
    }
    let technique = body.rate_limit_technique.trim().to_ascii_lowercase();
    if !matches!(technique.as_str(), "sliding" | "fixed") {
        return Err(ApiError::bad_request("rate_limit_technique must be `sliding` or `fixed`"));
    }
    let access_mode = body.access_mode.trim().to_ascii_lowercase();
    if !matches!(access_mode.as_str(), "disabled" | "optional" | "required") {
        return Err(ApiError::bad_request("access_mode must be `disabled`, `optional`, or `required`"));
    }
    let access_app_id = body.access_app_id.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    Ok(AiGatewayInput {
        id,
        auth_required: body.auth_required,
        byok_only: body.byok_only,
        collect_logs: body.collect_logs,
        log_retention_days: body.log_retention_days,
        cache_enabled: body.cache_enabled,
        cache_ttl_secs: body.cache_ttl_secs,
        rate_limit_rpm: body.rate_limit_rpm,
        rate_limit_tpm: body.rate_limit_tpm,
        rate_limit_technique: technique,
        guardrails_json: body.guardrails_json,
        otlp_destinations: body.otlp_destinations,
        access_mode,
        access_app_id,
    })
}

async fn list_gateways(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_ai_gateways(account_id.as_str()).await?;
    Ok(ok(json!(list)))
}

async fn get_gateway(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let gw = state
        .db
        .get_ai_gateway(account_id.as_str(), &id)
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway not found"))?;
    Ok(ok(json!(gw)))
}

async fn ensure_managed_gateway_access_app(
    state: &State,
    account: &selvedge_core::AccountId,
    gateway_id: &str,
    policy_ids: Option<&[String]>,
) -> ApiResult<selvedge_store::access::AccessApp> {
    let host =
        state.ai_gateway_host.as_deref().map(str::trim).filter(|h| !h.is_empty()).ok_or_else(|| {
            ApiError::bad_request(
                "SELVEDGE_AI_GATEWAY_HOST must be configured before enabling managed Access on an AI Gateway",
            )
        })?;
    let domain = format!("{}/v1/{}/{}", host.to_ascii_lowercase(), account.as_str(), gateway_id);
    let refs: Option<Vec<(String, i32)>> = policy_ids.map(|ids| {
        ids.iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let id = id.trim();
                (!id.is_empty()).then(|| (id.to_owned(), (i as i32) + 1))
            })
            .collect()
    });
    if let Some(existing) = state.db.find_managed_access_app(account, "ai_gateway", gateway_id).await? {
        if let Some(ref policy_refs) = refs {
            let updated = state
                .db
                .update_access_app(
                    account,
                    &existing.id,
                    selvedge_store::access::AppInput {
                        name: &existing.name,
                        app_type: "ai_gateway",
                        managed_resource_id: Some(gateway_id),
                        domain: &domain,
                        self_hosted_domains: &[],
                        session_duration: existing.session_duration,
                        enabled: existing.enabled,
                        allowed_idps: &existing.allowed_idps,
                        auto_redirect_to_identity: existing.auto_redirect_to_identity,
                        http_only_cookie_attribute: existing.http_only_cookie_attribute,
                        same_site_cookie_attribute: &existing.same_site_cookie_attribute,
                        app_launcher_visible: existing.app_launcher_visible,
                        policies: Some(policy_refs.as_slice()),
                    },
                )
                .await?
                .unwrap_or(existing);
            return Ok(updated);
        }
        return Ok(existing);
    }
    let _ = crate::access::ensure_active_key(&state.db, &state.secrets).await?;
    let app_name = format!("AI Gateway: {gateway_id}");
    let app = state
        .db
        .create_access_app(
            account,
            selvedge_store::access::AppInput {
                name: &app_name,
                app_type: "ai_gateway",
                managed_resource_id: Some(gateway_id),
                domain: &domain,
                self_hosted_domains: &[],
                session_duration: 86_400,
                enabled: true,
                allowed_idps: &[],
                auto_redirect_to_identity: false,
                http_only_cookie_attribute: true,
                same_site_cookie_attribute: "lax",
                app_launcher_visible: false,
                policies: refs.as_deref(),
            },
        )
        .await?;
    Ok(app)
}

#[derive(Deserialize, Default)]
struct ProvisionAccessAppBody {
    #[serde(default)]
    policy_ids: Option<Vec<String>>,
}

async fn provision_gateway_access_app(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
    JsonBody(body): JsonBody<ProvisionAccessAppBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let gw = state
        .db
        .get_ai_gateway(account_id.as_str(), &id)
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway not found"))?;
    let app = ensure_managed_gateway_access_app(&state, &account_id, &id, body.policy_ids.as_deref()).await?;
    if gw.access_app_id.as_deref() != Some(app.id.as_str()) {
        let updated_input = AiGatewayInput {
            id: gw.id.clone(),
            auth_required: gw.auth_required,
            byok_only: gw.byok_only,
            collect_logs: gw.collect_logs,
            log_retention_days: gw.log_retention_days,
            cache_enabled: gw.cache_enabled,
            cache_ttl_secs: gw.cache_ttl_secs,
            rate_limit_rpm: gw.rate_limit_rpm,
            rate_limit_tpm: gw.rate_limit_tpm,
            rate_limit_technique: gw.rate_limit_technique.clone(),
            guardrails_json: gw.guardrails_json.clone(),
            otlp_destinations: gw.otlp_destinations.clone(),
            access_mode: gw.access_mode.clone(),
            access_app_id: Some(app.id.clone()),
        };
        let _ = state.db.update_ai_gateway(account_id.as_str(), &id, &updated_input).await?;
    }
    Ok(ok(json!(app)))
}

async fn create_gateway(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<GatewayBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let id = body.id.clone().unwrap_or_default();
    let policy_ids = body.access_policy_ids.clone();
    let mut input = validate_gateway(&id, body)?;
    if input.access_mode != "disabled" {
        if let Some(ref app_id) = input.access_app_id {
            let app =
                state.db.get_access_app(&account_id, app_id).await?.ok_or_else(|| {
                    ApiError::bad_request("Bound Access application not found in this account")
                })?;
            if app.app_type == "ai_gateway" && policy_ids.is_some() {
                let _ =
                    ensure_managed_gateway_access_app(&state, &account_id, &input.id, policy_ids.as_deref())
                        .await?;
            }
        } else if state.ai_gateway_host.as_deref().is_some_and(|h| !h.trim().is_empty()) {
            let app =
                ensure_managed_gateway_access_app(&state, &account_id, &input.id, policy_ids.as_deref())
                    .await?;
            input.access_app_id = Some(app.id);
        }
    }
    let gw = state.db.create_ai_gateway(account_id.as_str(), &input).await.map_err(|e| {
        if e.to_string().contains("unique") || e.to_string().contains("duplicate") {
            ApiError::new(
                http::StatusCode::CONFLICT,
                10009,
                format!("AI Gateway `{}` already exists", input.id),
            )
        } else {
            ApiError::from(e)
        }
    })?;
    Ok(ok(json!(gw)))
}

async fn update_gateway(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
    JsonBody(body): JsonBody<GatewayBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let policy_ids = body.access_policy_ids.clone();
    let mut input = validate_gateway(&id, body)?;
    if input.access_mode != "disabled" {
        if let Some(ref app_id) = input.access_app_id {
            let app =
                state.db.get_access_app(&account_id, app_id).await?.ok_or_else(|| {
                    ApiError::bad_request("Bound Access application not found in this account")
                })?;
            if app.app_type == "ai_gateway" && policy_ids.is_some() {
                let _ = ensure_managed_gateway_access_app(&state, &account_id, &id, policy_ids.as_deref())
                    .await?;
            }
        } else if state.ai_gateway_host.as_deref().is_some_and(|h| !h.trim().is_empty()) {
            let app =
                ensure_managed_gateway_access_app(&state, &account_id, &id, policy_ids.as_deref()).await?;
            input.access_app_id = Some(app.id);
        }
    }
    let gw = state
        .db
        .update_ai_gateway(account_id.as_str(), &id, &input)
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway not found"))?;
    Ok(ok(json!(gw)))
}

async fn delete_gateway(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_ai_gateway(account_id.as_str(), &id).await? {
        return Err(ApiError::not_found("AI Gateway not found"));
    }
    if let Some(app) = state.db.find_managed_access_app(&account_id, "ai_gateway", &id).await? {
        let _ = state.db.delete_access_app(&account_id, &app.id).await;
    }
    Ok(ok(json!({ "id": id })))
}

// ---- AI Gateway Policies (Beta) ----

fn validate_policy_input(mut body: AiGatewayPolicyInput) -> ApiResult<AiGatewayPolicyInput> {
    body.name = body.name.trim().to_owned();
    if body.name.is_empty() || body.name.len() > 128 {
        return Err(ApiError::bad_request("policy name must be 1..=128 characters"));
    }
    body.action = body.action.trim().to_ascii_lowercase();
    if !matches!(body.action.as_str(), "allow" | "deny") {
        return Err(ApiError::bad_request("policy action must be `allow` or `deny`"));
    }
    body.spend_window = body.spend_window.trim().to_ascii_lowercase();
    if !matches!(body.spend_window.as_str(), "hourly" | "daily" | "weekly" | "monthly") {
        return Err(ApiError::bad_request("spend_window must be hourly, daily, weekly, or monthly"));
    }
    body.spend_scope = body.spend_scope.trim().to_ascii_lowercase();
    if !matches!(body.spend_scope.as_str(), "per_identity" | "shared") {
        return Err(ApiError::bad_request("spend_scope must be `per_identity` or `shared`"));
    }
    if let Some(limit) = body.spend_limit_micros
        && limit < 0
    {
        return Err(ApiError::bad_request("spend_limit_micros must be non-negative"));
    }
    if body.action == "deny" {
        body.spend_limit_micros = None;
    }
    let mut clean_ids: Vec<AiPolicyIdentityRule> = Vec::new();
    for mut rule in body.identities {
        rule.kind = rule.kind.trim().to_ascii_lowercase();
        rule.value = rule.value.trim().to_owned();
        if !matches!(
            rule.kind.as_str(),
            "everyone" | "email" | "email_domain" | "group" | "api_token" | "service_token" | "metadata"
        ) {
            return Err(ApiError::bad_request(format!("unsupported identity matcher `{}`", rule.kind)));
        }
        if rule.kind != "everyone" && rule.value.is_empty() {
            return Err(ApiError::bad_request(format!("identity matcher `{}` requires a value", rule.kind)));
        }
        clean_ids.push(rule);
    }
    if clean_ids.is_empty() {
        clean_ids.push(AiPolicyIdentityRule { kind: "everyone".into(), value: String::new() });
    }
    body.identities = clean_ids;

    let mut clean_models: Vec<String> = Vec::new();
    for m in body.models {
        let t = m.trim().to_owned();
        if !t.is_empty() && !clean_models.contains(&t) {
            clean_models.push(t);
        }
    }
    if clean_models.is_empty() {
        clean_models.push("*".into());
    }
    body.models = clean_models;
    Ok(body)
}

async fn list_policies(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_ai_gateway_policies(account_id.as_str(), &gw_id).await?;
    Ok(ok(json!(list)))
}

async fn create_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<AiGatewayPolicyInput>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if state.db.get_ai_gateway(account_id.as_str(), &gw_id).await?.is_none() {
        return Err(ApiError::not_found("AI Gateway not found"));
    }
    let input = validate_policy_input(body)?;
    let p = state.db.create_ai_gateway_policy(account_id.as_str(), &gw_id, &input).await?;
    Ok(ok(json!(p)))
}

async fn update_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, policy_id)): Path<(String, String, String)>,
    JsonBody(body): JsonBody<AiGatewayPolicyInput>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let input = validate_policy_input(body)?;
    let p = state
        .db
        .update_ai_gateway_policy(account_id.as_str(), &gw_id, &policy_id, &input)
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway policy not found"))?;
    Ok(ok(json!(p)))
}

async fn delete_policy(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, policy_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_ai_gateway_policy(account_id.as_str(), &gw_id, &policy_id).await? {
        return Err(ApiError::not_found("AI Gateway policy not found"));
    }
    Ok(ok(json!({ "id": policy_id })))
}

// ---- BYOK Provider Keys ----

#[derive(Deserialize)]
struct ProviderKeyBody {
    provider: String,
    #[serde(default = "default_alias")]
    alias: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    api_protocol: Option<String>,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    api_keys: Option<Vec<ApiKeySlotInput>>,
    #[serde(default)]
    extra_headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_alias() -> String {
    "default".into()
}

fn default_protocol_for(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "anthropic-messages",
        "google-ai-studio" => "gemini",
        _ => "openai-chat",
    }
}

fn normalize_api_protocol(raw: Option<&str>, provider: &str) -> ApiResult<String> {
    let proto = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| default_protocol_for(provider).to_owned());
    if !matches!(proto.as_str(), "openai-chat" | "openai-responses" | "anthropic-messages" | "gemini") {
        return Err(ApiError::bad_request(
            "api_protocol must be `openai-chat`, `openai-responses`, `anthropic-messages`, or `gemini`",
        ));
    }
    Ok(proto)
}

fn normalize_models(models: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for m in models {
        let s = m.trim().to_owned();
        if !s.is_empty() && s.len() <= 200 && !out.contains(&s) {
            out.push(s);
            if out.len() >= 200 {
                break;
            }
        }
    }
    out
}

async fn list_provider_keys(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_ai_provider_keys(&state.secrets, account_id.as_str(), &gw_id).await?;
    Ok(ok(json!(list)))
}

async fn upsert_provider_key(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<ProviderKeyBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if state.db.get_ai_gateway(account_id.as_str(), &gw_id).await?.is_none() {
        return Err(ApiError::not_found("AI Gateway not found"));
    }
    let provider = body.provider.trim().to_ascii_lowercase();
    if !valid_provider_name(&provider) {
        return Err(ApiError::bad_request("invalid provider name"));
    }
    let alias = body.alias.trim().to_ascii_lowercase();
    if !valid_slug(&alias) {
        return Err(ApiError::bad_request("alias must be 1..=64 chars of a-z, 0-9, '-' or '_'"));
    }
    let base_url = match body.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => Some(crate::ai_gateway::validate_public_provider_url(u).map_err(ApiError::bad_request)?),
        None => None,
    };
    if provider.starts_with("custom/") && base_url.is_none() {
        return Err(ApiError::bad_request("custom/<slug> providers require a public base_url"));
    }
    let api_protocol = normalize_api_protocol(body.api_protocol.as_deref(), &provider)?;
    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(128).collect::<String>());
    let models = normalize_models(body.models);
    let key = state
        .db
        .upsert_ai_provider_key(
            &state.secrets,
            account_id.as_str(),
            &gw_id,
            &AiProviderKeyInput {
                provider,
                alias,
                display_name,
                api_protocol,
                models,
                base_url,
                secret: body.secret,
                api_keys: body.api_keys,
                extra_headers: body.extra_headers,
                enabled: body.enabled,
            },
        )
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(ok(json!(key)))
}

#[derive(Deserialize)]
struct DiscoverModelsBody {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default = "default_alias")]
    alias: String,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    api_protocol: Option<String>,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    extra_headers: BTreeMap<String, String>,
    #[serde(default)]
    allow_private_network: bool,
}

async fn run_discover_models(
    base_url: &str,
    api_protocol: &str,
    secret: Option<&str>,
    extra_headers: &BTreeMap<String, String>,
) -> ApiResult<Vec<String>> {
    let base = base_url.trim().trim_end_matches('/');
    let url = match api_protocol {
        "anthropic-messages" => {
            if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        "gemini" => format!("{base}/v1beta/models"),
        _ => format!("{base}/models"),
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(anyhow::Error::from)?;
    let mut req = client.get(&url);
    if let Some(sec) = secret.map(str::trim).filter(|s| !s.is_empty()) {
        match api_protocol {
            "anthropic-messages" => {
                req = req.header("x-api-key", sec).header("anthropic-version", "2023-06-01");
            }
            "gemini" => {
                req = req.header("x-goog-api-key", sec);
            }
            _ => {
                let val = if sec.contains(' ') { sec.to_owned() } else { format!("Bearer {sec}") };
                req = req.header("authorization", val);
            }
        }
    } else if api_protocol == "anthropic-messages" {
        req = req.header("anthropic-version", "2023-06-01");
    }
    for (k, v) in extra_headers {
        req = req.header(k, v);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| ApiError::bad_request(format!("Failed to reach upstream models endpoint: {e}")))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let preview: String = body.chars().take(240).collect();
        return Err(ApiError::bad_request(format!("Upstream returned HTTP {}: {preview}", status.as_u16())));
    }
    let json_val: Value = serde_json::from_str(&body)
        .map_err(|_| ApiError::bad_request("Upstream /models response was not valid JSON"))?;
    let mut found = Vec::new();
    if let Some(arr) = json_val.get("data").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                found.push(id.to_owned());
            }
        }
    } else if let Some(arr) = json_val.get("models").and_then(Value::as_array) {
        for item in arr {
            if let Some(name) = item.get("name").or_else(|| item.get("id")).and_then(Value::as_str) {
                found.push(name.strip_prefix("models/").unwrap_or(name).to_owned());
            }
        }
    } else if let Some(arr) = json_val.as_array() {
        for item in arr {
            if let Some(s) = item.as_str() {
                found.push(s.to_owned());
            } else if let Some(id) = item.get("id").and_then(Value::as_str) {
                found.push(id.to_owned());
            }
        }
    }
    found.sort();
    found.dedup();
    found.truncate(200);
    Ok(found)
}

async fn discover_tenant_models(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<DiscoverModelsBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if state.db.get_ai_gateway(account_id.as_str(), &gw_id).await?.is_none() {
        return Err(ApiError::not_found("AI Gateway not found"));
    }
    let prov = body.provider.as_deref().map(str::trim).unwrap_or("").to_ascii_lowercase();
    let api_protocol = normalize_api_protocol(body.api_protocol.as_deref(), &prov)?;
    let raw_url = match body.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => u.to_owned(),
        None => crate::ai_gateway::builtin_provider_base_url(&prov)
            .ok_or_else(|| ApiError::bad_request("base_url is required to discover models"))?
            .to_owned(),
    };
    let validated_url =
        crate::ai_gateway::validate_public_provider_url(&raw_url).map_err(ApiError::bad_request)?;
    let stored_secret = if body.secret.as_deref().map(str::trim).unwrap_or("").is_empty() && !prov.is_empty()
    {
        state
            .db
            .get_ai_provider_key_secret(&state.secrets, account_id.as_str(), &gw_id, &prov, body.alias.trim())
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let secret = body.secret.as_deref().map(str::trim).filter(|s| !s.is_empty()).or(stored_secret.as_deref());
    let models = run_discover_models(&validated_url, &api_protocol, secret, &body.extra_headers).await?;
    Ok(ok(json!({ "models": models })))
}

async fn delete_provider_key(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, key_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_ai_provider_key(account_id.as_str(), &gw_id, &key_id).await? {
        return Err(ApiError::not_found("Provider key not found"));
    }
    Ok(ok(json!({ "id": key_id })))
}

// ---- Dynamic Routes ----

#[derive(Deserialize)]
struct DynamicRouteBody {
    #[serde(default)]
    name: Option<String>,
    graph_json: Value,
    #[serde(default = "default_true")]
    enabled: bool,
}

async fn list_routes(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_ai_dynamic_routes(account_id.as_str(), &gw_id).await?;
    Ok(ok(json!(list)))
}

async fn upsert_route(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<DynamicRouteBody>,
) -> ApiResult<Response> {
    let name = body.name.clone().unwrap_or_default();
    save_dynamic_route(state, caller, account, gw_id, name, body).await
}

async fn upsert_route_by_name(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, name)): Path<(String, String, String)>,
    JsonBody(body): JsonBody<DynamicRouteBody>,
) -> ApiResult<Response> {
    save_dynamic_route(state, caller, account, gw_id, name, body).await
}

async fn save_dynamic_route(
    state: State,
    caller: Caller,
    account: String,
    gw_id: String,
    name_raw: String,
    body: DynamicRouteBody,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if state.db.get_ai_gateway(account_id.as_str(), &gw_id).await?.is_none() {
        return Err(ApiError::not_found("AI Gateway not found"));
    }
    let name = name_raw.trim().to_ascii_lowercase();
    if !valid_slug(&name) {
        return Err(ApiError::bad_request("route name must be 1..=64 chars of a-z, 0-9, '-' or '_'"));
    }
    crate::ai_gateway::validate_dynamic_route_graph(&body.graph_json).map_err(ApiError::bad_request)?;
    let route = state
        .db
        .upsert_ai_dynamic_route(account_id.as_str(), &gw_id, &name, &body.graph_json, body.enabled)
        .await?;
    Ok(ok(json!(route)))
}

async fn delete_route(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, name)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_ai_dynamic_route(account_id.as_str(), &gw_id, &name).await? {
        return Err(ApiError::not_found("Dynamic route not found"));
    }
    Ok(ok(json!({ "name": name })))
}

// ---- Logs, Feedback, Analytics, Datasets ----

async fn list_logs(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    Query(filter): Query<AiLogFilter>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let logs = state.db.list_ai_gateway_logs(account_id.as_str(), &gw_id, &filter).await?;
    Ok(ok(json!(logs)))
}

async fn get_log(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, log_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let log = state
        .db
        .get_ai_gateway_log(account_id.as_str(), &gw_id, &log_id)
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway log not found"))?;
    Ok(ok(json!(log)))
}

#[derive(Deserialize)]
struct PatchLogBody {
    score: Option<i16>,
    metadata: Option<Value>,
}

async fn patch_log(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, log_id)): Path<(String, String, String)>,
    JsonBody(body): JsonBody<PatchLogBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if let Some(ref m) = body.metadata
        && !m.is_object()
    {
        return Err(ApiError::bad_request("metadata must be a JSON object"));
    }
    let log = state
        .db
        .patch_ai_gateway_log(account_id.as_str(), &gw_id, &log_id, body.score, body.metadata.as_ref())
        .await?
        .ok_or_else(|| ApiError::not_found("AI Gateway log not found"))?;
    Ok(ok(json!(log)))
}

async fn delete_logs(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let deleted = state.db.delete_ai_gateway_logs(account_id.as_str(), &gw_id).await?;
    Ok(ok(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
struct AnalyticsQuery {
    hours: Option<i64>,
}

async fn get_analytics(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    Query(q): Query<AnalyticsQuery>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let report = state.db.query_ai_analytics(account_id.as_str(), &gw_id, q.hours.unwrap_or(24)).await?;
    Ok(ok(json!(report)))
}

async fn list_datasets(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let list = state.db.list_ai_datasets(account_id.as_str(), &gw_id).await?;
    Ok(ok(json!(list)))
}

#[derive(Deserialize)]
struct DatasetBody {
    name: String,
    #[serde(default = "default_empty_obj")]
    filter_json: Value,
}

async fn create_dataset(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id)): Path<(String, String)>,
    JsonBody(body): JsonBody<DatasetBody>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request("dataset name must be 1..=128 characters"));
    }
    let ds = state.db.create_ai_dataset(account_id.as_str(), &gw_id, name, &body.filter_json).await?;
    Ok(ok(json!(ds)))
}

async fn delete_dataset(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, gw_id, dataset_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    if !state.db.delete_ai_dataset(account_id.as_str(), &gw_id, &dataset_id).await? {
        return Err(ApiError::not_found("Dataset not found"));
    }
    Ok(ok(json!({ "id": dataset_id })))
}

#[derive(Deserialize)]
struct CreditsQuery {
    hours: Option<i64>,
    gateway_id: Option<String>,
}

async fn get_account_credits(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<CreditsQuery>,
) -> ApiResult<Response> {
    let account_id = account_access(&state, &caller, &account).await?;
    let usage_hours = q.hours.unwrap_or(168).clamp(1, 720);
    let gw_filter = q.gateway_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let credits = state.db.get_ai_account_credits(account_id.as_str()).await?;
    let ledger = state.db.list_ai_credit_ledger(account_id.as_str(), 50).await?;
    let prices = state.db.list_ai_model_prices(Some(account_id.as_str())).await?;
    let byok_providers = state.db.list_account_byok_providers(account_id.as_str(), gw_filter).await?;
    let usage_by_model = state.db.query_ai_wholesale_usage(account_id.as_str(), usage_hours).await?;
    let providers: Vec<_> = state
        .db
        .list_ai_platform_providers(&state.secrets)
        .await?
        .into_iter()
        .filter(|p| {
            p.enabled && (p.default_allowed || p.allowed_accounts.iter().any(|a| a == account_id.as_str()))
        })
        .map(|p| {
            let has_byok_override = byok_providers.iter().any(|b| b == &p.provider);
            let mut model_names = p.models.clone();
            for pr in &prices {
                if pr.provider == p.provider && !model_names.iter().any(|m| m == &pr.model) {
                    model_names.push(pr.model.clone());
                }
            }
            let model_prices: Vec<_> = model_names
                .iter()
                .map(|m| {
                    let matched = prices
                        .iter()
                        .find(|pr| pr.provider == p.provider && pr.model == *m && pr.account_id.is_some())
                        .or_else(|| prices.iter().find(|pr| pr.provider == p.provider && pr.model == *m));
                    json!({
                        "model": m,
                        "input_per_1m_micros": matched.map_or(0, |pr| pr.input_per_1m_micros),
                        "output_per_1m_micros": matched.map_or(0, |pr| pr.output_per_1m_micros),
                        "cache_read_per_1m_micros": matched.map_or(0, |pr| pr.cache_read_per_1m_micros),
                        "cache_write_per_1m_micros": matched.map_or(0, |pr| pr.cache_write_per_1m_micros),
                    })
                })
                .collect();
            json!({
                "provider": p.provider,
                "display_name": p.display_name,
                "api_protocol": p.api_protocol,
                "models": p.models,
                "model_prices": model_prices,
                "has_byok_override": has_byok_override,
                "is_custom": p.provider.starts_with("custom/"),
            })
        })
        .collect();
    Ok(ok(json!({
        "ai_gateway_host": state.ai_gateway_host,
        "credits": credits,
        "ledger": ledger,
        "platform_providers": providers,
        "byok_providers": byok_providers,
        "usage_by_model": usage_by_model,
        "usage_hours": usage_hours,
    })))
}

// ---- Platform Admin Endpoints (Wholesale Providers, Global Pricing, Credits) ----

#[derive(Deserialize)]
struct PlatformProviderBody {
    provider: String,
    display_name: String,
    #[serde(default)]
    api_protocol: Option<String>,
    #[serde(default)]
    models: Vec<String>,
    base_url: String,
    #[serde(default)]
    allow_private_network: bool,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    api_keys: Option<Vec<ApiKeySlotInput>>,
    #[serde(default)]
    extra_headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    default_allowed: bool,
    #[serde(default)]
    allowed_accounts: Vec<String>,
    #[serde(default = "default_true")]
    enabled: bool,
}

async fn admin_list_providers(AxState(state): AxState<State>, caller: Caller) -> ApiResult<Response> {
    require_admin(&caller)?;
    let list = state.db.list_ai_platform_providers(&state.secrets).await?;
    Ok(ok(json!(list)))
}

async fn admin_upsert_provider(
    AxState(state): AxState<State>,
    caller: Caller,
    JsonBody(body): JsonBody<PlatformProviderBody>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    let provider = body.provider.trim().to_ascii_lowercase();
    if !valid_provider_name(&provider) {
        return Err(ApiError::bad_request("invalid provider slug"));
    }
    let display_name = body.display_name.trim().to_owned();
    if display_name.is_empty() || display_name.len() > 128 {
        return Err(ApiError::bad_request("display_name must be 1..=128 characters"));
    }
    let base_url = body.base_url.trim().trim_end_matches('/').to_owned();
    let parsed = url::Url::parse(&base_url).map_err(|_| ApiError::bad_request("invalid base_url"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request("base_url must use http or https"));
    }
    if !body.allow_private_network {
        crate::ai_gateway::validate_public_provider_url(&base_url).map_err(ApiError::bad_request)?;
    }
    let api_protocol = normalize_api_protocol(body.api_protocol.as_deref(), &provider)?;
    let models = normalize_models(body.models);
    let saved = state
        .db
        .upsert_ai_platform_provider(
            &state.secrets,
            &AiPlatformProviderInput {
                provider,
                display_name,
                api_protocol,
                models,
                base_url,
                allow_private_network: body.allow_private_network,
                secret: body.secret,
                api_keys: body.api_keys,
                extra_headers: body.extra_headers,
                default_allowed: body.default_allowed,
                allowed_accounts: body.allowed_accounts,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok(ok(json!(saved)))
}

async fn admin_discover_models(
    AxState(state): AxState<State>,
    caller: Caller,
    JsonBody(body): JsonBody<DiscoverModelsBody>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    let prov = body.provider.as_deref().map(str::trim).unwrap_or("").to_ascii_lowercase();
    let api_protocol = normalize_api_protocol(body.api_protocol.as_deref(), &prov)?;
    let base_url = match body.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => u.trim_end_matches('/').to_owned(),
        None => crate::ai_gateway::builtin_provider_base_url(&prov)
            .ok_or_else(|| ApiError::bad_request("base_url is required to discover models"))?
            .to_owned(),
    };
    let parsed = url::Url::parse(&base_url).map_err(|_| ApiError::bad_request("invalid base_url"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request("base_url must use http or https"));
    }
    if !body.allow_private_network {
        crate::ai_gateway::validate_public_provider_url(&base_url).map_err(ApiError::bad_request)?;
    }
    let stored_secret = if body.secret.as_deref().map(str::trim).unwrap_or("").is_empty() && !prov.is_empty()
    {
        state.db.get_ai_platform_provider_secret(&state.secrets, &prov).await.ok().flatten()
    } else {
        None
    };
    let secret = body.secret.as_deref().map(str::trim).filter(|s| !s.is_empty()).or(stored_secret.as_deref());
    let models = run_discover_models(&base_url, &api_protocol, secret, &body.extra_headers).await?;
    Ok(ok(json!({ "models": models })))
}

async fn admin_delete_provider(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(provider): Path<String>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    if !state.db.delete_ai_platform_provider(&provider).await? {
        return Err(ApiError::not_found("Platform provider not found"));
    }
    Ok(ok(json!({ "provider": provider })))
}

async fn admin_list_prices(AxState(state): AxState<State>, caller: Caller) -> ApiResult<Response> {
    require_admin(&caller)?;
    let list = state.db.list_ai_model_prices(None).await?;
    Ok(ok(json!(list)))
}

async fn admin_upsert_price(
    AxState(state): AxState<State>,
    caller: Caller,
    JsonBody(body): JsonBody<AiModelPriceInput>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    if body.provider.trim().is_empty() || body.model.trim().is_empty() {
        return Err(ApiError::bad_request("provider and model are required"));
    }
    let saved = state.db.upsert_ai_model_price(&body).await?;
    Ok(ok(json!(saved)))
}

async fn admin_delete_price(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    if !state.db.delete_ai_model_price(&id).await? {
        return Err(ApiError::not_found("Model price not found"));
    }
    Ok(ok(json!({ "id": id })))
}

async fn admin_list_all_credits(AxState(state): AxState<State>, caller: Caller) -> ApiResult<Response> {
    require_admin(&caller)?;
    let list = state.db.list_all_ai_account_credits().await?;
    Ok(ok(json!(list)))
}

async fn admin_get_credits(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    let account_id = account_access(&state, &caller, &account).await?;
    let credits = state.db.get_ai_account_credits(account_id.as_str()).await?;
    let ledger = state.db.list_ai_credit_ledger(account_id.as_str(), 100).await?;
    Ok(ok(json!({ "credits": credits, "ledger": ledger })))
}

#[derive(Deserialize)]
struct CreditSettingsBody {
    billing_mode: String,
    #[serde(default)]
    monthly_limit_micros: i64,
}

async fn admin_update_credit_settings(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<CreditSettingsBody>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    let account_id = account_access(&state, &caller, &account).await?;
    let mode = body.billing_mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "unlimited" | "prepaid" | "monthly_budget") {
        return Err(ApiError::bad_request(
            "billing_mode must be `unlimited`, `prepaid`, or `monthly_budget`",
        ));
    }
    if body.monthly_limit_micros < 0 {
        return Err(ApiError::bad_request("monthly_limit_micros must be non-negative"));
    }
    let updated = state
        .db
        .update_ai_account_credit_settings(account_id.as_str(), &mode, body.monthly_limit_micros)
        .await?;
    Ok(ok(json!(updated)))
}

#[derive(Deserialize)]
struct CreditAdjustBody {
    #[serde(default = "default_topup")]
    entry_type: String,
    delta_micros: i64,
    #[serde(default)]
    reference_id: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

fn default_topup() -> String {
    "topup".into()
}

async fn admin_adjust_credits(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(body): JsonBody<CreditAdjustBody>,
) -> ApiResult<Response> {
    require_admin(&caller)?;
    let account_id = account_access(&state, &caller, &account).await?;
    let entry_type = body.entry_type.trim().to_ascii_lowercase();
    if !matches!(entry_type.as_str(), "topup" | "adjustment" | "refund") {
        return Err(ApiError::bad_request("entry_type must be `topup`, `adjustment`, or `refund`"));
    }
    if body.delta_micros == 0 {
        return Err(ApiError::bad_request("delta_micros must be non-zero"));
    }
    let (credits, entry) = state
        .db
        .adjust_ai_account_credits(
            account_id.as_str(),
            &entry_type,
            body.delta_micros,
            body.reference_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            body.note.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            Some("admin"),
        )
        .await?;
    Ok(ok(json!({ "credits": credits, "entry": entry })))
}
