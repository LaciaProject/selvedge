//! PostgreSQL connection pool and append-only migrations.

use anyhow::{Context, Result};
use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use tokio_postgres::NoTls;

/// Migrations in order. Released entries are never edited or removed.
const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/0001_initial.sql")),
    (2, include_str!("../migrations/0002_r2.sql")),
    (3, include_str!("../migrations/0003_generation_sequence.sql")),
    (4, include_str!("../migrations/0004_d1.sql")),
    (5, include_str!("../migrations/0005_cron.sql")),
    (6, include_str!("../migrations/0006_queues.sql")),
    (7, include_str!("../migrations/0007_assets.sql")),
    (8, include_str!("../migrations/0008_tails.sql")),
    (9, include_str!("../migrations/0009_workflows.sql")),
    (10, include_str!("../migrations/0010_token_ids.sql")),
    (11, include_str!("../migrations/0011_asset_gc.sql")),
    (12, include_str!("../migrations/0012_gradual_deployments.sql")),
    (13, include_str!("../migrations/0013_zones.sql")),
    (14, include_str!("../migrations/0014_r2_public.sql")),
    (15, include_str!("../migrations/0015_r2_notifications.sql")),
    (16, include_str!("../migrations/0016_queue_http_pull.sql")),
    (17, include_str!("../migrations/0017_queue_settings.sql")),
    (18, include_str!("../migrations/0018_d1_transfers.sql")),
    (19, include_str!("../migrations/0019_r2_lifecycle.sql")),
    (20, include_str!("../migrations/0020_containers.sql")),
    (21, include_str!("../migrations/0021_dashboard.sql")),
    (22, include_str!("../migrations/0022_personal_account.sql")),
    (23, include_str!("../migrations/0023_workers_tls.sql")),
    (24, include_str!("../migrations/0024_access.sql")),
    (25, include_str!("../migrations/0025_quotas.sql")),
    (26, include_str!("../migrations/0026_governance_rbac_audit.sql")),
    (27, include_str!("../migrations/0027_analytics.sql")),
    (28, include_str!("../migrations/0028_access_v2.sql")),
    (29, include_str!("../migrations/0029_phase1_r2_cors_access_logs.sql")),
    (30, include_str!("../migrations/0030_phase2_edge_cache_observability.sql")),
    (31, include_str!("../migrations/0031_runtime_exports_rs256.sql")),
    (32, include_str!("../migrations/0032_workers_observability.sql")),
    (33, include_str!("../migrations/0033_ai_gateway.sql")),
    (34, include_str!("../migrations/0034_ai_provider_protocol.sql")),
    (35, include_str!("../migrations/0035_token_permissions.sql")),
    (36, include_str!("../migrations/0036_ai_gateway_policies.sql")),
    (37, include_str!("../migrations/0037_access_sessions_and_managed_apps.sql")),
];

/// An arbitrary constant identifying Selvedge's migration lock.
const MIGRATION_LOCK: i64 = 0x5e1_7ed9e;

#[derive(Clone)]
pub struct Db {
    pool: Pool,
    /// For dedicated connections (`LISTEN`), which a pool cannot lend.
    pub(crate) config: tokio_postgres::Config,
}

impl Db {
    pub async fn connect(url: &str, max_connections: usize) -> Result<Self> {
        let config: tokio_postgres::Config = url.parse().context("parsing database URL")?;
        let manager = Manager::from_config(
            config.clone(),
            NoTls,
            ManagerConfig { recycling_method: RecyclingMethod::Fast },
        );
        let pool = Pool::builder(manager).max_size(max_connections).build()?;
        // Fail fast on a bad URL or an unreachable server.
        drop(pool.get().await.context("connecting to PostgreSQL")?);
        Ok(Self { pool, config })
    }

    pub async fn client(&self) -> Result<deadpool_postgres::Object> {
        Ok(self.pool.get().await?)
    }

    /// Applies pending migrations. Safe to call from several replicas at once:
    /// an advisory lock serializes them.
    pub async fn migrate(&self) -> Result<()> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        tx.execute("SELECT pg_advisory_xact_lock($1)", &[&MIGRATION_LOCK]).await?;
        tx.batch_execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version integer PRIMARY KEY,
                applied_at timestamptz NOT NULL DEFAULT now()
            )",
        )
        .await?;
        let applied: Option<i32> =
            tx.query_one("SELECT max(version) FROM schema_migrations", &[]).await?.get(0);
        let applied = applied.unwrap_or(0);
        let newest = MIGRATIONS.last().map(|(v, _)| *v).unwrap_or(0);
        anyhow::ensure!(
            applied <= newest,
            "database schema version {applied} is newer than this binary supports ({newest}); \
             downgrades are not supported"
        );
        for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > applied) {
            tracing::info!(version, "applying migration");
            tx.batch_execute(sql).await.with_context(|| format!("migration {version}"))?;
            tx.execute("INSERT INTO schema_migrations (version) VALUES ($1)", &[version]).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
