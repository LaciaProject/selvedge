//! Selvedge Access policy engine, Ed25519 JWT signing/verification, and
//! gateway rule snapshot (RFC 0005).

use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use selvedge_store::access::{
    AccessApp, AccessPolicy, AccessRule, GatewayServiceToken, PolicyDecision, split_domain,
};
use selvedge_store::{Db, SecretBox};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const ACCESS_KEY_AAD: &str = "selvedge-access-signing-key";

/// Public Ed25519 JWK served at `/cdn-cgi/access/certs` and synced to gateways.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicJwk {
    pub kty: String,
    pub crv: String,
    pub alg: String,
    #[serde(rename = "use")]
    pub use_: String,
    pub kid: String,
    pub x: String,
}

impl PublicJwk {
    pub fn from_raw(kid: String, public_key: &[u8]) -> Self {
        Self {
            kty: "OKP".into(),
            crv: "Ed25519".into(),
            alg: "EdDSA".into(),
            use_: "sig".into(),
            kid,
            x: B64.encode(public_key),
        }
    }

    pub fn raw_bytes(&self) -> Result<Vec<u8>> {
        let bytes = B64.decode(&self.x).context("decoding JWK x")?;
        ensure!(bytes.len() == 32, "Ed25519 public key must be 32 bytes");
        Ok(bytes)
    }
}

/// Decrypted active signing key (stays strictly in the API process).
pub struct ActiveKey {
    pub kid: String,
    pair: Ed25519KeyPair,
    pub jwk: PublicJwk,
}

/// Ensures at least one active Ed25519 signing key exists in PostgreSQL and
/// returns the newest active key for signing.
pub async fn ensure_active_key(db: &Db, secrets: &SecretBox) -> Result<ActiveKey> {
    if let Some(row) = db.active_access_keys().await?.into_iter().next() {
        return open_key(row.kid, &row.pkcs8_sealed, &row.public_key, secrets);
    }
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow!("generating Ed25519 key"))?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow!("parsing Ed25519 key"))?;
    let public_key = pair.public_key().as_ref().to_vec();
    let kid = hex::encode(&Sha256::digest(&public_key)[..8]);
    let sealed = secrets.seal(pkcs8.as_ref(), ACCESS_KEY_AAD)?;
    db.insert_access_key(&kid, &sealed, &public_key).await?;
    // Re-read in case another API replica inserted concurrently.
    let row = db
        .active_access_keys()
        .await?
        .into_iter()
        .next()
        .context("access signing key missing after insert")?;
    open_key(row.kid, &row.pkcs8_sealed, &row.public_key, secrets)
}

pub async fn public_jwks(db: &Db, secrets: &SecretBox) -> Result<Vec<PublicJwk>> {
    let rows = db.active_access_keys().await?;
    if rows.is_empty() {
        let active = ensure_active_key(db, secrets).await?;
        return Ok(vec![active.jwk]);
    }
    Ok(rows.into_iter().map(|r| PublicJwk::from_raw(r.kid, &r.public_key)).collect())
}

fn open_key(kid: String, pkcs8_sealed: &[u8], public_key: &[u8], secrets: &SecretBox) -> Result<ActiveKey> {
    let plain = secrets.open(pkcs8_sealed, ACCESS_KEY_AAD)?;
    let pair = Ed25519KeyPair::from_pkcs8(&plain).map_err(|_| anyhow!("loading Ed25519 key {kid}"))?;
    let jwk = PublicJwk::from_raw(kid.clone(), public_key);
    Ok(ActiveKey { kid, pair, jwk })
}

/// JWT claims embedded in `CF_Authorization` and `Cf-Access-Jwt-Assertion`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccessClaims {
    pub aud: Vec<String>,
    pub sub: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub common_name: Option<String>,
    pub iss: String,
    pub iat: i64,
    pub exp: i64,
    #[serde(rename = "type")]
    pub token_type: String,
}

#[derive(Serialize, Deserialize)]
struct JwtHeader {
    alg: String,
    typ: String,
    kid: String,
}

pub fn sign_jwt(key: &ActiveKey, claims: &AccessClaims) -> Result<String> {
    let header = JwtHeader { alg: "EdDSA".into(), typ: "JWT".into(), kid: key.kid.clone() };
    let h = B64.encode(serde_json::to_vec(&header)?);
    let p = B64.encode(serde_json::to_vec(claims)?);
    let input = format!("{h}.{p}");
    let sig = key.pair.sign(input.as_bytes());
    Ok(format!("{input}.{}", B64.encode(sig.as_ref())))
}

pub fn verify_jwt(token: &str, keys: &[PublicJwk], expected_aud: &str, now: i64) -> Result<AccessClaims> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        bail!("malformed JWT");
    };
    let header: JwtHeader = serde_json::from_slice(&B64.decode(h).context("decoding JWT header")?)
        .context("parsing JWT header")?;
    ensure!(header.alg == "EdDSA", "unsupported JWT alg {}", header.alg);
    let sig = B64.decode(s).context("decoding JWT signature")?;
    let signing_input = format!("{h}.{p}");
    let key =
        keys.iter().find(|k| k.kid == header.kid).ok_or_else(|| anyhow!("unknown JWT kid {}", header.kid))?;
    let pub_bytes = key.raw_bytes()?;
    UnparsedPublicKey::new(&ED25519, &pub_bytes)
        .verify(signing_input.as_bytes(), &sig)
        .map_err(|_| anyhow!("invalid JWT signature"))?;
    let claims: AccessClaims = serde_json::from_slice(&B64.decode(p).context("decoding JWT payload")?)
        .context("parsing JWT payload")?;
    ensure!(claims.aud.iter().any(|a| a == expected_aud), "JWT audience mismatch");
    ensure!(claims.exp > now, "JWT expired");
    ensure!(claims.iat <= now + 60, "JWT issued in the future");
    Ok(claims)
}

/// Snapshot synced from API to Gateways inside `/internal/v1/routes`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GatewayAccessTable {
    #[serde(default)]
    pub dash_url: Option<String>,
    #[serde(default)]
    pub jwks: Vec<PublicJwk>,
    #[serde(default)]
    pub apps: Vec<AccessApp>,
    #[serde(default)]
    pub service_tokens: Vec<GatewayServiceToken>,
}

/// Validates every rule in a policy before saving to the database.
pub fn validate_rules(rules: &[AccessRule]) -> Result<()> {
    for r in rules {
        match r {
            AccessRule::Everyone {} | AccessRule::AnyValidServiceToken {} => {}
            AccessRule::Email { email } => {
                let e = email.trim();
                ensure!(e.contains('@') && !e.contains(char::is_whitespace), "invalid email rule: {email}");
            }
            AccessRule::EmailDomain { domain } => {
                let d = domain.trim().trim_start_matches('@');
                ensure!(
                    !d.is_empty() && d.contains('.') && !d.contains(char::is_whitespace),
                    "invalid email_domain rule: {domain}"
                );
            }
            AccessRule::Group { name } => {
                ensure!(!name.trim().is_empty(), "group name cannot be empty");
            }
            AccessRule::Ip { ip } => {
                parse_cidr(ip).with_context(|| format!("invalid ip/CIDR rule: {ip}"))?;
            }
            AccessRule::Country { country_code } => {
                let c = country_code.trim();
                ensure!(
                    c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()),
                    "invalid country_code: {country_code}"
                );
            }
            AccessRule::ServiceToken { token_id } => {
                ensure!(!token_id.trim().is_empty(), "service_token token_id cannot be empty");
            }
        }
    }
    Ok(())
}

/// Matches the most specific enabled Access application for `(host, path)`.
/// Host match is exact (case-insensitive); path prefix match respects segment
/// boundaries (`/admin` matches `/admin` and `/admin/foo`, not `/administrator`).
pub fn match_app<'a>(apps: &'a [AccessApp], host: &str, path: &str) -> Option<&'a AccessApp> {
    let host_lc = host.trim_end_matches('.').to_ascii_lowercase();
    let mut best: Option<(&AccessApp, usize)> = None;
    for app in apps {
        if !app.enabled {
            continue;
        }
        let (app_host, app_path) = split_domain(&app.domain);
        if app_host != host_lc {
            continue;
        }
        let specificity = match app_path {
            None => 0,
            Some(prefix) => {
                if path == prefix || path.starts_with(&format!("{prefix}/")) {
                    prefix.len()
                } else {
                    continue;
                }
            }
        };
        if best.is_none_or(|(_, s)| specificity > s) {
            best = Some((app, specificity));
        }
    }
    best.map(|(a, _)| a)
}

/// Checks whether a full redirect URL stays within `app.domain`.
pub fn url_matches_app(app: &AccessApp, url: &url::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    let (app_host, app_path) = split_domain(&app.domain);
    if host.trim_end_matches('.').to_ascii_lowercase() != app_host {
        return false;
    }
    match app_path {
        None => true,
        Some(prefix) => {
            let p = url.path();
            p == prefix || p.starts_with(&format!("{prefix}/"))
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserIdentity<'a> {
    pub email: Option<&'a str>,
    pub groups: &'a [String],
}

#[derive(Debug, Clone, Default)]
pub struct EvalContext<'a> {
    pub client_ip: Option<IpAddr>,
    pub country: Option<&'a str>,
    pub identity: Option<UserIdentity<'a>>,
    pub service_token_id: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum EvalOutcome {
    Bypass { policy_id: String, policy_name: String },
    AllowUser { policy_id: String, policy_name: String },
    AllowServiceToken { policy_id: String, policy_name: String },
    Deny { policy_id: Option<String>, policy_name: Option<String>, reason: String },
    Unauthenticated,
}

/// Evaluates an application's ordered policy list against `ctx`.
pub fn evaluate_app(app: &AccessApp, ctx: &EvalContext<'_>) -> EvalOutcome {
    // 1. Bypass policies (no authentication required when matched).
    for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Bypass) {
        if policy_matches(p, ctx) {
            return EvalOutcome::Bypass { policy_id: p.id.clone(), policy_name: p.name.clone() };
        }
    }

    // 2. Service Token path (`non_identity`).
    if ctx.service_token_id.is_some() {
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Deny) {
            if policy_matches(p, ctx) {
                return EvalOutcome::Deny {
                    policy_id: Some(p.id.clone()),
                    policy_name: Some(p.name.clone()),
                    reason: format!("Denied by policy '{}'", p.name),
                };
            }
        }
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::NonIdentity) {
            if policy_matches(p, ctx) {
                return EvalOutcome::AllowServiceToken {
                    policy_id: p.id.clone(),
                    policy_name: p.name.clone(),
                };
            }
        }
        return EvalOutcome::Deny {
            policy_id: None,
            policy_name: None,
            reason: "No Service Auth policy matched this service token".into(),
        };
    }

    // 3. Human identity path (`deny` overrides `allow`).
    if ctx.identity.is_some() {
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Deny) {
            if policy_matches(p, ctx) {
                return EvalOutcome::Deny {
                    policy_id: Some(p.id.clone()),
                    policy_name: Some(p.name.clone()),
                    reason: format!("Denied by policy '{}'", p.name),
                };
            }
        }
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Allow) {
            if policy_matches(p, ctx) {
                return EvalOutcome::AllowUser { policy_id: p.id.clone(), policy_name: p.name.clone() };
            }
        }
        return EvalOutcome::Deny {
            policy_id: None,
            policy_name: None,
            reason: "No Allow policy matched this user".into(),
        };
    }

    EvalOutcome::Unauthenticated
}

fn policy_matches(p: &AccessPolicy, ctx: &EvalContext<'_>) -> bool {
    if p.include.is_empty() {
        return false;
    }
    let included = p.include.iter().any(|r| rule_matches(r, ctx, p.decision));
    if !included {
        return false;
    }
    if p.exclude.iter().any(|r| rule_matches(r, ctx, p.decision)) {
        return false;
    }
    p.require.iter().all(|r| rule_matches(r, ctx, p.decision))
}

fn rule_matches(rule: &AccessRule, ctx: &EvalContext<'_>, decision: PolicyDecision) -> bool {
    match rule {
        AccessRule::Everyone {} => match decision {
            PolicyDecision::Bypass => true,
            _ => ctx.identity.is_some(),
        },
        AccessRule::Email { email } => ctx
            .identity
            .as_ref()
            .and_then(|id| id.email)
            .is_some_and(|e| e.eq_ignore_ascii_case(email.trim())),
        AccessRule::EmailDomain { domain } => {
            let want = domain.trim().trim_start_matches('@');
            ctx.identity
                .as_ref()
                .and_then(|id| id.email)
                .and_then(|e| e.rsplit_once('@'))
                .is_some_and(|(_, d)| d.eq_ignore_ascii_case(want))
        }
        AccessRule::Group { name } => {
            ctx.identity.as_ref().is_some_and(|id| id.groups.iter().any(|g| g == name.trim()))
        }
        AccessRule::Ip { ip } => ctx.client_ip.is_some_and(|addr| ip_matches(ip, addr)),
        AccessRule::Country { country_code } => {
            ctx.country.is_some_and(|c| c.eq_ignore_ascii_case(country_code.trim()))
        }
        AccessRule::ServiceToken { token_id } => ctx.service_token_id.is_some_and(|id| id == token_id.trim()),
        AccessRule::AnyValidServiceToken {} => ctx.service_token_id.is_some(),
    }
}

fn parse_cidr(raw: &str) -> Result<(IpAddr, u8)> {
    let raw = raw.trim();
    if let Some((ip_s, prefix_s)) = raw.split_once('/') {
        let addr: IpAddr = ip_s.parse().context("invalid IP address")?;
        let prefix: u8 = prefix_s.parse().context("invalid CIDR prefix")?;
        let max = match addr {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        ensure!(prefix <= max, "CIDR prefix /{prefix} exceeds /{max}");
        Ok((addr, prefix))
    } else {
        let addr: IpAddr = raw.parse().context("invalid IP address")?;
        let max = match addr {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        Ok((addr, max))
    }
}

pub fn ip_matches(cidr: &str, addr: IpAddr) -> bool {
    let Ok((net, prefix)) = parse_cidr(cidr) else { return false };
    match (net, addr) {
        (IpAddr::V4(n), IpAddr::V4(a)) => {
            if prefix == 0 {
                return true;
            }
            let mask = !0u32 << (32 - prefix);
            (u32::from(n) & mask) == (u32::from(a) & mask)
        }
        (IpAddr::V6(n), IpAddr::V6(a)) => {
            if prefix == 0 {
                return true;
            }
            let mask = !0u128 << (128 - prefix);
            (u128::from(n) & mask) == (u128::from(a) & mask)
        }
        _ => false,
    }
}

/// Verifies a presented `CF-Access-Client-Id` / `CF-Access-Client-Secret`
/// pair against the synced account service tokens in constant time.
pub fn verify_service_token<'a>(
    tokens: &'a [GatewayServiceToken],
    account_id: &str,
    client_id: &str,
    client_secret: &str,
    now: i64,
) -> Option<&'a GatewayServiceToken> {
    let presented_hash = Sha256::digest(client_secret.as_bytes());
    let tok = tokens.iter().find(|t| t.account_id == account_id && t.client_id == client_id)?;
    if let Some(exp) = tok.expires_at_unix
        && exp <= now
    {
        return None;
    }
    let expected = hex::decode(&tok.secret_hash_hex).ok()?;
    crate::constant_time_eq(&presented_hash, &expected).then_some(tok)
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_app(domain: &str, policies: Vec<AccessPolicy>) -> AccessApp {
        AccessApp {
            id: "app1".into(),
            account_id: "acct1".into(),
            name: "Admin".into(),
            domain: domain.into(),
            aud: "aud-123".into(),
            session_duration: 3600,
            enabled: true,
            policies,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn policy(
        id: &str,
        decision: PolicyDecision,
        include: Vec<AccessRule>,
        exclude: Vec<AccessRule>,
        require: Vec<AccessRule>,
    ) -> AccessPolicy {
        AccessPolicy {
            id: id.into(),
            app_id: "app1".into(),
            name: id.into(),
            decision,
            precedence: 1,
            include,
            exclude,
            require,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn cidr_matching_v4_and_v6() {
        assert!(ip_matches("10.0.0.0/8", "10.23.45.67".parse().unwrap()));
        assert!(!ip_matches("10.0.0.0/8", "11.0.0.1".parse().unwrap()));
        assert!(ip_matches("0.0.0.0/0", "203.0.113.1".parse().unwrap()));
        assert!(ip_matches("203.0.113.7", "203.0.113.7".parse().unwrap()));
        assert!(!ip_matches("203.0.113.7", "203.0.113.8".parse().unwrap()));
        assert!(ip_matches("2001:db8::/32", "2001:db8::abcd".parse().unwrap()));
        assert!(!ip_matches("2001:db8::/32", "2001:db9::1".parse().unwrap()));
        assert!(ip_matches("::/0", "::1".parse().unwrap()));
    }

    #[test]
    fn longest_path_prefix_matching() {
        let root = sample_app("app.example.com", vec![]);
        let mut admin = sample_app("app.example.com/admin", vec![]);
        admin.id = "admin".into();
        let apps = vec![root, admin];
        assert_eq!(match_app(&apps, "app.example.com", "/").unwrap().id, "app1");
        assert_eq!(match_app(&apps, "app.example.com", "/admin").unwrap().id, "admin");
        assert_eq!(match_app(&apps, "app.example.com", "/admin/users").unwrap().id, "admin");
        // Must respect path segment boundaries!
        assert_eq!(match_app(&apps, "app.example.com", "/administrator").unwrap().id, "app1");
        assert!(match_app(&apps, "other.example.com", "/admin").is_none());
    }

    #[test]
    fn policy_evaluation_precedence_and_rules() {
        let app = sample_app(
            "admin.example.com",
            vec![
                policy(
                    "bypass-office",
                    PolicyDecision::Bypass,
                    vec![AccessRule::Ip { ip: "10.1.0.0/16".into() }],
                    vec![],
                    vec![],
                ),
                policy(
                    "allow-eng",
                    PolicyDecision::Allow,
                    vec![AccessRule::EmailDomain { domain: "example.com".into() }],
                    vec![AccessRule::Email { email: "banned@example.com".into() }],
                    vec![AccessRule::Group { name: "eng".into() }],
                ),
                policy(
                    "deny-cn",
                    PolicyDecision::Deny,
                    vec![AccessRule::Country { country_code: "XX".into() }],
                    vec![],
                    vec![],
                ),
                policy(
                    "ci-bot",
                    PolicyDecision::NonIdentity,
                    vec![AccessRule::AnyValidServiceToken {}],
                    vec![],
                    vec![],
                ),
            ],
        );

        // Unauthenticated outside office -> Unauthenticated
        assert_eq!(
            evaluate_app(
                &app,
                &EvalContext { client_ip: Some("203.0.113.5".parse().unwrap()), ..Default::default() }
            ),
            EvalOutcome::Unauthenticated
        );

        // Office IP bypasses auth
        assert_eq!(
            evaluate_app(
                &app,
                &EvalContext { client_ip: Some("10.1.2.3".parse().unwrap()), ..Default::default() }
            ),
            EvalOutcome::Bypass { policy_id: "bypass-office".into(), policy_name: "bypass-office".into() }
        );

        // User with domain + required group -> Allow
        let eng = vec!["eng".to_owned()];
        assert_eq!(
            evaluate_app(
                &app,
                &EvalContext {
                    identity: Some(UserIdentity { email: Some("alice@example.com"), groups: &eng }),
                    ..Default::default()
                }
            ),
            EvalOutcome::AllowUser { policy_id: "allow-eng".into(), policy_name: "allow-eng".into() }
        );

        // Excluded email -> Deny
        assert!(matches!(
            evaluate_app(
                &app,
                &EvalContext {
                    identity: Some(UserIdentity { email: Some("banned@example.com"), groups: &eng }),
                    ..Default::default()
                }
            ),
            EvalOutcome::Deny { .. }
        ));

        // Explicit Deny country overrides Allow
        assert!(matches!(
            evaluate_app(
                &app,
                &EvalContext {
                    country: Some("XX"),
                    identity: Some(UserIdentity { email: Some("alice@example.com"), groups: &eng }),
                    ..Default::default()
                }
            ),
            EvalOutcome::Deny { policy_id: Some(ref id), .. } if id == "deny-cn"
        ));

        // Service token matches NonIdentity
        assert_eq!(
            evaluate_app(&app, &EvalContext { service_token_id: Some("tok1"), ..Default::default() }),
            EvalOutcome::AllowServiceToken { policy_id: "ci-bot".into(), policy_name: "ci-bot".into() }
        );
    }

    #[test]
    fn jwt_sign_and_verify_roundtrip() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_bytes = pair.public_key().as_ref().to_vec();
        let jwk = PublicJwk::from_raw("kid1".into(), &pub_bytes);
        let key = ActiveKey { kid: "kid1".into(), pair, jwk: jwk.clone() };
        let claims = AccessClaims {
            aud: vec!["aud-123".into()],
            sub: "user-1".into(),
            email: Some("alice@example.com".into()),
            groups: vec!["eng".into()],
            common_name: None,
            iss: "https://dash.example.com".into(),
            iat: 1000,
            exp: 2000,
            token_type: "app".into(),
        };
        let jwt = sign_jwt(&key, &claims).unwrap();
        let verified = verify_jwt(&jwt, std::slice::from_ref(&jwk), "aud-123", 1500).unwrap();
        assert_eq!(verified, claims);
        assert!(verify_jwt(&jwt, std::slice::from_ref(&jwk), "wrong-aud", 1500).is_err());
        assert!(verify_jwt(&jwt, std::slice::from_ref(&jwk), "aud-123", 2500).is_err());
        let tampered = format!("{jwt}x");
        assert!(verify_jwt(&tampered, &[jwk], "aud-123", 1500).is_err());
    }
}
