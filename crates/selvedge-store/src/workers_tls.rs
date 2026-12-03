//! Per-account `workers.dev` HTTPS readiness cache and reconciliation queries (RFC 0004).

use std::future::Future;

use anyhow::Result;
use selvedge_core::AccountId;

use crate::Db;
use crate::repo::rfc3339;

/// Advisory lock key so only one `api` replica reconciles Kubernetes Ingresses at a time.
const WORKERS_INGRESS_LOCK: i64 = 0x5e1_7e715;

/// An account that needs a `*.<subdomain>.<workersDevZone>` Ingress because it
/// has at least one deployed Worker with `workers.dev` enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveWorkersSubdomain {
    pub account_id: AccountId,
    pub subdomain: String,
}

/// Cached TLS status for an account's `workers.dev` wildcard Ingress.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorkersTlsRecord {
    pub host: String,
    pub status: String,
    pub message: Option<String>,
    pub updated_on: String,
}

impl Db {
    /// Accounts with a configured subdomain and at least one `workers.dev`-enabled script.
    pub async fn active_workers_subdomains(&self) -> Result<Vec<ActiveWorkersSubdomain>> {
        let rows = self
            .client()
            .await?
            .query(
                "SELECT DISTINCT a.id, a.subdomain
                 FROM accounts a
                 JOIN scripts s ON s.account_id = a.id
                 WHERE a.subdomain IS NOT NULL AND a.subdomain <> '' AND s.workers_dev = TRUE
                 ORDER BY a.id",
                &[],
            )
            .await?;
        rows.iter()
            .map(|r| {
                Ok(ActiveWorkersSubdomain { account_id: r.get::<_, String>(0).parse()?, subdomain: r.get(1) })
            })
            .collect()
    }

    pub async fn workers_tls(&self, account: &AccountId) -> Result<Option<WorkersTlsRecord>> {
        let row = self
            .client()
            .await?
            .query_opt(
                "SELECT host, status, message, updated_at FROM account_workers_tls WHERE account_id = $1",
                &[&account.as_str()],
            )
            .await?;
        Ok(row.map(|r| WorkersTlsRecord {
            host: r.get(0),
            status: r.get(1),
            message: r.get(2),
            updated_on: rfc3339(r.get(3)),
        }))
    }

    pub async fn upsert_workers_tls(
        &self,
        account: &AccountId,
        host: &str,
        status: &str,
        message: Option<&str>,
    ) -> Result<()> {
        self.client()
            .await?
            .execute(
                "INSERT INTO account_workers_tls (account_id, host, status, message, updated_at)
                 VALUES ($1, $2, $3, $4, now())
                 ON CONFLICT (account_id) DO UPDATE
                   SET host = EXCLUDED.host,
                       status = EXCLUDED.status,
                       message = EXCLUDED.message,
                       updated_at = now()",
                &[&account.as_str(), &host, &status, &message],
            )
            .await?;
        Ok(())
    }

    /// Removes cached TLS status for accounts no longer needing a managed Ingress.
    pub async fn prune_workers_tls(&self, active_accounts: &[String]) -> Result<u64> {
        let client = self.client().await?;
        let n = if active_accounts.is_empty() {
            client.execute("DELETE FROM account_workers_tls", &[]).await?
        } else {
            client
                .execute(
                    "DELETE FROM account_workers_tls WHERE NOT (account_id = ANY($1))",
                    &[&active_accounts],
                )
                .await?
        };
        Ok(n)
    }

    /// Runs `f` while holding a cluster-wide PostgreSQL advisory lock for
    /// workers Ingress reconciliation. Returns `Ok(None)` when another replica
    /// already holds the lock.
    pub async fn with_workers_ingress_lock<T, F, Fut>(&self, f: F) -> Result<Option<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let client = self.client().await?;
        let acquired: bool =
            client.query_one("SELECT pg_try_advisory_lock($1)", &[&WORKERS_INGRESS_LOCK]).await?.get(0);
        if !acquired {
            return Ok(None);
        }
        let res = f().await;
        if let Err(e) = client.query_one("SELECT pg_advisory_unlock($1)", &[&WORKERS_INGRESS_LOCK]).await {
            tracing::warn!(error = %e, "failed to release workers ingress advisory lock");
        }
        res.map(Some)
    }
}
