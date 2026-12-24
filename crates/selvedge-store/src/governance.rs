//! Tenant governance: in-account RBAC roles, scoped API tokens and persistent
//! audit logs (RFC 0007).

use std::time::SystemTime;

use anyhow::Result;
use selvedge_core::HexId;
use serde::{Deserialize, Serialize};

use crate::Db;
use crate::repo::rfc3339;

/// Member role within a single account.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountRole {
    #[default]
    Owner,
    Developer,
    Viewer,
}

impl AccountRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Developer => "developer",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "owner" => Some(Self::Owner),
            "developer" => Some(Self::Developer),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Viewer => 1,
            Self::Developer => 2,
            Self::Owner => 3,
        }
    }

    pub fn max(self, other: Self) -> Self {
        if self.rank() >= other.rank() { self } else { other }
    }

    pub fn may_write(self) -> bool {
        !matches!(self, Self::Viewer)
    }

    pub fn may_manage_account(self) -> bool {
        matches!(self, Self::Owner)
    }
}

/// Permission scope of an account API token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenScope {
    #[default]
    Full,
    Deploy,
    Read,
    AiGateway,
}

impl TokenScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Deploy => "deploy",
            Self::Read => "read",
            Self::AiGateway => "ai_gateway",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "deploy" => Some(Self::Deploy),
            "read" => Some(Self::Read),
            "ai_gateway" | "ai-gateway" | "aig" => Some(Self::AiGateway),
            _ => None,
        }
    }

    pub fn effective_role(self) -> AccountRole {
        match self {
            Self::Full => AccountRole::Owner,
            Self::Deploy => AccountRole::Developer,
            Self::Read | Self::AiGateway => AccountRole::Viewer,
        }
    }

    /// Whether this token may call `/client/v4/...` control-plane APIs, log into
    /// the dashboard, or authenticate against R2 S3 endpoints.
    pub fn may_access_control_plane(self) -> bool {
        !matches!(self, Self::AiGateway)
    }

    pub fn may_write(self) -> bool {
        matches!(self, Self::Full | Self::Deploy)
    }
}

/// One persisted audit log entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub account_id: Option<String>,
    pub actor_type: String,
    pub actor_id: String,
    pub actor_label: Option<String>,
    pub method: String,
    pub path: String,
    pub resource: String,
    pub status: i32,
    pub client_ip: Option<String>,
    pub created_on: String,
}

/// Input to [`Db::record_audit_log`].
pub struct NewAuditEntry<'a> {
    pub account_id: Option<&'a str>,
    pub actor_type: &'a str,
    pub actor_id: &'a str,
    pub actor_label: Option<&'a str>,
    pub method: &'a str,
    pub path: &'a str,
    pub resource: &'a str,
    pub status: u16,
    pub client_ip: Option<&'a str>,
}

/// Query filters for listing audit logs.
#[derive(Debug, Default)]
pub struct AuditFilter<'a> {
    pub account_id: Option<&'a str>,
    pub resource: Option<&'a str>,
    pub before: Option<&'a str>,
    pub limit: i64,
}

fn row_to_audit(r: &tokio_postgres::Row) -> AuditEntry {
    AuditEntry {
        id: r.get(0),
        account_id: r.get(1),
        actor_type: r.get(2),
        actor_id: r.get(3),
        actor_label: r.get(4),
        method: r.get(5),
        path: r.get(6),
        resource: r.get(7),
        status: r.get(8),
        client_ip: r.get(9),
        created_on: rfc3339(r.get::<_, SystemTime>(10)),
    }
}

impl Db {
    pub async fn record_audit_log(&self, e: NewAuditEntry<'_>) -> Result<String> {
        let id = HexId::random().to_string();
        let status = i32::from(e.status);
        self.client()
            .await?
            .execute(
                "INSERT INTO audit_logs (
                    id, account_id, actor_type, actor_id, actor_label,
                    method, path, resource, status, client_ip
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                &[
                    &id,
                    &e.account_id,
                    &e.actor_type,
                    &e.actor_id,
                    &e.actor_label,
                    &e.method,
                    &e.path,
                    &e.resource,
                    &status,
                    &e.client_ip,
                ],
            )
            .await?;
        Ok(id)
    }

    pub async fn list_audit_logs(&self, f: AuditFilter<'_>) -> Result<Vec<AuditEntry>> {
        let limit = f.limit.clamp(1, 200);
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, account_id, actor_type, actor_id, actor_label,
                        method, path, resource, status, client_ip, created_at
                 FROM audit_logs
                 WHERE ($1::text IS NULL OR account_id = $1)
                   AND ($2::text IS NULL OR resource = $2)
                   AND ($3::text IS NULL OR (created_at, id) < (
                       SELECT created_at, id FROM audit_logs WHERE id = $3
                   ))
                 ORDER BY created_at DESC, id DESC
                 LIMIT $4",
                &[&f.account_id, &f.resource, &f.before, &limit],
            )
            .await?;
        Ok(rows.iter().map(row_to_audit).collect())
    }

    /// Removes audit log rows older than `retention_days`.
    pub async fn purge_old_audit_logs(&self, retention_days: u32) -> Result<u64> {
        let days = i32::try_from(retention_days.max(1)).unwrap_or(90);
        let n = self
            .client()
            .await?
            .execute("DELETE FROM audit_logs WHERE created_at < now() - make_interval(days => $1)", &[&days])
            .await?;
        Ok(n)
    }
}

/// Maps a `/client/v4/...` path to a concise audit resource category.
pub fn audit_resource_from_path(path: &str) -> &'static str {
    let rest = path.strip_prefix("/client/v4").unwrap_or(path);
    if let Some(after_acct) = rest.strip_prefix("/accounts/") {
        let sub = match after_acct.find('/') {
            Some(i) => &after_acct[i + 1..],
            None => return "account",
        };
        if sub.starts_with("workers/") {
            return "workers";
        }
        if sub.starts_with("storage/kv") {
            return "kv";
        }
        if sub.starts_with("d1/") {
            return "d1";
        }
        if sub.starts_with("r2/") {
            return "r2";
        }
        if sub.starts_with("queues") {
            return "queues";
        }
        if sub.starts_with("workflows") {
            return "workflows";
        }
        if sub.starts_with("containers") {
            return "containers";
        }
        if sub.starts_with("access/") {
            return "access";
        }
        if sub.starts_with("selvedge/members") || sub.starts_with("selvedge/oidc-group") {
            return "members";
        }
        if sub.starts_with("selvedge/tokens") {
            return "tokens";
        }
        if sub.starts_with("selvedge/quotas") || sub.starts_with("selvedge/suspend") {
            return "governance";
        }
        return "account";
    }
    if rest.starts_with("/accounts") {
        return "account";
    }
    if rest.starts_with("/zones") {
        return "zones";
    }
    if rest.starts_with("/selvedge/users") {
        return "users";
    }
    "platform"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_scopes_round_trip() {
        for r in [AccountRole::Owner, AccountRole::Developer, AccountRole::Viewer] {
            assert_eq!(AccountRole::parse(r.as_str()), Some(r));
        }
        assert_eq!(AccountRole::parse("bogus"), None);
        assert!(AccountRole::Owner.may_manage_account());
        assert!(!AccountRole::Developer.may_manage_account());
        assert!(AccountRole::Developer.may_write());
        assert!(!AccountRole::Viewer.may_write());
        assert_eq!(AccountRole::Viewer.max(AccountRole::Developer), AccountRole::Developer);

        for s in [TokenScope::Full, TokenScope::Deploy, TokenScope::Read, TokenScope::AiGateway] {
            assert_eq!(TokenScope::parse(s.as_str()), Some(s));
        }
        assert_eq!(TokenScope::Full.effective_role(), AccountRole::Owner);
        assert_eq!(TokenScope::Deploy.effective_role(), AccountRole::Developer);
        assert_eq!(TokenScope::Read.effective_role(), AccountRole::Viewer);
        assert!(!TokenScope::Read.may_write());
        assert!(!TokenScope::AiGateway.may_write());
        assert!(!TokenScope::AiGateway.may_access_control_plane());
        assert!(TokenScope::Read.may_access_control_plane());
    }

    #[test]
    fn resource_categorization() {
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc/workers/scripts/foo"), "workers");
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc/storage/kv/namespaces"), "kv");
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc/access/apps"), "access");
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc/selvedge/members"), "members");
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc/selvedge/tokens"), "tokens");
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc/selvedge/quotas"), "governance");
        assert_eq!(audit_resource_from_path("/client/v4/accounts/abc"), "account");
        assert_eq!(audit_resource_from_path("/client/v4/zones"), "zones");
        assert_eq!(audit_resource_from_path("/client/v4/selvedge/users/123"), "users");
    }
}
