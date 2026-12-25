//! The per-account binding socket. workerd's external binding services (KV)
//! connect here; the agent stamps the account identity that the socket stands
//! for and forwards to the data service. Tenant code cannot open Unix sockets,
//! so only workerd's own binding calls arrive here.
//!
//! Static asset reads are immutable (keyed by content hash), so they are cached
//! on local disk: a runner keeps serving assets it has seen while the data
//! service is unreachable.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Result;
use http::{HeaderValue, StatusCode};
use selvedge_core::AccountId;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::Frame;

use super::AgentConfig;
use crate::data::ACCOUNT_HEADER;
use crate::proxy::{self, Body, Target};

/// Resolves the account's `selvedge-d1` Unix socket so isolated worker
/// processes can forward D1 binding calls over the account binding socket.
pub type D1SocketLookup =
    Arc<dyn Fn(AccountId) -> Pin<Box<dyn Future<Output = Option<PathBuf>> + Send>> + Send + Sync>;

/// Scripts with a live tail session: `(account, script)`.
#[derive(Clone, Default)]
pub struct Tailed(pub Arc<std::sync::RwLock<std::collections::HashSet<(AccountId, String)>>>);

/// Bounded memory buffer for Workers Logs & Trace Spans collected by a runner
/// agent (RFC 0013). Drops newest items when full so telemetry never
/// backpressures live traffic.
#[derive(Clone, Default)]
pub struct ObservabilityBuffer {
    logs: Arc<std::sync::Mutex<Vec<crate::workers_obs::IngestLogBatchItem>>>,
    spans: Arc<std::sync::Mutex<Vec<selvedge_store::workers_obs::WorkerTraceSpanInput>>>,
    notify: Arc<tokio::sync::Notify>,
}

const MAX_OBS_LOGS_BUFFERED: usize = 10_000;
const MAX_OBS_SPANS_BUFFERED: usize = 10_000;
const OBS_FLUSH_BATCH_SIZE: usize = 200;

impl ObservabilityBuffer {
    pub fn push_logs(&self, items: Vec<crate::workers_obs::IngestLogBatchItem>) {
        if items.is_empty() {
            return;
        }
        let trigger = {
            let mut buf = self.logs.lock().expect("poisoned");
            let avail = MAX_OBS_LOGS_BUFFERED.saturating_sub(buf.len());
            if avail == 0 {
                crate::metrics::OBSERVABILITY_DROPPED.inc_by(&["queue_full"], items.len() as u64);
                return;
            }
            if items.len() > avail {
                let dropped = (items.len() - avail) as u64;
                crate::metrics::OBSERVABILITY_DROPPED.inc_by(&["queue_full"], dropped);
                buf.extend(items.into_iter().take(avail));
            } else {
                buf.extend(items);
            }
            buf.len() >= OBS_FLUSH_BATCH_SIZE
        };
        if trigger {
            self.notify.notify_one();
        }
    }

    pub fn push_span(&self, span: selvedge_store::workers_obs::WorkerTraceSpanInput) {
        let trigger = {
            let mut buf = self.spans.lock().expect("poisoned");
            if buf.len() >= MAX_OBS_SPANS_BUFFERED {
                crate::metrics::OBSERVABILITY_DROPPED.inc(&["queue_full"]);
                return;
            }
            buf.push(span);
            buf.len() >= OBS_FLUSH_BATCH_SIZE
        };
        if trigger {
            self.notify.notify_one();
        }
    }

    pub async fn flush_once(&self, cfg: &AgentConfig, http: &reqwest::Client) {
        let logs: Vec<_> = {
            let mut buf = self.logs.lock().expect("poisoned");
            if buf.is_empty() {
                Vec::new()
            } else {
                let take = buf.len().min(500);
                buf.drain(..take).collect()
            }
        };
        if !logs.is_empty() {
            let url = format!("{}/internal/v1/observability/ingest-logs", cfg.api_url);
            if let Err(e) = http
                .post(url)
                .bearer_auth(&cfg.internal_token)
                .json(&logs)
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                tracing::debug!(error = %e, count = logs.len(), "flushing worker logs batch failed");
            }
        }
        let spans: Vec<_> = {
            let mut buf = self.spans.lock().expect("poisoned");
            if buf.is_empty() {
                Vec::new()
            } else {
                let take = buf.len().min(500);
                buf.drain(..take).collect()
            }
        };
        if !spans.is_empty() {
            let url = format!("{}/internal/v1/observability/ingest-spans", cfg.api_url);
            if let Err(e) = http
                .post(url)
                .bearer_auth(&cfg.internal_token)
                .json(&spans)
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                tracing::debug!(error = %e, count = spans.len(), "flushing worker spans batch failed");
            }
        }
    }

    /// Background flusher: wakes every 2s or whenever a batch reaches 200 items.
    pub fn spawn_flusher(&self, cfg: Arc<AgentConfig>, http: reqwest::Client) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                    () = me.notify.notified() => {}
                }
                me.flush_once(&cfg, &http).await;
            }
        })
    }
}

/// Largest batch of trace events accepted from the tail worker.
const MAX_TAIL_BYTES: usize = 4 << 20;

/// Largest asset response accepted from the data service.
const MAX_ASSET_BYTES: usize = (selvedge_core::assets::MAX_ASSET_SIZE as usize) + 1024;

#[allow(clippy::too_many_arguments)]
pub fn serve(
    cfg: Arc<AgentConfig>,
    account: AccountId,
    path: &Path,
    tailed: Tailed,
    obs: ObservabilityBuffer,
    http: reqwest::Client,
    uid: Option<u32>,
    d1_lookup: D1SocketLookup,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path)?;
    if let Some(uid) = uid {
        // Only the account's own process may connect.
        super::uids::own(path, uid, 0o600)?;
    }
    let account_header = HeaderValue::from_str(account.as_str())?;
    let auth = HeaderValue::from_str(&format!("Bearer {}", cfg.internal_token))?;
    let cache_dir = cfg.state_dir.join("assets").join(account.as_str());
    let worker_cache = Arc::new(crate::edge_cache::EdgeCache::new(32 << 20));
    let outbound_http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(5))
        .read_timeout(std::time::Duration::from_secs(120))
        .build()?;
    let handler = Arc::new(move |mut req: http::Request<hyper::body::Incoming>| {
        let cfg = cfg.clone();
        let account_header = account_header.clone();
        let auth = auth.clone();
        let cache_dir = cache_dir.clone();
        let worker_cache = worker_cache.clone();
        let tailed = tailed.clone();
        let obs = obs.clone();
        let http = http.clone();
        let outbound_http = outbound_http.clone();
        let account = account.clone();
        let d1_lookup = d1_lookup.clone();
        async move {
            if let Some(db_id) = req
                .headers()
                .get(selvedge_workerd::render::D1_PROXY_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
            {
                proxy::strip_internal(req.headers_mut());
                if let Ok(v) = HeaderValue::from_str(&db_id) {
                    req.headers_mut().insert("x-d1-database", v);
                }
                let Some(d1_socket) = d1_lookup(account.clone()).await else {
                    crate::metrics::AGENT_BINDING_REQUESTS.inc(&["d1", "error"]);
                    return proxy::full(StatusCode::SERVICE_UNAVAILABLE, "D1 backend unavailable");
                };
                let sent = proxy::forward(Target::Unix(&d1_socket), req).await;
                let code = sent.as_ref().map_or("error", |r| crate::metrics::code_class(r.status()));
                crate::metrics::AGENT_BINDING_REQUESTS.inc(&["d1", code]);
                return match sent {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::error!(error = %e, "D1 proxy request failed");
                        proxy::full(StatusCode::BAD_GATEWAY, "D1 backend unavailable")
                    }
                };
            }
            if req.headers().contains_key(selvedge_workerd::render::CACHE_HEADER) {
                return handle_cache_api(&worker_cache, &account, req).await;
            }
            if req.headers().contains_key(selvedge_workerd::render::TAIL_HEADER) {
                return forward_trace(&cfg, &http, &tailed, &obs, &account, req).await;
            }
            if req.headers().contains_key(selvedge_workerd::render::AI_HEADER) {
                return forward_ai_binding(&cfg, &http, &account, req).await;
            }
            if req.headers().contains_key(selvedge_workerd::render::OUTBOUND_HEADER) {
                return forward_outbound_allowlisted(&cfg, &outbound_http, req).await;
            }
            let asset = req.headers().contains_key(selvedge_workerd::render::ASSETS_HEADER)
                && req.method() == http::Method::GET;
            let cached = if asset { cache_path(&cache_dir, req.uri().path()) } else { None };
            if let Some(path) = &cached
                && let Some(resp) = read_cached(path).await
            {
                return resp;
            }
            let binding = {
                use selvedge_workerd::render::{
                    ASSETS_HEADER, KV_NAMESPACE_HEADER, QUEUE_HEADER, R2_BUCKET_HEADER,
                };
                let h = req.headers();
                [
                    (KV_NAMESPACE_HEADER, "kv"),
                    (R2_BUCKET_HEADER, "r2"),
                    (QUEUE_HEADER, "queue"),
                    (ASSETS_HEADER, "assets"),
                ]
                .into_iter()
                .find(|(name, _)| h.contains_key(*name))
                .map_or("other", |(_, b)| b)
            };
            let headers = req.headers_mut();
            proxy::strip_internal_except(
                headers,
                &[
                    selvedge_workerd::render::KV_NAMESPACE_HEADER,
                    selvedge_workerd::render::R2_BUCKET_HEADER,
                    selvedge_workerd::render::QUEUE_HEADER,
                    selvedge_workerd::render::ASSETS_HEADER,
                ],
            );
            headers.insert(ACCOUNT_HEADER, account_header);
            headers.insert(http::header::AUTHORIZATION, auth);
            let sent = proxy::POOL
                .request_retrying(
                    &cfg.data_addr,
                    crate::tls::Role::Data,
                    req.map(http_body_util::BodyExt::boxed),
                    4,
                )
                .await;
            let code = sent.as_ref().map_or("error", |r| crate::metrics::code_class(r.status()));
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&[binding, code]);
            match sent {
                Ok(r) if cached.is_some() && r.status() == StatusCode::OK => {
                    store_cached(cached.as_deref().expect("checked"), r).await
                }
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(error = %e, "binding request to data service failed");
                    proxy::full(StatusCode::SERVICE_UNAVAILABLE, "binding backend unavailable")
                }
            }
        }
    });
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => proxy::serve_connection(stream, handler.clone()),
                Err(e) => {
                    tracing::error!(error = %e, "binding socket accept failed");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }
        }
    });
    Ok(())
}

/// `<dir>/<hash>` for an asset read of `/<hash>`.
fn cache_path(dir: &Path, path: &str) -> Option<PathBuf> {
    let hash = path.trim_start_matches('/');
    selvedge_core::assets::valid_hash(hash).then(|| dir.join(hash))
}

fn meta_path(path: &Path) -> PathBuf {
    path.with_extension("meta")
}

fn asset_response(bytes: Bytes, meta: Option<&str>) -> http::Response<Body> {
    let mut r = http::Response::new(Full::new(bytes).map_err(|e| match e {}).boxed());
    if let Some(m) = meta.and_then(|m| HeaderValue::from_str(m).ok()) {
        r.headers_mut().insert("cf-kv-metadata", m);
    }
    r
}

async fn read_cached(path: &Path) -> Option<http::Response<Body>> {
    // The metadata file is written last, so its presence means the body is whole.
    let meta = tokio::fs::read_to_string(meta_path(path)).await.ok()?;
    let bytes = tokio::fs::read(path).await.ok()?;
    Some(asset_response(Bytes::from(bytes), Some(&meta)))
}

/// Buffers an asset from the data service, writes it to the cache and answers it.
async fn store_cached(path: &Path, resp: http::Response<Body>) -> http::Response<Body> {
    let (parts, body) = resp.into_parts();
    let meta = parts.headers.get("cf-kv-metadata").and_then(|v| v.to_str().ok()).unwrap_or("{}").to_owned();
    let bytes = match http_body_util::Limited::new(body, MAX_ASSET_BYTES).collect().await {
        Ok(b) => b.to_bytes(),
        Err(e) => {
            tracing::error!(error = %e, "reading an asset from the data service failed");
            return proxy::full(StatusCode::BAD_GATEWAY, "asset read failed");
        }
    };
    let write = {
        let path = path.to_owned();
        let bytes = bytes.clone();
        let meta = meta.clone();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, &bytes)?;
            std::fs::rename(&tmp, &path)?;
            let tmp = path.with_extension("metatmp");
            std::fs::write(&tmp, meta)?;
            std::fs::rename(&tmp, meta_path(&path))
        })
    };
    if let Ok(Err(e)) = write.await {
        tracing::warn!(error = %e, "caching an asset failed");
    }
    asset_response(bytes, Some(&meta))
}

/// Deletes the oldest cached assets until the cache is under 80% of `max`.
pub fn prune_asset_cache(dir: &Path, max: u64) {
    let mut files = Vec::new();
    let mut total = 0u64;
    let Ok(accounts) = std::fs::read_dir(dir) else { return };
    for account in accounts.flatten() {
        let Ok(entries) = std::fs::read_dir(account.path()) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().is_some() {
                continue;
            }
            if let Ok(m) = e.metadata() {
                total += m.len();
                files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), path));
            }
        }
    }
    if total <= max {
        return;
    }
    files.sort();
    let target = max / 5 * 4;
    for (_, len, path) in files {
        if total <= target {
            break;
        }
        // The metadata file goes first, so a reader never sees a partial entry.
        let _ = std::fs::remove_file(meta_path(&path));
        let _ = std::fs::remove_file(&path);
        total = total.saturating_sub(len);
    }
}

/// Trace events from the tail worker: forwarded to the API if someone is
/// tailing the script, and buffered for persistent / OTLP ingestion when
/// `persistLogs` is enabled on the script (RFC 0013).
async fn forward_trace(
    cfg: &AgentConfig,
    http: &reqwest::Client,
    tailed: &Tailed,
    obs: &ObservabilityBuffer,
    account: &AccountId,
    req: http::Request<hyper::body::Incoming>,
) -> http::Response<Body> {
    let body = match http_body_util::Limited::new(req.into_body(), MAX_TAIL_BYTES).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "too many events"),
    };
    #[derive(serde::Deserialize)]
    struct Batch {
        script: String,
        #[serde(default, rename = "versionId")]
        version_id: Option<String>,
        #[serde(default, rename = "persistLogs")]
        persist_logs: bool,
        #[serde(default = "default_true_flag", rename = "invocationLogs")]
        invocation_logs: bool,
        #[serde(default)]
        events: Vec<serde_json::Value>,
    }
    fn default_true_flag() -> bool {
        true
    }
    let Ok(batch) = serde_json::from_slice::<Batch>(&body) else {
        return proxy::full(StatusCode::BAD_REQUEST, "invalid events");
    };
    let active = tailed.0.read().expect("poisoned").contains(&(account.clone(), batch.script.clone()));
    if !active && !batch.persist_logs {
        return proxy::full(StatusCode::NO_CONTENT, "");
    }
    if batch.persist_logs && !batch.events.is_empty() {
        let items = batch
            .events
            .into_iter()
            .map(|event| crate::workers_obs::IngestLogBatchItem {
                account_id: account.as_str().to_owned(),
                script: batch.script.clone(),
                version_id: batch.version_id.clone(),
                invocation_logs: batch.invocation_logs,
                event,
            })
            .collect();
        obs.push_logs(items);
    }
    if active {
        let url = format!("{}/internal/v1/accounts/{account}/tail-events", cfg.api_url);
        let req = http
            .post(url)
            .bearer_auth(&cfg.internal_token)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(body);
        // Off the request path: the tail worker does not wait for the API.
        tokio::spawn(async move {
            if let Err(e) = req.send().await.and_then(|r| r.error_for_status()) {
                tracing::debug!(error = %e, "forwarding trace events failed");
            }
        });
    }
    let mut resp = proxy::full(StatusCode::ACCEPTED, "");
    resp.headers_mut()
        .insert("x-selvedge-tail-live", HeaderValue::from_static(if active { "1" } else { "0" }));
    resp
}

/// Forwards `env.AI` / `env.AI.gateway(id)` calls from `selvedge-ai` to the
/// internal AI Gateway endpoint (or API control plane for `getLog` / `patchLog`).
async fn forward_ai_binding(
    cfg: &AgentConfig,
    http: &reqwest::Client,
    account: &AccountId,
    mut req: http::Request<hyper::body::Incoming>,
) -> http::Response<Body> {
    let method = req.method().clone();
    let pq = req.uri().path_and_query().map(|x| x.as_str().to_owned()).unwrap_or_else(|| "/".into());
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);

    // Control-plane helpers (`getLog`, `patchLog`) go directly to the API.
    if let Some(rest) = path.strip_prefix("/_internal/logs/") {
        let mut parts = rest.splitn(2, '/');
        let (Some(gw), Some(log_id)) = (parts.next(), parts.next()) else {
            return proxy::full(StatusCode::BAD_REQUEST, "invalid AI log path");
        };
        let url =
            format!("{}/internal/v1/ai-gateway/accounts/{account}/gateways/{gw}/logs/{log_id}", cfg.api_url);
        let body = match http_body_util::Limited::new(req.into_body(), 1 << 20).collect().await {
            Ok(b) => b.to_bytes(),
            Err(_) => return proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "patch body too large"),
        };
        let mut out = http.request(method, url).bearer_auth(&cfg.internal_token);
        if !body.is_empty() {
            out = out.header(http::header::CONTENT_TYPE, "application/json").body(body);
        }
        return match out.send().await {
            Ok(r) => {
                let st = r.status();
                let bytes = r.bytes().await.unwrap_or_default();
                let mut resp = proxy::full(st, bytes);
                resp.headers_mut()
                    .insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                resp
            }
            Err(e) => {
                tracing::warn!(error = %e, "AI binding log request failed");
                proxy::full(StatusCode::BAD_GATEWAY, "AI Gateway log backend unavailable")
            }
        };
    }

    // Build target path for gateway AI handler.
    let target_path = if let Some(gw) = path.strip_prefix("/_internal/url/") {
        match query {
            Some(q) => format!("/_selvedge_ai/url/{account}/{gw}?{q}"),
            None => format!("/_selvedge_ai/url/{account}/{gw}"),
        }
    } else if let Some(rest) = pq.strip_prefix("/_internal/gw/") {
        format!("/v1/{account}/{rest}")
    } else {
        format!("/v1/{account}{pq}")
    };

    // Direct gateway hop when configured (`selvedge all` / non-mTLS), otherwise
    // relay via `api-internal` (which already bridges Runner mTLS -> Gateway mTLS
    // without weakening `GATEWAY_INTERNAL_CLIENTS`).
    if let Some(gw_url) = cfg.ai_gateway_url.as_deref().filter(|s| !s.is_empty()) {
        proxy::strip_internal(req.headers_mut());
        if let Ok(v) = HeaderValue::from_str(&cfg.internal_token) {
            req.headers_mut().insert(super::TOKEN_HEADER, v);
        }
        if let Ok(v) = HeaderValue::from_str(account.as_str()) {
            req.headers_mut().insert(super::ACCOUNT_HEADER, v);
        }
        req.headers_mut().insert("x-selvedge-ai-internal", HeaderValue::from_static("1"));

        let addr = gw_url
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or(gw_url)
            .to_owned();
        if let Ok(uri) = target_path.parse::<http::Uri>() {
            *req.uri_mut() = uri;
        }
        let sent = proxy::POOL
            .request(&addr, crate::tls::Role::Gateway, req.map(http_body_util::BodyExt::boxed))
            .await;
        let code = sent.as_ref().map_or("error", |r| crate::metrics::code_class(r.status()));
        crate::metrics::AGENT_BINDING_REQUESTS.inc(&["ai", code]);
        return match sent {
            Ok(r) => r,
            Err(proxy::Failed::Sent(e) | proxy::Failed::NotSent(_, e)) => {
                tracing::warn!(error = %e, "AI binding request to gateway failed");
                proxy::full(StatusCode::BAD_GATEWAY, "AI Gateway unavailable")
            }
        };
    }

    let mut forwarded_aig_headers: Vec<(http::header::HeaderName, HeaderValue)> = Vec::new();
    for (k, v) in req.headers() {
        if k.as_str().starts_with("cf-aig-") || k == http::header::AUTHORIZATION {
            forwarded_aig_headers.push((k.clone(), v.clone()));
        }
    }
    let body = match http_body_util::Limited::new(req.into_body(), 16 << 20).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "AI request body too large"),
    };
    let relay_url = format!("{}/internal/v1/ai-gateway/proxy{target_path}", cfg.api_url);
    let mut out = http.request(method, relay_url).bearer_auth(&cfg.internal_token);
    for (k, v) in forwarded_aig_headers {
        out = out.header(k, v);
    }
    if !body.is_empty() {
        out = out.header(http::header::CONTENT_TYPE, "application/json").body(body);
    }
    match out.send().await {
        Ok(r) => {
            let st = r.status();
            let code = crate::metrics::code_class(st);
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["ai", code]);
            let ct = r
                .headers()
                .get(http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/json")
                .to_owned();
            let log_id = r.headers().get("cf-aig-log-id").and_then(|v| v.to_str().ok()).map(str::to_owned);
            let bytes = r.bytes().await.unwrap_or_default();
            let mut resp = proxy::full(st, bytes);
            if let Ok(v) = HeaderValue::from_str(&ct) {
                resp.headers_mut().insert(http::header::CONTENT_TYPE, v);
            }
            if let Some(lid) = log_id
                && let Ok(v) = HeaderValue::from_str(&lid)
            {
                resp.headers_mut().insert("cf-aig-log-id", v);
            }
            resp
        }
        Err(e) => {
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["ai", "error"]);
            tracing::warn!(error = %e, "AI binding relay request failed");
            proxy::full(StatusCode::BAD_GATEWAY, "AI Gateway unavailable")
        }
    }
}

/// Largest request body forwarded through the allowlisted outbound proxy.
const MAX_OUTBOUND_REQ_BYTES: usize = 32 << 20;

fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

/// Relays tenant `fetch()` requests whose destination hostname matches the
/// operator-configured outbound allowlist (`SELVEDGE_AI_GATEWAY_HOST` and
/// `SELVEDGE_OUTBOUND_ALLOW_DOMAINS`). Re-validates the URL in Rust and
/// disables HTTP redirects to prevent SSRF pivots to private IPs.
async fn forward_outbound_allowlisted(
    cfg: &AgentConfig,
    outbound_http: &reqwest::Client,
    mut req: http::Request<hyper::body::Incoming>,
) -> http::Response<Body> {
    let raw_url = match req
        .headers()
        .get(selvedge_workerd::render::OUTBOUND_URL_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    {
        Some(u) if !u.is_empty() => u,
        _ => {
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", "4xx"]);
            return proxy::full(StatusCode::BAD_REQUEST, "missing outbound target URL");
        }
    };

    let parsed = match url::Url::parse(&raw_url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        _ => {
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", "4xx"]);
            return proxy::full(StatusCode::BAD_REQUEST, "invalid outbound target URL");
        }
    };

    let Some(host) = parsed.host_str().map(str::to_owned) else {
        crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", "4xx"]);
        return proxy::full(StatusCode::BAD_REQUEST, "missing outbound target host");
    };

    let allow_domains = cfg.effective_outbound_allow_domains();
    if !selvedge_workerd::matches_outbound_domain(&host, &allow_domains) {
        crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", "4xx"]);
        return proxy::full(StatusCode::FORBIDDEN, "outbound host is not allowlisted");
    }

    // Fast path for the platform's own AI Gateway when a direct local/internal
    // gateway URL is configured (e.g. `selvedge all`). Never inject
    // `x-selvedge-ai-internal` so standard API Key / Access / Policies apply.
    let is_own_ai_gw = cfg
        .ai_gateway_host
        .as_deref()
        .and_then(selvedge_workerd::normalize_outbound_domain)
        .is_some_and(|h| h == host.to_ascii_lowercase().trim_end_matches('.'));
    if is_own_ai_gw && let Some(gw_url) = cfg.ai_gateway_url.as_deref().filter(|s| !s.is_empty()) {
        proxy::strip_internal(req.headers_mut());
        let host_hdr = match parsed.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        if let Ok(v) = HeaderValue::from_str(&host_hdr) {
            req.headers_mut().insert(http::header::HOST, v);
        }
        let target_pq = match parsed.query() {
            Some(q) => format!("{}?{q}", parsed.path()),
            None => parsed.path().to_owned(),
        };
        if let Ok(uri) = target_pq.parse::<http::Uri>() {
            *req.uri_mut() = uri;
        }
        let addr = gw_url
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or(gw_url)
            .to_owned();
        let sent = proxy::POOL
            .request(&addr, crate::tls::Role::Gateway, req.map(http_body_util::BodyExt::boxed))
            .await;
        let code = sent.as_ref().map_or("error", |r| crate::metrics::code_class(r.status()));
        crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", code]);
        return match sent {
            Ok(r) => r,
            Err(proxy::Failed::Sent(e) | proxy::Failed::NotSent(_, e)) => {
                tracing::warn!(error = %e, host = %host, "allowlisted outbound request to AI Gateway failed");
                proxy::full(StatusCode::BAD_GATEWAY, "outbound target unavailable")
            }
        };
    }

    let method = req.method().clone();
    let mut forwarded_headers = Vec::new();
    for (k, v) in req.headers() {
        let lower = k.as_str();
        if lower.starts_with("x-selvedge-")
            || is_hop_by_hop(lower)
            || lower == "host"
            || lower == "content-length"
            || lower == "accept-encoding"
        {
            continue;
        }
        forwarded_headers.push((k.clone(), v.clone()));
    }
    let body = match http_body_util::Limited::new(req.into_body(), MAX_OUTBOUND_REQ_BYTES).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => {
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", "4xx"]);
            return proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "outbound request body too large");
        }
    };

    let mut out = outbound_http.request(method, parsed.as_str());
    for (k, v) in forwarded_headers {
        out = out.header(k, v);
    }
    if !body.is_empty() {
        out = out.body(body);
    }
    match out.send().await {
        Ok(mut resp) => {
            let status = resp.status();
            let code = crate::metrics::code_class(status);
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", code]);
            let mut builder = http::Response::builder().status(status);
            for (k, v) in resp.headers() {
                if !is_hop_by_hop(k.as_str()) {
                    builder = builder.header(k, v);
                }
            }
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, std::convert::Infallible>>(32);
            tokio::spawn(async move {
                while let Ok(Some(chunk)) = resp.chunk().await {
                    if !chunk.is_empty() && tx.send(Ok(Frame::data(chunk))).await.is_err() {
                        break;
                    }
                }
            });
            let out_stream =
                futures::stream::unfold(rx, |mut rx| async { rx.recv().await.map(|item| (item, rx)) });
            let stream_body: Body = StreamBody::new(out_stream).map_err(|e| match e {}).boxed();
            builder
                .body(stream_body)
                .unwrap_or_else(|_| proxy::full(StatusCode::BAD_GATEWAY, "outbound response build failed"))
        }
        Err(e) => {
            crate::metrics::AGENT_BINDING_REQUESTS.inc(&["outbound", "error"]);
            tracing::warn!(error = %e, host = %host, "allowlisted outbound request failed");
            proxy::full(StatusCode::BAD_GATEWAY, "outbound target unavailable")
        }
    }
}

/// Handles `workerd` `cacheApiOutbound` requests (`caches.default` and `caches.open(name)`).
async fn handle_cache_api(
    cache: &crate::edge_cache::EdgeCache,
    account: &AccountId,
    req: http::Request<hyper::body::Incoming>,
) -> http::Response<Body> {
    let namespace = req
        .headers()
        .get("cf-cache-namespace")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| "default".into());
    let host = req
        .headers()
        .get(http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| req.uri().host())
        .unwrap_or("")
        .to_ascii_lowercase();
    let path_and_query =
        req.uri().path_and_query().map(|pq| pq.as_str().to_owned()).unwrap_or_else(|| "/".into());
    let key =
        crate::edge_cache::CacheKey { account: account.as_str().to_owned(), namespace, host, path_and_query };

    match req.method().as_str() {
        "GET" => match cache.get(&key, None) {
            Some((status, headers, body, age)) => {
                let mut resp = http::Response::builder()
                    .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
                    .header("cf-cache-status", "HIT")
                    .header("age", age.to_string());
                for (k, v) in headers {
                    if let (Ok(hn), Ok(hv)) =
                        (http::header::HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v))
                    {
                        resp = resp.header(hn, hv);
                    }
                }
                resp.body(Full::new(body).map_err(|e| match e {}).boxed())
                    .unwrap_or_else(|_| proxy::full(StatusCode::INTERNAL_SERVER_ERROR, "cache build error"))
            }
            None => {
                let mut resp = proxy::full(StatusCode::GATEWAY_TIMEOUT, "Asset not found in cache");
                resp.headers_mut().insert("cf-cache-status", HeaderValue::from_static("MISS"));
                resp
            }
        },
        "PUT" => {
            let max = crate::edge_cache::MAX_CACHE_OBJECT_BYTES + 16_384;
            let Ok(raw) = http_body_util::Limited::new(req.into_body(), max).collect().await else {
                return proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "Cache object too large");
            };
            let raw_bytes = raw.to_bytes();
            let Some((status, headers, body)) = crate::edge_cache::parse_serialized_http_response(&raw_bytes)
            else {
                return proxy::full(StatusCode::BAD_REQUEST, "Malformed cache payload");
            };
            let Some(ttl) = crate::edge_cache::cache_api_response_ttl(status, &headers) else {
                return proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "Response is not cacheable");
            };
            if cache.put(key, status, headers, body, ttl, 0) {
                proxy::full(StatusCode::NO_CONTENT, "")
            } else {
                proxy::full(StatusCode::PAYLOAD_TOO_LARGE, "Cache storage failed")
            }
        }
        "PURGE" => {
            if cache.delete(&key) {
                proxy::full(StatusCode::OK, "")
            } else {
                proxy::full(StatusCode::NOT_FOUND, "Not found")
            }
        }
        _ => proxy::full(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}
