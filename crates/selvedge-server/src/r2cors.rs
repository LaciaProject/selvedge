//! R2 bucket CORS validation, preflight/response header evaluation, and S3 XML
//! serialization (RFC 0010).

use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_RULES: usize = 100;
const VALID_METHODS: &[&str] = &["GET", "PUT", "POST", "DELETE", "HEAD"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllowedCors {
    pub origins: Vec<String>,
    pub methods: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorsRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub allowed: AllowedCors,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expose_headers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_seconds: Option<u32>,
}

/// Validates and normalizes a Cloudflare R2 CORS rules JSON array.
pub fn parse_rules(raw: &Value) -> Result<Vec<CorsRule>, String> {
    let arr = raw.as_array().ok_or_else(|| "CORS rules must be a JSON array".to_owned())?;
    if arr.len() > MAX_RULES {
        return Err(format!("at most {MAX_RULES} CORS rules are allowed"));
    }
    let mut rules: Vec<CorsRule> =
        serde_json::from_value(raw.clone()).map_err(|e| format!("invalid CORS rule: {e}"))?;
    validate_rules(&mut rules)?;
    Ok(rules)
}

pub fn validate_rules(rules: &mut [CorsRule]) -> Result<(), String> {
    if rules.len() > MAX_RULES {
        return Err(format!("at most {MAX_RULES} CORS rules are allowed"));
    }
    for (idx, rule) in rules.iter_mut().enumerate() {
        if rule.allowed.origins.is_empty() {
            return Err(format!("CORS rule #{idx}: allowed.origins must not be empty"));
        }
        for origin in &mut rule.allowed.origins {
            *origin = origin.trim().to_owned();
            if origin.is_empty() || origin.contains(char::is_whitespace) {
                return Err(format!("CORS rule #{idx}: invalid origin '{origin}'"));
            }
            if origin.matches('*').count() > 1 {
                return Err(format!("CORS rule #{idx}: origin '{origin}' may contain at most one '*'"));
            }
        }
        if rule.allowed.methods.is_empty() {
            return Err(format!("CORS rule #{idx}: allowed.methods must not be empty"));
        }
        for m in &mut rule.allowed.methods {
            *m = m.trim().to_ascii_uppercase();
            if !VALID_METHODS.contains(&m.as_str()) {
                return Err(format!(
                    "CORS rule #{idx}: unsupported method '{m}' (allowed: GET, PUT, POST, DELETE, HEAD)"
                ));
            }
        }
        for h in &mut rule.allowed.headers {
            *h = h.trim().to_ascii_lowercase();
            if h.is_empty() || h.contains(char::is_whitespace) {
                return Err(format!("CORS rule #{idx}: invalid allowed header '{h}'"));
            }
        }
        for h in &mut rule.expose_headers {
            *h = h.trim().to_owned();
            if h.is_empty() || h.contains(char::is_whitespace) {
                return Err(format!("CORS rule #{idx}: invalid exposeHeader '{h}'"));
            }
        }
        if let Some(age) = rule.max_age_seconds
            && age > 86_400
        {
            return Err(format!("CORS rule #{idx}: maxAgeSeconds must be between 0 and 86400"));
        }
    }
    Ok(())
}

/// Decodes persisted JSONB rules, ignoring malformed data defensively.
pub fn load_rules(raw: &Value) -> Vec<CorsRule> {
    parse_rules(raw).unwrap_or_default()
}

fn wildcard_match_ci(pattern: &str, candidate: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let p = pattern.to_ascii_lowercase();
    let c = candidate.to_ascii_lowercase();
    if let Some((prefix, suffix)) = p.split_once('*') {
        c.len() >= prefix.len() + suffix.len() && c.starts_with(prefix) && c.ends_with(suffix)
    } else {
        c == p
    }
}

fn origin_matches(rule: &CorsRule, origin: &str) -> bool {
    rule.allowed.origins.iter().any(|p| wildcard_match_ci(p, origin))
}

fn method_matches(rule: &CorsRule, method: &str) -> bool {
    rule.allowed.methods.iter().any(|m| m.eq_ignore_ascii_case(method))
}

fn headers_match(rule: &CorsRule, requested: &[String]) -> bool {
    if requested.is_empty() {
        return true;
    }
    if rule.allowed.headers.iter().any(|h| h == "*") {
        return true;
    }
    requested.iter().all(|req_h| rule.allowed.headers.iter().any(|p| wildcard_match_ci(p, req_h)))
}

fn append_vary(headers: &mut HeaderMap, tokens: &[&str]) {
    let mut existing: Vec<String> = headers
        .get_all(header::VARY)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    for tok in tokens {
        if !existing.iter().any(|e| e.eq_ignore_ascii_case(tok)) {
            existing.push((*tok).to_owned());
        }
    }
    if let Ok(v) = HeaderValue::from_str(&existing.join(", ")) {
        headers.insert(header::VARY, v);
    }
}

fn allow_origin_value(rule: &CorsRule, origin: &str) -> String {
    if rule.allowed.origins.iter().any(|o| o == "*") { "*".to_owned() } else { origin.to_owned() }
}

/// Evaluates an HTTP `OPTIONS` CORS preflight request against bucket rules.
pub fn preflight_headers(rules: &[CorsRule], req_headers: &HeaderMap) -> Option<HeaderMap> {
    let origin = req_headers.get(header::ORIGIN)?.to_str().ok()?.trim();
    let req_method = req_headers
        .get(header::ACCESS_CONTROL_REQUEST_METHOD)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let req_hdrs: Vec<String> = req_headers
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .and_then(|v| v.to_str().ok())
        .map(|raw| raw.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();

    let rule = rules.iter().find(|r| {
        origin_matches(r, origin) && method_matches(r, req_method) && headers_match(r, &req_hdrs)
    })?;

    let mut out = HeaderMap::new();
    let ao = allow_origin_value(rule, origin);
    if let Ok(v) = HeaderValue::from_str(&ao) {
        out.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    if let Ok(v) = HeaderValue::from_str(&rule.allowed.methods.join(", ")) {
        out.insert(header::ACCESS_CONTROL_ALLOW_METHODS, v);
    }
    if !req_hdrs.is_empty() {
        let allowed = if rule.allowed.headers.iter().any(|h| h == "*") {
            req_hdrs.join(", ")
        } else {
            rule.allowed.headers.join(", ")
        };
        if let Ok(v) = HeaderValue::from_str(&allowed) {
            out.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, v);
        }
    } else if !rule.allowed.headers.is_empty()
        && let Ok(v) = HeaderValue::from_str(&rule.allowed.headers.join(", "))
    {
        out.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, v);
    }
    if !rule.expose_headers.is_empty()
        && let Ok(v) = HeaderValue::from_str(&rule.expose_headers.join(", "))
    {
        out.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, v);
    }
    if let Some(age) = rule.max_age_seconds
        && let Ok(v) = HeaderValue::from_str(&age.to_string())
    {
        out.insert(header::ACCESS_CONTROL_MAX_AGE, v);
    }
    append_vary(&mut out, &["Origin", "Access-Control-Request-Method", "Access-Control-Request-Headers"]);
    Some(out)
}

/// Applies CORS headers to an actual (non-OPTIONS) response when `Origin` matches a rule.
pub fn apply_actual_cors(
    rules: &[CorsRule],
    req_headers: &HeaderMap,
    method: &Method,
    resp_headers: &mut HeaderMap,
) {
    let Some(origin) = req_headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(str::trim) else {
        return;
    };
    let Some(rule) = rules.iter().find(|r| origin_matches(r, origin) && method_matches(r, method.as_str()))
    else {
        return;
    };
    let ao = allow_origin_value(rule, origin);
    if let Ok(v) = HeaderValue::from_str(&ao) {
        resp_headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    if !rule.expose_headers.is_empty()
        && let Ok(v) = HeaderValue::from_str(&rule.expose_headers.join(", "))
    {
        resp_headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, v);
    }
    if let Some(age) = rule.max_age_seconds
        && let Ok(v) = HeaderValue::from_str(&age.to_string())
    {
        resp_headers.insert(header::ACCESS_CONTROL_MAX_AGE, v);
    }
    append_vary(resp_headers, &["Origin"]);
}

pub fn preflight_status_response(rules: &[CorsRule], req_headers: &HeaderMap) -> (StatusCode, HeaderMap) {
    match preflight_headers(rules, req_headers) {
        Some(h) => (StatusCode::NO_CONTENT, h),
        None => {
            let mut h = HeaderMap::new();
            h.insert(HeaderName::from_static("vary"), HeaderValue::from_static("Origin"));
            (StatusCode::FORBIDDEN, h)
        }
    }
}

// ---- S3 XML conversion (`GET/PUT /bucket?cors`) ----

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unesc(s: &str) -> String {
    s.replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

fn extract_tag_values(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else { break };
        out.push(xml_unesc(after[..end].trim()));
        rest = &after[end + close.len()..];
    }
    out
}

pub fn rules_to_s3_xml(rules: &[CorsRule]) -> String {
    let mut out = String::from("<CORSConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">");
    for r in rules {
        out.push_str("<CORSRule>");
        if let Some(id) = &r.id {
            out.push_str(&format!("<ID>{}</ID>", xml_esc(id)));
        }
        for o in &r.allowed.origins {
            out.push_str(&format!("<AllowedOrigin>{}</AllowedOrigin>", xml_esc(o)));
        }
        for m in &r.allowed.methods {
            out.push_str(&format!("<AllowedMethod>{}</AllowedMethod>", xml_esc(m)));
        }
        for h in &r.allowed.headers {
            out.push_str(&format!("<AllowedHeader>{}</AllowedHeader>", xml_esc(h)));
        }
        for h in &r.expose_headers {
            out.push_str(&format!("<ExposeHeader>{}</ExposeHeader>", xml_esc(h)));
        }
        if let Some(age) = r.max_age_seconds {
            out.push_str(&format!("<MaxAgeSeconds>{age}</MaxAgeSeconds>"));
        }
        out.push_str("</CORSRule>");
    }
    out.push_str("</CORSConfiguration>");
    out
}

pub fn parse_s3_cors_xml(xml: &str) -> Result<Vec<CorsRule>, String> {
    let blocks = extract_tag_values(xml, "CORSRule");
    if blocks.is_empty() {
        return Err("CORSConfiguration must contain at least one CORSRule".into());
    }
    let mut rules = Vec::with_capacity(blocks.len());
    for block in blocks {
        let id = extract_tag_values(&block, "ID").into_iter().next().filter(|s| !s.is_empty());
        let origins = extract_tag_values(&block, "AllowedOrigin");
        let methods = extract_tag_values(&block, "AllowedMethod");
        let headers = extract_tag_values(&block, "AllowedHeader");
        let expose_headers = extract_tag_values(&block, "ExposeHeader");
        let max_age_seconds = match extract_tag_values(&block, "MaxAgeSeconds").into_iter().next() {
            Some(raw) if !raw.is_empty() => {
                Some(raw.parse::<u32>().map_err(|_| format!("invalid MaxAgeSeconds '{raw}'"))?)
            }
            _ => None,
        };
        rules.push(CorsRule {
            id,
            allowed: AllowedCors { origins, methods, headers },
            expose_headers,
            max_age_seconds,
        });
    }
    validate_rules(&mut rules)?;
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn validates_and_matches_preflight_and_actual() {
        let rules = parse_rules(&json!([
            {
                "id": "uploads",
                "allowed": {
                    "origins": ["https://*.example.com"],
                    "methods": ["get", "put"],
                    "headers": ["content-type", "x-amz-*"]
                },
                "exposeHeaders": ["etag"],
                "maxAgeSeconds": 3600
            }
        ]))
        .unwrap();

        let mut req = HeaderMap::new();
        req.insert(header::ORIGIN, HeaderValue::from_static("https://app.example.com"));
        req.insert(header::ACCESS_CONTROL_REQUEST_METHOD, HeaderValue::from_static("PUT"));
        req.insert(
            header::ACCESS_CONTROL_REQUEST_HEADERS,
            HeaderValue::from_static("Content-Type, X-Amz-Date"),
        );

        let pre = preflight_headers(&rules, &req).expect("preflight should match");
        assert_eq!(pre.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(), "https://app.example.com");
        assert_eq!(pre.get(header::ACCESS_CONTROL_ALLOW_METHODS).unwrap(), "GET, PUT");
        assert_eq!(pre.get(header::ACCESS_CONTROL_EXPOSE_HEADERS).unwrap(), "etag");
        assert_eq!(pre.get(header::ACCESS_CONTROL_MAX_AGE).unwrap(), "3600");

        let mut bad_req = req.clone();
        bad_req.insert(header::ORIGIN, HeaderValue::from_static("https://evil.org"));
        assert!(preflight_headers(&rules, &bad_req).is_none());

        let mut resp = HeaderMap::new();
        apply_actual_cors(&rules, &req, &Method::PUT, &mut resp);
        assert_eq!(resp.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(), "https://app.example.com");
        assert_eq!(resp.get(header::VARY).unwrap(), "Origin");
    }

    #[test]
    fn s3_xml_round_trip() {
        let orig = parse_rules(&json!([
            {
                "id": "r1",
                "allowed": {
                    "origins": ["*"],
                    "methods": ["GET", "HEAD", "PUT"],
                    "headers": ["*"]
                },
                "exposeHeaders": ["ETag"],
                "maxAgeSeconds": 600
            }
        ]))
        .unwrap();
        let xml = rules_to_s3_xml(&orig);
        let parsed = parse_s3_cors_xml(&xml).unwrap();
        assert_eq!(parsed, orig);
    }
}
