//! Tenant quotas, usage accounting, gateway rate limits and account suspension
//! (RFC 0006).

use std::collections::BTreeMap;
use std::time::SystemTime;

use anyhow::Result;
use selvedge_core::AccountId;
use serde::{Deserialize, Serialize};

use crate::Db;
use crate::repo::rfc3339;

/// Platform-wide default quotas (`0` means unlimited).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultQuotas {
    pub max_scripts: u32,
    pub max_kv_namespaces: u32,
    pub max_d1_databases: u32,
    pub max_r2_buckets: u32,
    pub max_queues: u32,
    pub max_access_apps: u32,
    pub requests_per_minute: u32,
    #[serde(default)]
    pub max_log_events_per_day: u32,
}

/// Per-account explicit overrides (`None` = inherit platform default, `Some(0)` = unlimited).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaOverrides {
    pub max_scripts: Option<i32>,
    pub max_kv_namespaces: Option<i32>,
    pub max_d1_databases: Option<i32>,
    pub max_r2_buckets: Option<i32>,
    pub max_queues: Option<i32>,
    pub max_access_apps: Option<i32>,
    pub requests_per_minute: Option<i32>,
    #[serde(default)]
    pub max_log_events_per_day: Option<i32>,
}

/// Resolved effective limits (`None` = unlimited).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveQuotas {
    pub max_scripts: Option<u32>,
    pub max_kv_namespaces: Option<u32>,
    pub max_d1_databases: Option<u32>,
    pub max_r2_buckets: Option<u32>,
    pub max_queues: Option<u32>,
    pub max_access_apps: Option<u32>,
    pub requests_per_minute: Option<u32>,
    #[serde(default)]
    pub max_log_events_per_day: Option<u32>,
}

fn resolve_one(override_val: Option<i32>, default_val: u32) -> Option<u32> {
    match override_val {
        Some(v) if v <= 0 => None,
        Some(v) => Some(v as u32),
        None if default_val == 0 => None,
        None => Some(default_val),
    }
}

impl EffectiveQuotas {
    pub fn resolve(overrides: &QuotaOverrides, defaults: &DefaultQuotas) -> Self {
        Self {
            max_scripts: resolve_one(overrides.max_scripts, defaults.max_scripts),
            max_kv_namespaces: resolve_one(overrides.max_kv_namespaces, defaults.max_kv_namespaces),
            max_d1_databases: resolve_one(overrides.max_d1_databases, defaults.max_d1_databases),
            max_r2_buckets: resolve_one(overrides.max_r2_buckets, defaults.max_r2_buckets),
            max_queues: resolve_one(overrides.max_queues, defaults.max_queues),
            max_access_apps: resolve_one(overrides.max_access_apps, defaults.max_access_apps),
            requests_per_minute: resolve_one(overrides.requests_per_minute, defaults.requests_per_minute),
            max_log_events_per_day: resolve_one(
                overrides.max_log_events_per_day,
                defaults.max_log_events_per_day,
            ),
        }
    }
}

/// Live resource counts for one account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountUsage {
    pub scripts: u32,
    pub kv_namespaces: u32,
    pub d1_databases: u32,
    pub r2_buckets: u32,
    pub queues: u32,
    pub access_apps: u32,
    pub workflows: u32,
    pub containers: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSuspension {
    pub suspended: bool,
    pub reason: Option<String>,
    pub suspended_at: Option<String>,
}

/// Compact governance state synced from API to Gateways inside `/internal/v1/routes`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GatewayGovernance {
    #[serde(default)]
    pub suspended: BTreeMap<String, Option<String>>,
    #[serde(default)]
    pub rate_limits: BTreeMap<String, u32>,
}

impl Db {
    pub async fn account_usage(&self, account: &AccountId) -> Result<AccountUsage> {
        let client = self.client().await?;
        let row = client
            .query_one(
                "SELECT
                    (SELECT COUNT(*) FROM scripts WHERE account_id = $1),
                    (SELECT COUNT(*) FROM kv_namespaces WHERE account_id = $1),
                    (SELECT COUNT(*) FROM d1_databases WHERE account_id = $1),
                    (SELECT COUNT(*) FROM r2_buckets WHERE account_id = $1),
                    (SELECT COUNT(*) FROM queues WHERE account_id = $1),
                    (SELECT COUNT(*) FROM access_apps WHERE account_id = $1),
                    (SELECT COUNT(*) FROM workflows WHERE account_id = $1),
                    (SELECT COUNT(*) FROM container_applications WHERE account_id = $1)",
                &[&account.as_str()],
            )
            .await?;
        Ok(AccountUsage {
            scripts: row.get::<_, i64>(0) as u32,
            kv_namespaces: row.get::<_, i64>(1) as u32,
            d1_databases: row.get::<_, i64>(2) as u32,
            r2_buckets: row.get::<_, i64>(3) as u32,
            queues: row.get::<_, i64>(4) as u32,
            access_apps: row.get::<_, i64>(5) as u32,
            workflows: row.get::<_, i64>(6) as u32,
            containers: row.get::<_, i64>(7) as u32,
        })
    }

    pub async fn script_exists(&self, account: &AccountId, name: &str) -> Result<bool> {
        let row = self
            .client()
            .await?
            .query_opt(
                "SELECT 1 FROM scripts WHERE account_id = $1 AND name = $2",
                &[&account.as_str(), &name],
            )
            .await?;
        Ok(row.is_some())
    }

    pub async fn account_quota_overrides(&self, account: &AccountId) -> Result<QuotaOverrides> {
        let row = self
            .client()
            .await?
            .query_opt(
                "SELECT max_scripts, max_kv_namespaces, max_d1_databases, max_r2_buckets,
                        max_queues, max_access_apps, requests_per_minute, max_log_events_per_day
                 FROM account_quotas WHERE account_id = $1",
                &[&account.as_str()],
            )
            .await?;
        Ok(match row {
            None => QuotaOverrides::default(),
            Some(r) => QuotaOverrides {
                max_scripts: r.get(0),
                max_kv_namespaces: r.get(1),
                max_d1_databases: r.get(2),
                max_r2_buckets: r.get(3),
                max_queues: r.get(4),
                max_access_apps: r.get(5),
                requests_per_minute: r.get(6),
                max_log_events_per_day: r.get(7),
            },
        })
    }

    pub async fn set_account_quotas(
        &self,
        account: &AccountId,
        q: &QuotaOverrides,
    ) -> Result<QuotaOverrides> {
        let client = self.client().await?;
        client
            .execute(
                "INSERT INTO account_quotas (
                    account_id, max_scripts, max_kv_namespaces, max_d1_databases,
                    max_r2_buckets, max_queues, max_access_apps, requests_per_minute,
                    max_log_events_per_day, updated_at
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now())
                 ON CONFLICT (account_id) DO UPDATE SET
                    max_scripts = EXCLUDED.max_scripts,
                    max_kv_namespaces = EXCLUDED.max_kv_namespaces,
                    max_d1_databases = EXCLUDED.max_d1_databases,
                    max_r2_buckets = EXCLUDED.max_r2_buckets,
                    max_queues = EXCLUDED.max_queues,
                    max_access_apps = EXCLUDED.max_access_apps,
                    requests_per_minute = EXCLUDED.requests_per_minute,
                    max_log_events_per_day = EXCLUDED.max_log_events_per_day,
                    updated_at = now()",
                &[
                    &account.as_str(),
                    &q.max_scripts,
                    &q.max_kv_namespaces,
                    &q.max_d1_databases,
                    &q.max_r2_buckets,
                    &q.max_queues,
                    &q.max_access_apps,
                    &q.requests_per_minute,
                    &q.max_log_events_per_day,
                ],
            )
            .await?;
        Ok(q.clone())
    }

    pub async fn set_account_suspended(
        &self,
        account: &AccountId,
        suspended: bool,
        reason: Option<&str>,
    ) -> Result<Option<AccountSuspension>> {
        let client = self.client().await?;
        let row = if suspended {
            client
                .query_opt(
                    "UPDATE accounts
                     SET suspended = TRUE, suspended_reason = $2, suspended_at = now()
                     WHERE id = $1
                     RETURNING suspended, suspended_reason, suspended_at",
                    &[&account.as_str(), &reason],
                )
                .await?
        } else {
            client
                .query_opt(
                    "UPDATE accounts
                     SET suspended = FALSE, suspended_reason = NULL, suspended_at = NULL
                     WHERE id = $1
                     RETURNING suspended, suspended_reason, suspended_at",
                    &[&account.as_str()],
                )
                .await?
        };
        Ok(row.map(|r| AccountSuspension {
            suspended: r.get(0),
            reason: r.get(1),
            suspended_at: r.get::<_, Option<SystemTime>>(2).map(rfc3339),
        }))
    }

    pub async fn gateway_governance(&self, defaults: &DefaultQuotas) -> Result<GatewayGovernance> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT a.id, a.suspended, a.suspended_reason, q.requests_per_minute
                 FROM accounts a
                 LEFT JOIN account_quotas q ON q.account_id = a.id
                 ORDER BY a.id ASC",
                &[],
            )
            .await?;
        let mut gov = GatewayGovernance::default();
        for r in rows {
            let id: String = r.get(0);
            let suspended: bool = r.get(1);
            let reason: Option<String> = r.get(2);
            let rpm_override: Option<i32> = r.get(3);
            if suspended {
                gov.suspended.insert(id.clone(), reason);
            }
            if let Some(rpm) = resolve_one(rpm_override, defaults.requests_per_minute) {
                gov.rate_limits.insert(id, rpm);
            }
        }
        Ok(gov)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_resolution_overrides_and_unlimited() {
        let defaults = DefaultQuotas {
            max_scripts: 10,
            max_kv_namespaces: 5,
            max_d1_databases: 0,
            max_r2_buckets: 3,
            max_queues: 2,
            max_access_apps: 5,
            requests_per_minute: 600,
            max_log_events_per_day: 100_000,
        };
        let overrides = QuotaOverrides {
            max_scripts: Some(25),
            max_kv_namespaces: Some(0), // explicit unlimited overrides default 5
            max_d1_databases: Some(4),
            max_r2_buckets: None, // inherits default 3
            max_queues: None,
            max_access_apps: None,
            requests_per_minute: Some(120),
            max_log_events_per_day: None,
        };
        let eff = EffectiveQuotas::resolve(&overrides, &defaults);
        assert_eq!(eff.max_scripts, Some(25));
        assert_eq!(eff.max_kv_namespaces, None);
        assert_eq!(eff.max_d1_databases, Some(4));
        assert_eq!(eff.max_r2_buckets, Some(3));
        assert_eq!(eff.max_queues, Some(2));
        assert_eq!(eff.max_access_apps, Some(5));
        assert_eq!(eff.requests_per_minute, Some(120));
        assert_eq!(eff.max_log_events_per_day, Some(100_000));
    }
}
