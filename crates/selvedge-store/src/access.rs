//! Selvedge Access v2 persistence: signing keys, multi-domain applications,
//! decoupled reusable policies, access groups, tenant-managed OAuth/OIDC
//! identity providers, and service tokens (RFC 0005, RFC 0009).

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail, ensure};
use selvedge_core::{AccountId, HexId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Db;
use crate::repo::rfc3339;

fn default_true_bool() -> bool {
    true
}

fn default_app_type() -> String {
    "self_hosted".into()
}

fn default_same_site() -> String {
    "lax".into()
}

/// A single matcher inside a policy or Access Group's `include`, `exclude` or `require` list.
/// Follows Cloudflare Access's tagged JSON object format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessRule {
    Everyone {},
    Email {
        email: String,
    },
    EmailDomain {
        domain: String,
    },
    /// OIDC / IdP group claim matcher.
    Group {
        name: String,
    },
    /// Reusable Selvedge Access Group reference by ID (RFC 0009).
    AccessGroup {
        id: String,
    },
    /// Specific Identity Provider ID matcher (`"platform"` or custom IdP ID, RFC 0009).
    LoginMethod {
        id: String,
    },
    Ip {
        ip: String,
    },
    Country {
        country_code: String,
    },
    ServiceToken {
        token_id: String,
    },
    AnyValidServiceToken {},
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    Deny,
    Bypass,
    NonIdentity,
}

impl PolicyDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Bypass => "bypass",
            Self::NonIdentity => "non_identity",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            "bypass" => Ok(Self::Bypass),
            "non_identity" => Ok(Self::NonIdentity),
            other => bail!("invalid policy decision '{other}'; expected allow, deny, bypass or non_identity"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdpType {
    Oidc,
    Oauth2,
    Github,
    Google,
}

impl IdpType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oidc => "oidc",
            Self::Oauth2 => "oauth2",
            Self::Github => "github",
            Self::Google => "google",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "oidc" => Ok(Self::Oidc),
            "oauth2" => Ok(Self::Oauth2),
            "github" => Ok(Self::Github),
            "google" => Ok(Self::Google),
            other => {
                bail!("invalid identity provider type '{other}'; expected oidc, oauth2, github or google")
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdpConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub userinfo_url: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups_claim: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_claim: Option<String>,
    #[serde(default = "default_true_bool")]
    pub pkce_enabled: bool,
    #[serde(default)]
    pub trust_unverified_email: bool,
}

impl Default for IdpConfig {
    fn default() -> Self {
        Self {
            issuer_url: None,
            authorization_url: None,
            token_url: None,
            userinfo_url: None,
            scopes: Vec::new(),
            groups_claim: None,
            email_claim: None,
            pkce_enabled: true,
            trust_unverified_email: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentityProvider {
    pub id: String,
    pub account_id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub provider_type: IdpType,
    pub client_id: String,
    pub has_client_secret: bool,
    pub config: IdpConfig,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Internal IdP row carrying the sealed client secret (never serialized to public API).
#[derive(Debug, Clone)]
pub struct IdentityProviderSecret {
    pub provider: IdentityProvider,
    pub client_secret_sealed: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessGroup {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub include: Vec<AccessRule>,
    pub exclude: Vec<AccessRule>,
    pub require: Vec<AccessRule>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessPolicy {
    pub id: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    pub name: String,
    pub decision: PolicyDecision,
    pub precedence: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_duration: Option<i32>,
    pub include: Vec<AccessRule>,
    pub exclude: Vec<AccessRule>,
    pub require: Vec<AccessRule>,
    #[serde(default)]
    pub app_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessApp {
    pub id: String,
    pub account_id: String,
    pub name: String,
    #[serde(rename = "type", default = "default_app_type")]
    pub app_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_resource_id: Option<String>,
    pub domain: String,
    #[serde(default)]
    pub self_hosted_domains: Vec<String>,
    pub aud: String,
    pub session_duration: i32,
    pub enabled: bool,
    #[serde(default)]
    pub allowed_idps: Vec<String>,
    #[serde(default)]
    pub auto_redirect_to_identity: bool,
    #[serde(default = "default_true_bool")]
    pub http_only_cookie_attribute: bool,
    #[serde(default = "default_same_site")]
    pub same_site_cookie_attribute: String,
    #[serde(default = "default_true_bool")]
    pub app_launcher_visible: bool,
    pub policies: Vec<AccessPolicy>,
    pub created_at: String,
    pub updated_at: String,
}

impl AccessApp {
    /// Returns every protected `host` or `host/path` covered by this application
    /// (primary `domain` plus any additional `self_hosted_domains`).
    pub fn all_domains(&self) -> Vec<&str> {
        let mut out = vec![self.domain.as_str()];
        for d in &self.self_hosted_domains {
            if !out.contains(&d.as_str()) {
                out.push(d.as_str());
            }
        }
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceToken {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub client_id: String,
    pub expires_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewServiceToken {
    #[serde(flatten)]
    pub token: ServiceToken,
    pub client_secret: String,
}

/// Service token verification data synced to gateways (never contains plaintext secret).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayServiceToken {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub client_id: String,
    pub secret_hash_hex: String,
    pub expires_at_unix: Option<i64>,
}

/// Stored signing key record. `pkcs8_sealed` stays strictly on the API process.
#[derive(Debug, Clone)]
pub struct SigningKeyRow {
    pub kid: String,
    pub alg: String,
    pub pkcs8_sealed: Vec<u8>,
    pub public_key: Vec<u8>,
    pub active: bool,
    pub created_at: String,
}

/// Recorded Access authentication / authorization event (RFC 0010).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessAuthLog {
    pub id: String,
    pub account_id: String,
    pub app_id: Option<String>,
    pub app_name: String,
    pub domain: String,
    pub event_type: String,
    pub outcome: String,
    pub user_email: Option<String>,
    pub idp_id: Option<String>,
    pub service_token_id: Option<String>,
    pub policy_name: Option<String>,
    pub client_ip: Option<String>,
    pub country: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessAuthLogInput {
    pub account_id: String,
    pub app_id: Option<String>,
    pub app_name: String,
    pub domain: String,
    pub event_type: String,
    pub outcome: String,
    pub user_email: Option<String>,
    pub idp_id: Option<String>,
    pub service_token_id: Option<String>,
    pub policy_name: Option<String>,
    pub client_ip: Option<String>,
    pub country: Option<String>,
}

/// An AI Gateway protected path owned by an account (`<ai_gateway_host>/v1/<account>/<gw>`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnedAiGatewayDomain {
    pub id: String,
    pub domain: String,
}

/// All domains and hostname suffixes owned by a tenant account that may be
/// protected with Selvedge Access applications.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountOwnedDomains {
    /// `<subdomain>.<workers_dev_zone>` when both are configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers_dev_suffix: Option<String>,
    /// Concrete `<script>.<subdomain>.<workers_dev_zone>` hostnames.
    #[serde(default)]
    pub worker_hosts: Vec<String>,
    /// DNS zones assigned to this account (allows root and any subdomain).
    #[serde(default)]
    pub zones: Vec<String>,
    /// Worker custom domains and R2 custom domains bound to this account.
    #[serde(default)]
    pub custom_domains: Vec<String>,
    /// Public R2 dev URLs (`pub-<id>.<r2_dev_zone>`) belonging to this account.
    #[serde(default)]
    pub r2_dev_hosts: Vec<String>,
    /// AI Gateway paths (`<ai_gateway_host>/v1/<account_id>/<gateway_id>`).
    #[serde(default)]
    pub ai_gateways: Vec<OwnedAiGatewayDomain>,
}

impl AccountOwnedDomains {
    /// Returns `true` if `normalized_domain` (`host` or `host/path`) falls
    /// strictly within the hostnames or paths owned by this account.
    pub fn owns_domain(&self, normalized_domain: &str) -> bool {
        let (host, path) = split_domain(normalized_domain);
        let host = host.to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        // 1. Account's workers.dev subdomain (`*.<subdomain>.<workers_dev_zone>`)
        if let Some(suffix) = self.workers_dev_suffix.as_deref() {
            let suffix = suffix.to_ascii_lowercase();
            if host.len() > suffix.len() + 1
                && host.ends_with(&suffix)
                && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
            {
                return true;
            }
        }
        // 2. Account DNS zones (`zone` or `*.zone`)
        for z in &self.zones {
            let z = z.to_ascii_lowercase();
            if host == z
                || (host.len() > z.len() + 1
                    && host.ends_with(&z)
                    && host.as_bytes()[host.len() - z.len() - 1] == b'.')
            {
                return true;
            }
        }
        // 3. Account custom domains (Worker custom domains & R2 custom domains) & R2 dev hosts
        if self.custom_domains.iter().any(|d| d.eq_ignore_ascii_case(&host))
            || self.r2_dev_hosts.iter().any(|d| d.eq_ignore_ascii_case(&host))
        {
            return true;
        }
        // 4. Account's own AI Gateway paths (`<ai_gateway_host>/v1/<account>/<gw>[/...]`).
        // Never allow bare `<ai_gateway_host>` or another account's `/v1/<other>/...`.
        for gw in &self.ai_gateways {
            let (gw_host, gw_path) = split_domain(&gw.domain);
            if host.eq_ignore_ascii_case(gw_host)
                && let (Some(req_path), Some(prefix)) = (path, gw_path)
                && (req_path == prefix
                    || (req_path.len() > prefix.len()
                        && req_path.starts_with(prefix)
                        && req_path.as_bytes()[prefix.len()] == b'/'))
            {
                return true;
            }
        }
        false
    }
}

/// Active or historical Access user session with device metadata (Cloudflare One Users).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessSession {
    pub id: String,
    pub account_id: String,
    pub app_id: String,
    pub app_name: String,
    pub app_domain: String,
    pub user_email: String,
    pub user_name: Option<String>,
    pub user_sub: String,
    pub idp_id: Option<String>,
    pub idp_name: Option<String>,
    pub client_ip: Option<String>,
    pub country: Option<String>,
    pub user_agent: Option<String>,
    pub device_os: String,
    pub device_browser: String,
    pub device_type: String,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
    pub revoked_at: Option<String>,
    pub revoked_by: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct NewAccessSessionInput {
    pub id: String,
    pub account_id: String,
    pub app_id: String,
    pub app_name: String,
    pub app_domain: String,
    pub user_email: String,
    pub user_name: Option<String>,
    pub user_sub: String,
    pub idp_id: Option<String>,
    pub idp_name: Option<String>,
    pub client_ip: Option<String>,
    pub country: Option<String>,
    pub user_agent: Option<String>,
    pub device_os: String,
    pub device_browser: String,
    pub device_type: String,
    pub expires_at_unix: i64,
}

/// Aggregated Access user identity summary (Cloudflare One Users directory).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessUserSummary {
    pub email: String,
    pub name: Option<String>,
    pub idp_name: Option<String>,
    pub active_sessions: i64,
    pub total_sessions: i64,
    pub device_count: i64,
    pub last_seen_at: String,
    pub last_ip: Option<String>,
    pub last_country: Option<String>,
    pub apps_accessed: Vec<String>,
}

/// Normalizes and validates an Access application `domain` (`host` or `host/path`).
/// Strips optional `http(s)://` scheme and trailing slashes, lowercases host.
pub fn normalize_domain(raw: &str) -> Result<String> {
    let s = raw.trim();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    ensure!(!s.is_empty(), "application domain cannot be empty");
    ensure!(!s.contains('?') && !s.contains('#') && !s.contains(char::is_whitespace), "invalid domain");
    let (host, path) = match s.find('/') {
        Some(i) => (&s[..i], Some(&s[i..])),
        None => (s, None),
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && !host.contains(':')
            && host.split('.').all(|l| {
                !l.is_empty()
                    && l.len() <= 63
                    && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && !l.starts_with('-')
                    && !l.ends_with('-')
            }),
        "domain host must be a valid DNS hostname without port"
    );
    match path {
        None => Ok(host),
        Some(p) => {
            let trimmed = p.trim_end_matches('/');
            if trimmed.is_empty() {
                Ok(host)
            } else {
                ensure!(!trimmed.contains(".."), "domain path cannot contain '..'");
                Ok(format!("{host}{trimmed}"))
            }
        }
    }
}

/// Splits a normalized `host` or `host/path` into `(host, path_prefix)`.
pub fn split_domain(domain: &str) -> (&str, Option<&str>) {
    match domain.find('/') {
        Some(i) => (&domain[..i], Some(&domain[i..])),
        None => (domain, None),
    }
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    for b in &mut buf {
        *b = rand::random();
    }
    hex::encode(buf)
}

fn normalize_domains_list(primary: &str, extras: &[String]) -> Result<(String, Vec<String>)> {
    let primary = normalize_domain(primary)?;
    let mut out = Vec::new();
    for raw in extras {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = normalize_domain(trimmed)?;
        if norm != primary && !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok((primary, out))
}

pub struct AppInput<'a> {
    pub name: &'a str,
    pub app_type: &'a str,
    pub managed_resource_id: Option<&'a str>,
    pub domain: &'a str,
    pub self_hosted_domains: &'a [String],
    pub session_duration: i32,
    pub enabled: bool,
    pub allowed_idps: &'a [String],
    pub auto_redirect_to_identity: bool,
    pub http_only_cookie_attribute: bool,
    pub same_site_cookie_attribute: &'a str,
    pub app_launcher_visible: bool,
    /// Optional ordered list of `(policy_id, precedence)` to attach atomically.
    pub policies: Option<&'a [(String, i32)]>,
}

pub struct PolicyInput<'a> {
    pub name: &'a str,
    pub decision: PolicyDecision,
    pub precedence: i32,
    pub session_duration: Option<i32>,
    pub include: &'a [AccessRule],
    pub exclude: &'a [AccessRule],
    pub require: &'a [AccessRule],
}

pub struct GroupInput<'a> {
    pub name: &'a str,
    pub include: &'a [AccessRule],
    pub exclude: &'a [AccessRule],
    pub require: &'a [AccessRule],
}

pub struct IdpInput<'a> {
    pub name: &'a str,
    pub provider_type: IdpType,
    pub client_id: &'a str,
    /// On create: `Some(sealed)` or `None`. On update: `Some(Some(sealed))` replaces,
    /// `Some(None)` clears, `None` keeps existing secret untouched.
    pub client_secret_sealed: Option<Option<&'a [u8]>>,
    pub config: &'a IdpConfig,
    pub enabled: bool,
}

const APP_SELECT: &str = "id, account_id, name, app_type, managed_resource_id, domain, \
    self_hosted_domains, aud, session_duration, enabled, allowed_idps, \
    auto_redirect_to_identity, http_only_cookie_attribute, same_site_cookie_attribute, \
    app_launcher_visible, created_at, updated_at";

impl Db {
    // ---- Signing keys ----

    pub async fn active_access_keys(&self) -> Result<Vec<SigningKeyRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT kid, alg, pkcs8_sealed, public_key, active, created_at
                 FROM access_signing_keys
                 WHERE active = TRUE
                 ORDER BY created_at DESC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| SigningKeyRow {
                kid: r.get(0),
                alg: r.get(1),
                pkcs8_sealed: r.get(2),
                public_key: r.get(3),
                active: r.get(4),
                created_at: rfc3339(r.get(5)),
            })
            .collect())
    }

    pub async fn insert_access_key(
        &self,
        kid: &str,
        alg: &str,
        pkcs8_sealed: &[u8],
        public_key: &[u8],
    ) -> Result<()> {
        let client = self.client().await?;
        client
            .execute(
                "INSERT INTO access_signing_keys (kid, alg, pkcs8_sealed, public_key, active)
                 VALUES ($1, $2, $3, $4, TRUE)
                 ON CONFLICT (kid) DO NOTHING",
                &[&kid, &alg, &pkcs8_sealed, &public_key],
            )
            .await?;
        Ok(())
    }

    /// Inserts a new active signing key and keeps at most the 2 newest active keys
    /// so existing sessions continue verifying seamlessly during rotation overlap.
    pub async fn rotate_access_key(
        &self,
        kid: &str,
        alg: &str,
        pkcs8_sealed: &[u8],
        public_key: &[u8],
    ) -> Result<()> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "INSERT INTO access_signing_keys (kid, alg, pkcs8_sealed, public_key, active)
             VALUES ($1, $2, $3, $4, TRUE)
             ON CONFLICT (kid) DO NOTHING",
            &[&kid, &alg, &pkcs8_sealed, &public_key],
        )
        .await?;
        tx.execute(
            "UPDATE access_signing_keys
             SET active = FALSE
             WHERE active = TRUE
               AND kid NOT IN (
                   SELECT kid FROM access_signing_keys WHERE active = TRUE ORDER BY created_at DESC LIMIT 2
               )",
            &[],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    // ---- Applications ----

    pub async fn list_access_apps(&self, account: &AccountId) -> Result<Vec<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                &format!(
                    "SELECT {APP_SELECT} FROM access_apps WHERE account_id = $1 ORDER BY created_at DESC"
                ),
                &[&account.as_str()],
            )
            .await?;
        let policy_rows = client
            .query(
                "SELECT p.id, p.account_id, ap.app_id, p.name, p.decision, ap.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_app_policies ap
                 JOIN access_policies p ON p.id = ap.policy_id
                 JOIN access_apps a ON a.id = ap.app_id
                 WHERE a.account_id = $1
                 ORDER BY ap.precedence ASC, p.created_at ASC",
                &[&account.as_str()],
            )
            .await?;
        assemble_apps(app_rows, policy_rows)
    }

    pub async fn list_all_enabled_access_apps(&self) -> Result<Vec<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                &format!(
                    "SELECT {APP_SELECT} FROM access_apps WHERE enabled = TRUE ORDER BY domain ASC, id ASC"
                ),
                &[],
            )
            .await?;
        let policy_rows = client
            .query(
                "SELECT p.id, p.account_id, ap.app_id, p.name, p.decision, ap.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_app_policies ap
                 JOIN access_policies p ON p.id = ap.policy_id
                 JOIN access_apps a ON a.id = ap.app_id
                 WHERE a.enabled = TRUE
                 ORDER BY ap.precedence ASC, p.created_at ASC",
                &[],
            )
            .await?;
        assemble_apps(app_rows, policy_rows)
    }

    pub async fn get_access_app(&self, account: &AccountId, app_id: &str) -> Result<Option<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                &format!("SELECT {APP_SELECT} FROM access_apps WHERE account_id = $1 AND id = $2"),
                &[&account.as_str(), &app_id],
            )
            .await?;
        if app_rows.is_empty() {
            return Ok(None);
        }
        let policy_rows = client
            .query(
                "SELECT p.id, p.account_id, ap.app_id, p.name, p.decision, ap.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_app_policies ap
                 JOIN access_policies p ON p.id = ap.policy_id
                 WHERE ap.app_id = $1
                 ORDER BY ap.precedence ASC, p.created_at ASC",
                &[&app_id],
            )
            .await?;
        Ok(assemble_apps(app_rows, policy_rows)?.into_iter().next())
    }

    /// Loads an Access application by its global ID (for the login flow).
    pub async fn get_access_app_by_id(&self, app_id: &str) -> Result<Option<AccessApp>> {
        let client = self.client().await?;
        let app_rows =
            client.query(&format!("SELECT {APP_SELECT} FROM access_apps WHERE id = $1"), &[&app_id]).await?;
        if app_rows.is_empty() {
            return Ok(None);
        }
        let policy_rows = client
            .query(
                "SELECT p.id, p.account_id, ap.app_id, p.name, p.decision, ap.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_app_policies ap
                 JOIN access_policies p ON p.id = ap.policy_id
                 WHERE ap.app_id = $1
                 ORDER BY ap.precedence ASC, p.created_at ASC",
                &[&app_id],
            )
            .await?;
        Ok(assemble_apps(app_rows, policy_rows)?.into_iter().next())
    }

    pub async fn create_access_app(&self, account: &AccountId, input: AppInput<'_>) -> Result<AccessApp> {
        let (domain, extras) = normalize_domains_list(input.domain, input.self_hosted_domains)?;
        let id = HexId::random().as_str().to_owned();
        let aud = random_hex(32);
        let duration = input.session_duration.clamp(60, 30 * 86_400);
        let extras_json = serde_json::to_value(&extras)?;
        let idps_json = serde_json::to_value(input.allowed_idps)?;
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "INSERT INTO access_apps (
                id, account_id, name, app_type, managed_resource_id, domain, self_hosted_domains,
                aud, session_duration, enabled, allowed_idps, auto_redirect_to_identity,
                http_only_cookie_attribute, same_site_cookie_attribute, app_launcher_visible
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
            &[
                &id,
                &account.as_str(),
                &input.name,
                &input.app_type,
                &input.managed_resource_id,
                &domain,
                &extras_json,
                &aud,
                &duration,
                &input.enabled,
                &idps_json,
                &input.auto_redirect_to_identity,
                &input.http_only_cookie_attribute,
                &input.same_site_cookie_attribute,
                &input.app_launcher_visible,
            ],
        )
        .await?;
        if let Some(refs) = input.policies {
            replace_app_policies_tx(&tx, account, &id, refs).await?;
        }
        tx.commit().await?;
        Ok(self.get_access_app(account, &id).await?.expect("just created"))
    }

    pub async fn update_access_app(
        &self,
        account: &AccountId,
        app_id: &str,
        input: AppInput<'_>,
    ) -> Result<Option<AccessApp>> {
        let (domain, extras) = normalize_domains_list(input.domain, input.self_hosted_domains)?;
        let duration = input.session_duration.clamp(60, 30 * 86_400);
        let extras_json = serde_json::to_value(&extras)?;
        let idps_json = serde_json::to_value(input.allowed_idps)?;
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let n = tx
            .execute(
                "UPDATE access_apps
                 SET name = $3, app_type = $4, managed_resource_id = $5, domain = $6,
                     self_hosted_domains = $7, session_duration = $8, enabled = $9,
                     allowed_idps = $10, auto_redirect_to_identity = $11,
                     http_only_cookie_attribute = $12, same_site_cookie_attribute = $13,
                     app_launcher_visible = $14, updated_at = now()
                 WHERE account_id = $1 AND id = $2",
                &[
                    &account.as_str(),
                    &app_id,
                    &input.name,
                    &input.app_type,
                    &input.managed_resource_id,
                    &domain,
                    &extras_json,
                    &duration,
                    &input.enabled,
                    &idps_json,
                    &input.auto_redirect_to_identity,
                    &input.http_only_cookie_attribute,
                    &input.same_site_cookie_attribute,
                    &input.app_launcher_visible,
                ],
            )
            .await?;
        if n == 0 {
            return Ok(None);
        }
        if let Some(refs) = input.policies {
            replace_app_policies_tx(&tx, account, app_id, refs).await?;
        }
        tx.commit().await?;
        self.get_access_app(account, app_id).await
    }

    pub async fn delete_access_app(&self, account: &AccountId, app_id: &str) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_apps WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &app_id],
            )
            .await?;
        Ok(n > 0)
    }

    /// Finds a managed Access application (e.g. `app_type = 'ai_gateway'`) by its
    /// owning resource ID within the account.
    pub async fn find_managed_access_app(
        &self,
        account: &AccountId,
        app_type: &str,
        managed_resource_id: &str,
    ) -> Result<Option<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                &format!(
                    "SELECT {APP_SELECT} FROM access_apps
                     WHERE account_id = $1 AND app_type = $2 AND managed_resource_id = $3
                     LIMIT 1"
                ),
                &[&account.as_str(), &app_type, &managed_resource_id],
            )
            .await?;
        if app_rows.is_empty() {
            return Ok(None);
        }
        let app_id: String = app_rows[0].get(0);
        let policy_rows = client
            .query(
                "SELECT p.id, p.account_id, ap.app_id, p.name, p.decision, ap.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_app_policies ap
                 JOIN access_policies p ON p.id = ap.policy_id
                 WHERE ap.app_id = $1
                 ORDER BY ap.precedence ASC, p.created_at ASC",
                &[&app_id],
            )
            .await?;
        Ok(assemble_apps(app_rows, policy_rows)?.into_iter().next())
    }

    /// Collects all hostnames, DNS zones, Worker/R2 domains, and AI Gateway
    /// endpoints owned by `account`.
    pub async fn list_account_owned_domains(
        &self,
        account: &AccountId,
        workers_dev_zone: Option<&str>,
        r2_dev_zone: Option<&str>,
        ai_gateway_host: Option<&str>,
    ) -> Result<AccountOwnedDomains> {
        let client = self.client().await?;
        let acct = account.as_str();
        let mut out = AccountOwnedDomains::default();

        if let Some(zone) = workers_dev_zone.map(str::trim).filter(|z| !z.is_empty()) {
            let sub_row = client.query_opt("SELECT subdomain FROM accounts WHERE id = $1", &[&acct]).await?;
            if let Some(sub) = sub_row.and_then(|r| r.get::<_, Option<String>>(0)).filter(|s| !s.is_empty()) {
                let suffix = format!("{}.{}", sub.to_ascii_lowercase(), zone.to_ascii_lowercase());
                let scripts = client
                    .query(
                        "SELECT name FROM scripts
                         WHERE account_id = $1 AND workers_dev = TRUE
                         ORDER BY name ASC",
                        &[&acct],
                    )
                    .await?;
                out.worker_hosts =
                    scripts.into_iter().map(|r| format!("{}.{suffix}", r.get::<_, String>(0))).collect();
                out.workers_dev_suffix = Some(suffix);
            }
        }

        let zone_rows =
            client.query("SELECT name FROM zones WHERE account_id = $1 ORDER BY name ASC", &[&acct]).await?;
        out.zones = zone_rows.into_iter().map(|r| r.get::<_, String>(0).to_ascii_lowercase()).collect();

        let mut custom_set = std::collections::BTreeSet::new();
        let wd_rows = client
            .query(
                "SELECT hostname FROM worker_domains WHERE account_id = $1 ORDER BY hostname ASC",
                &[&acct],
            )
            .await?;
        for r in wd_rows {
            custom_set.insert(r.get::<_, String>(0).to_ascii_lowercase());
        }
        let r2_cd_rows = client
            .query(
                "SELECT c.domain FROM r2_custom_domains c
                 JOIN zones z ON z.id = c.zone_id
                 WHERE z.account_id = $1
                 ORDER BY c.domain ASC",
                &[&acct],
            )
            .await?;
        for r in r2_cd_rows {
            custom_set.insert(r.get::<_, String>(0).to_ascii_lowercase());
        }
        out.custom_domains = custom_set.into_iter().collect();

        if let Some(r2z) = r2_dev_zone.map(str::trim).filter(|z| !z.is_empty()) {
            let r2_dev_rows = client
                .query(
                    "SELECT dev_url_id FROM r2_buckets
                     WHERE account_id = $1 AND dev_url_enabled = TRUE AND dev_url_id IS NOT NULL
                     ORDER BY name ASC",
                    &[&acct],
                )
                .await?;
            let r2z_lower = r2z.to_ascii_lowercase();
            out.r2_dev_hosts = r2_dev_rows
                .into_iter()
                .map(|r| format!("pub-{}.{r2z_lower}", r.get::<_, String>(0)))
                .collect();
        }

        if let Some(aig_host) = ai_gateway_host.map(str::trim).filter(|h| !h.is_empty()) {
            let gw_rows = client
                .query("SELECT id FROM ai_gateways WHERE account_id = $1 ORDER BY id ASC", &[&acct])
                .await?;
            let host_lower = aig_host.to_ascii_lowercase();
            out.ai_gateways = gw_rows
                .into_iter()
                .map(|r| {
                    let id: String = r.get(0);
                    let domain = format!("{host_lower}/v1/{acct}/{id}");
                    OwnedAiGatewayDomain { id, domain }
                })
                .collect();
        }

        Ok(out)
    }

    /// Checks whether another Access application already claims `normalized_domain`
    /// as its primary `domain` or one of its `self_hosted_domains`.
    pub async fn access_domain_conflict(
        &self,
        normalized_domain: &str,
        exclude_app_id: Option<&str>,
    ) -> Result<Option<String>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "SELECT id FROM access_apps
                 WHERE (domain = $1 OR self_hosted_domains ? $1)
                   AND ($2::text IS NULL OR id <> $2)
                 LIMIT 1",
                &[&normalized_domain, &exclude_app_id],
            )
            .await?;
        Ok(row.map(|r| r.get(0)))
    }

    // ---- Cloudflare One Users & Active Sessions ----

    pub async fn create_access_session(&self, input: &NewAccessSessionInput) -> Result<()> {
        let client = self.client().await?;
        let expires_at = UNIX_EPOCH + std::time::Duration::from_secs(input.expires_at_unix.max(0) as u64);
        client
            .execute(
                "INSERT INTO access_sessions (
                    id, account_id, app_id, app_name, app_domain, user_email, user_name, user_sub,
                    idp_id, idp_name, client_ip, country, user_agent, device_os, device_browser,
                    device_type, expires_at
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
                 ON CONFLICT (id) DO NOTHING",
                &[
                    &input.id,
                    &input.account_id,
                    &input.app_id,
                    &input.app_name,
                    &input.app_domain,
                    &input.user_email,
                    &input.user_name,
                    &input.user_sub,
                    &input.idp_id,
                    &input.idp_name,
                    &input.client_ip,
                    &input.country,
                    &input.user_agent,
                    &input.device_os,
                    &input.device_browser,
                    &input.device_type,
                    &expires_at,
                ],
            )
            .await?;
        Ok(())
    }

    /// Returns all unexpired revoked session IDs so gateways reject revoked JWTs immediately.
    pub async fn list_active_revoked_access_sessions(&self) -> Result<Vec<String>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id FROM access_sessions
                 WHERE revoked_at IS NOT NULL AND expires_at > now()
                 ORDER BY revoked_at DESC
                 LIMIT 50000",
                &[],
            )
            .await?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    pub async fn list_access_users(
        &self,
        account: &AccountId,
        search: Option<&str>,
    ) -> Result<Vec<AccessUserSummary>> {
        let client = self.client().await?;
        let pattern = search.map(str::trim).filter(|s| !s.is_empty()).map(|s| format!("%{s}%"));
        let rows = client
            .query(
                "SELECT
                    s.user_email,
                    MAX(s.user_name) AS user_name,
                    MAX(s.idp_name) AS idp_name,
                    COUNT(*) FILTER (WHERE s.revoked_at IS NULL AND s.expires_at > now())::int8 AS active_sessions,
                    COUNT(*)::int8 AS total_sessions,
                    COUNT(DISTINCT s.device_os || '|' || s.device_browser || '|' || s.device_type)::int8 AS device_count,
                    MAX(s.last_seen_at) AS last_seen_at,
                    (ARRAY_AGG(s.client_ip ORDER BY s.last_seen_at DESC) FILTER (WHERE s.client_ip IS NOT NULL))[1] AS last_ip,
                    (ARRAY_AGG(s.country ORDER BY s.last_seen_at DESC) FILTER (WHERE s.country IS NOT NULL))[1] AS last_country,
                    COALESCE(ARRAY_REMOVE(ARRAY_AGG(DISTINCT NULLIF(s.app_name, '')), NULL), ARRAY[]::text[]) AS apps_accessed
                 FROM access_sessions s
                 WHERE s.account_id = $1
                   AND ($2::text IS NULL OR s.user_email ILIKE $2 OR COALESCE(s.user_name, '') ILIKE $2)
                 GROUP BY s.user_email
                 ORDER BY MAX(s.last_seen_at) DESC
                 LIMIT 200",
                &[&account.as_str(), &pattern],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| AccessUserSummary {
                email: r.get(0),
                name: r.get(1),
                idp_name: r.get(2),
                active_sessions: r.get(3),
                total_sessions: r.get(4),
                device_count: r.get(5),
                last_seen_at: rfc3339(r.get(6)),
                last_ip: r.get(7),
                last_country: r.get(8),
                apps_accessed: r.get(9),
            })
            .collect())
    }

    pub async fn list_access_sessions(
        &self,
        account: &AccountId,
        email: Option<&str>,
        app_id: Option<&str>,
        active_only: bool,
        limit: i64,
    ) -> Result<Vec<AccessSession>> {
        let limit = limit.clamp(1, 200);
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, app_id, app_name, app_domain, user_email, user_name,
                        user_sub, idp_id, idp_name, client_ip, country, user_agent, device_os,
                        device_browser, device_type, created_at, last_seen_at, expires_at,
                        revoked_at, revoked_by,
                        (revoked_at IS NULL AND expires_at > now()) AS active
                 FROM access_sessions
                 WHERE account_id = $1
                   AND ($2::text IS NULL OR lower(user_email) = lower($2))
                   AND ($3::text IS NULL OR app_id = $3)
                   AND (NOT $4::bool OR (revoked_at IS NULL AND expires_at > now()))
                 ORDER BY created_at DESC
                 LIMIT $5",
                &[&account.as_str(), &email, &app_id, &active_only, &limit],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let revoked_at: Option<SystemTime> = r.get(19);
                AccessSession {
                    id: r.get(0),
                    account_id: r.get(1),
                    app_id: r.get(2),
                    app_name: r.get(3),
                    app_domain: r.get(4),
                    user_email: r.get(5),
                    user_name: r.get(6),
                    user_sub: r.get(7),
                    idp_id: r.get(8),
                    idp_name: r.get(9),
                    client_ip: r.get(10),
                    country: r.get(11),
                    user_agent: r.get(12),
                    device_os: r.get(13),
                    device_browser: r.get(14),
                    device_type: r.get(15),
                    created_at: rfc3339(r.get(16)),
                    last_seen_at: rfc3339(r.get(17)),
                    expires_at: rfc3339(r.get(18)),
                    revoked_at: revoked_at.map(rfc3339),
                    revoked_by: r.get(20),
                    active: r.get(21),
                }
            })
            .collect())
    }

    pub async fn revoke_access_session(
        &self,
        account: &AccountId,
        session_id: &str,
        revoked_by: Option<&str>,
    ) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "UPDATE access_sessions
                 SET revoked_at = COALESCE(revoked_at, now()),
                     revoked_by = COALESCE(revoked_by, $3)
                 WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &session_id, &revoked_by],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn revoke_user_access_sessions(
        &self,
        account: &AccountId,
        email: &str,
        revoked_by: Option<&str>,
    ) -> Result<u64> {
        let client = self.client().await?;
        let n = client
            .execute(
                "UPDATE access_sessions
                 SET revoked_at = now(), revoked_by = $3
                 WHERE account_id = $1
                   AND lower(user_email) = lower($2)
                   AND revoked_at IS NULL
                   AND expires_at > now()",
                &[&account.as_str(), &email, &revoked_by],
            )
            .await?;
        Ok(n)
    }

    // ---- Reusable Account-Level Policies (RFC 0009) ----

    pub async fn list_reusable_policies(&self, account: &AccountId) -> Result<Vec<AccessPolicy>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT p.id, p.account_id, NULL::text, p.name, p.decision, p.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at,
                        (SELECT COUNT(*) FROM access_app_policies ap WHERE ap.policy_id = p.id)
                 FROM access_policies p
                 WHERE p.account_id = $1
                 ORDER BY p.created_at DESC",
                &[&account.as_str()],
            )
            .await?;
        rows.into_iter().map(row_to_reusable_policy).collect()
    }

    pub async fn get_reusable_policy(
        &self,
        account: &AccountId,
        policy_id: &str,
    ) -> Result<Option<AccessPolicy>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "SELECT p.id, p.account_id, NULL::text, p.name, p.decision, p.precedence,
                        p.session_duration, p.include, p.exclude, p.require, p.created_at, p.updated_at,
                        (SELECT COUNT(*) FROM access_app_policies ap WHERE ap.policy_id = p.id)
                 FROM access_policies p
                 WHERE p.account_id = $1 AND p.id = $2",
                &[&account.as_str(), &policy_id],
            )
            .await?;
        row.map(row_to_reusable_policy).transpose()
    }

    pub async fn create_reusable_policy(
        &self,
        account: &AccountId,
        input: PolicyInput<'_>,
    ) -> Result<AccessPolicy> {
        let id = HexId::random().as_str().to_owned();
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let duration = input.session_duration.map(|d| d.clamp(60, 30 * 86_400));
        let client = self.client().await?;
        let row = client
            .query_one(
                "INSERT INTO access_policies (
                    id, account_id, name, decision, precedence, session_duration, include, exclude, require
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 RETURNING id, account_id, NULL::text, name, decision, precedence,
                           session_duration, include, exclude, require, created_at, updated_at, 0::bigint",
                &[
                    &id,
                    &account.as_str(),
                    &input.name,
                    &input.decision.as_str(),
                    &input.precedence,
                    &duration,
                    &include,
                    &exclude,
                    &require,
                ],
            )
            .await?;
        row_to_reusable_policy(row)
    }

    pub async fn update_reusable_policy(
        &self,
        account: &AccountId,
        policy_id: &str,
        input: PolicyInput<'_>,
    ) -> Result<Option<AccessPolicy>> {
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let duration = input.session_duration.map(|d| d.clamp(60, 30 * 86_400));
        let client = self.client().await?;
        let row = client
            .query_opt(
                "UPDATE access_policies
                 SET name = $3, decision = $4, precedence = $5, session_duration = $6,
                     include = $7, exclude = $8, require = $9, updated_at = now()
                 WHERE account_id = $1 AND id = $2
                 RETURNING id, account_id, NULL::text, name, decision, precedence,
                           session_duration, include, exclude, require, created_at, updated_at,
                           (SELECT COUNT(*) FROM access_app_policies ap WHERE ap.policy_id = access_policies.id)",
                &[
                    &account.as_str(),
                    &policy_id,
                    &input.name,
                    &input.decision.as_str(),
                    &input.precedence,
                    &duration,
                    &include,
                    &exclude,
                    &require,
                ],
            )
            .await?;
        row.map(row_to_reusable_policy).transpose()
    }

    pub async fn delete_reusable_policy(&self, account: &AccountId, policy_id: &str) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_policies WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &policy_id],
            )
            .await?;
        Ok(n > 0)
    }

    /// Replaces the ordered set of policies attached to an application.
    pub async fn set_app_policies(
        &self,
        account: &AccountId,
        app_id: &str,
        policy_refs: &[(String, i32)],
    ) -> Result<Option<Vec<AccessPolicy>>> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let exists = tx
            .query_opt(
                "SELECT 1 FROM access_apps WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &app_id],
            )
            .await?;
        if exists.is_none() {
            return Ok(None);
        }
        replace_app_policies_tx(&tx, account, app_id, policy_refs).await?;
        tx.commit().await?;
        Ok(self.get_access_app(account, app_id).await?.map(|a| a.policies))
    }

    // ---- Legacy / Convenience App-Scoped Policy Endpoints ----

    /// Creates a reusable policy and immediately attaches it to `app_id`.
    pub async fn create_access_policy(
        &self,
        account: &AccountId,
        app_id: &str,
        input: PolicyInput<'_>,
    ) -> Result<Option<AccessPolicy>> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let exists = tx
            .query_opt(
                "SELECT 1 FROM access_apps WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &app_id],
            )
            .await?;
        if exists.is_none() {
            return Ok(None);
        }
        let id = HexId::random().as_str().to_owned();
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let duration = input.session_duration.map(|d| d.clamp(60, 30 * 86_400));
        let row = tx
            .query_one(
                "INSERT INTO access_policies (
                    id, account_id, name, decision, precedence, session_duration, include, exclude, require
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 RETURNING id, account_id, $10::text, name, decision, precedence,
                           session_duration, include, exclude, require, created_at, updated_at",
                &[
                    &id,
                    &account.as_str(),
                    &input.name,
                    &input.decision.as_str(),
                    &input.precedence,
                    &duration,
                    &include,
                    &exclude,
                    &require,
                    &app_id,
                ],
            )
            .await?;
        tx.execute(
            "INSERT INTO access_app_policies (app_id, policy_id, precedence) VALUES ($1, $2, $3)
             ON CONFLICT (app_id, policy_id) DO UPDATE SET precedence = EXCLUDED.precedence",
            &[&app_id, &id, &input.precedence],
        )
        .await?;
        tx.commit().await?;
        Ok(Some(row_to_attached_policy(row)?))
    }

    pub async fn update_access_policy(
        &self,
        account: &AccountId,
        app_id: &str,
        policy_id: &str,
        input: PolicyInput<'_>,
    ) -> Result<Option<AccessPolicy>> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let attached = tx
            .query_opt(
                "SELECT 1 FROM access_app_policies ap
                 JOIN access_apps a ON a.id = ap.app_id
                 WHERE a.account_id = $1 AND ap.app_id = $2 AND ap.policy_id = $3",
                &[&account.as_str(), &app_id, &policy_id],
            )
            .await?;
        if attached.is_none() {
            return Ok(None);
        }
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let duration = input.session_duration.map(|d| d.clamp(60, 30 * 86_400));
        let row = tx
            .query_one(
                "UPDATE access_policies
                 SET name = $3, decision = $4, precedence = $5, session_duration = $6,
                     include = $7, exclude = $8, require = $9, updated_at = now()
                 WHERE account_id = $1 AND id = $2
                 RETURNING id, account_id, $10::text, name, decision, precedence,
                           session_duration, include, exclude, require, created_at, updated_at",
                &[
                    &account.as_str(),
                    &policy_id,
                    &input.name,
                    &input.decision.as_str(),
                    &input.precedence,
                    &duration,
                    &include,
                    &exclude,
                    &require,
                    &app_id,
                ],
            )
            .await?;
        tx.execute(
            "UPDATE access_app_policies SET precedence = $3 WHERE app_id = $1 AND policy_id = $2",
            &[&app_id, &policy_id, &input.precedence],
        )
        .await?;
        tx.commit().await?;
        Ok(Some(row_to_attached_policy(row)?))
    }

    /// Detaches `policy_id` from `app_id`. The reusable policy remains in the account library.
    pub async fn detach_access_policy(
        &self,
        account: &AccountId,
        app_id: &str,
        policy_id: &str,
    ) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_app_policies ap
                 USING access_apps a
                 WHERE ap.app_id = a.id AND a.account_id = $1 AND ap.app_id = $2 AND ap.policy_id = $3",
                &[&account.as_str(), &app_id, &policy_id],
            )
            .await?;
        Ok(n > 0)
    }

    // ---- Access Groups (RFC 0009) ----

    pub async fn list_access_groups(&self, account: &AccountId) -> Result<Vec<AccessGroup>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, name, include, exclude, require, created_at, updated_at
                 FROM access_groups
                 WHERE account_id = $1
                 ORDER BY created_at DESC",
                &[&account.as_str()],
            )
            .await?;
        rows.into_iter().map(row_to_group).collect()
    }

    pub async fn list_all_access_groups(&self) -> Result<Vec<AccessGroup>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, name, include, exclude, require, created_at, updated_at
                 FROM access_groups
                 ORDER BY id ASC",
                &[],
            )
            .await?;
        rows.into_iter().map(row_to_group).collect()
    }

    pub async fn get_access_group(&self, account: &AccountId, group_id: &str) -> Result<Option<AccessGroup>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "SELECT id, account_id, name, include, exclude, require, created_at, updated_at
                 FROM access_groups
                 WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &group_id],
            )
            .await?;
        row.map(row_to_group).transpose()
    }

    pub async fn create_access_group(
        &self,
        account: &AccountId,
        input: GroupInput<'_>,
    ) -> Result<AccessGroup> {
        let id = HexId::random().as_str().to_owned();
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let client = self.client().await?;
        let row = client
            .query_one(
                "INSERT INTO access_groups (id, account_id, name, include, exclude, require)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 RETURNING id, account_id, name, include, exclude, require, created_at, updated_at",
                &[&id, &account.as_str(), &input.name, &include, &exclude, &require],
            )
            .await?;
        row_to_group(row)
    }

    pub async fn update_access_group(
        &self,
        account: &AccountId,
        group_id: &str,
        input: GroupInput<'_>,
    ) -> Result<Option<AccessGroup>> {
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let client = self.client().await?;
        let row = client
            .query_opt(
                "UPDATE access_groups
                 SET name = $3, include = $4, exclude = $5, require = $6, updated_at = now()
                 WHERE account_id = $1 AND id = $2
                 RETURNING id, account_id, name, include, exclude, require, created_at, updated_at",
                &[&account.as_str(), &group_id, &input.name, &include, &exclude, &require],
            )
            .await?;
        row.map(row_to_group).transpose()
    }

    pub async fn delete_access_group(&self, account: &AccountId, group_id: &str) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_groups WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &group_id],
            )
            .await?;
        Ok(n > 0)
    }

    // ---- Identity Providers (Custom OAuth / OIDC Clients, RFC 0009) ----

    pub async fn list_access_idps(&self, account: &AccountId) -> Result<Vec<IdentityProvider>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                        config, enabled, created_at, updated_at
                 FROM access_identity_providers
                 WHERE account_id = $1
                 ORDER BY created_at DESC",
                &[&account.as_str()],
            )
            .await?;
        rows.into_iter().map(row_to_idp).collect()
    }

    pub async fn list_enabled_access_idps_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<IdentityProvider>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                        config, enabled, created_at, updated_at
                 FROM access_identity_providers
                 WHERE account_id = $1 AND enabled = TRUE
                 ORDER BY created_at ASC",
                &[&account_id],
            )
            .await?;
        rows.into_iter().map(row_to_idp).collect()
    }

    pub async fn get_access_idp(
        &self,
        account: &AccountId,
        idp_id: &str,
    ) -> Result<Option<IdentityProvider>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "SELECT id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                        config, enabled, created_at, updated_at
                 FROM access_identity_providers
                 WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &idp_id],
            )
            .await?;
        row.map(row_to_idp).transpose()
    }

    pub async fn get_access_idp_secret_by_id(&self, idp_id: &str) -> Result<Option<IdentityProviderSecret>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "SELECT id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                        config, enabled, created_at, updated_at, client_secret_sealed
                 FROM access_identity_providers
                 WHERE id = $1",
                &[&idp_id],
            )
            .await?;
        match row {
            None => Ok(None),
            Some(r) => {
                let sealed: Option<Vec<u8>> = r.get(10);
                let provider = row_to_idp(r)?;
                Ok(Some(IdentityProviderSecret { provider, client_secret_sealed: sealed }))
            }
        }
    }

    pub async fn create_access_idp(
        &self,
        account: &AccountId,
        id: &str,
        input: IdpInput<'_>,
    ) -> Result<IdentityProvider> {
        let cfg_json = serde_json::to_value(input.config)?;
        let secret: Option<&[u8]> = input.client_secret_sealed.flatten();
        let client = self.client().await?;
        let row = client
            .query_one(
                "INSERT INTO access_identity_providers (
                    id, account_id, name, provider_type, client_id, client_secret_sealed, config, enabled
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 RETURNING id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                           config, enabled, created_at, updated_at",
                &[
                    &id,
                    &account.as_str(),
                    &input.name,
                    &input.provider_type.as_str(),
                    &input.client_id,
                    &secret,
                    &cfg_json,
                    &input.enabled,
                ],
            )
            .await?;
        row_to_idp(row)
    }

    pub async fn update_access_idp(
        &self,
        account: &AccountId,
        idp_id: &str,
        input: IdpInput<'_>,
    ) -> Result<Option<IdentityProvider>> {
        let cfg_json = serde_json::to_value(input.config)?;
        let client = self.client().await?;
        let row = match input.client_secret_sealed {
            None => {
                client
                    .query_opt(
                        "UPDATE access_identity_providers
                         SET name = $3, provider_type = $4, client_id = $5, config = $6,
                             enabled = $7, updated_at = now()
                         WHERE account_id = $1 AND id = $2
                         RETURNING id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                                   config, enabled, created_at, updated_at",
                        &[
                            &account.as_str(),
                            &idp_id,
                            &input.name,
                            &input.provider_type.as_str(),
                            &input.client_id,
                            &cfg_json,
                            &input.enabled,
                        ],
                    )
                    .await?
            }
            Some(secret) => {
                client
                    .query_opt(
                        "UPDATE access_identity_providers
                         SET name = $3, provider_type = $4, client_id = $5, client_secret_sealed = $6,
                             config = $7, enabled = $8, updated_at = now()
                         WHERE account_id = $1 AND id = $2
                         RETURNING id, account_id, name, provider_type, client_id, client_secret_sealed IS NOT NULL,
                                   config, enabled, created_at, updated_at",
                        &[
                            &account.as_str(),
                            &idp_id,
                            &input.name,
                            &input.provider_type.as_str(),
                            &input.client_id,
                            &secret,
                            &cfg_json,
                            &input.enabled,
                        ],
                    )
                    .await?
            }
        };
        row.map(row_to_idp).transpose()
    }

    pub async fn delete_access_idp(&self, account: &AccountId, idp_id: &str) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_identity_providers WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &idp_id],
            )
            .await?;
        Ok(n > 0)
    }

    // ---- Service Tokens ----

    pub async fn list_access_service_tokens(&self, account: &AccountId) -> Result<Vec<ServiceToken>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, name, client_id, expires_at, last_seen_at, created_at
                 FROM access_service_tokens
                 WHERE account_id = $1
                 ORDER BY created_at DESC",
                &[&account.as_str()],
            )
            .await?;
        Ok(rows.into_iter().map(row_to_service_token).collect())
    }

    pub async fn list_all_gateway_service_tokens(&self) -> Result<Vec<GatewayServiceToken>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, name, client_id, secret_hash, expires_at
                 FROM access_service_tokens
                 ORDER BY id ASC",
                &[],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let hash: Vec<u8> = r.get(4);
                let expires: Option<SystemTime> = r.get(5);
                GatewayServiceToken {
                    id: r.get(0),
                    account_id: r.get(1),
                    name: r.get(2),
                    client_id: r.get(3),
                    secret_hash_hex: hex::encode(hash),
                    expires_at_unix: expires
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64),
                }
            })
            .collect())
    }

    pub async fn create_access_service_token(
        &self,
        account: &AccountId,
        name: &str,
        expires_at: Option<SystemTime>,
    ) -> Result<NewServiceToken> {
        let id = HexId::random().as_str().to_owned();
        let client_id = format!("{}.access", random_hex(16));
        let client_secret = random_hex(32);
        let secret_hash = sha256(client_secret.as_bytes());
        let client = self.client().await?;
        let row = client
            .query_one(
                "INSERT INTO access_service_tokens (id, account_id, name, client_id, secret_hash, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 RETURNING id, account_id, name, client_id, expires_at, last_seen_at, created_at",
                &[&id, &account.as_str(), &name, &client_id, &secret_hash, &expires_at],
            )
            .await?;
        Ok(NewServiceToken { token: row_to_service_token(row), client_secret })
    }

    pub async fn delete_access_service_token(&self, account: &AccountId, token_id: &str) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_service_tokens WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &token_id],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn touch_access_service_token(&self, token_id: &str) -> Result<()> {
        let client = self.client().await?;
        client
            .execute("UPDATE access_service_tokens SET last_seen_at = now() WHERE id = $1", &[&token_id])
            .await?;
        Ok(())
    }

    // ---- Access App Launcher & Auth Logs (RFC 0010) ----

    /// Enabled applications marked visible in the App Launcher for the given accounts
    /// (`None` returns visible apps across all accounts, for platform admins).
    pub async fn list_launcher_access_apps(&self, account_ids: Option<&[String]>) -> Result<Vec<AccessApp>> {
        let client = self.client().await?;
        let app_rows = match account_ids {
            None => {
                client
                    .query(
                        &format!(
                            "SELECT {APP_SELECT} FROM access_apps
                             WHERE enabled = TRUE AND app_launcher_visible = TRUE
                             ORDER BY name ASC, domain ASC"
                        ),
                        &[],
                    )
                    .await?
            }
            Some([]) => return Ok(Vec::new()),
            Some(ids) => {
                client
                    .query(
                        &format!(
                            "SELECT {APP_SELECT} FROM access_apps
                             WHERE enabled = TRUE AND app_launcher_visible = TRUE AND account_id = ANY($1)
                             ORDER BY name ASC, domain ASC"
                        ),
                        &[&ids],
                    )
                    .await?
            }
        };
        assemble_apps(app_rows, Vec::new())
    }

    /// Batch-inserts Access authentication/authorization log events and prunes entries older than 90 days.
    pub async fn insert_access_auth_logs(&self, entries: &[AccessAuthLogInput]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        for e in entries {
            let id = HexId::random().as_str().to_owned();
            tx.execute(
                "INSERT INTO access_auth_logs (
                    id, account_id, app_id, app_name, domain, event_type, outcome,
                    user_email, idp_id, service_token_id, policy_name, client_ip, country
                 )
                 SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13
                 WHERE EXISTS (SELECT 1 FROM accounts WHERE id = $2)",
                &[
                    &id,
                    &e.account_id,
                    &e.app_id,
                    &e.app_name,
                    &e.domain,
                    &e.event_type,
                    &e.outcome,
                    &e.user_email,
                    &e.idp_id,
                    &e.service_token_id,
                    &e.policy_name,
                    &e.client_ip,
                    &e.country,
                ],
            )
            .await?;
        }
        tx.execute("DELETE FROM access_auth_logs WHERE created_at < now() - interval '90 days'", &[]).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_access_auth_logs(
        &self,
        account: &AccountId,
        app_id: Option<&str>,
        outcome: Option<&str>,
        email: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AccessAuthLog>> {
        let limit = limit.clamp(1, 200);
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, app_id, app_name, domain, event_type, outcome,
                        user_email, idp_id, service_token_id, policy_name, client_ip, country, created_at
                 FROM access_auth_logs
                 WHERE account_id = $1
                   AND ($2::text IS NULL OR app_id = $2)
                   AND ($3::text IS NULL OR outcome = $3)
                   AND ($4::text IS NULL OR lower(user_email) = lower($4))
                 ORDER BY created_at DESC, id DESC
                 LIMIT $5",
                &[&account.as_str(), &app_id, &outcome, &email, &limit],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| AccessAuthLog {
                id: r.get(0),
                account_id: r.get(1),
                app_id: r.get(2),
                app_name: r.get(3),
                domain: r.get(4),
                event_type: r.get(5),
                outcome: r.get(6),
                user_email: r.get(7),
                idp_id: r.get(8),
                service_token_id: r.get(9),
                policy_name: r.get(10),
                client_ip: r.get(11),
                country: r.get(12),
                created_at: rfc3339(r.get(13)),
            })
            .collect())
    }
}

async fn replace_app_policies_tx(
    tx: &tokio_postgres::Transaction<'_>,
    account: &AccountId,
    app_id: &str,
    refs: &[(String, i32)],
) -> Result<()> {
    tx.execute("DELETE FROM access_app_policies WHERE app_id = $1", &[&app_id]).await?;
    for (policy_id, precedence) in refs {
        let owned = tx
            .query_opt(
                "SELECT 1 FROM access_policies WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), policy_id],
            )
            .await?;
        ensure!(owned.is_some(), "policy '{policy_id}' does not belong to this account");
        tx.execute(
            "INSERT INTO access_app_policies (app_id, policy_id, precedence)
             VALUES ($1, $2, $3)
             ON CONFLICT (app_id, policy_id) DO UPDATE SET precedence = EXCLUDED.precedence",
            &[&app_id, policy_id, precedence],
        )
        .await?;
    }
    Ok(())
}

fn row_to_attached_policy(r: tokio_postgres::Row) -> Result<AccessPolicy> {
    let decision: String = r.get(4);
    let include: serde_json::Value = r.get(7);
    let exclude: serde_json::Value = r.get(8);
    let require: serde_json::Value = r.get(9);
    Ok(AccessPolicy {
        id: r.get(0),
        account_id: r.get(1),
        app_id: r.get(2),
        name: r.get(3),
        decision: PolicyDecision::parse(&decision)?,
        precedence: r.get(5),
        session_duration: r.get(6),
        include: serde_json::from_value(include)?,
        exclude: serde_json::from_value(exclude)?,
        require: serde_json::from_value(require)?,
        app_count: 0,
        created_at: rfc3339(r.get(10)),
        updated_at: rfc3339(r.get(11)),
    })
}

fn row_to_reusable_policy(r: tokio_postgres::Row) -> Result<AccessPolicy> {
    let app_count: i64 = r.get(12);
    let mut p = row_to_attached_policy(r)?;
    p.app_count = app_count;
    Ok(p)
}

fn row_to_group(r: tokio_postgres::Row) -> Result<AccessGroup> {
    Ok(AccessGroup {
        id: r.get(0),
        account_id: r.get(1),
        name: r.get(2),
        include: serde_json::from_value(r.get(3))?,
        exclude: serde_json::from_value(r.get(4))?,
        require: serde_json::from_value(r.get(5))?,
        created_at: rfc3339(r.get(6)),
        updated_at: rfc3339(r.get(7)),
    })
}

fn row_to_idp(r: tokio_postgres::Row) -> Result<IdentityProvider> {
    let kind: String = r.get(3);
    let cfg: serde_json::Value = r.get(6);
    Ok(IdentityProvider {
        id: r.get(0),
        account_id: r.get(1),
        name: r.get(2),
        provider_type: IdpType::parse(&kind)?,
        client_id: r.get(4),
        has_client_secret: r.get(5),
        config: serde_json::from_value(cfg)?,
        enabled: r.get(7),
        created_at: rfc3339(r.get(8)),
        updated_at: rfc3339(r.get(9)),
    })
}

fn row_to_service_token(r: tokio_postgres::Row) -> ServiceToken {
    let expires: Option<SystemTime> = r.get(4);
    let last_seen: Option<SystemTime> = r.get(5);
    ServiceToken {
        id: r.get(0),
        account_id: r.get(1),
        name: r.get(2),
        client_id: r.get(3),
        expires_at: expires.map(rfc3339),
        last_seen_at: last_seen.map(rfc3339),
        created_at: rfc3339(r.get(6)),
    }
}

fn assemble_apps(
    app_rows: Vec<tokio_postgres::Row>,
    policy_rows: Vec<tokio_postgres::Row>,
) -> Result<Vec<AccessApp>> {
    let mut by_app: HashMap<String, Vec<AccessPolicy>> = HashMap::new();
    for r in policy_rows {
        let p = row_to_attached_policy(r)?;
        if let Some(app_id) = p.app_id.clone() {
            by_app.entry(app_id).or_default().push(p);
        }
    }
    let mut out = Vec::with_capacity(app_rows.len());
    for r in app_rows {
        let id: String = r.get(0);
        let policies = by_app.remove(&id).unwrap_or_default();
        let self_hosted_domains: Vec<String> = serde_json::from_value(r.get(6))?;
        let allowed_idps: Vec<String> = serde_json::from_value(r.get(10))?;
        out.push(AccessApp {
            id,
            account_id: r.get(1),
            name: r.get(2),
            app_type: r.get(3),
            managed_resource_id: r.get(4),
            domain: r.get(5),
            self_hosted_domains,
            aud: r.get(7),
            session_duration: r.get(8),
            enabled: r.get(9),
            allowed_idps,
            auto_redirect_to_identity: r.get(11),
            http_only_cookie_attribute: r.get(12),
            same_site_cookie_attribute: r.get(13),
            app_launcher_visible: r.get(14),
            policies,
            created_at: rfc3339(r.get(15)),
            updated_at: rfc3339(r.get(16)),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_normalization() {
        assert_eq!(normalize_domain("Admin.Example.COM").unwrap(), "admin.example.com");
        assert_eq!(normalize_domain("https://App.Sub.Workers.Local/").unwrap(), "app.sub.workers.local");
        assert_eq!(
            normalize_domain("https://admin.example.com/panel/v1/").unwrap(),
            "admin.example.com/panel/v1"
        );
        assert!(normalize_domain("").is_err());
        assert!(normalize_domain("bad host.com").is_err());
        assert!(normalize_domain("example.com:8080").is_err());
        assert!(normalize_domain("example.com/../etc").is_err());
    }

    #[test]
    fn idp_type_round_trip() {
        for t in [IdpType::Oidc, IdpType::Oauth2, IdpType::Github, IdpType::Google] {
            assert_eq!(IdpType::parse(t.as_str()).unwrap(), t);
        }
        assert!(IdpType::parse("unknown").is_err());
    }

    #[test]
    fn owned_domain_check_enforces_account_boundaries() {
        let owned = AccountOwnedDomains {
            workers_dev_suffix: Some("alice.workers.test".into()),
            worker_hosts: vec!["app.alice.workers.test".into()],
            zones: vec!["acme.example".into()],
            custom_domains: vec!["api.partner.io".into()],
            r2_dev_hosts: vec!["pub-123.r2.test".into()],
            ai_gateways: vec![OwnedAiGatewayDomain {
                id: "default".into(),
                domain: "ai.selvedge.test/v1/acct-a/default".into(),
            }],
        };
        assert!(owned.owns_domain("app.alice.workers.test"));
        assert!(owned.owns_domain("app.alice.workers.test/admin"));
        assert!(owned.owns_domain("acme.example"));
        assert!(owned.owns_domain("sub.acme.example/v1"));
        assert!(owned.owns_domain("api.partner.io"));
        assert!(owned.owns_domain("pub-123.r2.test"));
        assert!(owned.owns_domain("ai.selvedge.test/v1/acct-a/default"));
        assert!(owned.owns_domain("ai.selvedge.test/v1/acct-a/default/compat"));

        // Must reject other tenants' subdomains, bare workers.dev, evil suffix, and bare/foreign AI Gateway!
        assert!(!owned.owns_domain("alice.workers.test"));
        assert!(!owned.owns_domain("app.bob.workers.test"));
        assert!(!owned.owns_domain("evilacme.example"));
        assert!(!owned.owns_domain("ai.selvedge.test"));
        assert!(!owned.owns_domain("ai.selvedge.test/v1/acct-b/default"));
        assert!(!owned.owns_domain("ai.selvedge.test/v1/acct-a/default-other"));
        assert!(!owned.owns_domain("unrelated.com"));
    }
}
