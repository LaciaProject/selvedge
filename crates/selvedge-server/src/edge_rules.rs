//! Gateway Edge Rules validation and evaluation engine (RFC 0011).
//!
//! Executes per-account structured rules in Cloudflare-like phase order:
//!   1. `waf` (`allow` short-circuits remaining WAF rules; `block` rejects immediately)
//!   2. `rate_limit` (per-rule token bucket keyed by IP, IP+path, or account)
//!   3. `redirect` (`301`/`302`/`307`/`308` with optional query preservation)
//!   4. `transform` (mutate request and response headers; blocks `x-selvedge-*` spoofing)

use std::collections::HashMap;
use std::net::IpAddr;

use http::HeaderMap;
use http::header::HeaderName;
use selvedge_store::edge::{EdgeRule, EdgeRuleAction, EdgeRuleInput, EdgeRuleMatch, EdgeRulePhase};

const MAX_NAME_LEN: usize = 128;
const MAX_MATCH_ITEMS: usize = 64;
const MAX_HEADERS_PER_RULE: usize = 32;

/// Validates and normalizes an Edge Rule input before storing.
pub fn validate_input(input: &mut EdgeRuleInput) -> Result<(), String> {
    input.name = input.name.trim().to_owned();
    if input.name.is_empty() || input.name.len() > MAX_NAME_LEN {
        return Err(format!("rule name must be 1..={MAX_NAME_LEN} characters"));
    }
    if !(1..=10_000).contains(&input.priority) {
        return Err("priority must be between 1 and 10000".into());
    }
    validate_matcher(&mut input.matcher)?;
    validate_action(input.phase, &mut input.action)?;
    Ok(())
}

fn validate_matcher(m: &mut EdgeRuleMatch) -> Result<(), String> {
    if m.hosts.len() > MAX_MATCH_ITEMS
        || m.methods.len() > MAX_MATCH_ITEMS
        || m.countries.len() > MAX_MATCH_ITEMS
        || m.ip_cidrs.len() > MAX_MATCH_ITEMS
        || m.user_agent_contains.len() > MAX_MATCH_ITEMS
    {
        return Err(format!("matcher lists may contain at most {MAX_MATCH_ITEMS} items"));
    }
    m.hosts = m
        .hosts
        .iter()
        .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    if let Some(p) = &mut m.path_prefix {
        *p = p.trim().to_owned();
        if p.is_empty() {
            m.path_prefix = None;
        } else if !p.starts_with('/') {
            return Err("path_prefix must start with '/'".into());
        }
    }
    m.methods = m.methods.iter().map(|s| s.trim().to_ascii_uppercase()).filter(|s| !s.is_empty()).collect();
    m.countries =
        m.countries.iter().map(|c| c.trim().to_ascii_uppercase()).filter(|c| !c.is_empty()).collect();
    for c in &m.countries {
        if c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(format!("invalid ISO-2 country code: {c}"));
        }
    }
    m.ip_cidrs = m.ip_cidrs.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    for cidr in &m.ip_cidrs {
        if !valid_cidr_or_ip(cidr) {
            return Err(format!("invalid IP or CIDR: {cidr}"));
        }
    }
    m.user_agent_contains = m
        .user_agent_contains
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(hm) = &mut m.header_match {
        hm.name = hm.name.trim().to_ascii_lowercase();
        if hm.name.is_empty() {
            m.header_match = None;
        } else if HeaderName::from_bytes(hm.name.as_bytes()).is_err() {
            return Err(format!("invalid header_match name: {}", hm.name));
        }
    }
    Ok(())
}

fn valid_cidr_or_ip(s: &str) -> bool {
    if let Some((ip_s, prefix_s)) = s.split_once('/') {
        let Ok(ip) = ip_s.parse::<IpAddr>() else { return false };
        let Ok(prefix) = prefix_s.parse::<u8>() else { return false };
        match ip {
            IpAddr::V4(_) => prefix <= 32,
            IpAddr::V6(_) => prefix <= 128,
        }
    } else {
        s.parse::<IpAddr>().is_ok()
    }
}

fn validate_header_name(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || HeaderName::from_bytes(lower.as_bytes()).is_err() {
        return Err(format!("invalid HTTP header name: {raw}"));
    }
    if lower.starts_with("x-selvedge-")
        || lower == "host"
        || lower == "content-length"
        || lower == "transfer-encoding"
        || lower == "connection"
    {
        return Err(format!("header `{lower}` cannot be modified by Edge Rules"));
    }
    Ok(lower)
}

fn validate_action(phase: EdgeRulePhase, action: &mut EdgeRuleAction) -> Result<(), String> {
    match (phase, action) {
        (EdgeRulePhase::Waf, EdgeRuleAction::Block { status, body }) => {
            if !(400..=599).contains(status) {
                return Err("WAF block status must be between 400 and 599".into());
            }
            if let Some(b) = body
                && b.len() > 8192
            {
                return Err("WAF block body must be <= 8192 bytes".into());
            }
            Ok(())
        }
        (EdgeRulePhase::Waf, EdgeRuleAction::Allow {}) => Ok(()),
        (EdgeRulePhase::RateLimit, EdgeRuleAction::RateLimit { requests_per_minute, key_by }) => {
            if *requests_per_minute == 0 || *requests_per_minute > 1_000_000 {
                return Err("requests_per_minute must be between 1 and 1000000".into());
            }
            *key_by = key_by.trim().to_ascii_lowercase();
            if !matches!(key_by.as_str(), "ip" | "ip_path" | "account") {
                return Err("rate_limit key_by must be one of: ip, ip_path, account".into());
            }
            Ok(())
        }
        (EdgeRulePhase::Redirect, EdgeRuleAction::Redirect { target_url, status_code, .. }) => {
            *target_url = target_url.trim().to_owned();
            if !matches!(*status_code, 301 | 302 | 307 | 308) {
                return Err("redirect status_code must be 301, 302, 307, or 308".into());
            }
            if target_url.starts_with('/') {
                if target_url.starts_with("//") {
                    return Err("relative redirect target_url must not start with //".into());
                }
            } else {
                let parsed =
                    url::Url::parse(target_url).map_err(|_| "invalid redirect target_url".to_owned())?;
                if !matches!(parsed.scheme(), "http" | "https") {
                    return Err("redirect target_url must use http or https".into());
                }
            }
            Ok(())
        }
        (
            EdgeRulePhase::Transform,
            EdgeRuleAction::Transform {
                set_request_headers,
                remove_request_headers,
                set_response_headers,
                remove_response_headers,
            },
        ) => {
            if set_request_headers.len() + remove_request_headers.len() > MAX_HEADERS_PER_RULE
                || set_response_headers.len() + remove_response_headers.len() > MAX_HEADERS_PER_RULE
            {
                return Err(format!("transform rule may modify at most {MAX_HEADERS_PER_RULE} headers"));
            }
            let mut clean_req = HashMap::with_capacity(set_request_headers.len());
            for (k, v) in set_request_headers.drain() {
                let name = validate_header_name(&k)?;
                if v.len() > 4096 || v.contains('\r') || v.contains('\n') {
                    return Err(format!("invalid value for header `{name}`"));
                }
                clean_req.insert(name, v);
            }
            *set_request_headers = clean_req;
            for k in remove_request_headers.iter_mut() {
                *k = validate_header_name(k)?;
            }
            let mut clean_resp = HashMap::with_capacity(set_response_headers.len());
            for (k, v) in set_response_headers.drain() {
                let name = validate_header_name(&k)?;
                if v.len() > 4096 || v.contains('\r') || v.contains('\n') {
                    return Err(format!("invalid value for header `{name}`"));
                }
                clean_resp.insert(name, v);
            }
            *set_response_headers = clean_resp;
            for k in remove_response_headers.iter_mut() {
                *k = validate_header_name(k)?;
            }
            Ok(())
        }
        _ => Err(format!("action type does not match phase `{}`", phase.as_str())),
    }
}

/// Request attributes passed into the Edge Rules matcher.
pub struct MatchContext<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub method: &'a str,
    pub client_ip: Option<IpAddr>,
    pub country: Option<&'a str>,
    pub headers: &'a HeaderMap,
}

pub fn host_matches(pattern: &str, host: &str) -> bool {
    if pattern == "*" || pattern == host {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host.len() > suffix.len() + 1
            && host.ends_with(suffix)
            && host.as_bytes()[host.len() - suffix.len() - 1] == b'.';
    }
    false
}

pub fn rule_matches(matcher: &EdgeRuleMatch, ctx: &MatchContext<'_>) -> bool {
    if !matcher.hosts.is_empty() && !matcher.hosts.iter().any(|h| host_matches(h, ctx.host)) {
        return false;
    }
    if let Some(prefix) = matcher.path_prefix.as_deref()
        && !ctx.path.starts_with(prefix)
    {
        return false;
    }
    if !matcher.methods.is_empty() && !matcher.methods.iter().any(|m| m.eq_ignore_ascii_case(ctx.method)) {
        return false;
    }
    if !matcher.countries.is_empty() {
        let Some(cc) = ctx.country else { return false };
        if !matcher.countries.iter().any(|c| c.eq_ignore_ascii_case(cc)) {
            return false;
        }
    }
    if !matcher.ip_cidrs.is_empty() {
        let Some(ip) = ctx.client_ip else { return false };
        if !matcher.ip_cidrs.iter().any(|cidr| crate::access::ip_matches(cidr, ip)) {
            return false;
        }
    }
    if !matcher.user_agent_contains.is_empty() {
        let ua = ctx
            .headers
            .get(http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matcher.user_agent_contains.iter().any(|needle| ua.contains(needle)) {
            return false;
        }
    }
    if let Some(hm) = &matcher.header_match {
        let Some(actual) = ctx.headers.get(hm.name.as_str()).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        if hm.contains {
            if !actual.to_ascii_lowercase().contains(&hm.value.to_ascii_lowercase()) {
                return false;
            }
        } else if !hm.value.is_empty() && actual != hm.value {
            return false;
        }
    }
    true
}

/// Builds the `Location` header for a Redirect action, preserving query string when requested.
pub fn build_redirect_location(target_url: &str, raw_query: Option<&str>, preserve_query: bool) -> String {
    if !preserve_query {
        return target_url.to_owned();
    }
    let Some(q) = raw_query.filter(|q| !q.is_empty()) else {
        return target_url.to_owned();
    };
    if target_url.contains('?') { format!("{target_url}&{q}") } else { format!("{target_url}?{q}") }
}

/// Filters enabled rules for one phase in already-sorted priority order.
pub fn rules_for_phase(rules: &[EdgeRule], phase: EdgeRulePhase) -> impl Iterator<Item = &EdgeRule> {
    rules.iter().filter(move |r| r.enabled && r.phase == phase)
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;
    use selvedge_store::edge::EdgeHeaderMatch;

    use super::*;

    #[test]
    fn validates_and_normalizes_rules() {
        let mut inp = EdgeRuleInput {
            name: "  Block bots  ".into(),
            phase: EdgeRulePhase::Waf,
            priority: 10,
            enabled: true,
            matcher: EdgeRuleMatch {
                hosts: vec!["*.Example.COM.".into()],
                path_prefix: Some("/api".into()),
                methods: vec!["post".into()],
                countries: vec!["cn".into()],
                ip_cidrs: vec!["203.0.113.0/24".into()],
                user_agent_contains: vec!["BadBot".into()],
                header_match: Some(EdgeHeaderMatch {
                    name: "X-Custom".into(),
                    value: "abc".into(),
                    contains: false,
                }),
            },
            action: EdgeRuleAction::Block { status: 403, body: Some("nope".into()) },
        };
        assert!(validate_input(&mut inp).is_ok());
        assert_eq!(inp.name, "Block bots");
        assert_eq!(inp.matcher.hosts, vec!["*.example.com"]);
        assert_eq!(inp.matcher.countries, vec!["CN"]);
        assert_eq!(inp.matcher.user_agent_contains, vec!["badbot"]);

        // Internal header transforms must be rejected.
        let mut bad = EdgeRuleInput {
            name: "Spoof".into(),
            phase: EdgeRulePhase::Transform,
            priority: 10,
            enabled: true,
            matcher: EdgeRuleMatch::default(),
            action: EdgeRuleAction::Transform {
                set_request_headers: HashMap::from([("x-selvedge-account".into(), "evil".into())]),
                remove_request_headers: vec![],
                set_response_headers: HashMap::new(),
                remove_response_headers: vec![],
            },
        };
        assert!(validate_input(&mut bad).is_err());
    }

    #[test]
    fn matches_hosts_country_ip_ua_and_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("user-agent", HeaderValue::from_static("SuperBadBot/2.0"));
        headers.insert("x-env", HeaderValue::from_static("staging-eu"));
        let ctx = MatchContext {
            host: "api.acme.example",
            path: "/v1/login",
            method: "POST",
            client_ip: Some("203.0.113.42".parse().unwrap()),
            country: Some("DE"),
            headers: &headers,
        };
        let m = EdgeRuleMatch {
            hosts: vec!["*.acme.example".into()],
            path_prefix: Some("/v1/".into()),
            methods: vec!["POST".into()],
            countries: vec!["DE".into(), "FR".into()],
            ip_cidrs: vec!["203.0.113.0/24".into()],
            user_agent_contains: vec!["badbot".into()],
            header_match: Some(EdgeHeaderMatch {
                name: "x-env".into(),
                value: "staging".into(),
                contains: true,
            }),
        };
        assert!(rule_matches(&m, &ctx));
        assert!(!host_matches("*.acme.example", "acme.example"));
        assert_eq!(
            build_redirect_location("https://new.example/app", Some("a=1"), true),
            "https://new.example/app?a=1"
        );
    }
}
