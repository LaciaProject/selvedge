//! Gateway Edge Rules & distributed Edge Cache purge persistence (RFC 0011).

use std::collections::HashMap;
use std::time::SystemTime;

use anyhow::Result;
use selvedge_core::HexId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Db;
use crate::repo::rfc3339;

/// Execution phase of an Edge Rule in the gateway pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeRulePhase {
    Waf,
    RateLimit,
    Redirect,
    Transform,
}

impl EdgeRulePhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waf => "waf",
            Self::RateLimit => "rate_limit",
            Self::Redirect => "redirect",
            Self::Transform => "transform",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "waf" => Some(Self::Waf),
            "rate_limit" => Some(Self::RateLimit),
            "redirect" => Some(Self::Redirect),
            "transform" => Some(Self::Transform),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeHeaderMatch {
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub contains: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeRuleMatch {
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub countries: Vec<String>,
    #[serde(default)]
    pub ip_cidrs: Vec<String>,
    #[serde(default)]
    pub user_agent_contains: Vec<String>,
    #[serde(default)]
    pub header_match: Option<EdgeHeaderMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EdgeRuleAction {
    Block {
        #[serde(default = "default_block_status")]
        status: u16,
        #[serde(default)]
        body: Option<String>,
    },
    Allow {},
    RateLimit {
        requests_per_minute: u32,
        #[serde(default = "default_key_by")]
        key_by: String,
    },
    Redirect {
        target_url: String,
        #[serde(default = "default_redirect_status")]
        status_code: u16,
        #[serde(default = "default_true")]
        preserve_query: bool,
    },
    Transform {
        #[serde(default)]
        set_request_headers: HashMap<String, String>,
        #[serde(default)]
        remove_request_headers: Vec<String>,
        #[serde(default)]
        set_response_headers: HashMap<String, String>,
        #[serde(default)]
        remove_response_headers: Vec<String>,
    },
}

fn default_block_status() -> u16 {
    403
}
fn default_redirect_status() -> u16 {
    302
}
fn default_key_by() -> String {
    "ip".into()
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeRule {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub phase: EdgeRulePhase,
    pub priority: i32,
    pub enabled: bool,
    pub matcher: EdgeRuleMatch,
    pub action: EdgeRuleAction,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct EdgeRuleInput {
    pub name: String,
    pub phase: EdgeRulePhase,
    pub priority: i32,
    pub enabled: bool,
    pub matcher: EdgeRuleMatch,
    pub action: EdgeRuleAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrefixPurgeEntry {
    pub epoch: i64,
    #[serde(default)]
    pub host: Option<String>,
    pub prefix: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EdgeCachePurgeState {
    pub purge_epoch: i64,
    #[serde(default)]
    pub prefix_entries: Vec<PrefixPurgeEntry>,
    #[serde(default)]
    pub last_purged_at: Option<String>,
}

/// Snapshot of Edge Rules and Cache Purge state served to gateways in `/internal/v1/routes`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GatewayEdgeTable {
    #[serde(default)]
    pub rules: HashMap<String, Vec<EdgeRule>>,
    #[serde(default)]
    pub purges: HashMap<String, EdgeCachePurgeState>,
    /// Account IDs that currently have at least one enabled `http_requests` Logpush job.
    #[serde(default)]
    pub http_logpush_accounts: Vec<String>,
}

fn row_to_rule(row: &tokio_postgres::Row) -> Result<EdgeRule> {
    let phase_s: String = row.get(3);
    let phase = EdgeRulePhase::parse(&phase_s).unwrap_or(EdgeRulePhase::Waf);
    let match_val: Value = row.get(6);
    let action_val: Value = row.get(7);
    let matcher: EdgeRuleMatch = serde_json::from_value(match_val).unwrap_or_default();
    let action: EdgeRuleAction = serde_json::from_value(action_val).unwrap_or(EdgeRuleAction::Allow {});
    let created: SystemTime = row.get(8);
    let updated: SystemTime = row.get(9);
    Ok(EdgeRule {
        id: row.get(0),
        account_id: row.get(1),
        name: row.get(2),
        phase,
        priority: row.get(4),
        enabled: row.get(5),
        matcher,
        action,
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    })
}

impl Db {
    pub async fn list_edge_rules(&self, account_id: &str) -> Result<Vec<EdgeRule>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, phase, priority, enabled, match_json, action_json, \
                        created_at, updated_at \
                 FROM edge_rules \
                 WHERE account_id = $1 \
                 ORDER BY priority ASC, created_at ASC",
                &[&account_id],
            )
            .await?;
        rows.iter().map(row_to_rule).collect()
    }

    pub async fn create_edge_rule(&self, account_id: &str, input: &EdgeRuleInput) -> Result<EdgeRule> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let match_json = serde_json::to_value(&input.matcher)?;
        let action_json = serde_json::to_value(&input.action)?;
        let row = c
            .query_one(
                "INSERT INTO edge_rules \
                     (id, account_id, name, phase, priority, enabled, match_json, action_json) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 RETURNING id, account_id, name, phase, priority, enabled, match_json, action_json, \
                           created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.phase.as_str(),
                    &input.priority,
                    &input.enabled,
                    &match_json,
                    &action_json,
                ],
            )
            .await?;
        row_to_rule(&row)
    }

    pub async fn update_edge_rule(
        &self,
        account_id: &str,
        id: &str,
        input: &EdgeRuleInput,
    ) -> Result<Option<EdgeRule>> {
        let c = self.client().await?;
        let match_json = serde_json::to_value(&input.matcher)?;
        let action_json = serde_json::to_value(&input.action)?;
        let row = c
            .query_opt(
                "UPDATE edge_rules \
                 SET name = $3, phase = $4, priority = $5, enabled = $6, \
                     match_json = $7, action_json = $8, updated_at = now() \
                 WHERE id = $1 AND account_id = $2 \
                 RETURNING id, account_id, name, phase, priority, enabled, match_json, action_json, \
                           created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.name,
                    &input.phase.as_str(),
                    &input.priority,
                    &input.enabled,
                    &match_json,
                    &action_json,
                ],
            )
            .await?;
        row.as_ref().map(row_to_rule).transpose()
    }

    pub async fn delete_edge_rule(&self, account_id: &str, id: &str) -> Result<bool> {
        let c = self.client().await?;
        let n = c
            .execute("DELETE FROM edge_rules WHERE id = $1 AND account_id = $2", &[&id, &account_id])
            .await?;
        Ok(n > 0)
    }

    /// Reads the current cache purge state for an account.
    pub async fn edge_cache_purge_state(&self, account_id: &str) -> Result<EdgeCachePurgeState> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT purge_epoch, prefix_entries, last_purged_at \
                 FROM edge_cache_purges WHERE account_id = $1",
                &[&account_id],
            )
            .await?;
        Ok(match row {
            Some(r) => {
                let prefixes: Value = r.get(1);
                let ts: SystemTime = r.get(2);
                EdgeCachePurgeState {
                    purge_epoch: r.get(0),
                    prefix_entries: serde_json::from_value(prefixes).unwrap_or_default(),
                    last_purged_at: Some(rfc3339(ts)),
                }
            }
            None => EdgeCachePurgeState::default(),
        })
    }

    /// Purges either the entire account cache (`purge_everything = true`) or specific URL prefixes.
    pub async fn record_edge_cache_purge(
        &self,
        account_id: &str,
        purge_everything: bool,
        prefixes: &[(Option<String>, String)],
    ) -> Result<EdgeCachePurgeState> {
        let mut c = self.client().await?;
        let tx = c.transaction().await?;
        let existing = tx
            .query_opt(
                "SELECT purge_epoch, prefix_entries FROM edge_cache_purges \
                 WHERE account_id = $1 FOR UPDATE",
                &[&account_id],
            )
            .await?;
        let (prev_epoch, mut entries): (i64, Vec<PrefixPurgeEntry>) = match existing {
            Some(r) => {
                let v: Value = r.get(1);
                (r.get(0), serde_json::from_value(v).unwrap_or_default())
            }
            None => (0, Vec::new()),
        };
        let next_epoch = if purge_everything {
            entries.clear();
            prev_epoch + 1
        } else {
            let max_entry_epoch = entries.iter().map(|e| e.epoch).max().unwrap_or(prev_epoch);
            for (offset, (host, prefix)) in prefixes.iter().enumerate() {
                entries.push(PrefixPurgeEntry {
                    epoch: max_entry_epoch + offset as i64 + 1,
                    host: host.clone(),
                    prefix: prefix.clone(),
                });
            }
            if entries.len() > 32 {
                let drop_n = entries.len() - 32;
                entries.drain(..drop_n);
            }
            prev_epoch
        };
        let entries_val = serde_json::to_value(&entries)?;
        let row = tx
            .query_one(
                "INSERT INTO edge_cache_purges (account_id, purge_epoch, prefix_entries, last_purged_at) \
                 VALUES ($1, $2, $3, now()) \
                 ON CONFLICT (account_id) DO UPDATE \
                 SET purge_epoch = EXCLUDED.purge_epoch, \
                     prefix_entries = EXCLUDED.prefix_entries, \
                     last_purged_at = now() \
                 RETURNING purge_epoch, prefix_entries, last_purged_at",
                &[&account_id, &next_epoch, &entries_val],
            )
            .await?;
        tx.commit().await?;
        let ts: SystemTime = row.get(2);
        Ok(EdgeCachePurgeState {
            purge_epoch: row.get(0),
            prefix_entries: entries,
            last_purged_at: Some(rfc3339(ts)),
        })
    }

    /// Loads all enabled Edge Rules, Cache Purge epochs, and Logpush HTTP-request account IDs
    /// for gateway sync (`/internal/v1/routes`).
    pub async fn gateway_edge_table(&self) -> Result<GatewayEdgeTable> {
        let c = self.client().await?;
        let rule_rows = c
            .query(
                "SELECT id, account_id, name, phase, priority, enabled, match_json, action_json, \
                        created_at, updated_at \
                 FROM edge_rules \
                 WHERE enabled = true \
                 ORDER BY priority ASC, created_at ASC",
                &[],
            )
            .await?;
        let mut rules: HashMap<String, Vec<EdgeRule>> = HashMap::new();
        for row in &rule_rows {
            let r = row_to_rule(row)?;
            rules.entry(r.account_id.clone()).or_default().push(r);
        }

        let purge_rows = c
            .query(
                "SELECT account_id, purge_epoch, prefix_entries, last_purged_at FROM edge_cache_purges",
                &[],
            )
            .await?;
        let mut purges: HashMap<String, EdgeCachePurgeState> = HashMap::new();
        for row in &purge_rows {
            let account_id: String = row.get(0);
            let v: Value = row.get(2);
            let ts: SystemTime = row.get(3);
            purges.insert(
                account_id,
                EdgeCachePurgeState {
                    purge_epoch: row.get(1),
                    prefix_entries: serde_json::from_value(v).unwrap_or_default(),
                    last_purged_at: Some(rfc3339(ts)),
                },
            );
        }

        let lp_rows = c
            .query(
                "SELECT DISTINCT account_id FROM logpush_jobs \
                 WHERE enabled = true AND dataset = 'http_requests'",
                &[],
            )
            .await?;
        let http_logpush_accounts: Vec<String> = lp_rows.into_iter().map(|r| r.get(0)).collect();

        Ok(GatewayEdgeTable { rules, purges, http_logpush_accounts })
    }
}
