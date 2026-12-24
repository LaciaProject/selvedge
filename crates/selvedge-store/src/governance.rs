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

/// Summary preset scope of an account API token.
/// Fine-grained per-resource permissions live in [`TokenPermissions`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenScope {
    #[default]
    Full,
    Deploy,
    Read,
    AiGateway,
    Custom,
}

impl TokenScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Deploy => "deploy",
            Self::Read => "read",
            Self::AiGateway => "ai_gateway",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "deploy" => Some(Self::Deploy),
            "read" => Some(Self::Read),
            "ai_gateway" | "ai-gateway" | "aig" => Some(Self::AiGateway),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn effective_role(self) -> AccountRole {
        match self {
            Self::Full => AccountRole::Owner,
            Self::Deploy | Self::Custom => AccountRole::Developer,
            Self::Read | Self::AiGateway => AccountRole::Viewer,
        }
    }

    /// Whether this legacy scope grants control-plane access.
    pub fn may_access_control_plane(self) -> bool {
        !matches!(self, Self::AiGateway)
    }

    pub fn may_write(self) -> bool {
        matches!(self, Self::Full | Self::Deploy | Self::Custom)
    }
}

/// Access level for a single control-plane resource group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessLevel {
    #[default]
    None,
    Read,
    Write,
}

impl AccessLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// Control-plane resource groups controllable by fine-grained API tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenResource {
    Workers,
    Kv,
    D1,
    R2,
    Queues,
    Containers,
    Edge,
    Access,
    Observability,
    AiGateway,
    Account,
}

impl TokenResource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workers => "workers",
            Self::Kv => "kv",
            Self::D1 => "d1",
            Self::R2 => "r2",
            Self::Queues => "queues",
            Self::Containers => "containers",
            Self::Edge => "edge",
            Self::Access => "access",
            Self::Observability => "observability",
            Self::AiGateway => "ai_gateway",
            Self::Account => "account",
        }
    }
}

/// Cloudflare-style fine-grained permission matrix for an account API token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenPermissions {
    #[serde(default)]
    pub workers: AccessLevel,
    #[serde(default)]
    pub kv: AccessLevel,
    #[serde(default)]
    pub d1: AccessLevel,
    #[serde(default)]
    pub r2: AccessLevel,
    #[serde(default)]
    pub queues: AccessLevel,
    #[serde(default)]
    pub containers: AccessLevel,
    #[serde(default)]
    pub edge: AccessLevel,
    #[serde(default)]
    pub access: AccessLevel,
    #[serde(default)]
    pub observability: AccessLevel,
    #[serde(default)]
    pub ai_gateway: AccessLevel,
    #[serde(default)]
    pub account: AccessLevel,
    /// Data-plane AI Gateway inference access (`/v1/{account}/{gateway}/...`).
    #[serde(default)]
    pub ai_gateway_run: bool,
    /// Optional allow-list of gateway IDs when `ai_gateway_run` is enabled.
    /// Empty means all gateways belonging to the account.
    #[serde(default)]
    pub ai_gateway_ids: Vec<String>,
}

impl TokenPermissions {
    pub fn from_legacy_scope(scope: TokenScope) -> Self {
        match scope {
            TokenScope::Full => Self {
                workers: AccessLevel::Write,
                kv: AccessLevel::Write,
                d1: AccessLevel::Write,
                r2: AccessLevel::Write,
                queues: AccessLevel::Write,
                containers: AccessLevel::Write,
                edge: AccessLevel::Write,
                access: AccessLevel::Write,
                observability: AccessLevel::Write,
                ai_gateway: AccessLevel::Write,
                account: AccessLevel::Write,
                ai_gateway_run: true,
                ai_gateway_ids: Vec::new(),
            },
            TokenScope::Deploy => Self {
                workers: AccessLevel::Write,
                kv: AccessLevel::Write,
                d1: AccessLevel::Write,
                r2: AccessLevel::Write,
                queues: AccessLevel::Write,
                containers: AccessLevel::Write,
                edge: AccessLevel::Write,
                access: AccessLevel::Write,
                observability: AccessLevel::Write,
                ai_gateway: AccessLevel::Write,
                account: AccessLevel::Read,
                ai_gateway_run: true,
                ai_gateway_ids: Vec::new(),
            },
            TokenScope::Read => Self {
                workers: AccessLevel::Read,
                kv: AccessLevel::Read,
                d1: AccessLevel::Read,
                r2: AccessLevel::Read,
                queues: AccessLevel::Read,
                containers: AccessLevel::Read,
                edge: AccessLevel::Read,
                access: AccessLevel::Read,
                observability: AccessLevel::Read,
                ai_gateway: AccessLevel::Read,
                account: AccessLevel::Read,
                ai_gateway_run: true,
                ai_gateway_ids: Vec::new(),
            },
            TokenScope::AiGateway => Self { ai_gateway_run: true, ..Self::default() },
            TokenScope::Custom => Self::default(),
        }
    }

    pub fn from_db_json(scope: TokenScope, raw: Option<serde_json::Value>) -> Self {
        match raw.and_then(|v| serde_json::from_value::<Self>(v).ok()) {
            Some(mut p) => {
                p.normalize();
                p
            }
            None => Self::from_legacy_scope(scope),
        }
    }

    pub fn normalize(&mut self) {
        if !self.ai_gateway_run {
            self.ai_gateway_ids.clear();
            return;
        }
        let mut clean = Vec::new();
        for g in &self.ai_gateway_ids {
            let trimmed = g.trim();
            if !trimmed.is_empty() && !clean.iter().any(|x: &String| x == trimmed) {
                clean.push(trimmed.to_owned());
            }
        }
        self.ai_gateway_ids = clean;
    }

    pub fn level(&self, resource: TokenResource) -> AccessLevel {
        match resource {
            TokenResource::Workers => self.workers,
            TokenResource::Kv => self.kv,
            TokenResource::D1 => self.d1,
            TokenResource::R2 => self.r2,
            TokenResource::Queues => self.queues,
            TokenResource::Containers => self.containers,
            TokenResource::Edge => self.edge,
            TokenResource::Access => self.access,
            TokenResource::Observability => self.observability,
            TokenResource::AiGateway => self.ai_gateway,
            TokenResource::Account => self.account,
        }
    }

    pub fn allows(&self, resource: TokenResource, required: AccessLevel) -> bool {
        self.level(resource) >= required
    }

    pub fn may_access_control_plane(&self) -> bool {
        [
            self.workers,
            self.kv,
            self.d1,
            self.r2,
            self.queues,
            self.containers,
            self.edge,
            self.access,
            self.observability,
            self.ai_gateway,
            self.account,
        ]
        .into_iter()
        .any(|l| l != AccessLevel::None)
    }

    pub fn may_write_any(&self) -> bool {
        [
            self.workers,
            self.kv,
            self.d1,
            self.r2,
            self.queues,
            self.containers,
            self.edge,
            self.access,
            self.observability,
            self.ai_gateway,
            self.account,
        ]
        .into_iter()
        .any(|l| l == AccessLevel::Write)
    }

    pub fn is_empty(&self) -> bool {
        !self.may_access_control_plane() && !self.ai_gateway_run
    }

    /// Account-management write access is restricted to account owners & platform admins.
    pub fn requires_owner(&self) -> bool {
        self.account == AccessLevel::Write
    }

    pub fn effective_role(&self) -> AccountRole {
        if self.account == AccessLevel::Write {
            AccountRole::Owner
        } else if self.may_write_any() {
            AccountRole::Developer
        } else {
            AccountRole::Viewer
        }
    }

    pub fn allows_ai_gateway(&self, gateway_id: &str) -> bool {
        self.ai_gateway_run
            && (self.ai_gateway_ids.is_empty() || self.ai_gateway_ids.iter().any(|g| g == gateway_id))
    }

    /// Derives a concise summary [`TokenScope`] badge matching this matrix.
    pub fn infer_scope(&self) -> TokenScope {
        if *self == Self::from_legacy_scope(TokenScope::Full) {
            TokenScope::Full
        } else if !self.may_access_control_plane() && self.ai_gateway_run {
            TokenScope::AiGateway
        } else if *self == Self::from_legacy_scope(TokenScope::Deploy) {
            TokenScope::Deploy
        } else if *self == Self::from_legacy_scope(TokenScope::Read) {
            TokenScope::Read
        } else {
            TokenScope::Custom
        }
    }
}

/// Maps a `/client/v4/...` HTTP `(method, path)` to the fine-grained resource
/// and access level required for an account API token.
///
/// Returns `None` for token self-inspection endpoints (`/user`, `/accounts`,
/// `/accounts/{id}` GET, `/accounts/{id}/tokens/verify`) which only require
/// any control-plane permission.
pub fn required_permission_for_path(method: &str, path: &str) -> Option<(TokenResource, AccessLevel)> {
    let is_read_method = matches!(method, "GET" | "HEAD" | "OPTIONS");
    let level = if is_read_method { AccessLevel::Read } else { AccessLevel::Write };
    let rest = path.strip_prefix("/client/v4").unwrap_or(path);

    if rest == "/user" || rest == "/accounts" {
        return None;
    }
    if rest.starts_with("/zones") {
        return Some((TokenResource::Edge, level));
    }
    if let Some(after_acct) = rest.strip_prefix("/accounts/") {
        let Some(slash) = after_acct.find('/') else {
            // GET /accounts/{id} is account envelope inspection (allowed for any CP token).
            return if is_read_method { None } else { Some((TokenResource::Account, AccessLevel::Write)) };
        };
        let sub = &after_acct[slash + 1..];
        if sub == "tokens/verify" {
            return None;
        }
        if sub.starts_with("workers/observability/telemetry/query") {
            return Some((TokenResource::Observability, AccessLevel::Read));
        }
        if sub.starts_with("workers/observability") {
            return Some((TokenResource::Observability, level));
        }
        if sub.starts_with("workers/domains") {
            return Some((TokenResource::Edge, level));
        }
        if sub.starts_with("workers/") || sub.starts_with("workflows") {
            return Some((TokenResource::Workers, level));
        }
        if sub.starts_with("storage/kv") {
            return Some((TokenResource::Kv, level));
        }
        if sub.starts_with("d1/") {
            return Some((TokenResource::D1, level));
        }
        if sub.starts_with("r2/") || sub.starts_with("event_notifications/r2") {
            return Some((TokenResource::R2, level));
        }
        if sub.starts_with("queues") {
            return Some((TokenResource::Queues, level));
        }
        if sub.starts_with("containers") {
            return Some((TokenResource::Containers, level));
        }
        if sub.starts_with("access/") {
            return Some((TokenResource::Access, level));
        }
        if sub.starts_with("ai-gateway/") {
            return Some((TokenResource::AiGateway, level));
        }
        if sub.starts_with("logpush/")
            || sub.starts_with("selvedge/alerts/")
            || sub.starts_with("selvedge/analytics")
        {
            return Some((TokenResource::Observability, level));
        }
        if sub.starts_with("selvedge/edge-rules")
            || sub.starts_with("selvedge/cache/")
            || sub.starts_with("selvedge/workers-tls")
        {
            return Some((TokenResource::Edge, level));
        }
        return Some((TokenResource::Account, level));
    }
    Some((TokenResource::Account, level))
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

        for s in [
            TokenScope::Full,
            TokenScope::Deploy,
            TokenScope::Read,
            TokenScope::AiGateway,
            TokenScope::Custom,
        ] {
            assert_eq!(TokenScope::parse(s.as_str()), Some(s));
        }
        assert_eq!(TokenScope::Full.effective_role(), AccountRole::Owner);
        assert_eq!(TokenScope::Deploy.effective_role(), AccountRole::Developer);
        assert_eq!(TokenScope::Read.effective_role(), AccountRole::Viewer);
        assert!(!TokenScope::Read.may_write());
        assert!(!TokenScope::AiGateway.may_write());
        assert!(!TokenScope::AiGateway.may_access_control_plane());
        assert!(TokenScope::Read.may_access_control_plane());

        // Fine-grained permission matrix & path mapping
        let mut custom = TokenPermissions {
            kv: AccessLevel::Read,
            r2: AccessLevel::Write,
            ai_gateway_run: true,
            ai_gateway_ids: vec!["prod".into()],
            ..TokenPermissions::default()
        };
        custom.normalize();
        assert_eq!(custom.infer_scope(), TokenScope::Custom);
        assert!(custom.may_access_control_plane());
        assert!(!custom.requires_owner());
        assert!(custom.allows(TokenResource::Kv, AccessLevel::Read));
        assert!(!custom.allows(TokenResource::Kv, AccessLevel::Write));
        assert!(custom.allows(TokenResource::R2, AccessLevel::Write));
        assert!(!custom.allows(TokenResource::Workers, AccessLevel::Read));
        assert!(custom.allows_ai_gateway("prod"));
        assert!(!custom.allows_ai_gateway("staging"));

        assert_eq!(
            required_permission_for_path(
                "POST",
                "/client/v4/accounts/abc/workers/observability/telemetry/query"
            ),
            Some((TokenResource::Observability, AccessLevel::Read))
        );
        assert_eq!(
            required_permission_for_path("PUT", "/client/v4/accounts/abc/workers/scripts/foo"),
            Some((TokenResource::Workers, AccessLevel::Write))
        );
        assert_eq!(
            required_permission_for_path("GET", "/client/v4/accounts/abc/storage/kv/namespaces"),
            Some((TokenResource::Kv, AccessLevel::Read))
        );
        assert_eq!(
            required_permission_for_path("POST", "/client/v4/accounts/abc/r2/buckets"),
            Some((TokenResource::R2, AccessLevel::Write))
        );
        assert_eq!(required_permission_for_path("GET", "/client/v4/accounts/abc"), None);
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
