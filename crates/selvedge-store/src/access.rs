//! Selvedge Access persistence: signing keys, protected applications, policies
//! and service tokens (RFC 0005).

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail, ensure};
use selvedge_core::{AccountId, HexId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Db;
use crate::repo::rfc3339;

/// A single matcher inside a policy's `include`, `exclude` or `require` list.
/// Follows Cloudflare Access's tagged JSON object format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessRule {
    Everyone {},
    Email { email: String },
    EmailDomain { domain: String },
    Group { name: String },
    Ip { ip: String },
    Country { country_code: String },
    ServiceToken { token_id: String },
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessPolicy {
    pub id: String,
    pub app_id: String,
    pub name: String,
    pub decision: PolicyDecision,
    pub precedence: i32,
    pub include: Vec<AccessRule>,
    pub exclude: Vec<AccessRule>,
    pub require: Vec<AccessRule>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessApp {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub domain: String,
    pub aud: String,
    pub session_duration: i32,
    pub enabled: bool,
    pub policies: Vec<AccessPolicy>,
    pub created_at: String,
    pub updated_at: String,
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
    pub pkcs8_sealed: Vec<u8>,
    pub public_key: Vec<u8>,
    pub active: bool,
    pub created_at: String,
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

pub struct CreateApp<'a> {
    pub name: &'a str,
    pub domain: &'a str,
    pub session_duration: i32,
    pub enabled: bool,
}

pub struct UpdateApp<'a> {
    pub name: &'a str,
    pub domain: &'a str,
    pub session_duration: i32,
    pub enabled: bool,
}

pub struct PolicyInput<'a> {
    pub name: &'a str,
    pub decision: PolicyDecision,
    pub precedence: i32,
    pub include: &'a [AccessRule],
    pub exclude: &'a [AccessRule],
    pub require: &'a [AccessRule],
}

impl Db {
    // ---- Signing keys ----

    pub async fn active_access_keys(&self) -> Result<Vec<SigningKeyRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT kid, pkcs8_sealed, public_key, active, created_at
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
                pkcs8_sealed: r.get(1),
                public_key: r.get(2),
                active: r.get(3),
                created_at: rfc3339(r.get(4)),
            })
            .collect())
    }

    pub async fn insert_access_key(&self, kid: &str, pkcs8_sealed: &[u8], public_key: &[u8]) -> Result<()> {
        let client = self.client().await?;
        client
            .execute(
                "INSERT INTO access_signing_keys (kid, pkcs8_sealed, public_key, active)
                 VALUES ($1, $2, $3, TRUE)
                 ON CONFLICT (kid) DO NOTHING",
                &[&kid, &pkcs8_sealed, &public_key],
            )
            .await?;
        Ok(())
    }

    // ---- Applications ----

    pub async fn list_access_apps(&self, account: &AccountId) -> Result<Vec<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                "SELECT id, account_id, name, domain, aud, session_duration, enabled, created_at, updated_at
                 FROM access_apps
                 WHERE account_id = $1
                 ORDER BY created_at DESC",
                &[&account.as_str()],
            )
            .await?;
        let policy_rows = client
            .query(
                "SELECT p.id, p.app_id, p.name, p.decision, p.precedence,
                        p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_policies p
                 JOIN access_apps a ON a.id = p.app_id
                 WHERE a.account_id = $1
                 ORDER BY p.precedence ASC, p.created_at ASC",
                &[&account.as_str()],
            )
            .await?;
        assemble_apps(app_rows, policy_rows)
    }

    pub async fn list_all_enabled_access_apps(&self) -> Result<Vec<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                "SELECT id, account_id, name, domain, aud, session_duration, enabled, created_at, updated_at
                 FROM access_apps
                 WHERE enabled = TRUE
                 ORDER BY domain ASC, id ASC",
                &[],
            )
            .await?;
        let policy_rows = client
            .query(
                "SELECT p.id, p.app_id, p.name, p.decision, p.precedence,
                        p.include, p.exclude, p.require, p.created_at, p.updated_at
                 FROM access_policies p
                 JOIN access_apps a ON a.id = p.app_id
                 WHERE a.enabled = TRUE
                 ORDER BY p.precedence ASC, p.created_at ASC",
                &[],
            )
            .await?;
        assemble_apps(app_rows, policy_rows)
    }

    pub async fn get_access_app(&self, account: &AccountId, app_id: &str) -> Result<Option<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                "SELECT id, account_id, name, domain, aud, session_duration, enabled, created_at, updated_at
                 FROM access_apps
                 WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &app_id],
            )
            .await?;
        if app_rows.is_empty() {
            return Ok(None);
        }
        let policy_rows = client
            .query(
                "SELECT id, app_id, name, decision, precedence,
                        include, exclude, require, created_at, updated_at
                 FROM access_policies
                 WHERE app_id = $1
                 ORDER BY precedence ASC, created_at ASC",
                &[&app_id],
            )
            .await?;
        Ok(assemble_apps(app_rows, policy_rows)?.into_iter().next())
    }

    /// Loads an enabled Access application by its global ID (for the login flow).
    pub async fn get_access_app_by_id(&self, app_id: &str) -> Result<Option<AccessApp>> {
        let client = self.client().await?;
        let app_rows = client
            .query(
                "SELECT id, account_id, name, domain, aud, session_duration, enabled, created_at, updated_at
                 FROM access_apps
                 WHERE id = $1",
                &[&app_id],
            )
            .await?;
        if app_rows.is_empty() {
            return Ok(None);
        }
        let policy_rows = client
            .query(
                "SELECT id, app_id, name, decision, precedence,
                        include, exclude, require, created_at, updated_at
                 FROM access_policies
                 WHERE app_id = $1
                 ORDER BY precedence ASC, created_at ASC",
                &[&app_id],
            )
            .await?;
        Ok(assemble_apps(app_rows, policy_rows)?.into_iter().next())
    }

    pub async fn create_access_app(&self, account: &AccountId, input: CreateApp<'_>) -> Result<AccessApp> {
        let domain = normalize_domain(input.domain)?;
        let id = HexId::random().as_str().to_owned();
        let aud = random_hex(32);
        let duration = input.session_duration.clamp(60, 30 * 86_400);
        let client = self.client().await?;
        let row = client
            .query_one(
                "INSERT INTO access_apps (id, account_id, name, domain, aud, session_duration, enabled)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 RETURNING id, account_id, name, domain, aud, session_duration, enabled, created_at, updated_at",
                &[&id, &account.as_str(), &input.name, &domain, &aud, &duration, &input.enabled],
            )
            .await?;
        Ok(assemble_apps(vec![row], vec![])?.remove(0))
    }

    pub async fn update_access_app(
        &self,
        account: &AccountId,
        app_id: &str,
        input: UpdateApp<'_>,
    ) -> Result<Option<AccessApp>> {
        let domain = normalize_domain(input.domain)?;
        let duration = input.session_duration.clamp(60, 30 * 86_400);
        let client = self.client().await?;
        let n = client
            .execute(
                "UPDATE access_apps
                 SET name = $3, domain = $4, session_duration = $5, enabled = $6, updated_at = now()
                 WHERE account_id = $1 AND id = $2",
                &[&account.as_str(), &app_id, &input.name, &domain, &duration, &input.enabled],
            )
            .await?;
        if n == 0 {
            return Ok(None);
        }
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

    // ---- Policies ----

    pub async fn create_access_policy(
        &self,
        account: &AccountId,
        app_id: &str,
        input: PolicyInput<'_>,
    ) -> Result<Option<AccessPolicy>> {
        let client = self.client().await?;
        let exists = client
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
        let row = client
            .query_one(
                "INSERT INTO access_policies (id, app_id, name, decision, precedence, include, exclude, require)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 RETURNING id, app_id, name, decision, precedence, include, exclude, require, created_at, updated_at",
                &[
                    &id,
                    &app_id,
                    &input.name,
                    &input.decision.as_str(),
                    &input.precedence,
                    &include,
                    &exclude,
                    &require,
                ],
            )
            .await?;
        Ok(Some(row_to_policy(row)?))
    }

    pub async fn update_access_policy(
        &self,
        account: &AccountId,
        app_id: &str,
        policy_id: &str,
        input: PolicyInput<'_>,
    ) -> Result<Option<AccessPolicy>> {
        let client = self.client().await?;
        let include = serde_json::to_value(input.include)?;
        let exclude = serde_json::to_value(input.exclude)?;
        let require = serde_json::to_value(input.require)?;
        let row = client
            .query_opt(
                "UPDATE access_policies p
                 SET name = $4, decision = $5, precedence = $6,
                     include = $7, exclude = $8, require = $9, updated_at = now()
                 FROM access_apps a
                 WHERE p.app_id = a.id AND a.account_id = $1 AND p.app_id = $2 AND p.id = $3
                 RETURNING p.id, p.app_id, p.name, p.decision, p.precedence,
                           p.include, p.exclude, p.require, p.created_at, p.updated_at",
                &[
                    &account.as_str(),
                    &app_id,
                    &policy_id,
                    &input.name,
                    &input.decision.as_str(),
                    &input.precedence,
                    &include,
                    &exclude,
                    &require,
                ],
            )
            .await?;
        row.map(row_to_policy).transpose()
    }

    pub async fn delete_access_policy(
        &self,
        account: &AccountId,
        app_id: &str,
        policy_id: &str,
    ) -> Result<bool> {
        let client = self.client().await?;
        let n = client
            .execute(
                "DELETE FROM access_policies p
                 USING access_apps a
                 WHERE p.app_id = a.id AND a.account_id = $1 AND p.app_id = $2 AND p.id = $3",
                &[&account.as_str(), &app_id, &policy_id],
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
}

fn row_to_policy(r: tokio_postgres::Row) -> Result<AccessPolicy> {
    let decision: String = r.get(3);
    let include: serde_json::Value = r.get(5);
    let exclude: serde_json::Value = r.get(6);
    let require: serde_json::Value = r.get(7);
    Ok(AccessPolicy {
        id: r.get(0),
        app_id: r.get(1),
        name: r.get(2),
        decision: PolicyDecision::parse(&decision)?,
        precedence: r.get(4),
        include: serde_json::from_value(include)?,
        exclude: serde_json::from_value(exclude)?,
        require: serde_json::from_value(require)?,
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
    let mut by_app: std::collections::HashMap<String, Vec<AccessPolicy>> = std::collections::HashMap::new();
    for r in policy_rows {
        let p = row_to_policy(r)?;
        by_app.entry(p.app_id.clone()).or_default().push(p);
    }
    let mut out = Vec::with_capacity(app_rows.len());
    for r in app_rows {
        let id: String = r.get(0);
        let policies = by_app.remove(&id).unwrap_or_default();
        out.push(AccessApp {
            id,
            account_id: r.get(1),
            name: r.get(2),
            domain: r.get(3),
            aud: r.get(4),
            session_duration: r.get(5),
            enabled: r.get(6),
            policies,
            created_at: rfc3339(r.get(7)),
            updated_at: rfc3339(r.get(8)),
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
}
