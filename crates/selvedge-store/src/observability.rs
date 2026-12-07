//! Logpush jobs, Alert Webhooks, Alert Rules and Delivery History persistence (RFC 0011).

use std::time::SystemTime;

use anyhow::Result;
use selvedge_core::HexId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::repo::rfc3339;
use crate::{Db, SecretBox};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogpushJob {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub dataset: String,
    pub destination_type: String,
    pub destination_conf: Value,
    pub has_secret: bool,
    pub sample_rate: f64,
    pub enabled: bool,
    pub total_pushed: i64,
    pub last_pushed_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct LogpushJobWithSecret {
    pub job: LogpushJob,
    pub secret: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LogpushJobInput {
    pub name: String,
    pub dataset: String,
    pub destination_type: String,
    pub destination_conf: Value,
    pub secret: Option<String>,
    pub sample_rate: f64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertWebhook {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub url: String,
    pub has_secret: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct AlertWebhookWithSecret {
    pub webhook: AlertWebhook,
    pub secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRule {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub metric: String,
    pub threshold: f64,
    pub window_minutes: i32,
    pub cooldown_minutes: i32,
    pub script_name: Option<String>,
    pub webhook_id: String,
    pub enabled: bool,
    pub last_triggered_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct AlertRuleInput {
    pub name: String,
    pub metric: String,
    pub threshold: f64,
    pub window_minutes: i32,
    pub cooldown_minutes: i32,
    pub script_name: Option<String>,
    pub webhook_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertDelivery {
    pub id: String,
    pub account_id: String,
    pub rule_id: Option<String>,
    pub rule_name: String,
    pub webhook_id: Option<String>,
    pub webhook_name: String,
    pub metric: String,
    pub observed_value: f64,
    pub threshold: f64,
    pub status_code: Option<i32>,
    pub ok: bool,
    pub error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct AlertDeliveryInput {
    pub account_id: String,
    pub rule_id: Option<String>,
    pub rule_name: String,
    pub webhook_id: Option<String>,
    pub webhook_name: String,
    pub metric: String,
    pub observed_value: f64,
    pub threshold: f64,
    pub status_code: Option<i32>,
    pub ok: bool,
    pub error: Option<String>,
}

fn row_to_logpush(row: &tokio_postgres::Row) -> LogpushJob {
    let ct: Option<Vec<u8>> = row.get(6);
    let last_pushed: Option<SystemTime> = row.get(10);
    let created: SystemTime = row.get(12);
    let updated: SystemTime = row.get(13);
    LogpushJob {
        id: row.get(0),
        account_id: row.get(1),
        name: row.get(2),
        dataset: row.get(3),
        destination_type: row.get(4),
        destination_conf: row.get(5),
        has_secret: ct.is_some(),
        sample_rate: row.get(7),
        enabled: row.get(8),
        total_pushed: row.get(9),
        last_pushed_at: last_pushed.map(rfc3339),
        last_error: row.get(11),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    }
}

fn row_to_webhook(row: &tokio_postgres::Row) -> AlertWebhook {
    let ct: Option<Vec<u8>> = row.get(4);
    let created: SystemTime = row.get(5);
    let updated: SystemTime = row.get(6);
    AlertWebhook {
        id: row.get(0),
        account_id: row.get(1),
        name: row.get(2),
        url: row.get(3),
        has_secret: ct.is_some(),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    }
}

fn row_to_alert_rule(row: &tokio_postgres::Row) -> AlertRule {
    let last: Option<SystemTime> = row.get(10);
    let created: SystemTime = row.get(11);
    let updated: SystemTime = row.get(12);
    AlertRule {
        id: row.get(0),
        account_id: row.get(1),
        name: row.get(2),
        metric: row.get(3),
        threshold: row.get(4),
        window_minutes: row.get(5),
        cooldown_minutes: row.get(6),
        script_name: row.get(7),
        webhook_id: row.get(8),
        enabled: row.get(9),
        last_triggered_at: last.map(rfc3339),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    }
}

impl Db {
    // ---- Logpush ----

    pub async fn list_logpush_jobs(&self, account_id: &str) -> Result<Vec<LogpushJob>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, dataset, destination_type, destination_conf, \
                        secret_ciphertext, sample_rate, enabled, total_pushed, last_pushed_at, \
                        last_error, created_at, updated_at \
                 FROM logpush_jobs WHERE account_id = $1 ORDER BY created_at DESC",
                &[&account_id],
            )
            .await?;
        Ok(rows.iter().map(row_to_logpush).collect())
    }

    pub async fn get_logpush_job_with_secret(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        id: &str,
    ) -> Result<Option<LogpushJobWithSecret>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT id, account_id, name, dataset, destination_type, destination_conf, \
                        secret_ciphertext, sample_rate, enabled, total_pushed, last_pushed_at, \
                        last_error, created_at, updated_at \
                 FROM logpush_jobs WHERE account_id = $1 AND id = $2",
                &[&account_id, &id],
            )
            .await?;
        let Some(row) = row else { return Ok(None) };
        let job = row_to_logpush(&row);
        let ct: Option<Vec<u8>> = row.get(6);
        let aad = format!("logpush:{account_id}:{}", job.id);
        let secret = match ct {
            Some(ct) => {
                let plain = secrets.open(&ct, &aad)?;
                Some(String::from_utf8_lossy(&plain).into_owned())
            }
            None => None,
        };
        Ok(Some(LogpushJobWithSecret { job, secret }))
    }

    pub async fn list_enabled_logpush_jobs_for_account(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        dataset: &str,
    ) -> Result<Vec<LogpushJobWithSecret>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, dataset, destination_type, destination_conf, \
                        secret_ciphertext, sample_rate, enabled, total_pushed, last_pushed_at, \
                        last_error, created_at, updated_at \
                 FROM logpush_jobs \
                 WHERE account_id = $1 AND dataset = $2 AND enabled = true",
                &[&account_id, &dataset],
            )
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let job = row_to_logpush(row);
            let ct: Option<Vec<u8>> = row.get(6);
            let aad = format!("logpush:{account_id}:{}", job.id);
            let secret = match ct {
                Some(ct) => {
                    let plain = secrets.open(&ct, &aad)?;
                    Some(String::from_utf8_lossy(&plain).into_owned())
                }
                None => None,
            };
            out.push(LogpushJobWithSecret { job, secret });
        }
        Ok(out)
    }

    pub async fn create_logpush_job(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        input: &LogpushJobInput,
    ) -> Result<LogpushJob> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let aad = format!("logpush:{account_id}:{id}");
        let ct = match input.secret.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => Some(secrets.seal(s.as_bytes(), &aad)?),
            None => None,
        };
        let row = c
            .query_one(
                "INSERT INTO logpush_jobs \
                     (id, account_id, name, dataset, destination_type, destination_conf, \
                      secret_ciphertext, sample_rate, enabled) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
                 RETURNING id, account_id, name, dataset, destination_type, destination_conf, \
                           secret_ciphertext, sample_rate, enabled, total_pushed, last_pushed_at, \
                           last_error, created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.dataset,
                    &input.destination_type,
                    &input.destination_conf,
                    &ct,
                    &input.sample_rate,
                    &input.enabled,
                ],
            )
            .await?;
        Ok(row_to_logpush(&row))
    }

    pub async fn update_logpush_job(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        id: &str,
        input: &LogpushJobInput,
    ) -> Result<Option<LogpushJob>> {
        let c = self.client().await?;
        let row = if let Some(s) = input.secret.as_deref() {
            let aad = format!("logpush:{account_id}:{id}");
            let ct = if s.is_empty() { None } else { Some(secrets.seal(s.as_bytes(), &aad)?) };
            c.query_opt(
                "UPDATE logpush_jobs \
                 SET name = $3, dataset = $4, destination_type = $5, destination_conf = $6, \
                     secret_ciphertext = $7, sample_rate = $8, enabled = $9, \
                     updated_at = now() \
                 WHERE id = $1 AND account_id = $2 \
                 RETURNING id, account_id, name, dataset, destination_type, destination_conf, \
                           secret_ciphertext, sample_rate, enabled, total_pushed, last_pushed_at, \
                           last_error, created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.dataset,
                    &input.destination_type,
                    &input.destination_conf,
                    &ct,
                    &input.sample_rate,
                    &input.enabled,
                ],
            )
            .await?
        } else {
            c.query_opt(
                "UPDATE logpush_jobs \
                 SET name = $3, dataset = $4, destination_type = $5, destination_conf = $6, \
                     sample_rate = $7, enabled = $8, updated_at = now() \
                 WHERE id = $1 AND account_id = $2 \
                 RETURNING id, account_id, name, dataset, destination_type, destination_conf, \
                           secret_ciphertext, sample_rate, enabled, total_pushed, last_pushed_at, \
                           last_error, created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.dataset,
                    &input.destination_type,
                    &input.destination_conf,
                    &input.sample_rate,
                    &input.enabled,
                ],
            )
            .await?
        };
        Ok(row.as_ref().map(row_to_logpush))
    }

    pub async fn delete_logpush_job(&self, account_id: &str, id: &str) -> Result<bool> {
        let c = self.client().await?;
        let n = c
            .execute("DELETE FROM logpush_jobs WHERE id = $1 AND account_id = $2", &[&id, &account_id])
            .await?;
        Ok(n > 0)
    }

    pub async fn record_logpush_delivery(
        &self,
        job_id: &str,
        pushed_count: i64,
        error: Option<&str>,
    ) -> Result<()> {
        let c = self.client().await?;
        if let Some(err) = error {
            c.execute(
                "UPDATE logpush_jobs SET last_error = $2, updated_at = now() WHERE id = $1",
                &[&job_id, &err],
            )
            .await?;
        } else {
            c.execute(
                "UPDATE logpush_jobs \
                 SET total_pushed = total_pushed + $2, last_pushed_at = now(), \
                     last_error = NULL, updated_at = now() \
                 WHERE id = $1",
                &[&job_id, &pushed_count],
            )
            .await?;
        }
        Ok(())
    }

    // ---- Alert Webhooks ----

    pub async fn list_alert_webhooks(&self, account_id: &str) -> Result<Vec<AlertWebhook>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, url, secret_ciphertext, created_at, updated_at \
                 FROM alert_webhooks WHERE account_id = $1 ORDER BY created_at DESC",
                &[&account_id],
            )
            .await?;
        Ok(rows.iter().map(row_to_webhook).collect())
    }

    pub async fn get_alert_webhook_with_secret(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        id: &str,
    ) -> Result<Option<AlertWebhookWithSecret>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT id, account_id, name, url, secret_ciphertext, created_at, updated_at \
                 FROM alert_webhooks WHERE account_id = $1 AND id = $2",
                &[&account_id, &id],
            )
            .await?;
        let Some(row) = row else { return Ok(None) };
        let webhook = row_to_webhook(&row);
        let ct: Option<Vec<u8>> = row.get(4);
        let aad = format!("webhook:{account_id}:{}", webhook.id);
        let secret = match ct {
            Some(ct) => {
                let plain = secrets.open(&ct, &aad)?;
                Some(String::from_utf8_lossy(&plain).into_owned())
            }
            None => None,
        };
        Ok(Some(AlertWebhookWithSecret { webhook, secret }))
    }

    pub async fn create_alert_webhook(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        name: &str,
        url: &str,
        secret: Option<&str>,
    ) -> Result<AlertWebhook> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let aad = format!("webhook:{account_id}:{id}");
        let ct = match secret.filter(|s| !s.is_empty()) {
            Some(s) => Some(secrets.seal(s.as_bytes(), &aad)?),
            None => None,
        };
        let row = c
            .query_one(
                "INSERT INTO alert_webhooks (id, account_id, name, url, secret_ciphertext) \
                 VALUES ($1, $2, $3, $4, $5) \
                 RETURNING id, account_id, name, url, secret_ciphertext, created_at, updated_at",
                &[&id, &account_id, &name, &url, &ct],
            )
            .await?;
        Ok(row_to_webhook(&row))
    }

    pub async fn delete_alert_webhook(&self, account_id: &str, id: &str) -> Result<bool> {
        let c = self.client().await?;
        let n = c
            .execute("DELETE FROM alert_webhooks WHERE id = $1 AND account_id = $2", &[&id, &account_id])
            .await?;
        Ok(n > 0)
    }

    // ---- Alert Rules ----

    pub async fn list_alert_rules(&self, account_id: &str) -> Result<Vec<AlertRule>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, metric, threshold, window_minutes, cooldown_minutes, \
                        script_name, webhook_id, enabled, last_triggered_at, created_at, updated_at \
                 FROM alert_rules WHERE account_id = $1 ORDER BY created_at DESC",
                &[&account_id],
            )
            .await?;
        Ok(rows.iter().map(row_to_alert_rule).collect())
    }

    pub async fn list_due_alert_rules(&self) -> Result<Vec<AlertRule>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, metric, threshold, window_minutes, cooldown_minutes, \
                        script_name, webhook_id, enabled, last_triggered_at, created_at, updated_at \
                 FROM alert_rules \
                 WHERE enabled = true \
                   AND (last_triggered_at IS NULL \
                        OR last_triggered_at <= now() - (cooldown_minutes || ' minutes')::interval)",
                &[],
            )
            .await?;
        Ok(rows.iter().map(row_to_alert_rule).collect())
    }

    pub async fn create_alert_rule(&self, account_id: &str, input: &AlertRuleInput) -> Result<AlertRule> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let row = c
            .query_one(
                "INSERT INTO alert_rules \
                     (id, account_id, name, metric, threshold, window_minutes, cooldown_minutes, \
                      script_name, webhook_id, enabled) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
                 RETURNING id, account_id, name, metric, threshold, window_minutes, cooldown_minutes, \
                           script_name, webhook_id, enabled, last_triggered_at, created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.metric,
                    &input.threshold,
                    &input.window_minutes,
                    &input.cooldown_minutes,
                    &input.script_name,
                    &input.webhook_id,
                    &input.enabled,
                ],
            )
            .await?;
        Ok(row_to_alert_rule(&row))
    }

    pub async fn update_alert_rule(
        &self,
        account_id: &str,
        id: &str,
        input: &AlertRuleInput,
    ) -> Result<Option<AlertRule>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "UPDATE alert_rules \
                 SET name = $3, metric = $4, threshold = $5, window_minutes = $6, \
                     cooldown_minutes = $7, script_name = $8, webhook_id = $9, enabled = $10, \
                     updated_at = now() \
                 WHERE id = $1 AND account_id = $2 \
                 RETURNING id, account_id, name, metric, threshold, window_minutes, cooldown_minutes, \
                           script_name, webhook_id, enabled, last_triggered_at, created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.metric,
                    &input.threshold,
                    &input.window_minutes,
                    &input.cooldown_minutes,
                    &input.script_name,
                    &input.webhook_id,
                    &input.enabled,
                ],
            )
            .await?;
        Ok(row.as_ref().map(row_to_alert_rule))
    }

    pub async fn delete_alert_rule(&self, account_id: &str, id: &str) -> Result<bool> {
        let c = self.client().await?;
        let n = c
            .execute("DELETE FROM alert_rules WHERE id = $1 AND account_id = $2", &[&id, &account_id])
            .await?;
        Ok(n > 0)
    }

    pub async fn mark_alert_rule_triggered(&self, id: &str) -> Result<()> {
        let c = self.client().await?;
        c.execute("UPDATE alert_rules SET last_triggered_at = now() WHERE id = $1", &[&id]).await?;
        Ok(())
    }

    // ---- Alert Deliveries ----

    pub async fn record_alert_delivery(&self, d: &AlertDeliveryInput) -> Result<AlertDelivery> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let row = c
            .query_one(
                "INSERT INTO alert_deliveries \
                     (id, account_id, rule_id, rule_name, webhook_id, webhook_name, \
                      metric, observed_value, threshold, status_code, ok, error) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
                 RETURNING id, account_id, rule_id, rule_name, webhook_id, webhook_name, \
                           metric, observed_value, threshold, status_code, ok, error, created_at",
                &[
                    &id,
                    &d.account_id,
                    &d.rule_id,
                    &d.rule_name,
                    &d.webhook_id,
                    &d.webhook_name,
                    &d.metric,
                    &d.observed_value,
                    &d.threshold,
                    &d.status_code,
                    &d.ok,
                    &d.error,
                ],
            )
            .await?;
        let _ = c
            .execute("DELETE FROM alert_deliveries WHERE created_at < now() - interval '30 days'", &[])
            .await;
        let ts: SystemTime = row.get(12);
        Ok(AlertDelivery {
            id: row.get(0),
            account_id: row.get(1),
            rule_id: row.get(2),
            rule_name: row.get(3),
            webhook_id: row.get(4),
            webhook_name: row.get(5),
            metric: row.get(6),
            observed_value: row.get(7),
            threshold: row.get(8),
            status_code: row.get(9),
            ok: row.get(10),
            error: row.get(11),
            created_at: rfc3339(ts),
        })
    }

    pub async fn list_alert_deliveries(&self, account_id: &str, limit: i64) -> Result<Vec<AlertDelivery>> {
        let c = self.client().await?;
        let limit = limit.clamp(1, 200);
        let rows = c
            .query(
                "SELECT id, account_id, rule_id, rule_name, webhook_id, webhook_name, \
                        metric, observed_value, threshold, status_code, ok, error, created_at \
                 FROM alert_deliveries \
                 WHERE account_id = $1 \
                 ORDER BY created_at DESC \
                 LIMIT $2",
                &[&account_id, &limit],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let ts: SystemTime = row.get(12);
                AlertDelivery {
                    id: row.get(0),
                    account_id: row.get(1),
                    rule_id: row.get(2),
                    rule_name: row.get(3),
                    webhook_id: row.get(4),
                    webhook_name: row.get(5),
                    metric: row.get(6),
                    observed_value: row.get(7),
                    threshold: row.get(8),
                    status_code: row.get(9),
                    ok: row.get(10),
                    error: row.get(11),
                    created_at: rfc3339(ts),
                }
            })
            .collect())
    }
}
