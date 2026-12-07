//! Bounded in-memory Edge Cache shared by:
//! 1. The gateway's HTTP response cache (`CF-Cache-Status: HIT | MISS | BYPASS | DYNAMIC`)
//!    with distributed `purge_epoch` & URL-prefix invalidation.
//! 2. The runner agent's `workerd` Cache API backend (`cacheApiOutbound`), powering
//!    `caches.default` and `caches.open(name)` (`GET` / `PUT` / `PURGE`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::HeaderMap;
use selvedge_store::edge::EdgeCachePurgeState;

/// Maximum size of a single cached object (2 MiB).
pub const MAX_CACHE_OBJECT_BYTES: usize = 2 << 20;

/// Maximum TTL accepted for a cached entry (7 days).
const MAX_TTL_SECS: u64 = 7 * 86_400;

pub type HeaderPairs = Vec<(String, String)>;
pub type CacheHit = (u16, HeaderPairs, Bytes, u64);
pub type ParsedHttpResponse = (u16, HeaderPairs, Bytes);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub account: String,
    pub namespace: String,
    pub host: String,
    pub path_and_query: String,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    status: u16,
    headers: Vec<(String, String)>,
    body: Bytes,
    stored_at: Instant,
    expires_at: Instant,
    last_used: Instant,
    purge_epoch: i64,
    approx_bytes: usize,
}

#[derive(Debug, Default)]
struct Inner {
    entries: HashMap<CacheKey, CacheEntry>,
    used_bytes: usize,
}

#[derive(Debug)]
pub struct EdgeCache {
    max_bytes: usize,
    inner: Mutex<Inner>,
}

impl Default for EdgeCache {
    fn default() -> Self {
        Self::new(0)
    }
}

impl EdgeCache {
    pub fn new(max_bytes: usize) -> Self {
        Self { max_bytes, inner: Mutex::new(Inner::default()) }
    }

    pub fn enabled(&self) -> bool {
        self.max_bytes > 0
    }

    pub fn get(&self, key: &CacheKey, purge: Option<&EdgeCachePurgeState>) -> Option<CacheHit> {
        if self.max_bytes == 0 {
            return None;
        }
        let now = Instant::now();
        let mut inner = self.inner.lock().expect("poisoned");
        let expired_or_purged = {
            let e = inner.entries.get(key)?;
            if now >= e.expires_at {
                true
            } else if let Some(p) = purge {
                is_purged(e.purge_epoch, &key.host, &key.path_and_query, p)
            } else {
                false
            }
        };
        if expired_or_purged {
            if let Some(old) = inner.entries.remove(key) {
                inner.used_bytes = inner.used_bytes.saturating_sub(old.approx_bytes);
            }
            return None;
        }
        let e = inner.entries.get_mut(key)?;
        e.last_used = now;
        let age = now.saturating_duration_since(e.stored_at).as_secs();
        Some((e.status, e.headers.clone(), e.body.clone(), age))
    }

    pub fn put(
        &self,
        key: CacheKey,
        status: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
        ttl: Duration,
        purge_epoch: i64,
    ) -> bool {
        if self.max_bytes == 0 || ttl.is_zero() || body.len() > MAX_CACHE_OBJECT_BYTES {
            return false;
        }
        let approx = body.len()
            + key.account.len()
            + key.namespace.len()
            + key.host.len()
            + key.path_and_query.len()
            + headers.iter().map(|(k, v)| k.len() + v.len() + 16).sum::<usize>()
            + 128;
        if approx > self.max_bytes {
            return false;
        }
        let now = Instant::now();
        let ttl = ttl.min(Duration::from_secs(MAX_TTL_SECS));
        let mut inner = self.inner.lock().expect("poisoned");

        if let Some(old) = inner.entries.remove(&key) {
            inner.used_bytes = inner.used_bytes.saturating_sub(old.approx_bytes);
        }

        // First evict expired entries if over budget.
        if inner.used_bytes + approx > self.max_bytes {
            let mut expired_bytes = 0usize;
            inner.entries.retain(|_, v| {
                if now >= v.expires_at {
                    expired_bytes += v.approx_bytes;
                    false
                } else {
                    true
                }
            });
            inner.used_bytes = inner.used_bytes.saturating_sub(expired_bytes);
        }

        // Then evict least-recently-used entries until we fit.
        while inner.used_bytes + approx > self.max_bytes {
            let Some(oldest_key) =
                inner.entries.iter().min_by_key(|(_, v)| v.last_used).map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(old) = inner.entries.remove(&oldest_key) {
                inner.used_bytes = inner.used_bytes.saturating_sub(old.approx_bytes);
            }
        }

        inner.used_bytes += approx;
        inner.entries.insert(
            key,
            CacheEntry {
                status,
                headers,
                body,
                stored_at: now,
                expires_at: now + ttl,
                last_used: now,
                purge_epoch,
                approx_bytes: approx,
            },
        );
        true
    }

    pub fn delete(&self, key: &CacheKey) -> bool {
        let mut inner = self.inner.lock().expect("poisoned");
        if let Some(old) = inner.entries.remove(key) {
            inner.used_bytes = inner.used_bytes.saturating_sub(old.approx_bytes);
            true
        } else {
            false
        }
    }

    /// Eagerly evicts entries invalidated by updated purge epochs/prefixes.
    pub fn apply_purges(&self, purges: &HashMap<String, EdgeCachePurgeState>) {
        if self.max_bytes == 0 || purges.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().expect("poisoned");
        let mut freed = 0usize;
        inner.entries.retain(|k, v| {
            let Some(p) = purges.get(&k.account) else { return true };
            if is_purged(v.purge_epoch, &k.host, &k.path_and_query, p) {
                freed += v.approx_bytes;
                false
            } else {
                true
            }
        });
        inner.used_bytes = inner.used_bytes.saturating_sub(freed);
    }
}

fn is_purged(entry_epoch: i64, host: &str, path_and_query: &str, state: &EdgeCachePurgeState) -> bool {
    if entry_epoch < state.purge_epoch {
        return true;
    }
    state.prefix_entries.iter().any(|p| {
        p.epoch > entry_epoch
            && p.host.as_deref().is_none_or(|h| h.eq_ignore_ascii_case(host))
            && path_and_query.starts_with(&p.prefix)
    })
}

pub fn effective_purge_epoch(state: Option<&EdgeCachePurgeState>) -> i64 {
    let Some(s) = state else { return 0 };
    s.prefix_entries.iter().map(|e| e.epoch).max().unwrap_or(0).max(s.purge_epoch)
}

#[derive(Debug, Default)]
struct CcDirectives {
    no_store: bool,
    private: bool,
    no_cache: bool,
    public: bool,
    max_age: Option<u64>,
    s_maxage: Option<u64>,
}

fn parse_cc(header: &str) -> CcDirectives {
    let mut d = CcDirectives::default();
    for part in header.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), Some(v.trim().trim_matches('"'))),
            None => (part.to_ascii_lowercase(), None),
        };
        match k.as_str() {
            "no-store" => d.no_store = true,
            "private" => d.private = true,
            "no-cache" => d.no_cache = true,
            "public" => d.public = true,
            "max-age" => d.max_age = v.and_then(|s| s.parse::<u64>().ok()),
            "s-maxage" => d.s_maxage = v.and_then(|s| s.parse::<u64>().ok()),
            _ => {}
        }
    }
    d
}

pub fn is_cacheable_status(status: u16) -> bool {
    matches!(status, 200 | 203 | 204 | 206 | 301 | 308 | 404 | 410)
}

pub fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "cf-cache-status"
            | "age"
    )
}

/// Checks whether an incoming HTTP request is eligible for gateway edge caching.
pub fn request_allows_cache(method: &http::Method, headers: &HeaderMap) -> bool {
    if *method != http::Method::GET && *method != http::Method::HEAD {
        return false;
    }
    if let Some(cc) = headers.get(http::header::CACHE_CONTROL).and_then(|v| v.to_str().ok()) {
        let d = parse_cc(cc);
        if d.no_store || d.no_cache {
            return false;
        }
    }
    true
}

/// Computes cache TTL for a gateway HTTP response.
/// Returns `Some(ttl)` when the response explicitly opts into shared/edge caching.
pub fn gateway_response_ttl(
    req_headers: &HeaderMap,
    status: u16,
    resp_headers: &HeaderMap,
) -> Option<Duration> {
    if !is_cacheable_status(status) {
        return None;
    }
    if resp_headers.contains_key(http::header::SET_COOKIE) {
        return None;
    }
    if let Some(vary) = resp_headers.get(http::header::VARY).and_then(|v| v.to_str().ok())
        && vary.trim() == "*"
    {
        return None;
    }
    let cc_raw = resp_headers
        .get("cdn-cache-control")
        .or_else(|| resp_headers.get(http::header::CACHE_CONTROL))
        .and_then(|v| v.to_str().ok())?;
    let cc = parse_cc(cc_raw);
    if cc.no_store || cc.private || cc.no_cache {
        return None;
    }
    let has_auth = req_headers.contains_key(http::header::AUTHORIZATION)
        || req_headers.contains_key(http::header::COOKIE);
    if has_auth && !cc.public && cc.s_maxage.is_none() {
        return None;
    }
    let secs = cc.s_maxage.or(cc.max_age)?;
    if secs == 0 {
        return None;
    }
    Some(Duration::from_secs(secs.min(MAX_TTL_SECS)))
}

/// Computes cache TTL for an explicit Worker `caches.default.put(req, res)` call.
pub fn cache_api_response_ttl(status: u16, headers: &[(String, String)]) -> Option<Duration> {
    if !is_cacheable_status(status) && !matches!(status, 302 | 303 | 307) {
        return None;
    }
    if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
        return None;
    }
    if headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("vary") && v.trim() == "*") {
        return None;
    }
    if let Some((_, cc_raw)) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cdn-cache-control"))
        .or_else(|| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cache-control")))
    {
        let cc = parse_cc(cc_raw);
        if cc.no_store || cc.private {
            return None;
        }
        if let Some(s) = cc.s_maxage.or(cc.max_age) {
            return (s > 0).then(|| Duration::from_secs(s.min(MAX_TTL_SECS)));
        }
    }
    if let Some((_, exp_raw)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("expires"))
        && let Ok(t) = chrono::DateTime::parse_from_rfc2822(exp_raw.trim())
    {
        let diff = t.signed_duration_since(chrono::Utc::now()).num_seconds();
        return (diff > 0).then(|| Duration::from_secs((diff as u64).min(MAX_TTL_SECS)));
    }
    // Explicit `caches.put()` without explicit max-age uses a conservative 1-hour default,
    // matching standard HTTP heuristic caching when no `no-store`/`private` directive is set.
    Some(Duration::from_secs(3600))
}

/// Parses the serialized HTTP/1.1 response body sent by `workerd` on `cacheApiOutbound` `PUT`.
pub fn parse_serialized_http_response(raw: &[u8]) -> Option<ParsedHttpResponse> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let body = Bytes::copy_from_slice(&raw[split + 4..]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.split_whitespace();
    let proto = parts.next()?;
    if !proto.starts_with("HTTP/") {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let name = k.trim().to_ascii_lowercase();
            if !name.is_empty() && !is_hop_by_hop_header(&name) {
                headers.push((name, v.trim().to_owned()));
            }
        }
    }
    Some((status, headers, body))
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;
    use selvedge_store::edge::PrefixPurgeEntry;

    use super::*;

    #[test]
    fn cache_put_get_lru_and_purge() {
        let cache = EdgeCache::new(1024);
        let k1 = CacheKey {
            account: "a1".into(),
            namespace: "edge".into(),
            host: "app.example".into(),
            path_and_query: "/blog/1".into(),
        };
        let k2 = CacheKey {
            account: "a1".into(),
            namespace: "edge".into(),
            host: "app.example".into(),
            path_and_query: "/api/ping".into(),
        };
        assert!(cache.put(
            k1.clone(),
            200,
            vec![("content-type".into(), "text/plain".into())],
            Bytes::from_static(b"hello"),
            Duration::from_secs(60),
            0
        ));
        assert!(cache.put(k2.clone(), 200, vec![], Bytes::from_static(b"pong"), Duration::from_secs(60), 0));
        assert_eq!(cache.get(&k1, None).unwrap().2, Bytes::from_static(b"hello"));

        // Prefix purge invalidates only /blog/
        let purge = EdgeCachePurgeState {
            purge_epoch: 0,
            prefix_entries: vec![PrefixPurgeEntry {
                epoch: 1,
                host: Some("app.example".into()),
                prefix: "/blog/".into(),
            }],
            last_purged_at: None,
        };
        assert!(cache.get(&k1, Some(&purge)).is_none());
        assert!(cache.get(&k2, Some(&purge)).is_some());

        // Full epoch purge invalidates everything older than epoch 2.
        let full = EdgeCachePurgeState { purge_epoch: 2, prefix_entries: vec![], last_purged_at: None };
        assert!(cache.get(&k2, Some(&full)).is_none());
    }

    #[test]
    fn parses_cache_control_and_workerd_serialized_response() {
        let req = HeaderMap::new();
        let mut resp = HeaderMap::new();
        resp.insert("cache-control", HeaderValue::from_static("public, max-age=120, s-maxage=300"));
        assert_eq!(gateway_response_ttl(&req, 200, &resp), Some(Duration::from_secs(300)));
        resp.insert("set-cookie", HeaderValue::from_static("sid=1"));
        assert_eq!(gateway_response_ttl(&req, 200, &resp), None);

        let wire = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: max-age=60\r\n\r\n{\"ok\":true}";
        let (st, hdrs, body) = parse_serialized_http_response(wire).unwrap();
        assert_eq!(st, 200);
        assert_eq!(body, Bytes::from_static(b"{\"ok\":true}"));
        assert_eq!(cache_api_response_ttl(st, &hdrs), Some(Duration::from_secs(60)));
    }
}
