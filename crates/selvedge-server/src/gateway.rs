//! The gateway: maps a request's hostname to an account and script, and sends it
//! to one of the runners chosen for that account.
//!
//! Runners are chosen by rendezvous hashing over the healthy runners, so every
//! gateway picks the same small set for an account without coordination, and a
//! runner joining or leaving moves only its share. Each request goes to a random
//! member of the account's set, which keeps the set warm; if a connection to one
//! cannot be opened, the next is tried with the same request.
//!
//! The routing table is fetched from the API and cached; while the API is down
//! the gateway keeps routing with the last table it had.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::Result;
use http::{HeaderValue, Request, Response, StatusCode};
use hyper::body::Incoming;
use selvedge_store::Route;
use sha2::{Digest, Sha256};

use crate::agent::{ACCOUNT_HEADER, EVENT_SCRIPT_HEADER, SCRIPT_HEADER, TOKEN_HEADER};
use crate::proxy::{self, Body};

#[derive(Clone, Debug)]
pub enum Runners {
    /// Fixed `host:port` list.
    Static(Vec<String>),
    /// A DNS name resolving to every runner (a headless Service), and the port.
    Dns { host: String, port: u16 },
}

#[derive(Clone, Debug)]
pub struct GatewayConfig {
    pub listen: SocketAddr,
    /// For platform components (the API, the data service): requests naming
    /// an account and script directly. With mTLS this is the only listener
    /// that honors them, and it requires a platform certificate.
    pub internal_listen: Option<SocketAddr>,
    pub api_url: String,
    pub internal_token: String,
    pub runners: Runners,
    /// How many runners serve each worker/account by default.
    pub replicas: usize,
    /// Bounded-load scale-out threshold: when every runner in the active set
    /// has at least this many in-flight requests for the target, the gateway
    /// overflows to additional ranked runners (`0` disables dynamic scale-out).
    pub scale_inflight_threshold: usize,
    /// Trust `x-forwarded-for`/`x-forwarded-proto` from the load balancer.
    pub trust_forwarded: bool,
    /// `request.cf` fields read from request headers the load balancer sets
    /// (GeoIP and the like): `(field, lowercase header name)`.
    pub cf_headers: Vec<(String, String)>,
    /// `request.cf.colo`: a name for this site.
    pub colo: Option<String>,
    /// Optional MaxMind `.mmdb` databases (City/Country/ASN) for built-in GeoIP (RFC 0010).
    pub geoip_dbs: Vec<std::path::PathBuf>,
    /// In-memory HTTP edge cache budget in MiB (`0` disables gateway edge caching, RFC 0011).
    pub edge_cache_mb: usize,
    /// After SIGTERM, how long to keep serving while health checks fail, so
    /// that kube-proxy and load balancers stop sending new connections first.
    pub drain_delay: Duration,
    /// Dedicated AI Gateway hostname (e.g. `ai.example.com`, RFC 0014).
    pub ai_gateway_host: Option<String>,
    /// Idle read timeout between SSE chunks for upstream LLM responses (RFC 0014).
    pub ai_gateway_idle_read_timeout: Duration,
}

/// How long a stopping gateway waits for the requests it is answering.
const DRAIN_LIMIT: Duration = Duration::from_secs(20);

/// `request.cf` fields that can come from a load balancer's headers, and
/// whether each is a number (the rest are strings, as on Cloudflare).
pub const CF_FIELDS: &[(&str, bool)] = &[
    ("country", false),
    ("city", false),
    ("continent", false),
    ("region", false),
    ("regionCode", false),
    ("postalCode", false),
    ("metroCode", false),
    ("timezone", false),
    ("latitude", false),
    ("longitude", false),
    ("asn", true),
    ("asOrganization", false),
    ("tlsVersion", false),
    ("tlsCipher", false),
    ("clientTcpRtt", true),
];

/// European Union member states, for `request.cf.isEUCountry`.
const EU: &[&str] = &[
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT",
    "LU", "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE",
];

/// Parses `field=header` pairs, checking each field against [`CF_FIELDS`].
pub fn parse_cf_headers(pairs: &[String]) -> Result<Vec<(String, String)>> {
    pairs
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let (field, header) = p
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("`{p}`: expected <request.cf field>=<header name>"))?;
            let field = field.trim();
            anyhow::ensure!(
                CF_FIELDS.iter().any(|(f, _)| *f == field),
                "`{field}` is not a request.cf field Selvedge fills from headers; use one of {}",
                CF_FIELDS.iter().map(|(f, _)| *f).collect::<Vec<_>>().join(", ")
            );
            let header = header.trim().to_ascii_lowercase();
            anyhow::ensure!(
                http::HeaderName::try_from(header.as_str()).is_ok(),
                "`{header}` is not a header name"
            );
            Ok((field.to_owned(), header))
        })
        .collect()
}

/// `request.cf` for a request: the protocol, the configured `colo`, optional
/// built-in MaxMind GeoIP fields, and the fields the load balancer's headers
/// carry (`--cf-header`, which take precedence over GeoIP).
fn request_cf(
    cfg: &GatewayConfig,
    geoip: &crate::geoip::GeoIp,
    client_ip: Option<std::net::IpAddr>,
    version: http::Version,
    headers: &http::HeaderMap,
) -> serde_json::Value {
    let mut cf = serde_json::Map::new();
    cf.insert("httpProtocol".into(), format!("{version:?}").into());
    if let Some(colo) = &cfg.colo {
        cf.insert("colo".into(), colo.clone().into());
    }
    if let Some(ip) = client_ip
        && let Some(geo) = geoip.lookup(ip)
    {
        if let Some(v) = geo.country {
            cf.insert("country".into(), v.into());
        }
        if let Some(v) = geo.continent {
            cf.insert("continent".into(), v.into());
        }
        if let Some(v) = geo.city {
            cf.insert("city".into(), v.into());
        }
        if let Some(v) = geo.region {
            cf.insert("region".into(), v.into());
        }
        if let Some(v) = geo.region_code {
            cf.insert("regionCode".into(), v.into());
        }
        if let Some(v) = geo.postal_code {
            cf.insert("postalCode".into(), v.into());
        }
        if let Some(v) = geo.timezone {
            cf.insert("timezone".into(), v.into());
        }
        if let Some(v) = geo.latitude {
            cf.insert("latitude".into(), v.into());
        }
        if let Some(v) = geo.longitude {
            cf.insert("longitude".into(), v.into());
        }
        if let Some(v) = geo.asn {
            cf.insert("asn".into(), v.into());
        }
        if let Some(v) = geo.as_organization {
            cf.insert("asOrganization".into(), v.into());
        }
    }
    for (field, header) in &cfg.cf_headers {
        let Some(v) = headers.get(header).and_then(|v| v.to_str().ok()).map(str::trim) else { continue };
        if v.is_empty() || v.len() > 256 {
            continue;
        }
        let number = CF_FIELDS.iter().any(|(f, n)| f == field && *n);
        let value = if number {
            match v.parse::<i64>() {
                Ok(n) => n.into(),
                Err(_) => continue,
            }
        } else {
            v.into()
        };
        cf.insert(field.clone(), value);
    }
    if let Some(country) = cf.get("country").and_then(|c| c.as_str()) {
        let eu = EU.contains(&country.to_ascii_uppercase().as_str());
        cf.insert("isEUCountry".into(), if eu { "1" } else { "0" }.into());
    }
    serde_json::Value::Object(cf)
}

struct TokenBucket {
    limit_rpm: u32,
    capacity: f64,
    tokens: f64,
    last: std::time::Instant,
}

impl TokenBucket {
    fn new(limit_rpm: u32, now: std::time::Instant) -> Self {
        let capacity = limit_rpm.clamp(1, 60) as f64;
        Self { limit_rpm, capacity, tokens: capacity, last: now }
    }

    fn take(&mut self, limit_rpm: u32, now: std::time::Instant) -> Result<u32, u64> {
        if self.limit_rpm != limit_rpm {
            *self = Self::new(limit_rpm, now);
        }
        let rate = (self.limit_rpm as f64) / 60.0;
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate).min(self.capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(self.tokens.floor() as u32)
        } else {
            let wait = ((1.0 - self.tokens) / rate).ceil().max(1.0) as u64;
            Err(wait)
        }
    }
}

#[derive(Clone, Default)]
struct InflightTracker {
    counts: Arc<Mutex<HashMap<(String, String), usize>>>,
}

impl InflightTracker {
    fn count(&self, key: &str, runner: &str) -> usize {
        self.counts.lock().expect("poisoned").get(&(key.to_owned(), runner.to_owned())).copied().unwrap_or(0)
    }

    fn acquire(&self, key: &str, runner: &str) -> InflightGuard {
        let map_key = (key.to_owned(), runner.to_owned());
        {
            let mut map = self.counts.lock().expect("poisoned");
            *map.entry(map_key.clone()).or_default() += 1;
        }
        crate::metrics::GATEWAY_INFLIGHT_REQUESTS.add(&[], 1);
        InflightGuard { counts: self.counts.clone(), key: map_key }
    }
}

struct InflightGuard {
    counts: Arc<Mutex<HashMap<(String, String), usize>>>,
    key: (String, String),
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        {
            let mut map = self.counts.lock().expect("poisoned");
            if let Some(v) = map.get_mut(&self.key) {
                if *v <= 1 {
                    map.remove(&self.key);
                } else {
                    *v -= 1;
                }
            }
        }
        crate::metrics::GATEWAY_INFLIGHT_REQUESTS.add(&[], -1);
    }
}

#[derive(Default)]
struct Shared {
    routes: RwLock<HashMap<String, Route>>,
    /// Zone route patterns, tried when no hostname matches.
    patterns: RwLock<Vec<selvedge_store::zones::PatternRoute>>,
    /// Selvedge Access apps, service tokens and public JWKS (RFC 0005).
    access: RwLock<crate::access::GatewayAccessTable>,
    /// Short-lived signed JWT cache for validated Service Tokens: `(app_id, token_id) -> (jwt, exp)`.
    service_jwts: RwLock<HashMap<(String, String), (String, i64)>>,
    /// Account suspension & rate-limit governance state synced from API (RFC 0006).
    governance: RwLock<selvedge_store::quotas::GatewayGovernance>,
    /// Per-account token buckets for gateway rate limiting.
    buckets: RwLock<HashMap<String, TokenBucket>>,
    /// In-memory hourly traffic rollups flushed periodically to the API (RFC 0008).
    analytics: Mutex<HashMap<(String, String, i64), selvedge_store::analytics::AnalyticsDelta>>,
    /// Bounded buffer of Access enforcement log events flushed periodically to the API (RFC 0010).
    access_logs: Mutex<Vec<selvedge_store::access::AccessAuthLogInput>>,
    /// Edge Rules, Cache Purge epochs, and Logpush account set synced from API (RFC 0011).
    edge: RwLock<selvedge_store::edge::GatewayEdgeTable>,
    /// Per-edge-rule rate-limit token buckets (`rule_id:key -> TokenBucket`, RFC 0011).
    rule_buckets: RwLock<HashMap<String, TokenBucket>>,
    /// Bounded in-memory HTTP edge cache (RFC 0011).
    cache: crate::edge_cache::EdgeCache,
    /// Bounded buffer of HTTP request logs for enabled Logpush accounts (RFC 0011).
    http_logs: Mutex<Vec<crate::observability::HttpRequestLog>>,
    /// Per-script trace head-sampling rates synced from API (`(account_id, script) -> rate`, RFC 0013).
    trace_configs: RwLock<HashMap<(String, String), f64>>,
    /// Bounded buffer of gateway root trace spans flushed periodically to the API (RFC 0013).
    trace_spans: Mutex<Vec<selvedge_store::workers_obs::WorkerTraceSpanInput>>,
    /// AI Gateway data-plane state (RFC 0014).
    ai: Arc<crate::ai_gateway::AiGatewayState>,
    /// Optional built-in MaxMind GeoIP lookup tables (RFC 0010).
    geoip: crate::geoip::GeoIp,
    /// Runner addresses that passed their last health check, sorted.
    healthy: RwLock<Vec<String>>,
    /// Per-(route_key, runner) in-flight requests for bounded-load dynamic scaling.
    inflight: InflightTracker,
    /// Stopping: health checks fail, requests are still served.
    draining: std::sync::atomic::AtomicBool,
    /// The route table has loaded at least once.
    routes_loaded: std::sync::atomic::AtomicBool,
    /// A runner has passed a health check at least once.
    runners_seen: std::sync::atomic::AtomicBool,
}

impl Shared {
    /// Whether to take new connections: warmed up and not stopping. Until
    /// then a gateway would answer every request 404 or 503, so it stays out
    /// of the load balancer. Once warm it stays ready even if the API or every
    /// runner goes away, like the other gateways.
    fn ready(&self) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        !self.draining.load(SeqCst) && self.routes_loaded.load(SeqCst) && self.runners_seen.load(SeqCst)
    }
}

pub async fn run(cfg: GatewayConfig, shutdown: impl std::future::Future<Output = ()>) -> Result<()> {
    let geoip = if cfg.geoip_dbs.is_empty() {
        crate::geoip::GeoIp::default()
    } else {
        let g = crate::geoip::GeoIp::load_paths(&cfg.geoip_dbs)?;
        tracing::info!(count = cfg.geoip_dbs.len(), "loaded MaxMind GeoIP databases");
        g
    };
    let cache = crate::edge_cache::EdgeCache::new(cfg.edge_cache_mb.saturating_mul(1 << 20));
    let ai = Arc::new(crate::ai_gateway::AiGatewayState::new(
        cfg.ai_gateway_host.clone(),
        cfg.ai_gateway_idle_read_timeout,
    ));
    let cfg = Arc::new(cfg);
    let shared = Arc::new(Shared { geoip, cache, ai, ..Shared::default() });
    use crate::tls::Role;
    let http = crate::tls::reqwest(reqwest::Client::builder(), &[Role::Api])
        .timeout(Duration::from_secs(5))
        .build()?;
    let probe = crate::tls::reqwest(reqwest::Client::builder(), &[Role::Runner]).build()?;

    // Load routes once before serving, but do not fail if the API is down:
    // a restarted gateway should come up and serve once the API is back.
    let mut etag = None;
    let mut ai_etag = None;
    if let Err(e) = refresh_routes(&http, &cfg, &shared, &mut etag).await {
        tracing::warn!(error = %format!("{e:#}"), "initial route load failed");
    }
    if let Err(e) = shared.ai.refresh_snapshot(&http, &cfg.api_url, &cfg.internal_token, &mut ai_etag).await {
        tracing::debug!(error = %format!("{e:#}"), "initial AI Gateway snapshot load failed");
    }
    check_runners(&probe, &cfg, &shared).await;
    let mut tasks = vec![
        tokio::spawn({
            let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
            async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    if let Err(e) = refresh_routes(&http, &cfg, &shared, &mut etag).await {
                        tracing::warn!(error = %format!("{e:#}"), "route refresh failed; keeping the last table");
                    }
                    if let Err(e) = shared
                        .ai
                        .refresh_snapshot(&http, &cfg.api_url, &cfg.internal_token, &mut ai_etag)
                        .await
                    {
                        tracing::debug!(error = %format!("{e:#}"), "AI Gateway snapshot refresh failed");
                    }
                }
            }
        }),
        tokio::spawn({
            let (probe, cfg, shared) = (probe.clone(), cfg.clone(), shared.clone());
            async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    check_runners(&probe, &cfg, &shared).await;
                }
            }
        }),
        tokio::spawn({
            let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
            async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    flush_analytics(&http, &cfg, &shared).await;
                    flush_access_logs(&http, &cfg, &shared).await;
                    flush_http_logs(&http, &cfg, &shared).await;
                    flush_trace_spans(&http, &cfg, &shared).await;
                    shared.ai.flush_all(&http, &cfg.api_url, &cfg.internal_token).await;
                }
            }
        }),
    ];

    if let Some(addr) = cfg.internal_listen {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        tracing::info!(%addr, "gateway internal listener");
        let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
        tasks.push(tokio::spawn(async move {
            loop {
                let Ok((stream, peer)) = listener.accept().await else { continue };
                let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
                tokio::spawn(async move {
                    let stream = match tokio::time::timeout(
                        Duration::from_secs(10),
                        crate::tls::accept(stream, crate::tls::GATEWAY_INTERNAL_CLIENTS),
                    )
                    .await
                    {
                        Ok(Ok(s)) => s,
                        _ => return,
                    };
                    let health_only = stream.health_only();
                    let handler = Arc::new(move |req: Request<Incoming>| {
                        let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
                        async move {
                            if health_only && !crate::tls::health_path(req.uri().path()) {
                                return proxy::full(StatusCode::FORBIDDEN, "forbidden");
                            }
                            handle(&http, &cfg, &shared, peer, req, true).await
                        }
                    });
                    proxy::serve_connection(stream, handler);
                });
            }
        }));
    }
    let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
    tracing::info!(addr = %cfg.listen, "gateway listening");
    let drain = proxy::Drain::default();
    let accept = |accepted: std::io::Result<(tokio::net::TcpStream, SocketAddr)>| match accepted {
        Ok((stream, peer)) => {
            let _ = stream.set_nodelay(true);
            let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
            let handler = Arc::new(move |req| {
                let (http, cfg, shared) = (http.clone(), cfg.clone(), shared.clone());
                async move { handle(&http, &cfg, &shared, peer, req, false).await }
            });
            proxy::serve_connection_draining(stream, handler, drain.guard());
        }
        Err(e) => tracing::warn!(error = %e, "accept failed"),
    };
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => accept(accepted),
            () = &mut shutdown => break,
        }
    }
    // Fail health checks but keep serving, so that new connections go to
    // other gateways before this one stops accepting.
    shared.draining.store(true, std::sync::atomic::Ordering::SeqCst);
    tracing::info!(delay = ?cfg.drain_delay, "gateway unhealthy; waiting before draining");
    let delay = tokio::time::sleep(cfg.drain_delay);
    tokio::pin!(delay);
    loop {
        tokio::select! {
            accepted = listener.accept() => accept(accepted),
            () = &mut delay => break,
        }
    }
    drop(listener);
    tracing::info!("gateway draining");
    if !drain.finish(DRAIN_LIMIT).await {
        tracing::warn!(limit = ?DRAIN_LIMIT, "requests still running after the drain limit; stopping anyway");
    }
    flush_analytics(&http, &cfg, &shared).await;
    flush_access_logs(&http, &cfg, &shared).await;
    flush_http_logs(&http, &cfg, &shared).await;
    flush_trace_spans(&http, &cfg, &shared).await;
    shared.ai.flush_all(&http, &cfg.api_url, &cfg.internal_token).await;
    for t in tasks {
        t.abort();
    }
    Ok(())
}

async fn refresh_routes(
    http: &reqwest::Client,
    cfg: &GatewayConfig,
    shared: &Shared,
    etag: &mut Option<String>,
) -> Result<()> {
    let mut req = http.get(format!("{}/internal/v1/routes", cfg.api_url)).bearer_auth(&cfg.internal_token);
    if let Some(e) = etag.as_ref() {
        req = req.header("if-none-match", e);
    }
    let resp = req.send().await?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(());
    }
    let resp = resp.error_for_status()?;
    let new_etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
    #[derive(serde::Deserialize)]
    struct Table {
        routes: Vec<Route>,
        #[serde(default)]
        patterns: Vec<selvedge_store::zones::PatternRoute>,
        #[serde(default)]
        access: crate::access::GatewayAccessTable,
        #[serde(default)]
        governance: selvedge_store::quotas::GatewayGovernance,
        #[serde(default)]
        edge: selvedge_store::edge::GatewayEdgeTable,
        #[serde(default)]
        trace_configs: Vec<(String, String, f64)>,
    }
    let table: Table = resp.json().await?;
    let map = table.routes.into_iter().map(|r| (r.hostname.clone(), r)).collect();
    *shared.routes.write().expect("poisoned") = map;
    *shared.patterns.write().expect("poisoned") = table.patterns;
    *shared.access.write().expect("poisoned") = table.access;
    shared.buckets.write().expect("poisoned").retain(|k, _| table.governance.rate_limits.contains_key(k));
    *shared.governance.write().expect("poisoned") = table.governance;
    shared.cache.apply_purges(&table.edge.purges);
    let active_rule_ids: HashSet<String> =
        table.edge.rules.values().flat_map(|v| v.iter().map(|r| r.id.clone())).collect();
    shared
        .rule_buckets
        .write()
        .expect("poisoned")
        .retain(|k, _| k.split(':').next().is_some_and(|id| active_rule_ids.contains(id)));
    *shared.edge.write().expect("poisoned") = table.edge;
    *shared.trace_configs.write().expect("poisoned") =
        table.trace_configs.into_iter().map(|(a, s, r)| ((a, s), r)).collect();
    *etag = new_etag;
    shared.routes_loaded.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

async fn runner_addresses(cfg: &GatewayConfig) -> Vec<String> {
    match &cfg.runners {
        Runners::Static(list) => list.clone(),
        Runners::Dns { host, port } => match tokio::net::lookup_host((host.as_str(), *port)).await {
            Ok(addrs) => addrs.map(|a| a.to_string()).collect(),
            Err(e) => {
                tracing::warn!(%host, error = %e, "resolving runners failed");
                vec![]
            }
        },
    }
}

async fn check_runners(http: &reqwest::Client, cfg: &GatewayConfig, shared: &Shared) {
    let addrs: HashSet<String> = runner_addresses(cfg).await.into_iter().collect();
    let checks = addrs.into_iter().map(|addr| {
        let http = http.clone();
        async move {
            let ok = http
                .get(format!("{}://{addr}/healthz", crate::tls::scheme()))
                .timeout(Duration::from_secs(1))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());
            ok.then_some(addr)
        }
    });
    let mut healthy: Vec<String> = futures::future::join_all(checks).await.into_iter().flatten().collect();
    healthy.sort();
    crate::metrics::GATEWAY_HEALTHY_RUNNERS.set(&[], healthy.len() as i64);
    if !healthy.is_empty() {
        shared.runners_seen.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let mut current = shared.healthy.write().expect("poisoned");
    if *current != healthy {
        tracing::info!(runners = ?healthy, "healthy runners changed");
        *current = healthy;
    }
}

/// The runners for a routing key, best first (rendezvous hashing).
pub fn rank(key: &str, runners: &[String]) -> Vec<String> {
    let mut scored: Vec<_> = runners
        .iter()
        .map(|r| {
            let mut h = Sha256::new();
            h.update(key.as_bytes());
            h.update([0]);
            h.update(r.as_bytes());
            (h.finalize(), r.clone())
        })
        .collect();
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    scored.into_iter().map(|(_, r)| r).collect()
}

/// Routing hash key: per-worker for user scripts so different workers of one
/// account spread across runners; per-account for reserved system services
/// (`selvedge-d1`, `selvedge-workflows`, `selvedge-events`).
pub fn route_key(account: &str, service: &str) -> String {
    if service.is_empty() || service.starts_with(selvedge_core::ids::RESERVED_SCRIPT_PREFIX) {
        account.to_owned()
    } else {
        format!("{account}\0{service}")
    }
}

/// Orders healthy runners for `key` using rendezvous hashing with bounded-load
/// dynamic scale-out:
/// - Normally routes within the top `base_replicas` runners, picking the runner
///   with the fewest in-flight requests (random tie-breaking keeps the set warm).
/// - When `scale_threshold > 0` and every runner in the current active set has
///   at least `scale_threshold` in-flight requests, dynamically expands the
///   active set to include additional ranked runners so hot workers scale out
///   across the runner fleet automatically.
/// - Remaining ranked runners follow as connection-failure fallbacks.
fn select_runners(
    key: &str,
    healthy: &[String],
    base_replicas: usize,
    scale_threshold: usize,
    inflight: &InflightTracker,
) -> (Vec<String>, bool) {
    let mut ranked = rank(key, healthy);
    if ranked.is_empty() {
        return (ranked, false);
    }
    let base = base_replicas.clamp(1, ranked.len());
    let mut active_set = base;
    if scale_threshold > 0 {
        while active_set < ranked.len()
            && ranked[..active_set].iter().all(|r| inflight.count(key, r) >= scale_threshold)
        {
            active_set += 1;
        }
    }
    let scaled_out = active_set > base;

    // Order the active set by least in-flight requests, breaking ties randomly
    // so idle/equal-load traffic spreads evenly and keeps the base set warm.
    let mut active: Vec<(usize, u64, String)> = ranked[..active_set]
        .iter()
        .map(|r| (inflight.count(key, r), rand::random::<u64>(), r.clone()))
        .collect();
    active.sort_by_key(|(load, tie, _)| (*load, *tie));
    for (slot, (_, _, addr)) in ranked[..active_set].iter_mut().zip(active) {
        *slot = addr;
    }
    (ranked, scaled_out)
}

fn hostname(req: &Request<Incoming>) -> Option<String> {
    let host =
        req.headers().get(http::header::HOST).and_then(|v| v.to_str().ok()).or_else(|| req.uri().host())?;
    // Strip a port, keeping IPv6 literals intact.
    let host = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(rest),
        None => host.split(':').next().unwrap_or(host),
    };
    Some(host.trim_end_matches('.').to_ascii_lowercase())
}

async fn handle(
    http: &reqwest::Client,
    cfg: &GatewayConfig,
    shared: &Shared,
    peer: SocketAddr,
    req: Request<Incoming>,
    internal_listener: bool,
) -> Response<Body> {
    if req.uri().path() == "/__selvedge/healthz" {
        if shared.draining.load(std::sync::atomic::Ordering::SeqCst) {
            return proxy::full(StatusCode::SERVICE_UNAVAILABLE, "draining");
        }
        return proxy::full(StatusCode::OK, "ok");
    }
    if req.uri().path() == "/__selvedge/readyz" {
        if shared.ready() {
            return proxy::full(StatusCode::OK, "ok");
        }
        let why =
            if shared.draining.load(std::sync::atomic::Ordering::SeqCst) { "draining" } else { "starting" };
        return proxy::full(StatusCode::SERVICE_UNAVAILABLE, why);
    }
    let start = std::time::Instant::now();
    let resp = route(http, cfg, shared, peer, req, internal_listener, start).await;
    crate::metrics::request("gateway", resp.status(), start.elapsed());
    resp
}

async fn route(
    http: &reqwest::Client,
    cfg: &GatewayConfig,
    shared: &Shared,
    peer: SocketAddr,
    mut req: Request<Incoming>,
    internal_listener: bool,
    start: std::time::Instant,
) -> Response<Body> {
    // Platform components (the API) may name the account and script directly.
    let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    // With mTLS, direct routing needs the internal listener (and so a
    // platform certificate) as well as the token.
    let internal = (internal_listener || crate::tls::get().is_none())
        && header(TOKEN_HEADER)
            .is_some_and(|t| crate::constant_time_eq(t.as_bytes(), cfg.internal_token.as_bytes()));
    let direct = match (internal, header(ACCOUNT_HEADER), header(SCRIPT_HEADER)) {
        (true, Some(account), Some(service)) => {
            account.parse().ok().map(|account_id| Route { hostname: String::new(), account_id, service })
        }
        _ => None,
    };
    let event_script = if internal { header(EVENT_SCRIPT_HEADER) } else { None };

    // Snapshot client-supplied Access credentials before stripping spoofable headers.
    let raw_host_header = header("host");
    let access_client_id = header("cf-access-client-id");
    let access_client_secret = header("cf-access-client-secret");
    let access_jwt_presented =
        cookie_value(req.headers(), "CF_Authorization").or_else(|| header("cf-access-jwt-assertion"));
    let req_host = hostname(&req);

    // Handle built-in `/cdn-cgi/access/*` endpoints on any host protected by Access
    // (including AI Gateway hosts with Selvedge Access enabled).
    if direct.is_none()
        && let Some(host) = req_host.as_deref()
        && req.uri().path().starts_with("/cdn-cgi/access/")
        && let Some(resp) = handle_access_builtin(cfg, shared, host, &req)
    {
        return resp;
    }

    // Dispatch AI Gateway traffic: either dedicated AI Gateway host (`SELVEDGE_AI_GATEWAY_HOST`)
    // or internal `env.AI` / `env.AI.gateway(id)` calls from runner agents (RFC 0014).
    let ai_internal = internal && req.headers().contains_key(crate::ai_gateway::AI_INTERNAL_HEADER);
    if ai_internal || shared.ai.matches_host(req_host.as_deref()) {
        if !ai_internal {
            // Strip client-spoofable Access identity headers before entering AI Gateway;
            // verified identity is computed exclusively from signed JWT / Service Token below.
            req.headers_mut().remove("cf-access-authenticated-user-email");
            req.headers_mut().remove("cf-access-jwt-assertion");
        }
        let access_ctx = crate::ai_gateway::AiAccessContext {
            table: shared.access.read().expect("poisoned").clone(),
            host: req_host.clone(),
            client_ip: peer.ip(),
            client_id: access_client_id,
            client_secret: access_client_secret,
            jwt_presented: access_jwt_presented,
        };
        return crate::ai_gateway::handle(
            shared.ai.clone(),
            &shared.cache,
            req,
            ai_internal,
            Some(access_ctx),
        )
        .await;
    }

    let route = match direct {
        Some(r) => r,
        None => {
            let Some(host) = req_host.clone() else {
                return proxy::full(StatusCode::BAD_REQUEST, "missing Host header");
            };
            let exact = shared.routes.read().expect("poisoned").get(&host).cloned();
            let route = exact.or_else(|| {
                let patterns = shared.patterns.read().expect("poisoned");
                let i = selvedge_core::routes::best(
                    patterns.iter().map(|p| p.pattern.as_str()),
                    &host,
                    req.uri().path(),
                )?;
                let p = &patterns[i];
                // A route without a script: matching requests skip Workers.
                (!p.service.is_empty()).then(|| Route {
                    hostname: host.clone(),
                    account_id: p.account_id.clone(),
                    service: p.service.clone(),
                })
            });
            let Some(route) = route else {
                return proxy::full(
                    StatusCode::NOT_FOUND,
                    "There is nothing here yet. (Selvedge: no Worker is routed for this hostname)",
                );
            };
            route
        }
    };

    // Enforce account suspension and per-account rate limits on external traffic (RFC 0006).
    let mut rate_limit_headers: Option<(u32, u32)> = None;
    if !internal {
        let account_key = route.account_id.as_str();
        let (suspended, rpm) = {
            let gov = shared.governance.read().expect("poisoned");
            (gov.suspended.get(account_key).cloned(), gov.rate_limits.get(account_key).copied())
        };
        if let Some(reason) = suspended {
            crate::metrics::GATEWAY_SUSPENDED_BLOCKED.inc(&[]);
            let msg = match reason.as_deref().filter(|s| !s.is_empty()) {
                Some(r) => format!("Account suspended: {r}"),
                None => "Account suspended".to_owned(),
            };
            let mut resp = proxy::full(StatusCode::FORBIDDEN, msg);
            resp.headers_mut().insert("x-selvedge-suspended", HeaderValue::from_static("1"));
            record_analytics(
                shared,
                account_key,
                &route.service,
                resp.status(),
                start.elapsed(),
                false,
                false,
            );
            return resp;
        }
        if let Some(limit) = rpm.filter(|&n| n > 0) {
            let decision = {
                let mut buckets = shared.buckets.write().expect("poisoned");
                let now = std::time::Instant::now();
                buckets
                    .entry(account_key.to_owned())
                    .or_insert_with(|| TokenBucket::new(limit, now))
                    .take(limit, now)
            };
            match decision {
                Ok(remaining) => rate_limit_headers = Some((limit, remaining)),
                Err(retry_after) => {
                    crate::metrics::GATEWAY_RATE_LIMITED.inc(&[]);
                    let mut resp = proxy::full(StatusCode::TOO_MANY_REQUESTS, "Account rate limit exceeded");
                    let h = resp.headers_mut();
                    if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
                        h.insert(http::header::RETRY_AFTER, v);
                    }
                    if let Ok(v) = HeaderValue::from_str(&limit.to_string()) {
                        h.insert("x-ratelimit-limit", v);
                    }
                    h.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
                    record_analytics(
                        shared,
                        account_key,
                        &route.service,
                        resp.status(),
                        start.elapsed(),
                        true,
                        false,
                    );
                    return resp;
                }
            }
        }
    }

    let version = req.version();
    let method = req.method().clone();
    let req_path_and_query =
        req.uri().path_and_query().map(|pq| pq.as_str().to_owned()).unwrap_or_else(|| "/".into());
    let req_path = req.uri().path().to_owned();
    let req_query = req.uri().query().map(str::to_owned);
    let accept_html = req
        .headers()
        .get(http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/html"));

    let headers = req.headers_mut();
    proxy::strip_internal(headers);
    if !internal {
        // Never allow external clients to spoof verified Access identity headers.
        headers.remove("cf-access-jwt-assertion");
        headers.remove("cf-access-authenticated-user-email");
        headers.remove("cf-access-client-secret");
    }
    let client_ip = if cfg.trust_forwarded {
        headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(|v| v.trim().to_owned())
            .unwrap_or_else(|| peer.ip().to_string())
    } else {
        headers.remove("x-forwarded-proto");
        peer.ip().to_string()
    };
    if let Ok(v) = HeaderValue::from_str(&client_ip) {
        headers.insert("cf-connecting-ip", v.clone());
        headers.insert("x-real-ip", v);
    }
    if !headers.contains_key("x-forwarded-proto") {
        headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    }
    let proto = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).unwrap_or("http").to_owned();
    let parsed_ip = client_ip.parse::<std::net::IpAddr>().ok();
    let cf_val = request_cf(cfg, &shared.geoip, parsed_ip, version, headers);
    let cf_country = cf_val.get("country").and_then(|v| v.as_str()).map(str::to_owned);
    let req_headers_snap = headers.clone();

    // Snapshot account Edge Rules, Cache Purge state, and HTTP Logpush opt-in (RFC 0011).
    let (account_rules, purge_state, logpush_enabled) = if !internal {
        let edge = shared.edge.read().expect("poisoned");
        let acct = route.account_id.as_str();
        (
            edge.rules.get(acct).cloned().unwrap_or_default(),
            edge.purges.get(acct).cloned(),
            edge.http_logpush_accounts.iter().any(|a| a == acct),
        )
    } else {
        (Vec::new(), None, false)
    };

    // Execute Gateway Edge Rules: WAF -> Rate Limit -> Redirect -> Header Transform (RFC 0011).
    let mut resp_set_headers: Vec<(String, String)> = Vec::new();
    let mut resp_remove_headers: Vec<String> = Vec::new();
    if !internal
        && !account_rules.is_empty()
        && let Some(host) = req_host.as_deref()
    {
        let match_ctx = crate::edge_rules::MatchContext {
            host,
            path: &req_path,
            method: method.as_str(),
            client_ip: parsed_ip,
            country: cf_country.as_deref(),
            headers: &req_headers_snap,
        };
        // Phase 1: WAF
        for rule in
            crate::edge_rules::rules_for_phase(&account_rules, selvedge_store::edge::EdgeRulePhase::Waf)
        {
            if !crate::edge_rules::rule_matches(&rule.matcher, &match_ctx) {
                continue;
            }
            match &rule.action {
                selvedge_store::edge::EdgeRuleAction::Allow {} => break,
                selvedge_store::edge::EdgeRuleAction::Block { status, body } => {
                    let code = StatusCode::from_u16(*status).unwrap_or(StatusCode::FORBIDDEN);
                    let mut resp =
                        proxy::full(code, body.clone().unwrap_or_else(|| "Blocked by Edge WAF".into()));
                    if let Ok(v) = HeaderValue::from_str(&rule.name) {
                        resp.headers_mut().insert("x-selvedge-waf-rule", v);
                    }
                    record_analytics(
                        shared,
                        route.account_id.as_str(),
                        &route.service,
                        resp.status(),
                        start.elapsed(),
                        false,
                        false,
                    );
                    if logpush_enabled {
                        record_http_log(
                            shared,
                            &route,
                            host,
                            method.as_str(),
                            &req_path,
                            resp.status(),
                            start.elapsed(),
                            &client_ip,
                            cf_country.as_deref(),
                            None,
                            Some(&rule.name),
                            false,
                            false,
                        );
                    }
                    return resp;
                }
                _ => {}
            }
        }
        // Phase 2: Route-level Rate Limit
        for rule in
            crate::edge_rules::rules_for_phase(&account_rules, selvedge_store::edge::EdgeRulePhase::RateLimit)
        {
            if !crate::edge_rules::rule_matches(&rule.matcher, &match_ctx) {
                continue;
            }
            if let selvedge_store::edge::EdgeRuleAction::RateLimit { requests_per_minute, key_by } =
                &rule.action
            {
                let bucket_key = match key_by.as_str() {
                    "account" => format!("{}:acct", rule.id),
                    "ip_path" => format!("{}:{client_ip}:{req_path}", rule.id),
                    _ => format!("{}:{client_ip}", rule.id),
                };
                let decision = {
                    let mut buckets = shared.rule_buckets.write().expect("poisoned");
                    if buckets.len() > 20_000 && !buckets.contains_key(&bucket_key) {
                        buckets.clear();
                    }
                    let now = std::time::Instant::now();
                    buckets
                        .entry(bucket_key)
                        .or_insert_with(|| TokenBucket::new(*requests_per_minute, now))
                        .take(*requests_per_minute, now)
                };
                match decision {
                    Ok(rem) => rate_limit_headers = Some((*requests_per_minute, rem)),
                    Err(retry_after) => {
                        crate::metrics::GATEWAY_RATE_LIMITED.inc(&[]);
                        let mut resp = proxy::full(StatusCode::TOO_MANY_REQUESTS, "Edge rate limit exceeded");
                        let h = resp.headers_mut();
                        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
                            h.insert(http::header::RETRY_AFTER, v);
                        }
                        if let Ok(v) = HeaderValue::from_str(&requests_per_minute.to_string()) {
                            h.insert("x-ratelimit-limit", v);
                        }
                        h.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
                        record_analytics(
                            shared,
                            route.account_id.as_str(),
                            &route.service,
                            resp.status(),
                            start.elapsed(),
                            true,
                            false,
                        );
                        if logpush_enabled {
                            record_http_log(
                                shared,
                                &route,
                                host,
                                method.as_str(),
                                &req_path,
                                resp.status(),
                                start.elapsed(),
                                &client_ip,
                                cf_country.as_deref(),
                                None,
                                Some(&rule.name),
                                true,
                                false,
                            );
                        }
                        return resp;
                    }
                }
            }
        }
        // Phase 3: Redirect Rules
        for rule in
            crate::edge_rules::rules_for_phase(&account_rules, selvedge_store::edge::EdgeRulePhase::Redirect)
        {
            if !crate::edge_rules::rule_matches(&rule.matcher, &match_ctx) {
                continue;
            }
            if let selvedge_store::edge::EdgeRuleAction::Redirect {
                target_url,
                status_code,
                preserve_query,
            } = &rule.action
            {
                let loc = crate::edge_rules::build_redirect_location(
                    target_url,
                    req_query.as_deref(),
                    *preserve_query,
                );
                let code = StatusCode::from_u16(*status_code).unwrap_or(StatusCode::FOUND);
                let mut resp = proxy::full(code, "");
                if let Ok(v) = HeaderValue::from_str(&loc) {
                    resp.headers_mut().insert(http::header::LOCATION, v);
                }
                record_analytics(
                    shared,
                    route.account_id.as_str(),
                    &route.service,
                    resp.status(),
                    start.elapsed(),
                    false,
                    false,
                );
                if logpush_enabled {
                    record_http_log(
                        shared,
                        &route,
                        host,
                        method.as_str(),
                        &req_path,
                        resp.status(),
                        start.elapsed(),
                        &client_ip,
                        cf_country.as_deref(),
                        None,
                        None,
                        false,
                        false,
                    );
                }
                return resp;
            }
        }
        // Phase 4: Header Transforms
        for rule in
            crate::edge_rules::rules_for_phase(&account_rules, selvedge_store::edge::EdgeRulePhase::Transform)
        {
            if !crate::edge_rules::rule_matches(&rule.matcher, &match_ctx) {
                continue;
            }
            if let selvedge_store::edge::EdgeRuleAction::Transform {
                set_request_headers,
                remove_request_headers,
                set_response_headers,
                remove_response_headers,
            } = &rule.action
            {
                for name in remove_request_headers {
                    if let Ok(hn) = http::header::HeaderName::from_bytes(name.as_bytes()) {
                        headers.remove(hn);
                    }
                }
                for (name, val) in set_request_headers {
                    if let (Ok(hn), Ok(hv)) =
                        (http::header::HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(val))
                    {
                        headers.insert(hn, hv);
                    }
                }
                for name in remove_response_headers {
                    resp_remove_headers.push(name.clone());
                }
                for (name, val) in set_response_headers {
                    resp_set_headers.push((name.clone(), val.clone()));
                }
            }
        }
    }

    // Enforce Selvedge Access policies on external requests (RFC 0005).
    let mut access_cacheable = true;
    if !internal && let Some(host) = req_host.as_deref() {
        match enforce_access(
            http,
            cfg,
            shared,
            AccessReq {
                account_id: route.account_id.as_str(),
                host,
                host_header: raw_host_header.as_deref().unwrap_or(host),
                proto: &proto,
                method: &method,
                path: &req_path,
                path_and_query: &req_path_and_query,
                accept_html,
                client_ip: &client_ip,
                country: cf_country.as_deref(),
                client_id: access_client_id.as_deref(),
                client_secret: access_client_secret.as_deref(),
                jwt_presented: access_jwt_presented.as_deref(),
            },
        )
        .await
        {
            AccessDecision::Allow(injected) => {
                if injected.jwt.is_some() || injected.email.is_some() || injected.client_id.is_some() {
                    access_cacheable = false;
                }
                if let Some(jwt) = injected.jwt
                    && let Ok(v) = HeaderValue::from_str(&jwt)
                {
                    headers.insert("cf-access-jwt-assertion", v);
                }
                if let Some(email) = injected.email
                    && let Ok(v) = HeaderValue::from_str(&email)
                {
                    headers.insert("cf-access-authenticated-user-email", v);
                }
                if let Some(cid) = injected.client_id
                    && let Ok(v) = HeaderValue::from_str(&cid)
                {
                    headers.insert("cf-access-client-id", v);
                }
            }
            AccessDecision::Respond(resp) => {
                let denied = matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
                record_analytics(
                    shared,
                    route.account_id.as_str(),
                    &route.service,
                    resp.status(),
                    start.elapsed(),
                    false,
                    denied,
                );
                if logpush_enabled {
                    record_http_log(
                        shared,
                        &route,
                        host,
                        method.as_str(),
                        &req_path,
                        resp.status(),
                        start.elapsed(),
                        &client_ip,
                        cf_country.as_deref(),
                        None,
                        None,
                        false,
                        denied,
                    );
                }
                return resp;
            }
        }
    }

    // Check Gateway HTTP Edge Cache before forwarding to runners (RFC 0011).
    let req_cache_allowed = !internal
        && access_cacheable
        && shared.cache.enabled()
        && crate::edge_cache::request_allows_cache(&method, &req_headers_snap);
    let edge_cache_key = req_cache_allowed.then(|| crate::edge_cache::CacheKey {
        account: route.account_id.as_str().to_owned(),
        namespace: "edge".into(),
        host: req_host.clone().unwrap_or_default(),
        path_and_query: req_path_and_query.clone(),
    });
    if let Some(ref key) = edge_cache_key
        && let Some((status, cached_headers, body, age)) = shared.cache.get(key, purge_state.as_ref())
    {
        let body_out = if method == http::Method::HEAD { bytes::Bytes::new() } else { body };
        let mut r = Response::builder()
            .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
            .body(http_body_util::BodyExt::boxed(http_body_util::BodyExt::map_err(
                http_body_util::Full::new(body_out),
                |e| match e {},
            )))
            .unwrap_or_else(|_| proxy::full(StatusCode::INTERNAL_SERVER_ERROR, "cache build error"));
        for (k, v) in cached_headers {
            if let (Ok(hn), Ok(hv)) =
                (http::header::HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v))
            {
                r.headers_mut().append(hn, hv);
            }
        }
        r.headers_mut().insert("cf-cache-status", HeaderValue::from_static("HIT"));
        if let Ok(v) = HeaderValue::from_str(&age.to_string()) {
            r.headers_mut().insert(http::header::AGE, v);
        }
        apply_response_transforms(r.headers_mut(), &resp_remove_headers, &resp_set_headers);
        apply_rate_limit_headers(r.headers_mut(), rate_limit_headers);
        record_analytics(
            shared,
            route.account_id.as_str(),
            &route.service,
            r.status(),
            start.elapsed(),
            false,
            false,
        );
        if logpush_enabled {
            record_http_log(
                shared,
                &route,
                req_host.as_deref().unwrap_or(""),
                method.as_str(),
                &req_path,
                r.status(),
                start.elapsed(),
                &client_ip,
                cf_country.as_deref(),
                Some("HIT"),
                None,
                false,
                false,
            );
        }
        return r;
    }

    let (Ok(account), Ok(script), Ok(token)) = (
        HeaderValue::from_str(route.account_id.as_str()),
        HeaderValue::from_str(&route.service),
        HeaderValue::from_str(&cfg.internal_token),
    ) else {
        return proxy::full(StatusCode::INTERNAL_SERVER_ERROR, "bad route");
    };
    let trace_sample_rate = shared
        .trace_configs
        .read()
        .expect("poisoned")
        .get(&(route.account_id.as_str().to_owned(), route.service.clone()))
        .copied();
    let incoming_tp = headers.get("traceparent").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let trace_ctx = crate::workers_obs::start_gateway_trace(incoming_tp.as_deref(), trace_sample_rate);
    let trace_start_us = crate::workers_obs::now_unix_us();
    if let Ok(v) = HeaderValue::from_str(&trace_ctx.to_header()) {
        headers.insert(crate::workers_obs::TRACEPARENT_HEADER, v);
    }
    headers.insert(ACCOUNT_HEADER, account);
    headers.insert(SCRIPT_HEADER, script);
    if let Some(ev) = &event_script
        && let Ok(v) = HeaderValue::from_str(ev)
    {
        headers.insert(EVENT_SCRIPT_HEADER, v);
    }
    headers.insert(TOKEN_HEADER, token);
    // `request.cf`: what the gateway knows, and what the load balancer's
    // headers say (`--cf-header`).
    let cf = cf_val.to_string();
    if let Ok(v) = HeaderValue::from_str(&cf) {
        headers.insert(selvedge_workerd::render::CF_HEADER, v);
    }

    let healthy = shared.healthy.read().expect("poisoned").clone();
    let rkey = route_key(route.account_id.as_str(), event_script.as_deref().unwrap_or(&route.service));
    let (ranked, scaled_out) =
        select_runners(&rkey, &healthy, cfg.replicas, cfg.scale_inflight_threshold, &shared.inflight);
    if ranked.is_empty() {
        let resp = proxy::full(StatusCode::SERVICE_UNAVAILABLE, "no runners available");
        if !internal {
            record_analytics(
                shared,
                route.account_id.as_str(),
                &route.service,
                resp.status(),
                start.elapsed(),
                false,
                false,
            );
        }
        return resp;
    }
    if scaled_out {
        crate::metrics::GATEWAY_SCALE_OUT_REQUESTS.inc(&[]);
    }

    let mut req = req.map(http_body_util::BodyExt::boxed);
    for addr in &ranked {
        let _inflight_guard = shared.inflight.acquire(&rkey, addr);
        match proxy::POOL.request(addr, crate::tls::Role::Runner, req).await {
            Ok(mut r) => {
                apply_response_transforms(r.headers_mut(), &resp_remove_headers, &resp_set_headers);
                apply_rate_limit_headers(r.headers_mut(), rate_limit_headers);

                let mut cache_status: Option<&'static str> = None;
                if !internal && shared.cache.enabled() {
                    let ttl = edge_cache_key.as_ref().and_then(|_| {
                        crate::edge_cache::gateway_response_ttl(
                            &req_headers_snap,
                            r.status().as_u16(),
                            r.headers(),
                        )
                    });
                    let len_ok = r
                        .headers()
                        .get(http::header::CONTENT_LENGTH)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<usize>().ok())
                        .is_none_or(|n| n <= crate::edge_cache::MAX_CACHE_OBJECT_BYTES);
                    if let (Some(key), Some(ttl)) = (edge_cache_key, ttl)
                        && method == http::Method::GET
                        && len_ok
                    {
                        let (parts, body) = r.into_parts();
                        match http_body_util::BodyExt::collect(http_body_util::Limited::new(
                            body,
                            crate::edge_cache::MAX_CACHE_OBJECT_BYTES,
                        ))
                        .await
                        {
                            Ok(collected) => {
                                let bytes = collected.to_bytes();
                                let stored_headers: Vec<(String, String)> = parts
                                    .headers
                                    .iter()
                                    .filter_map(|(k, v)| {
                                        let name = k.as_str();
                                        if crate::edge_cache::is_hop_by_hop_header(name) {
                                            return None;
                                        }
                                        v.to_str().ok().map(|s| (name.to_owned(), s.to_owned()))
                                    })
                                    .collect();
                                let epoch = crate::edge_cache::effective_purge_epoch(purge_state.as_ref());
                                shared.cache.put(
                                    key,
                                    parts.status.as_u16(),
                                    stored_headers,
                                    bytes.clone(),
                                    ttl,
                                    epoch,
                                );
                                let mut rebuilt = Response::from_parts(
                                    parts,
                                    http_body_util::BodyExt::boxed(http_body_util::BodyExt::map_err(
                                        http_body_util::Full::new(bytes),
                                        |e| match e {},
                                    )),
                                );
                                rebuilt
                                    .headers_mut()
                                    .insert("cf-cache-status", HeaderValue::from_static("MISS"));
                                cache_status = Some("MISS");
                                r = rebuilt;
                            }
                            Err(_) => {
                                let mut err_resp =
                                    proxy::full(StatusCode::BAD_GATEWAY, "cacheable response exceeded 2 MiB");
                                err_resp
                                    .headers_mut()
                                    .insert("cf-cache-status", HeaderValue::from_static("BYPASS"));
                                cache_status = Some("BYPASS");
                                r = err_resp;
                            }
                        }
                    } else {
                        let st = if !req_cache_allowed { "BYPASS" } else { "DYNAMIC" };
                        r.headers_mut().insert("cf-cache-status", HeaderValue::from_static(st));
                        cache_status = Some(st);
                    }
                }

                if !internal {
                    if trace_ctx.sampled {
                        record_trace_span(
                            shared,
                            selvedge_store::workers_obs::WorkerTraceSpanInput {
                                trace_id: trace_ctx.trace_id.clone(),
                                span_id: trace_ctx.span_id.clone(),
                                parent_span_id: trace_ctx.parent_span_id.clone(),
                                account_id: route.account_id.as_str().to_owned(),
                                script_name: route.service.clone(),
                                service_name: "gateway".into(),
                                operation: format!("{} {}", method.as_str(), req_path),
                                status_code: if r.status().is_server_error() {
                                    "error".into()
                                } else {
                                    "ok".into()
                                },
                                start_time_us: trace_start_us,
                                duration_us: start.elapsed().as_micros() as i64,
                                attributes: serde_json::json!({
                                    "http.request.method": method.as_str(),
                                    "url.path": req_path,
                                    "server.address": req_host.as_deref().unwrap_or(""),
                                    "http.response.status_code": r.status().as_u16(),
                                    "cf.cache_status": cache_status.unwrap_or("DYNAMIC"),
                                }),
                            },
                        );
                    }
                    record_analytics(
                        shared,
                        route.account_id.as_str(),
                        &route.service,
                        r.status(),
                        start.elapsed(),
                        false,
                        false,
                    );
                    if logpush_enabled {
                        record_http_log(
                            shared,
                            &route,
                            req_host.as_deref().unwrap_or(""),
                            method.as_str(),
                            &req_path,
                            r.status(),
                            start.elapsed(),
                            &client_ip,
                            cf_country.as_deref(),
                            cache_status,
                            None,
                            false,
                            false,
                        );
                    }
                }
                return r;
            }
            Err(proxy::Failed::Sent(e)) => {
                crate::metrics::GATEWAY_RUNNER_ERRORS.inc(&["failed"]);
                tracing::warn!(runner = %addr, error = %e, "runner request failed");
                let resp = proxy::full(StatusCode::BAD_GATEWAY, "Worker unavailable");
                if !internal {
                    if trace_ctx.sampled {
                        record_trace_span(
                            shared,
                            selvedge_store::workers_obs::WorkerTraceSpanInput {
                                trace_id: trace_ctx.trace_id.clone(),
                                span_id: trace_ctx.span_id.clone(),
                                parent_span_id: trace_ctx.parent_span_id.clone(),
                                account_id: route.account_id.as_str().to_owned(),
                                script_name: route.service.clone(),
                                service_name: "gateway".into(),
                                operation: format!("{} {}", method.as_str(), req_path),
                                status_code: "error".into(),
                                start_time_us: trace_start_us,
                                duration_us: start.elapsed().as_micros() as i64,
                                attributes: serde_json::json!({
                                    "http.request.method": method.as_str(),
                                    "url.path": req_path,
                                    "server.address": req_host.as_deref().unwrap_or(""),
                                    "http.response.status_code": resp.status().as_u16(),
                                }),
                            },
                        );
                    }
                    record_analytics(
                        shared,
                        route.account_id.as_str(),
                        &route.service,
                        resp.status(),
                        start.elapsed(),
                        false,
                        false,
                    );
                }
                return resp;
            }
            Err(proxy::Failed::NotSent(r, e)) => {
                crate::metrics::GATEWAY_RUNNER_ERRORS.inc(&["unreachable"]);
                tracing::warn!(runner = %addr, error = %e, "runner unreachable; trying the next");
                shared.healthy.write().expect("poisoned").retain(|r| r != addr);
                req = *r;
            }
        }
    }
    let resp = proxy::full(StatusCode::SERVICE_UNAVAILABLE, "no runners reachable");
    if !internal {
        record_analytics(
            shared,
            route.account_id.as_str(),
            &route.service,
            resp.status(),
            start.elapsed(),
            false,
            false,
        );
    }
    resp
}

const ANALYTICS_MAX_KEYS: usize = 10_000;
const ACCESS_LOG_MAX_BUFFERED: usize = 2_000;
const HTTP_LOG_MAX_BUFFERED: usize = 2_000;
const TRACE_SPANS_MAX_BUFFERED: usize = 4_000;

fn record_trace_span(shared: &Shared, span: selvedge_store::workers_obs::WorkerTraceSpanInput) {
    let mut buf = shared.trace_spans.lock().expect("poisoned");
    if buf.len() >= TRACE_SPANS_MAX_BUFFERED {
        crate::metrics::OBSERVABILITY_DROPPED.inc(&["queue_full"]);
        return;
    }
    buf.push(span);
}

async fn flush_trace_spans(http: &reqwest::Client, cfg: &GatewayConfig, shared: &Shared) {
    let batch = {
        let mut buf = shared.trace_spans.lock().expect("poisoned");
        if buf.is_empty() {
            return;
        }
        std::mem::take(&mut *buf)
    };
    let resp = http
        .post(format!("{}/internal/v1/observability/ingest-spans", cfg.api_url))
        .bearer_auth(&cfg.internal_token)
        .json(&batch)
        .send()
        .await;
    if let Err(e) = resp.and_then(|r| r.error_for_status().map(|_| ())) {
        tracing::debug!(
            error = %format!("{e:#}"),
            count = batch.len(),
            "flushing gateway trace spans failed; dropping batch"
        );
    }
}

fn apply_response_transforms(
    headers: &mut http::HeaderMap,
    remove_headers: &[String],
    set_headers: &[(String, String)],
) {
    for name in remove_headers {
        if let Ok(hn) = http::header::HeaderName::from_bytes(name.as_bytes()) {
            headers.remove(hn);
        }
    }
    for (name, val) in set_headers {
        if let (Ok(hn), Ok(hv)) =
            (http::header::HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(val))
        {
            headers.insert(hn, hv);
        }
    }
}

fn apply_rate_limit_headers(headers: &mut http::HeaderMap, rate_limit_headers: Option<(u32, u32)>) {
    if let Some((limit, remaining)) = rate_limit_headers {
        if let Ok(v) = HeaderValue::from_str(&limit.to_string()) {
            headers.insert("x-ratelimit-limit", v);
        }
        if let Ok(v) = HeaderValue::from_str(&remaining.to_string()) {
            headers.insert("x-ratelimit-remaining", v);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record_http_log(
    shared: &Shared,
    route: &Route,
    host: &str,
    method: &str,
    path: &str,
    status: StatusCode,
    took: Duration,
    client_ip: &str,
    country: Option<&str>,
    cache_status: Option<&str>,
    waf_rule: Option<&str>,
    rate_limited: bool,
    access_denied: bool,
) {
    let entry = crate::observability::HttpRequestLog {
        timestamp: chrono::Utc::now().to_rfc3339(),
        account_id: route.account_id.as_str().to_owned(),
        script: route.service.clone(),
        host: host.to_owned(),
        method: method.to_owned(),
        path: path.to_owned(),
        status: status.as_u16(),
        duration_ms: took.as_millis() as u64,
        client_ip: client_ip.to_owned(),
        country: country.map(str::to_owned),
        cache_status: cache_status.map(str::to_owned),
        waf_rule: waf_rule.map(str::to_owned),
        rate_limited,
        access_denied,
    };
    let mut buf = shared.http_logs.lock().expect("poisoned");
    if buf.len() >= HTTP_LOG_MAX_BUFFERED {
        let drop_n = buf.len() - HTTP_LOG_MAX_BUFFERED + 1;
        buf.drain(..drop_n);
    }
    buf.push(entry);
}

async fn flush_http_logs(http: &reqwest::Client, cfg: &GatewayConfig, shared: &Shared) {
    let batch = {
        let mut buf = shared.http_logs.lock().expect("poisoned");
        if buf.is_empty() {
            return;
        }
        std::mem::take(&mut *buf)
    };
    let resp = http
        .post(format!("{}/internal/v1/logpush/http", cfg.api_url))
        .bearer_auth(&cfg.internal_token)
        .json(&batch)
        .send()
        .await;
    if let Err(e) = resp.and_then(|r| r.error_for_status().map(|_| ())) {
        tracing::warn!(
            error = %format!("{e:#}"),
            count = batch.len(),
            "flushing gateway HTTP Logpush batch failed; dropping batch"
        );
    }
}

fn record_access_log(shared: &Shared, entry: selvedge_store::access::AccessAuthLogInput) {
    let mut buf = shared.access_logs.lock().expect("poisoned");
    if buf.len() >= ACCESS_LOG_MAX_BUFFERED {
        let drop_n = buf.len() - ACCESS_LOG_MAX_BUFFERED + 1;
        buf.drain(..drop_n);
    }
    buf.push(entry);
}

async fn flush_access_logs(http: &reqwest::Client, cfg: &GatewayConfig, shared: &Shared) {
    let batch = {
        let mut buf = shared.access_logs.lock().expect("poisoned");
        if buf.is_empty() {
            return;
        }
        std::mem::take(&mut *buf)
    };
    let resp = http
        .post(format!("{}/internal/v1/access/logs", cfg.api_url))
        .bearer_auth(&cfg.internal_token)
        .json(&batch)
        .send()
        .await;
    if let Err(e) = resp.and_then(|r| r.error_for_status().map(|_| ())) {
        tracing::warn!(
            error = %format!("{e:#}"),
            count = batch.len(),
            "flushing gateway access logs failed; dropping batch"
        );
    }
}

fn record_analytics(
    shared: &Shared,
    account_id: &str,
    script_name: &str,
    status: StatusCode,
    took: Duration,
    rate_limited: bool,
    access_denied: bool,
) {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let hour = selvedge_store::analytics::floor_hour_unix(now_secs);
    let key = (account_id.to_owned(), script_name.to_owned(), hour);
    let mut map = shared.analytics.lock().expect("poisoned");
    if !map.contains_key(&key) && map.len() >= ANALYTICS_MAX_KEYS {
        return;
    }
    let entry = map.entry(key).or_insert_with(|| selvedge_store::analytics::AnalyticsDelta {
        account_id: account_id.to_owned(),
        script_name: script_name.to_owned(),
        bucket_hour_unix: hour,
        ..Default::default()
    });
    entry.record(status.as_u16(), took.as_millis() as i64, rate_limited, access_denied);
}

async fn flush_analytics(http: &reqwest::Client, cfg: &GatewayConfig, shared: &Shared) {
    let batch: Vec<selvedge_store::analytics::AnalyticsDelta> = {
        let mut map = shared.analytics.lock().expect("poisoned");
        if map.is_empty() {
            return;
        }
        std::mem::take(&mut *map).into_values().collect()
    };
    let resp = http
        .post(format!("{}/internal/v1/analytics", cfg.api_url))
        .bearer_auth(&cfg.internal_token)
        .json(&batch)
        .send()
        .await;
    if let Err(e) = resp.and_then(|r| r.error_for_status().map(|_| ())) {
        tracing::warn!(error = %format!("{e:#}"), count = batch.len(), "flushing gateway analytics failed; retaining batch");
        let mut map = shared.analytics.lock().expect("poisoned");
        for d in batch {
            let key = (d.account_id.clone(), d.script_name.clone(), d.bucket_hour_unix);
            if !map.contains_key(&key) && map.len() >= ANALYTICS_MAX_KEYS {
                break;
            }
            map.entry(key).and_modify(|cur| cur.merge_from(&d)).or_insert(d);
        }
    }
}

// ---- Selvedge Access enforcement (RFC 0005) ----

struct AccessReq<'a> {
    account_id: &'a str,
    host: &'a str,
    host_header: &'a str,
    proto: &'a str,
    method: &'a http::Method,
    path: &'a str,
    path_and_query: &'a str,
    accept_html: bool,
    client_ip: &'a str,
    country: Option<&'a str>,
    client_id: Option<&'a str>,
    client_secret: Option<&'a str>,
    jwt_presented: Option<&'a str>,
}

#[derive(Default)]
struct InjectedAccessHeaders {
    jwt: Option<String>,
    email: Option<String>,
    client_id: Option<String>,
}

enum AccessDecision {
    Allow(InjectedAccessHeaders),
    Respond(Response<Body>),
}

fn cookie_value(headers: &http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_owned())
}

fn json_response(status: StatusCode, body: serde_json::Value) -> Response<Body> {
    let mut r = proxy::full(status, body.to_string());
    r.headers_mut().insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r.headers_mut().insert(http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn redirect_response(location: &str, cookie: Option<String>) -> Response<Body> {
    let mut r = proxy::full(StatusCode::FOUND, "");
    if let Ok(loc) = HeaderValue::from_str(location) {
        r.headers_mut().insert(http::header::LOCATION, loc);
    }
    if let Some(c) = cookie
        && let Ok(v) = HeaderValue::from_str(&c)
    {
        r.headers_mut().append(http::header::SET_COOKIE, v);
    }
    r.headers_mut().insert(http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(http::header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    r
}

fn handle_access_builtin(
    cfg: &GatewayConfig,
    shared: &Shared,
    host: &str,
    req: &Request<Incoming>,
) -> Option<Response<Body>> {
    let access = shared.access.read().expect("poisoned").clone();
    let host_apps: Vec<_> = access
        .apps
        .iter()
        .filter(|a| {
            a.enabled
                && a.all_domains().into_iter().any(|d| selvedge_store::access::split_domain(d).0 == host)
        })
        .collect();
    if host_apps.is_empty() {
        return None;
    }
    let secure = cfg.trust_forwarded
        && req
            .headers()
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|p| p.eq_ignore_ascii_case("https"));
    let secure_attr = if secure { "; Secure" } else { "" };

    match req.uri().path() {
        "/cdn-cgi/access/certs" => {
            let mut r = json_response(StatusCode::OK, serde_json::json!({ "keys": access.jwks }));
            r.headers_mut()
                .insert(http::header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
            Some(r)
        }
        "/cdn-cgi/access/logout" => {
            let clear = format!("CF_Authorization=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure_attr}");
            Some(redirect_response("/", Some(clear)))
        }
        "/cdn-cgi/access/callback" => {
            let query = req.uri().query().unwrap_or("");
            let mut token = None;
            let mut redirect = None;
            for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
                if k == "token" {
                    token = Some(v.into_owned());
                } else if k == "redirect" {
                    redirect = Some(v.into_owned());
                }
            }
            let Some(token) = token else {
                return Some(json_response(
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({ "error": "missing_token" }),
                ));
            };
            let now = crate::access::unix_now();
            let verified = host_apps.iter().find_map(|app| {
                crate::access::verify_jwt(&token, &access.jwks, &app.aud, now)
                    .ok()
                    .filter(|c| now - c.iat <= 120 && !crate::access::is_session_revoked(&access, c))
                    .map(|c| (*app, c))
            });
            let Some((matched_app, claims)) = verified else {
                return Some(json_response(
                    StatusCode::FORBIDDEN,
                    serde_json::json!({ "error": "invalid_callback_token" }),
                ));
            };
            let target = match redirect.as_deref() {
                Some(p)
                    if p.starts_with('/')
                        && !p.starts_with("//")
                        && !p.contains('\\')
                        && !p.contains('\r')
                        && !p.contains('\n') =>
                {
                    p
                }
                _ => "/",
            };
            let max_age = (claims.exp - now).max(1);
            let http_only = if matched_app.http_only_cookie_attribute { "; HttpOnly" } else { "" };
            let same_site = match matched_app.same_site_cookie_attribute.as_str() {
                "strict" => "Strict",
                "none" if secure => "None",
                _ => "Lax",
            };
            let cookie = format!(
                "CF_Authorization={token}; Path=/{http_only}; SameSite={same_site}; Max-Age={max_age}{secure_attr}"
            );
            Some(redirect_response(target, Some(cookie)))
        }
        _ => None,
    }
}

async fn enforce_access(
    http: &reqwest::Client,
    cfg: &GatewayConfig,
    shared: &Shared,
    req: AccessReq<'_>,
) -> AccessDecision {
    let access = shared.access.read().expect("poisoned").clone();
    if access.apps.is_empty() {
        return AccessDecision::Allow(InjectedAccessHeaders::default());
    }
    let Some(app) = crate::access::match_app_for_account(&access.apps, req.account_id, req.host, req.path)
    else {
        return AccessDecision::Allow(InjectedAccessHeaders::default());
    };
    let client_ip = req.client_ip.parse::<std::net::IpAddr>().ok();
    let now = crate::access::unix_now();

    // 1. Bypass policies require no identity.
    if let crate::access::EvalOutcome::Bypass { policy_name, .. } = crate::access::evaluate_app(
        app,
        &crate::access::EvalContext {
            client_ip,
            country: req.country,
            identity: None,
            service_token_id: None,
            groups_table: &access.groups,
        },
    ) {
        record_access_log(
            shared,
            selvedge_store::access::AccessAuthLogInput {
                account_id: app.account_id.clone(),
                app_id: Some(app.id.clone()),
                app_name: app.name.clone(),
                domain: app.domain.clone(),
                event_type: "gateway".into(),
                outcome: "bypass".into(),
                user_email: None,
                idp_id: None,
                service_token_id: None,
                policy_name: Some(policy_name),
                client_ip: Some(req.client_ip.to_owned()),
                country: req.country.map(str::to_owned),
            },
        );
        return AccessDecision::Allow(InjectedAccessHeaders::default());
    }

    // 2. Service Token headers (`CF-Access-Client-Id` + `CF-Access-Client-Secret`).
    if let (Some(cid), Some(csec)) = (req.client_id, req.client_secret) {
        let Some(tok) =
            crate::access::verify_service_token(&access.service_tokens, &app.account_id, cid, csec, now)
        else {
            record_access_log(
                shared,
                selvedge_store::access::AccessAuthLogInput {
                    account_id: app.account_id.clone(),
                    app_id: Some(app.id.clone()),
                    app_name: app.name.clone(),
                    domain: app.domain.clone(),
                    event_type: "service_token".into(),
                    outcome: "deny".into(),
                    user_email: None,
                    idp_id: None,
                    service_token_id: Some(cid.to_owned()),
                    policy_name: None,
                    client_ip: Some(req.client_ip.to_owned()),
                    country: req.country.map(str::to_owned),
                },
            );
            return AccessDecision::Respond(json_response(
                StatusCode::FORBIDDEN,
                serde_json::json!({
                    "error": "access_denied",
                    "message": "Invalid or expired Access service token"
                }),
            ));
        };
        return match crate::access::evaluate_app(
            app,
            &crate::access::EvalContext {
                client_ip,
                country: req.country,
                identity: None,
                service_token_id: Some(&tok.id),
                groups_table: &access.groups,
            },
        ) {
            crate::access::EvalOutcome::AllowServiceToken { policy_name, .. } => {
                record_access_log(
                    shared,
                    selvedge_store::access::AccessAuthLogInput {
                        account_id: app.account_id.clone(),
                        app_id: Some(app.id.clone()),
                        app_name: app.name.clone(),
                        domain: app.domain.clone(),
                        event_type: "service_token".into(),
                        outcome: "service_token".into(),
                        user_email: None,
                        idp_id: None,
                        service_token_id: Some(tok.id.clone()),
                        policy_name: Some(policy_name),
                        client_ip: Some(req.client_ip.to_owned()),
                        country: req.country.map(str::to_owned),
                    },
                );
                let jwt = fetch_service_jwt(http, cfg, shared, app, tok, now).await;
                AccessDecision::Allow(InjectedAccessHeaders {
                    jwt,
                    email: None,
                    client_id: Some(tok.client_id.clone()),
                })
            }
            crate::access::EvalOutcome::Deny { reason, policy_name, .. } => {
                record_access_log(
                    shared,
                    selvedge_store::access::AccessAuthLogInput {
                        account_id: app.account_id.clone(),
                        app_id: Some(app.id.clone()),
                        app_name: app.name.clone(),
                        domain: app.domain.clone(),
                        event_type: "service_token".into(),
                        outcome: "deny".into(),
                        user_email: None,
                        idp_id: None,
                        service_token_id: Some(tok.id.clone()),
                        policy_name,
                        client_ip: Some(req.client_ip.to_owned()),
                        country: req.country.map(str::to_owned),
                    },
                );
                AccessDecision::Respond(json_response(
                    StatusCode::FORBIDDEN,
                    serde_json::json!({ "error": "access_denied", "message": reason }),
                ))
            }
            _ => AccessDecision::Respond(json_response(
                StatusCode::FORBIDDEN,
                serde_json::json!({ "error": "access_denied", "message": "Service token not permitted" }),
            )),
        };
    }

    // 3. Human session JWT (`CF_Authorization` cookie or `Cf-Access-Jwt-Assertion` header).
    if let Some(raw_jwt) = req.jwt_presented
        && let Ok(claims) = crate::access::verify_jwt(raw_jwt, &access.jwks, &app.aud, now)
    {
        if crate::access::is_session_revoked(&access, &claims) {
            record_access_log(
                shared,
                selvedge_store::access::AccessAuthLogInput {
                    account_id: app.account_id.clone(),
                    app_id: Some(app.id.clone()),
                    app_name: app.name.clone(),
                    domain: app.domain.clone(),
                    event_type: "gateway".into(),
                    outcome: "revoked".into(),
                    user_email: claims.email.clone(),
                    idp_id: claims.idp_id.clone(),
                    service_token_id: None,
                    policy_name: None,
                    client_ip: Some(req.client_ip.to_owned()),
                    country: req.country.map(str::to_owned),
                },
            );
        } else {
            return match crate::access::evaluate_app(
                app,
                &crate::access::EvalContext {
                    client_ip,
                    country: req.country,
                    identity: Some(crate::access::UserIdentity {
                        email: claims.email.as_deref(),
                        groups: &claims.groups,
                        idp_id: claims.idp_id.as_deref(),
                    }),
                    service_token_id: None,
                    groups_table: &access.groups,
                },
            ) {
                crate::access::EvalOutcome::AllowUser { policy_name, .. } => {
                    record_access_log(
                        shared,
                        selvedge_store::access::AccessAuthLogInput {
                            account_id: app.account_id.clone(),
                            app_id: Some(app.id.clone()),
                            app_name: app.name.clone(),
                            domain: app.domain.clone(),
                            event_type: "gateway".into(),
                            outcome: "allow".into(),
                            user_email: claims.email.clone(),
                            idp_id: claims.idp_id.clone(),
                            service_token_id: None,
                            policy_name: Some(policy_name),
                            client_ip: Some(req.client_ip.to_owned()),
                            country: req.country.map(str::to_owned),
                        },
                    );
                    AccessDecision::Allow(InjectedAccessHeaders {
                        jwt: Some(raw_jwt.to_owned()),
                        email: claims.email,
                        client_id: None,
                    })
                }
                crate::access::EvalOutcome::Deny { reason, policy_name, .. } => {
                    record_access_log(
                        shared,
                        selvedge_store::access::AccessAuthLogInput {
                            account_id: app.account_id.clone(),
                            app_id: Some(app.id.clone()),
                            app_name: app.name.clone(),
                            domain: app.domain.clone(),
                            event_type: "gateway".into(),
                            outcome: "deny".into(),
                            user_email: claims.email.clone(),
                            idp_id: claims.idp_id.clone(),
                            service_token_id: None,
                            policy_name,
                            client_ip: Some(req.client_ip.to_owned()),
                            country: req.country.map(str::to_owned),
                        },
                    );
                    AccessDecision::Respond(json_response(
                        StatusCode::FORBIDDEN,
                        serde_json::json!({ "error": "access_denied", "message": reason }),
                    ))
                }
                _ => AccessDecision::Respond(json_response(
                    StatusCode::FORBIDDEN,
                    serde_json::json!({ "error": "access_denied", "message": "Access denied" }),
                )),
            };
        }
    }

    // 4. Unauthenticated: redirect browser navigations to Dashboard OIDC login,
    // or return 401 JSON for API / CLI callers.
    if let Some(dash_url) = access.dash_url.as_deref().filter(|u| !u.is_empty())
        && matches!(*req.method, http::Method::GET | http::Method::HEAD)
        && req.accept_html
    {
        let full_url = format!("{}://{}{}", req.proto, req.host_header, req.path_and_query);
        let enc_app = percent_encoding::utf8_percent_encode(&app.id, percent_encoding::NON_ALPHANUMERIC);
        let enc_url = percent_encoding::utf8_percent_encode(&full_url, percent_encoding::NON_ALPHANUMERIC);
        let loc = format!(
            "{}/auth/access/authorize?app={enc_app}&redirect={enc_url}",
            dash_url.trim_end_matches('/')
        );
        return AccessDecision::Respond(redirect_response(&loc, None));
    }

    AccessDecision::Respond(json_response(
        StatusCode::UNAUTHORIZED,
        serde_json::json!({
            "error": "access_unauthorized",
            "message": "Authentication required by Selvedge Access"
        }),
    ))
}

async fn fetch_service_jwt(
    http: &reqwest::Client,
    cfg: &GatewayConfig,
    shared: &Shared,
    app: &selvedge_store::access::AccessApp,
    tok: &selvedge_store::access::GatewayServiceToken,
    now: i64,
) -> Option<String> {
    let key = (app.id.clone(), tok.id.clone());
    if let Some((jwt, exp)) = shared.service_jwts.read().expect("poisoned").get(&key)
        && *exp > now + 30
    {
        return Some(jwt.clone());
    }
    #[derive(serde::Deserialize)]
    struct Resp {
        jwt: String,
        expires_at: i64,
    }
    let resp = http
        .post(format!("{}/internal/v1/access/service-jwt", cfg.api_url))
        .bearer_auth(&cfg.internal_token)
        .json(&serde_json::json!({
            "app_id": app.id,
            "account_id": app.account_id,
            "token_id": tok.id,
            "client_id": tok.client_id,
        }))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Resp = resp.json().await.ok()?;
    shared.service_jwts.write().expect("poisoned").insert(key, (body.jwt.clone(), body.expires_at));
    Some(body.jwt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(cf_headers: &[&str], colo: Option<&str>) -> GatewayConfig {
        GatewayConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            internal_listen: None,
            api_url: String::new(),
            internal_token: String::new(),
            runners: Runners::Static(vec![]),
            replicas: 1,
            scale_inflight_threshold: 16,
            trust_forwarded: true,
            cf_headers: parse_cf_headers(&cf_headers.iter().map(|s| s.to_string()).collect::<Vec<_>>())
                .unwrap(),
            colo: colo.map(str::to_owned),
            geoip_dbs: vec![],
            edge_cache_mb: 8,
            drain_delay: Duration::ZERO,
            ai_gateway_host: None,
            ai_gateway_idle_read_timeout: Duration::from_secs(120),
        }
    }

    #[tokio::test]
    async fn ready_once_warm_until_draining() {
        use std::sync::atomic::Ordering::SeqCst;
        let shared = Shared::default();
        assert!(!shared.ready(), "no routes, no runners");
        shared.routes_loaded.store(true, SeqCst);
        assert!(!shared.ready(), "no runner seen yet");
        // A runner answering /healthz marks the gateway warm, and it stays
        // warm when that runner goes away.
        let runner = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = runner.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (s, _) = runner.accept().await.unwrap();
                let handler = Arc::new(|_req| async { proxy::full(StatusCode::OK, "ok") });
                proxy::serve_connection(s, handler);
            }
        });
        let mut cfg = cfg_with(&[], None);
        cfg.runners = Runners::Static(vec![addr]);
        let http = reqwest::Client::new();
        check_runners(&http, &cfg, &shared).await;
        assert!(shared.ready());
        cfg.runners = Runners::Static(vec![]);
        check_runners(&http, &cfg, &shared).await;
        assert!(shared.healthy.read().unwrap().is_empty());
        assert!(shared.ready());
        shared.draining.store(true, SeqCst);
        assert!(!shared.ready());
    }

    #[test]
    fn request_cf_from_headers() {
        let cfg = cfg_with(
            &["country=X-Geo-Country", "city=x-geo-city", "asn=x-geo-asn", "latitude=x-geo-lat"],
            Some("fra1"),
        );
        let mut h = http::HeaderMap::new();
        h.insert("x-geo-country", HeaderValue::from_static("DE"));
        h.insert("x-geo-city", HeaderValue::from_static("Berlin"));
        h.insert("x-geo-asn", HeaderValue::from_static("3320"));
        h.insert("x-geo-lat", HeaderValue::from_static("52.52"));
        let geo = crate::geoip::GeoIp::default();
        let cf = request_cf(&cfg, &geo, None, http::Version::HTTP_11, &h);
        assert_eq!(
            cf,
            serde_json::json!({
                "httpProtocol": "HTTP/1.1", "colo": "fra1", "country": "DE", "city": "Berlin",
                "asn": 3320, "latitude": "52.52", "isEUCountry": "1"
            })
        );
        // A number field with a non-number is left out; nothing else is added.
        h.insert("x-geo-asn", HeaderValue::from_static("nope"));
        h.insert("x-geo-country", HeaderValue::from_static("US"));
        h.remove("x-geo-city");
        let cf = request_cf(&cfg, &geo, None, http::Version::HTTP_2, &h);
        assert_eq!(cf["asn"], serde_json::Value::Null);
        assert_eq!(cf["city"], serde_json::Value::Null);
        assert_eq!(cf["isEUCountry"], "0");
        assert_eq!(cf["httpProtocol"], "HTTP/2.0");
    }

    #[test]
    fn cf_header_mappings_are_checked() {
        assert!(parse_cf_headers(&["country".into()]).is_err());
        assert!(parse_cf_headers(&["botManagement=x-bot".into()]).is_err());
        assert!(parse_cf_headers(&["country=bad header".into()]).is_err());
        assert_eq!(parse_cf_headers(&["".into()]).unwrap(), vec![]);
    }

    #[test]
    fn rendezvous_is_stable_and_minimal() {
        let runners: Vec<String> = (0..5).map(|i| format!("10.0.0.{i}:9000")).collect();
        let a = rank("acct", &runners);
        assert_eq!(a, rank("acct", &runners));
        assert_eq!(a.len(), 5);
        // Removing a runner that is not in the top two keeps the top two.
        let removed = a[4].clone();
        let fewer: Vec<_> = runners.iter().filter(|r| **r != removed).cloned().collect();
        assert_eq!(rank("acct", &fewer)[..2], a[..2]);
    }

    #[test]
    fn bounded_load_scales_out_and_picks_least_inflight() {
        let runners: Vec<String> = (0..4).map(|i| format!("10.0.0.{i}:9000")).collect();
        let key = route_key("acct1", "hot-worker");
        let base_order = rank(&key, &runners);
        let tracker = InflightTracker::default();

        // Under threshold: stays in base set (2 runners) and picks the less-loaded one.
        let g0 = tracker.acquire(&key, &base_order[0]);
        let (picked, scaled) = select_runners(&key, &runners, 2, 2, &tracker);
        assert!(!scaled);
        assert_eq!(picked[0], base_order[1], "should pick runner with 0 inflight over 1");

        // Saturate both base runners (>= threshold = 2): dynamically expands to runner #2.
        let g1 = tracker.acquire(&key, &base_order[0]);
        let g2 = tracker.acquire(&key, &base_order[1]);
        let g3 = tracker.acquire(&key, &base_order[1]);
        let (picked, scaled) = select_runners(&key, &runners, 2, 2, &tracker);
        assert!(scaled);
        assert_eq!(picked[0], base_order[2], "overflow should route to 3rd ranked runner");

        // Threshold 0 disables scale-out even when saturated.
        let (picked_fixed, scaled_fixed) = select_runners(&key, &runners, 2, 0, &tracker);
        assert!(!scaled_fixed);
        assert!(picked_fixed[0] == base_order[0] || picked_fixed[0] == base_order[1]);

        // Dropping guards restores counts to zero and shrinks active set back to base.
        drop((g0, g1, g2, g3));
        assert_eq!(tracker.count(&key, &base_order[0]), 0);
        let (_, scaled_after) = select_runners(&key, &runners, 2, 2, &tracker);
        assert!(!scaled_after);
    }

    #[test]
    fn route_key_separates_workers_and_pins_system_services() {
        assert_ne!(route_key("acct1", "worker-a"), route_key("acct1", "worker-b"));
        assert_eq!(route_key("acct1", "selvedge-d1"), "acct1");
        assert_eq!(route_key("acct1", "selvedge-events"), "acct1");
        assert_eq!(route_key("acct1", ""), "acct1");
    }

    #[test]
    fn token_bucket_burst_refill_and_reconfigure() {
        let t0 = std::time::Instant::now();
        let mut bucket = TokenBucket::new(2, t0);
        // Burst capacity for 2 rpm is 2 tokens.
        assert_eq!(bucket.take(2, t0), Ok(1));
        assert_eq!(bucket.take(2, t0), Ok(0));
        // Next immediate request is rejected with 30s retry-after.
        assert_eq!(bucket.take(2, t0), Err(30));
        // After 15s only 0.5 tokens refilled, still rejected with 15s wait.
        assert_eq!(bucket.take(2, t0 + Duration::from_secs(15)), Err(15));
        // After 30s total, 1 token refilled and passes.
        assert_eq!(bucket.take(2, t0 + Duration::from_secs(30)), Ok(0));
        // Raising the limit resets cleanly with the new capacity.
        assert_eq!(bucket.take(120, t0 + Duration::from_secs(30)), Ok(59));
    }
}
