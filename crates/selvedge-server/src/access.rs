//! Selvedge Access v2 policy engine, RS256 / Ed25519 JWT signing and
//! verification, custom OAuth 2.0 / OIDC identity provider client, and
//! gateway rule snapshot (RFC 0005, RFC 0009, RFC 0012).

use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::rand::SystemRandom;
use ring::signature::{
    ED25519, Ed25519KeyPair, KeyPair, RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_SHA256, RsaKeyPair,
    RsaPublicKeyComponents, UnparsedPublicKey,
};
use rsa::pkcs8::EncodePrivateKey;
use rsa::traits::PublicKeyParts;
use selvedge_store::access::{
    AccessApp, AccessGroup, AccessPolicy, AccessRule, GatewayServiceToken, IdentityProviderSecret, IdpConfig,
    IdpType, PolicyDecision, split_domain,
};
use selvedge_store::{Db, SecretBox};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

const ACCESS_KEY_AAD: &str = "selvedge-access-signing-key";
const MAX_GROUP_DEPTH: u8 = 4;

/// AAD used to encrypt/decrypt a tenant-managed Access Identity Provider's `client_secret`.
pub fn idp_secret_aad(account_id: &str, idp_id: &str) -> String {
    format!("selvedge-access-idp-secret/{account_id}/{idp_id}")
}

/// JWT signing algorithm supported by Selvedge Access.
/// New keys default to `RS256` (Cloudflare Access standard); existing `EdDSA`
/// keys continue to sign/verify seamlessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SigningAlg {
    #[serde(rename = "RS256")]
    Rs256,
    #[serde(rename = "EdDSA")]
    EdDsa,
}

impl SigningAlg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rs256 => "RS256",
            Self::EdDsa => "EdDSA",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "RS256" => Ok(Self::Rs256),
            "EdDSA" => Ok(Self::EdDsa),
            other => bail!("unsupported Access signing algorithm `{other}` (use `RS256` or `EdDSA`)"),
        }
    }
}

/// Public JWK (`RSA` / `OKP`) served at `/cdn-cgi/access/certs` and synced to gateways.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicJwk {
    pub kty: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crv: Option<String>,
    pub alg: String,
    #[serde(rename = "use")]
    pub use_: String,
    pub kid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct StoredRsaPublic {
    n: String,
    e: String,
}

impl PublicJwk {
    pub fn from_ed25519(kid: String, public_key: &[u8]) -> Self {
        Self {
            kty: "OKP".into(),
            crv: Some("Ed25519".into()),
            alg: "EdDSA".into(),
            use_: "sig".into(),
            kid,
            x: Some(B64.encode(public_key)),
            n: None,
            e: None,
        }
    }

    pub fn from_rsa_b64(kid: String, n: String, e: String) -> Self {
        Self {
            kty: "RSA".into(),
            crv: None,
            alg: "RS256".into(),
            use_: "sig".into(),
            kid,
            x: None,
            n: Some(n),
            e: Some(e),
        }
    }

    pub fn from_stored(kid: String, alg: &str, public_key: &[u8]) -> Result<Self> {
        match SigningAlg::parse(alg)? {
            SigningAlg::EdDsa => Ok(Self::from_ed25519(kid, public_key)),
            SigningAlg::Rs256 => {
                let rsa: StoredRsaPublic = serde_json::from_slice(public_key)
                    .with_context(|| format!("decoding stored RS256 public key for {kid}"))?;
                Ok(Self::from_rsa_b64(kid, rsa.n, rsa.e))
            }
        }
    }

    pub fn ed25519_bytes(&self) -> Result<Vec<u8>> {
        let x = self.x.as_deref().context("Ed25519 JWK missing `x`")?;
        let bytes = B64.decode(x).context("decoding JWK x")?;
        ensure!(bytes.len() == 32, "Ed25519 public key must be 32 bytes");
        Ok(bytes)
    }

    pub fn rsa_components(&self) -> Result<(Vec<u8>, Vec<u8>)> {
        let n = B64.decode(self.n.as_deref().context("RSA JWK missing `n`")?).context("decoding JWK n")?;
        let e = B64.decode(self.e.as_deref().context("RSA JWK missing `e`")?).context("decoding JWK e")?;
        ensure!(!n.is_empty() && !e.is_empty(), "RSA JWK components must be non-empty");
        Ok((n, e))
    }
}

enum KeyMaterial {
    Ed25519(Ed25519KeyPair),
    Rsa(RsaKeyPair),
}

/// Decrypted active signing key (stays strictly in the API process).
pub struct ActiveKey {
    pub kid: String,
    pub alg: SigningAlg,
    pair: KeyMaterial,
    pub jwk: PublicJwk,
}

struct GeneratedKey {
    active: ActiveKey,
    pkcs8_sealed: Vec<u8>,
    public_key: Vec<u8>,
}

fn generate_key_material(alg: SigningAlg, secrets: &SecretBox) -> Result<GeneratedKey> {
    match alg {
        SigningAlg::EdDsa => {
            let rng = SystemRandom::new();
            let pkcs8 =
                Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow!("generating Ed25519 key"))?;
            let pair =
                Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow!("parsing Ed25519 key"))?;
            let public_key = pair.public_key().as_ref().to_vec();
            let kid = hex::encode(&Sha256::digest(&public_key)[..8]);
            let pkcs8_sealed = secrets.seal(pkcs8.as_ref(), ACCESS_KEY_AAD)?;
            let jwk = PublicJwk::from_ed25519(kid.clone(), &public_key);
            Ok(GeneratedKey {
                active: ActiveKey { kid, alg, pair: KeyMaterial::Ed25519(pair), jwk },
                pkcs8_sealed,
                public_key,
            })
        }
        SigningAlg::Rs256 => {
            let mut rng = rsa::rand_core::OsRng;
            let priv_key = rsa::RsaPrivateKey::new(&mut rng, 2048).context("generating 2048-bit RSA key")?;
            let pkcs8_doc = priv_key.to_pkcs8_der().context("encoding RSA key as PKCS#8")?;
            let pkcs8 = pkcs8_doc.as_bytes();
            let pair = RsaKeyPair::from_pkcs8(pkcs8).map_err(|_| anyhow!("parsing generated RSA key"))?;
            let n = B64.encode(priv_key.n().to_bytes_be());
            let e = B64.encode(priv_key.e().to_bytes_be());
            let public_key = serde_json::to_vec(&StoredRsaPublic { n: n.clone(), e: e.clone() })?;
            let kid = hex::encode(&Sha256::digest(&public_key)[..8]);
            let pkcs8_sealed = secrets.seal(pkcs8, ACCESS_KEY_AAD)?;
            let jwk = PublicJwk::from_rsa_b64(kid.clone(), n, e);
            Ok(GeneratedKey {
                active: ActiveKey { kid, alg, pair: KeyMaterial::Rsa(pair), jwk },
                pkcs8_sealed,
                public_key,
            })
        }
    }
}

/// Ensures at least one active signing key exists in PostgreSQL and returns
/// the newest active key for signing. Newly created installations default to
/// `RS256` (Cloudflare Access standard).
pub async fn ensure_active_key(db: &Db, secrets: &SecretBox) -> Result<ActiveKey> {
    if let Some(row) = db.active_access_keys().await?.into_iter().next() {
        return open_key(row.kid, &row.alg, &row.pkcs8_sealed, &row.public_key, secrets);
    }
    let secrets_cloned = secrets.clone();
    let generated =
        tokio::task::spawn_blocking(move || generate_key_material(SigningAlg::Rs256, &secrets_cloned))
            .await
            .context("key generation task failed")??;
    db.insert_access_key(
        &generated.active.kid,
        generated.active.alg.as_str(),
        &generated.pkcs8_sealed,
        &generated.public_key,
    )
    .await?;
    // Re-read in case another API replica inserted concurrently.
    let row = db
        .active_access_keys()
        .await?
        .into_iter()
        .next()
        .context("access signing key missing after insert")?;
    open_key(row.kid, &row.alg, &row.pkcs8_sealed, &row.public_key, secrets)
}

/// Generates and activates a new signing key (default `RS256`) while keeping
/// the previous key active in JWKS for zero-downtime session verification overlap.
pub async fn rotate_signing_key(db: &Db, secrets: &SecretBox) -> Result<ActiveKey> {
    rotate_signing_key_with_alg(db, secrets, SigningAlg::Rs256).await
}

pub async fn rotate_signing_key_with_alg(db: &Db, secrets: &SecretBox, alg: SigningAlg) -> Result<ActiveKey> {
    let secrets_cloned = secrets.clone();
    let generated = tokio::task::spawn_blocking(move || generate_key_material(alg, &secrets_cloned))
        .await
        .context("key generation task failed")??;
    db.rotate_access_key(
        &generated.active.kid,
        generated.active.alg.as_str(),
        &generated.pkcs8_sealed,
        &generated.public_key,
    )
    .await?;
    Ok(generated.active)
}

pub async fn public_jwks(db: &Db, secrets: &SecretBox) -> Result<Vec<PublicJwk>> {
    let rows = db.active_access_keys().await?;
    if rows.is_empty() {
        let active = ensure_active_key(db, secrets).await?;
        return Ok(vec![active.jwk]);
    }
    rows.into_iter().map(|r| PublicJwk::from_stored(r.kid, &r.alg, &r.public_key)).collect()
}

fn open_key(
    kid: String,
    alg: &str,
    pkcs8_sealed: &[u8],
    public_key: &[u8],
    secrets: &SecretBox,
) -> Result<ActiveKey> {
    let parsed_alg = SigningAlg::parse(alg)?;
    let plain = secrets.open(pkcs8_sealed, ACCESS_KEY_AAD)?;
    let pair = match parsed_alg {
        SigningAlg::EdDsa => KeyMaterial::Ed25519(
            Ed25519KeyPair::from_pkcs8(&plain).map_err(|_| anyhow!("loading Ed25519 key {kid}"))?,
        ),
        SigningAlg::Rs256 => {
            KeyMaterial::Rsa(RsaKeyPair::from_pkcs8(&plain).map_err(|_| anyhow!("loading RS256 key {kid}"))?)
        }
    };
    let jwk = PublicJwk::from_stored(kid.clone(), alg, public_key)?;
    Ok(ActiveKey { kid, alg: parsed_alg, pair, jwk })
}

/// JWT claims embedded in `CF_Authorization` and `Cf-Access-Jwt-Assertion`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccessClaims {
    pub aud: Vec<String>,
    pub sub: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idp_id: Option<String>,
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
    let header = JwtHeader { alg: key.alg.as_str().into(), typ: "JWT".into(), kid: key.kid.clone() };
    let h = B64.encode(serde_json::to_vec(&header)?);
    let p = B64.encode(serde_json::to_vec(claims)?);
    let input = format!("{h}.{p}");
    let sig_bytes: Vec<u8> = match &key.pair {
        KeyMaterial::Ed25519(pair) => pair.sign(input.as_bytes()).as_ref().to_vec(),
        KeyMaterial::Rsa(pair) => {
            let mut sig = vec![0u8; pair.public().modulus_len()];
            let rng = SystemRandom::new();
            pair.sign(&RSA_PKCS1_SHA256, &rng, input.as_bytes(), &mut sig)
                .map_err(|_| anyhow!("signing RS256 JWT"))?;
            sig
        }
    };
    Ok(format!("{input}.{}", B64.encode(&sig_bytes)))
}

pub fn verify_jwt(token: &str, keys: &[PublicJwk], expected_aud: &str, now: i64) -> Result<AccessClaims> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        bail!("malformed JWT");
    };
    let header: JwtHeader = serde_json::from_slice(&B64.decode(h).context("decoding JWT header")?)
        .context("parsing JWT header")?;
    let alg = SigningAlg::parse(&header.alg)?;
    let sig = B64.decode(s).context("decoding JWT signature")?;
    let signing_input = format!("{h}.{p}");
    let key =
        keys.iter().find(|k| k.kid == header.kid).ok_or_else(|| anyhow!("unknown JWT kid {}", header.kid))?;
    ensure!(key.alg == alg.as_str(), "JWT alg {} does not match key alg {}", header.alg, key.alg);
    match alg {
        SigningAlg::EdDsa => {
            let pub_bytes = key.ed25519_bytes()?;
            UnparsedPublicKey::new(&ED25519, &pub_bytes)
                .verify(signing_input.as_bytes(), &sig)
                .map_err(|_| anyhow!("invalid JWT signature"))?;
        }
        SigningAlg::Rs256 => {
            let (n, e) = key.rsa_components()?;
            RsaPublicKeyComponents { n, e }
                .verify(&RSA_PKCS1_2048_8192_SHA256, signing_input.as_bytes(), &sig)
                .map_err(|_| anyhow!("invalid JWT signature"))?;
        }
    }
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
    pub groups: Vec<AccessGroup>,
    #[serde(default)]
    pub service_tokens: Vec<GatewayServiceToken>,
    /// Unexpired session IDs (`sid`) explicitly revoked by an admin or account owner.
    #[serde(default)]
    pub revoked_sessions: std::collections::HashSet<String>,
}

/// Returns `true` if `claims` carries a session ID (`sid`) that has been revoked.
pub fn is_session_revoked(table: &GatewayAccessTable, claims: &AccessClaims) -> bool {
    claims.sid.as_deref().is_some_and(|sid| table.revoked_sessions.contains(sid))
}

/// Lightweight User-Agent parser returning `(device_os, device_browser, device_type)`.
pub fn parse_user_agent(ua: Option<&str>) -> (String, String, String) {
    let raw = ua.map(str::trim).unwrap_or("");
    if raw.is_empty() {
        return ("Unknown".into(), "Unknown".into(), "unknown".into());
    }
    let lc = raw.to_ascii_lowercase();
    let device_os = if lc.contains("iphone") || lc.contains("ipad") || lc.contains("ios") {
        "iOS"
    } else if lc.contains("android") {
        "Android"
    } else if lc.contains("mac os x") || lc.contains("macintosh") {
        "macOS"
    } else if lc.contains("windows") {
        "Windows"
    } else if lc.contains("cros") {
        "ChromeOS"
    } else if lc.contains("linux") {
        "Linux"
    } else {
        "Unknown"
    };
    let device_browser = if lc.contains("edg/") || lc.contains("edge/") {
        "Edge"
    } else if lc.contains("opr/") || lc.contains("opera") {
        "Opera"
    } else if lc.contains("firefox/") {
        "Firefox"
    } else if lc.contains("chrome/") || lc.contains("chromium/") {
        "Chrome"
    } else if lc.contains("safari/") && !lc.contains("chrome") {
        "Safari"
    } else if lc.contains("curl/") {
        "curl"
    } else if lc.contains("python") {
        "Python"
    } else if lc.contains("node") || lc.contains("undici") {
        "Node.js"
    } else if lc.contains("go-http-client") {
        "Go"
    } else {
        "Other"
    };
    let device_type = if lc.contains("ipad") || lc.contains("tablet") {
        "tablet"
    } else if lc.contains("mobile") || lc.contains("iphone") || lc.contains("android") {
        "mobile"
    } else if lc.contains("curl/")
        || lc.contains("bot")
        || lc.contains("python")
        || lc.contains("go-http-client")
        || lc.contains("node")
    {
        "cli"
    } else if device_os != "Unknown" {
        "desktop"
    } else {
        "unknown"
    };
    (device_os.into(), device_browser.into(), device_type.into())
}

/// Validates every rule in a policy or Access Group before saving to the database.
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
            AccessRule::AccessGroup { id } => {
                ensure!(!id.trim().is_empty(), "access_group id cannot be empty");
            }
            AccessRule::LoginMethod { id } => {
                ensure!(!id.trim().is_empty(), "login_method id cannot be empty");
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

fn check_http_url(raw: &str, label: &str) -> Result<()> {
    let parsed = url::Url::parse(raw.trim()).with_context(|| format!("invalid {label} URL"))?;
    ensure!(matches!(parsed.scheme(), "http" | "https"), "{label} must use http:// or https://");
    ensure!(parsed.host_str().is_some(), "{label} must include a hostname");
    Ok(())
}

/// Validates tenant-supplied custom Identity Provider configuration.
pub fn validate_idp_config(provider_type: IdpType, cfg: &IdpConfig) -> Result<()> {
    match provider_type {
        IdpType::Oidc => {
            let issuer = cfg
                .issuer_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("OIDC provider requires issuer_url"))?;
            check_http_url(issuer, "issuer_url")?;
        }
        IdpType::Oauth2 => {
            let auth = cfg
                .authorization_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("OAuth 2.0 provider requires authorization_url"))?;
            let token = cfg
                .token_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("OAuth 2.0 provider requires token_url"))?;
            let userinfo = cfg
                .userinfo_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("OAuth 2.0 provider requires userinfo_url"))?;
            check_http_url(auth, "authorization_url")?;
            check_http_url(token, "token_url")?;
            check_http_url(userinfo, "userinfo_url")?;
        }
        IdpType::Github => {
            if let Some(u) = cfg.authorization_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                check_http_url(u, "authorization_url")?;
            }
            if let Some(u) = cfg.token_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                check_http_url(u, "token_url")?;
            }
            if let Some(u) = cfg.userinfo_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                check_http_url(u, "userinfo_url")?;
            }
        }
        IdpType::Google => {
            if let Some(u) = cfg.issuer_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                check_http_url(u, "issuer_url")?;
            }
        }
    }
    Ok(())
}

/// Matches the most specific enabled Access application for `(host, path)` across
/// every app's primary `domain` and additional `self_hosted_domains`.
/// Host match is exact (case-insensitive); path prefix match respects segment
/// boundaries (`/admin` matches `/admin` and `/admin/foo`, not `/administrator`).
pub fn match_app<'a>(apps: &'a [AccessApp], host: &str, path: &str) -> Option<&'a AccessApp> {
    match_app_filtered(apps, None, host, path)
}

/// Like [`match_app`], restricted strictly to applications owned by `account_id`
/// so one tenant's Access rules can never intercept another tenant's routes.
pub fn match_app_for_account<'a>(
    apps: &'a [AccessApp],
    account_id: &str,
    host: &str,
    path: &str,
) -> Option<&'a AccessApp> {
    match_app_filtered(apps, Some(account_id), host, path)
}

fn match_app_filtered<'a>(
    apps: &'a [AccessApp],
    account_id: Option<&str>,
    host: &str,
    path: &str,
) -> Option<&'a AccessApp> {
    let host_lc = host.trim_end_matches('.').to_ascii_lowercase();
    let mut best: Option<(&AccessApp, usize)> = None;
    for app in apps {
        if !app.enabled || account_id.is_some_and(|acct| app.account_id != acct) {
            continue;
        }
        for domain in app.all_domains() {
            let (app_host, app_path) = split_domain(domain);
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
    }
    best.map(|(a, _)| a)
}

/// Checks whether a full redirect URL stays within any of `app`'s configured domains.
pub fn url_matches_app(app: &AccessApp, url: &url::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    let host_lc = host.trim_end_matches('.').to_ascii_lowercase();
    app.all_domains().into_iter().any(|domain| {
        let (app_host, app_path) = split_domain(domain);
        if host_lc != app_host {
            return false;
        }
        match app_path {
            None => true,
            Some(prefix) => {
                let p = url.path();
                p == prefix || p.starts_with(&format!("{prefix}/"))
            }
        }
    })
}

#[derive(Debug, Clone)]
pub struct UserIdentity<'a> {
    pub email: Option<&'a str>,
    pub groups: &'a [String],
    pub idp_id: Option<&'a str>,
}

#[derive(Debug, Clone, Default)]
pub struct EvalContext<'a> {
    pub client_ip: Option<IpAddr>,
    pub country: Option<&'a str>,
    pub identity: Option<UserIdentity<'a>>,
    pub service_token_id: Option<&'a str>,
    pub groups_table: &'a [AccessGroup],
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

/// Resolves the effective session duration (in seconds) for a matched outcome:
/// prefers the matched policy's `session_duration` override if set, otherwise
/// falls back to `app.session_duration`.
pub fn effective_session_duration(app: &AccessApp, outcome: &EvalOutcome) -> i32 {
    let policy_id = match outcome {
        EvalOutcome::AllowUser { policy_id, .. } | EvalOutcome::Bypass { policy_id, .. } => {
            Some(policy_id.as_str())
        }
        _ => None,
    };
    policy_id
        .and_then(|pid| app.policies.iter().find(|p| p.id == pid))
        .and_then(|p| p.session_duration)
        .unwrap_or(app.session_duration)
}

/// Evaluates an application's ordered policy list against `ctx`.
pub fn evaluate_app(app: &AccessApp, ctx: &EvalContext<'_>) -> EvalOutcome {
    // 1. Bypass policies (no authentication required when matched).
    for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Bypass) {
        if policy_matches(&app.account_id, p, ctx) {
            return EvalOutcome::Bypass { policy_id: p.id.clone(), policy_name: p.name.clone() };
        }
    }

    // 2. Service Token path (`non_identity`).
    if ctx.service_token_id.is_some() {
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Deny) {
            if policy_matches(&app.account_id, p, ctx) {
                return EvalOutcome::Deny {
                    policy_id: Some(p.id.clone()),
                    policy_name: Some(p.name.clone()),
                    reason: format!("Denied by policy '{}'", p.name),
                };
            }
        }
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::NonIdentity) {
            if policy_matches(&app.account_id, p, ctx) {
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
            if policy_matches(&app.account_id, p, ctx) {
                return EvalOutcome::Deny {
                    policy_id: Some(p.id.clone()),
                    policy_name: Some(p.name.clone()),
                    reason: format!("Denied by policy '{}'", p.name),
                };
            }
        }
        for p in app.policies.iter().filter(|p| p.decision == PolicyDecision::Allow) {
            if policy_matches(&app.account_id, p, ctx) {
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

fn policy_matches(account_id: &str, p: &AccessPolicy, ctx: &EvalContext<'_>) -> bool {
    rules_triplet_matches(account_id, &p.include, &p.exclude, &p.require, ctx, p.decision, 0)
}

fn rules_triplet_matches(
    account_id: &str,
    include: &[AccessRule],
    exclude: &[AccessRule],
    require: &[AccessRule],
    ctx: &EvalContext<'_>,
    decision: PolicyDecision,
    depth: u8,
) -> bool {
    if include.is_empty() {
        return false;
    }
    let included = include.iter().any(|r| rule_matches(account_id, r, ctx, decision, depth));
    if !included {
        return false;
    }
    if exclude.iter().any(|r| rule_matches(account_id, r, ctx, decision, depth)) {
        return false;
    }
    require.iter().all(|r| rule_matches(account_id, r, ctx, decision, depth))
}

fn rule_matches(
    account_id: &str,
    rule: &AccessRule,
    ctx: &EvalContext<'_>,
    decision: PolicyDecision,
    depth: u8,
) -> bool {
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
        AccessRule::AccessGroup { id } => {
            if depth >= MAX_GROUP_DEPTH {
                return false;
            }
            let target = id.trim();
            let Some(group) = ctx.groups_table.iter().find(|g| g.account_id == account_id && g.id == target)
            else {
                return false;
            };
            rules_triplet_matches(
                account_id,
                &group.include,
                &group.exclude,
                &group.require,
                ctx,
                decision,
                depth + 1,
            )
        }
        AccessRule::LoginMethod { id } => {
            ctx.identity.as_ref().and_then(|u| u.idp_id).is_some_and(|m| m == id.trim())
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

// ---- Tenant-managed OAuth 2.0 / OIDC Identity Provider execution (RFC 0009) ----

#[derive(Debug, Clone)]
pub struct IdpUser {
    pub subject: String,
    pub email: Option<String>,
    pub name: Option<String>,
    pub groups: Vec<String>,
}

fn unseal_idp_secret(idp: &IdentityProviderSecret, secrets: &SecretBox) -> Result<Option<String>> {
    match &idp.client_secret_sealed {
        None => Ok(None),
        Some(sealed) => {
            let aad = idp_secret_aad(&idp.provider.account_id, &idp.provider.id);
            let plain = secrets.open(sealed, &aad).context("decrypting IdP client secret")?;
            let s = String::from_utf8(plain).context("IdP client secret is not valid UTF-8")?;
            Ok(Some(s))
        }
    }
}

fn build_oidc_provider(
    idp: &IdentityProviderSecret,
    secrets: &SecretBox,
) -> Result<crate::dash::oidc::Provider> {
    let issuer = match idp.provider.provider_type {
        IdpType::Google => idp
            .provider
            .config
            .issuer_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://accounts.google.com".into()),
        _ => idp
            .provider
            .config
            .issuer_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("OIDC provider is missing issuer_url"))?,
    };
    let scopes = if idp.provider.config.scopes.is_empty() {
        vec!["openid".into(), "email".into(), "profile".into()]
    } else {
        idp.provider.config.scopes.clone()
    };
    let groups_claim = idp
        .provider
        .config
        .groups_claim
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "groups".into());
    let client_secret = unseal_idp_secret(idp, secrets)?;
    crate::dash::oidc::Provider::new(crate::dash::oidc::OidcConfig {
        issuer,
        client_id: idp.provider.client_id.clone(),
        client_secret,
        name: idp.provider.name.clone(),
        scopes,
        groups_claim,
        admin_groups: Vec::new(),
        admin_emails: Vec::new(),
        trust_unverified_email: idp.provider.config.trust_unverified_email,
    })
}

fn oauth2_http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("selvedge-access/1.0")
        .build()?)
}

fn claim_path<'a>(claims: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    if let Some(v) = claims.get(path) {
        return Some(v);
    }
    let mut parts = path.split('.');
    let mut v = claims.get(parts.next()?)?;
    for p in parts {
        v = v.get(p)?;
    }
    Some(v)
}

fn extract_groups(claims: &Map<String, Value>, groups_claim: &str) -> Vec<String> {
    match claim_path(claims, groups_claim) {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        Some(Value::String(s)) => s.split([' ', ',']).filter(|g| !g.is_empty()).map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Builds the upstream OAuth 2.0 / OIDC authorization redirect URL for a custom IdP.
pub async fn idp_authorization_url(
    idp: &IdentityProviderSecret,
    secrets: &SecretBox,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
) -> Result<String> {
    match idp.provider.provider_type {
        IdpType::Oidc | IdpType::Google => {
            let provider = build_oidc_provider(idp, secrets)?;
            provider.authorization_url(redirect_uri, state, nonce, verifier).await
        }
        IdpType::Github => {
            let auth_url = idp
                .provider
                .config
                .authorization_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("https://github.com/login/oauth/authorize");
            let scopes = if idp.provider.config.scopes.is_empty() {
                "read:user user:email".to_owned()
            } else {
                idp.provider.config.scopes.join(" ")
            };
            let mut url = url::Url::parse(auth_url).context("parsing GitHub authorization_url")?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs
                    .append_pair("client_id", &idp.provider.client_id)
                    .append_pair("redirect_uri", redirect_uri)
                    .append_pair("scope", &scopes)
                    .append_pair("state", state);
                if idp.provider.config.pkce_enabled {
                    pairs
                        .append_pair("code_challenge", &crate::dash::oidc::pkce_challenge(verifier))
                        .append_pair("code_challenge_method", "S256");
                }
            }
            Ok(url.into())
        }
        IdpType::Oauth2 => {
            let auth_url = idp
                .provider
                .config
                .authorization_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("OAuth 2.0 provider is missing authorization_url"))?;
            let scopes = if idp.provider.config.scopes.is_empty() {
                "openid profile email".to_owned()
            } else {
                idp.provider.config.scopes.join(" ")
            };
            let mut url = url::Url::parse(auth_url).context("parsing OAuth 2.0 authorization_url")?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs
                    .append_pair("response_type", "code")
                    .append_pair("client_id", &idp.provider.client_id)
                    .append_pair("redirect_uri", redirect_uri)
                    .append_pair("scope", &scopes)
                    .append_pair("state", state);
                if idp.provider.config.pkce_enabled {
                    pairs
                        .append_pair("code_challenge", &crate::dash::oidc::pkce_challenge(verifier))
                        .append_pair("code_challenge_method", "S256");
                }
            }
            Ok(url.into())
        }
    }
}

/// Exchanges the OAuth 2.0 / OIDC authorization code for a verified user identity.
pub async fn idp_exchange_code(
    idp: &IdentityProviderSecret,
    secrets: &SecretBox,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    nonce: &str,
) -> Result<IdpUser> {
    match idp.provider.provider_type {
        IdpType::Oidc | IdpType::Google => {
            let provider = build_oidc_provider(idp, secrets)?;
            let id = provider.finish(code, redirect_uri, verifier, nonce).await?;
            let email =
                if id.email_verified || idp.provider.config.trust_unverified_email { id.email } else { None };
            Ok(IdpUser { subject: id.subject, email, name: id.name, groups: id.groups })
        }
        IdpType::Github => exchange_github_code(idp, secrets, code, redirect_uri, verifier).await,
        IdpType::Oauth2 => exchange_oauth2_code(idp, secrets, code, redirect_uri, verifier).await,
    }
}

async fn exchange_github_code(
    idp: &IdentityProviderSecret,
    secrets: &SecretBox,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<IdpUser> {
    let http = oauth2_http_client()?;
    let token_url = idp
        .provider
        .config
        .token_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("https://github.com/login/oauth/access_token");
    let userinfo_url = idp
        .provider
        .config
        .userinfo_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("https://api.github.com/user");
    let client_secret = unseal_idp_secret(idp, secrets)?;

    let mut form: Vec<(&str, &str)> =
        vec![("client_id", &idp.provider.client_id), ("code", code), ("redirect_uri", redirect_uri)];
    if let Some(sec) = client_secret.as_deref() {
        form.push(("client_secret", sec));
    }
    if idp.provider.config.pkce_enabled {
        form.push(("code_verifier", verifier));
    }
    let resp = http
        .post(token_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(&form)
        .send()
        .await
        .context("calling GitHub token endpoint")?;
    let status = resp.status();
    let tok_body: Value = resp.json().await.context("reading GitHub token response")?;
    ensure!(status.is_success(), "GitHub token endpoint returned {status}: {tok_body}");
    let access_token = tok_body["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("GitHub token response missing access_token: {tok_body}"))?;

    let user: Map<String, Value> = http
        .get(userinfo_url)
        .bearer_auth(access_token)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .context("fetching GitHub user profile")?
        .error_for_status()
        .context("GitHub user profile error")?
        .json()
        .await
        .context("decoding GitHub user profile")?;

    let subject = user
        .get("id")
        .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_owned)))
        .or_else(|| user.get("login").and_then(Value::as_str).map(str::to_owned))
        .ok_or_else(|| anyhow!("GitHub user profile missing id/login"))?;
    let name = user
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| user.get("login").and_then(Value::as_str))
        .map(str::to_owned);
    let mut email = user.get("email").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    if email.is_none() {
        let emails_url = format!("{}/emails", userinfo_url.trim_end_matches('/'));
        if let Ok(resp) = http
            .get(&emails_url)
            .bearer_auth(access_token)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            && let Ok(ok_resp) = resp.error_for_status()
            && let Ok(list) = ok_resp.json::<Vec<Value>>().await
        {
            email = list
                .iter()
                .find(|e| {
                    e.get("primary").and_then(Value::as_bool) == Some(true)
                        && e.get("verified").and_then(Value::as_bool) == Some(true)
                })
                .or_else(|| list.iter().find(|e| e.get("verified").and_then(Value::as_bool) == Some(true)))
                .and_then(|e| e.get("email").and_then(Value::as_str))
                .map(str::to_owned);
        }
    }
    let groups_claim =
        idp.provider.config.groups_claim.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("groups");
    let groups = extract_groups(&user, groups_claim);
    Ok(IdpUser { subject, email, name, groups })
}

async fn exchange_oauth2_code(
    idp: &IdentityProviderSecret,
    secrets: &SecretBox,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<IdpUser> {
    let http = oauth2_http_client()?;
    let token_url = idp
        .provider
        .config
        .token_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("OAuth 2.0 provider is missing token_url"))?;
    let userinfo_url = idp
        .provider
        .config
        .userinfo_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("OAuth 2.0 provider is missing userinfo_url"))?;
    let client_secret = unseal_idp_secret(idp, secrets)?;

    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("client_id", &idp.provider.client_id),
        ("code", code),
        ("redirect_uri", redirect_uri),
    ];
    if let Some(sec) = client_secret.as_deref() {
        form.push(("client_secret", sec));
    }
    if idp.provider.config.pkce_enabled {
        form.push(("code_verifier", verifier));
    }
    let resp = http
        .post(token_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(&form)
        .send()
        .await
        .context("calling OAuth 2.0 token endpoint")?;
    let status = resp.status();
    let tok_body: Value = resp.json().await.context("reading OAuth 2.0 token response")?;
    ensure!(status.is_success(), "OAuth 2.0 token endpoint returned {status}: {tok_body}");
    let access_token = tok_body["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("OAuth 2.0 token response missing access_token"))?;

    let info: Map<String, Value> = http
        .get(userinfo_url)
        .bearer_auth(access_token)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .context("fetching OAuth 2.0 userinfo")?
        .error_for_status()
        .context("OAuth 2.0 userinfo error")?
        .json()
        .await
        .context("decoding OAuth 2.0 userinfo")?;

    let email_claim =
        idp.provider.config.email_claim.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("email");
    let groups_claim =
        idp.provider.config.groups_claim.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("groups");
    let email =
        claim_path(&info, email_claim).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    let subject = info
        .get("sub")
        .or_else(|| info.get("id"))
        .or_else(|| info.get("user_id"))
        .or_else(|| info.get("login"))
        .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_i64().map(|n| n.to_string())))
        .or_else(|| email.clone())
        .ok_or_else(|| anyhow!("OAuth 2.0 userinfo missing subject identifier"))?;
    let name = info
        .get("name")
        .or_else(|| info.get("preferred_username"))
        .or_else(|| info.get("login"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let groups = extract_groups(&info, groups_claim);
    Ok(IdpUser { subject, email, name, groups })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_app(domain: &str, policies: Vec<AccessPolicy>) -> AccessApp {
        AccessApp {
            id: "app1".into(),
            account_id: "acct1".into(),
            name: "Admin".into(),
            app_type: "self_hosted".into(),
            managed_resource_id: None,
            domain: domain.into(),
            self_hosted_domains: Vec::new(),
            aud: "aud-123".into(),
            session_duration: 3600,
            enabled: true,
            allowed_idps: Vec::new(),
            auto_redirect_to_identity: false,
            http_only_cookie_attribute: true,
            same_site_cookie_attribute: "lax".into(),
            app_launcher_visible: true,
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
            account_id: "acct1".into(),
            app_id: Some("app1".into()),
            name: id.into(),
            decision,
            precedence: 1,
            session_duration: None,
            include,
            exclude,
            require,
            app_count: 1,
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
    fn longest_path_prefix_and_multi_domain_matching() {
        let mut root = sample_app("app.example.com", vec![]);
        root.self_hosted_domains = vec!["portal.example.com".into(), "portal.example.com/v2".into()];
        let mut admin = sample_app("app.example.com/admin", vec![]);
        admin.id = "admin".into();
        let apps = vec![root, admin];
        assert_eq!(match_app(&apps, "app.example.com", "/").unwrap().id, "app1");
        assert_eq!(match_app(&apps, "app.example.com", "/admin").unwrap().id, "admin");
        assert_eq!(match_app(&apps, "app.example.com", "/admin/users").unwrap().id, "admin");
        assert_eq!(match_app(&apps, "portal.example.com", "/v2/home").unwrap().id, "app1");
        // Must respect path segment boundaries!
        assert_eq!(match_app(&apps, "app.example.com", "/administrator").unwrap().id, "app1");
        assert!(match_app(&apps, "other.example.com", "/admin").is_none());

        let u = url::Url::parse("https://portal.example.com/dashboard").unwrap();
        assert!(url_matches_app(&apps[0], &u));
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
                    identity: Some(UserIdentity {
                        email: Some("alice@example.com"),
                        groups: &eng,
                        idp_id: None,
                    }),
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
                    identity: Some(UserIdentity {
                        email: Some("banned@example.com"),
                        groups: &eng,
                        idp_id: None,
                    }),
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
                    identity: Some(UserIdentity {
                        email: Some("alice@example.com"),
                        groups: &eng,
                        idp_id: None,
                    }),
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
    fn access_group_and_login_method_evaluation() {
        let groups = vec![AccessGroup {
            id: "grp-staff".into(),
            account_id: "acct1".into(),
            name: "Staff".into(),
            include: vec![AccessRule::EmailDomain { domain: "acme.io".into() }],
            exclude: vec![AccessRule::Email { email: "contractor@acme.io".into() }],
            require: vec![],
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let mut p = policy(
            "allow-staff-gh",
            PolicyDecision::Allow,
            vec![AccessRule::AccessGroup { id: "grp-staff".into() }],
            vec![],
            vec![AccessRule::LoginMethod { id: "idp-github".into() }],
        );
        p.session_duration = Some(1800);
        let app = sample_app("internal.acme.io", vec![p]);

        // Matching group + matching login_method -> Allow + policy session_duration override
        let outcome = evaluate_app(
            &app,
            &EvalContext {
                identity: Some(UserIdentity {
                    email: Some("alice@acme.io"),
                    groups: &[],
                    idp_id: Some("idp-github"),
                }),
                groups_table: &groups,
                ..Default::default()
            },
        );
        assert_eq!(
            outcome,
            EvalOutcome::AllowUser {
                policy_id: "allow-staff-gh".into(),
                policy_name: "allow-staff-gh".into()
            }
        );
        assert_eq!(effective_session_duration(&app, &outcome), 1800);

        // Wrong login_method -> Deny
        assert!(matches!(
            evaluate_app(
                &app,
                &EvalContext {
                    identity: Some(UserIdentity {
                        email: Some("alice@acme.io"),
                        groups: &[],
                        idp_id: Some("platform"),
                    }),
                    groups_table: &groups,
                    ..Default::default()
                }
            ),
            EvalOutcome::Deny { .. }
        ));

        // Excluded by AccessGroup -> Deny
        assert!(matches!(
            evaluate_app(
                &app,
                &EvalContext {
                    identity: Some(UserIdentity {
                        email: Some("contractor@acme.io"),
                        groups: &[],
                        idp_id: Some("idp-github"),
                    }),
                    groups_table: &groups,
                    ..Default::default()
                }
            ),
            EvalOutcome::Deny { .. }
        ));
    }

    #[test]
    fn jwt_sign_and_verify_roundtrip() {
        let secrets = SecretBox::from_hex(&"11".repeat(32)).unwrap();
        let ed = generate_key_material(SigningAlg::EdDsa, &secrets).unwrap();
        assert_eq!(ed.active.jwk.kty, "OKP");
        assert_eq!(ed.active.jwk.alg, "EdDSA");
        assert!(open_key(ed.active.kid.clone(), "EdDSA", &ed.pkcs8_sealed, &ed.public_key, &secrets).is_ok());

        let rsa = generate_key_material(SigningAlg::Rs256, &secrets).unwrap();
        assert_eq!(rsa.active.jwk.kty, "RSA");
        assert_eq!(rsa.active.jwk.alg, "RS256");
        assert!(rsa.active.jwk.n.is_some() && rsa.active.jwk.e.is_some());
        assert!(
            open_key(rsa.active.kid.clone(), "RS256", &rsa.pkcs8_sealed, &rsa.public_key, &secrets).is_ok()
        );

        let claims = AccessClaims {
            aud: vec!["aud-123".into()],
            sub: "user-1".into(),
            sid: Some("sid-test-1".into()),
            email: Some("alice@example.com".into()),
            groups: vec!["eng".into()],
            idp_id: Some("idp-1".into()),
            common_name: None,
            iss: "https://dash.example.com".into(),
            iat: 1000,
            exp: 2000,
            token_type: "app".into(),
        };

        // Both RS256 and EdDSA verify seamlessly in a mixed JWKS (zero-downtime rotation).
        let jwks = vec![rsa.active.jwk.clone(), ed.active.jwk.clone()];
        let ed_jwt = sign_jwt(&ed.active, &claims).unwrap();
        let rsa_jwt = sign_jwt(&rsa.active, &claims).unwrap();
        assert_eq!(verify_jwt(&ed_jwt, &jwks, "aud-123", 1500).unwrap(), claims);
        assert_eq!(verify_jwt(&rsa_jwt, &jwks, "aud-123", 1500).unwrap(), claims);

        assert!(verify_jwt(&rsa_jwt, &jwks, "wrong-aud", 1500).is_err());
        assert!(verify_jwt(&rsa_jwt, &jwks, "aud-123", 2500).is_err());
        let tampered = format!("{rsa_jwt}x");
        assert!(verify_jwt(&tampered, &jwks, "aud-123", 1500).is_err());
    }
}
