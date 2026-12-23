//! Workers Observability persistence (RFC 0013):
//! - Daily range-partitioned `worker_invocation_logs` and `worker_trace_spans`
//!   with `UNNEST` batch inserts, UUIDv7 partition pruning, and O(1) `DROP TABLE` retention.
//! - Automatic exception clustering (`worker_issues`) with regression detection.
//! - OpenTelemetry (OTLP) Destinations (`observability_destinations`, AES-256-GCM headers).
//! - Saved Query Builder queries (`observability_saved_queries`).

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use selvedge_core::{HexId, new_uuid_v7, uuid_v7_timestamp_ms};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_postgres::types::ToSql;

use crate::repo::rfc3339;
use crate::{Db, SecretBox};

fn system_time_from_ms(ms: i64) -> SystemTime {
    if ms <= 0 { UNIX_EPOCH } else { UNIX_EPOCH + Duration::from_millis(ms as u64) }
}

fn system_time_to_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Clamps an event timestamp to `[now - 1 day, now + 1 hour]` so clock-skewed
/// events always land in pre-created daily partitions instead of `default`.
fn clamp_occurred_at(ms: i64) -> SystemTime {
    let now_ms = system_time_to_ms(SystemTime::now());
    let min_ms = now_ms.saturating_sub(24 * 3600 * 1000);
    let max_ms = now_ms.saturating_add(3600 * 1000);
    system_time_from_ms(ms.clamp(min_ms, max_ms))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerInvocationLogInput {
    pub id: String,
    pub account_id: String,
    pub script_name: String,
    pub version_id: Option<String>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
    pub event_type: String,
    pub outcome: String,
    pub method: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
    pub status: Option<i16>,
    pub duration_ms: i32,
    pub cold_start: bool,
    pub has_exception: bool,
    pub max_log_level: Option<String>,
    pub request_meta: Value,
    pub logs_json: Value,
    pub exceptions_json: Value,
    pub truncated: bool,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerInvocationLog {
    pub id: String,
    pub account_id: String,
    pub script_name: String,
    pub version_id: Option<String>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
    pub event_type: String,
    pub outcome: String,
    pub method: Option<String>,
    pub host: Option<String>,
    pub path: Option<String>,
    pub status: Option<i16>,
    pub duration_ms: i32,
    pub cold_start: bool,
    pub has_exception: bool,
    pub max_log_level: Option<String>,
    pub request_meta: Value,
    pub logs_json: Value,
    pub exceptions_json: Value,
    pub truncated: bool,
    pub occurred_at: String,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerTraceSpanInput {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub account_id: String,
    pub script_name: String,
    pub service_name: String,
    pub operation: String,
    pub status_code: String,
    pub start_time_us: i64,
    pub duration_us: i64,
    pub attributes: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerTraceSpan {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub account_id: String,
    pub script_name: String,
    pub service_name: String,
    pub operation: String,
    pub status_code: String,
    pub start_time_us: i64,
    pub duration_us: i64,
    pub attributes: Value,
    pub occurred_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSummary {
    pub trace_id: String,
    pub script_name: String,
    pub root_service: String,
    pub root_operation: String,
    pub status_code: String,
    pub span_count: i64,
    pub start_time_us: i64,
    pub total_duration_us: i64,
    pub occurred_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceDetail {
    pub trace_id: String,
    pub spans: Vec<WorkerTraceSpan>,
    pub invocations: Vec<WorkerInvocationLog>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerIssue {
    pub id: String,
    pub account_id: String,
    pub script_name: String,
    pub fingerprint: String,
    pub exception_name: String,
    pub message_sample: String,
    pub stack_sample: Option<String>,
    pub status: String,
    pub occurrences: i64,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub last_invocation_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorkerIssueUpsert {
    pub account_id: String,
    pub script_name: String,
    pub fingerprint: String,
    pub exception_name: String,
    pub message_sample: String,
    pub stack_sample: Option<String>,
    pub occurred_at_ms: i64,
    pub invocation_id: String,
}

#[derive(Debug, Clone)]
pub struct WorkerIssueUpsertOutcome {
    pub issue: WorkerIssue,
    /// True if a previously `resolved` issue re-occurred and was reopened.
    pub regressed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservabilityDestination {
    pub id: String,
    pub account_id: String,
    pub slug: String,
    pub kind: String,
    pub signals: Vec<String>,
    pub endpoint: String,
    pub protocol: String,
    pub has_headers: bool,
    pub header_names: Vec<String>,
    pub enabled: bool,
    pub delivered_count: i64,
    pub failed_count: i64,
    pub last_error: Option<String>,
    pub last_success_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct ObservabilityDestinationWithHeaders {
    pub destination: ObservabilityDestination,
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ObservabilityDestinationInput {
    pub slug: String,
    pub kind: String,
    pub signals: Vec<String>,
    pub endpoint: String,
    pub protocol: String,
    /// `None` on update keeps existing encrypted headers; `Some(map)` replaces them.
    pub headers: Option<BTreeMap<String, String>>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedObservabilityQuery {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub query_json: Value,
    pub created_by: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TelemetryQuery {
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
    /// `invocations` (default), `events`, or `calculations`.
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default)]
    pub status: Option<i16>,
    #[serde(default)]
    pub status_class: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub min_duration_ms: Option<i32>,
    #[serde(default)]
    pub has_exception: Option<bool>,
    /// `script` | `status` | `outcome` | `hour`
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryCalculationBucket {
    pub group: String,
    pub count: i64,
    pub errors: i64,
    pub avg_duration_ms: f64,
    pub p50_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub p99_duration_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryQueryResult {
    pub view: String,
    pub invocations: Vec<WorkerInvocationLog>,
    pub calculations: Vec<TelemetryCalculationBucket>,
    pub total: i64,
}

fn row_to_invocation(row: &tokio_postgres::Row) -> WorkerInvocationLog {
    let occurred: SystemTime = row.get(20);
    WorkerInvocationLog {
        id: row.get(0),
        account_id: row.get(1),
        script_name: row.get(2),
        version_id: row.get(3),
        trace_id: row.get(4),
        span_id: row.get(5),
        event_type: row.get(6),
        outcome: row.get(7),
        method: row.get(8),
        host: row.get(9),
        path: row.get(10),
        status: row.get(11),
        duration_ms: row.get(12),
        cold_start: row.get(13),
        has_exception: row.get(14),
        max_log_level: row.get(15),
        request_meta: row.get(16),
        logs_json: row.get(17),
        exceptions_json: row.get(18),
        truncated: row.get(19),
        occurred_at: rfc3339(occurred),
        occurred_at_ms: system_time_to_ms(occurred),
    }
}

fn row_to_span(row: &tokio_postgres::Row) -> WorkerTraceSpan {
    let occurred: SystemTime = row.get(11);
    WorkerTraceSpan {
        trace_id: row.get(0),
        span_id: row.get(1),
        parent_span_id: row.get(2),
        account_id: row.get(3),
        script_name: row.get(4),
        service_name: row.get(5),
        operation: row.get(6),
        status_code: row.get(7),
        start_time_us: row.get(8),
        duration_us: row.get(9),
        attributes: row.get(10),
        occurred_at: rfc3339(occurred),
    }
}

fn row_to_issue(row: &tokio_postgres::Row) -> WorkerIssue {
    let first: SystemTime = row.get(9);
    let last: SystemTime = row.get(10);
    WorkerIssue {
        id: row.get(0),
        account_id: row.get(1),
        script_name: row.get(2),
        fingerprint: row.get(3),
        exception_name: row.get(4),
        message_sample: row.get(5),
        stack_sample: row.get(6),
        status: row.get(7),
        occurrences: row.get(8),
        first_seen_at: rfc3339(first),
        last_seen_at: rfc3339(last),
        last_invocation_id: row.get(11),
    }
}

fn dest_aad(account_id: &str, id: &str) -> String {
    format!("obs-dest:{account_id}:{id}")
}

fn decode_dest_headers(
    secrets: &SecretBox,
    account_id: &str,
    id: &str,
    enc: Option<&[u8]>,
) -> Result<BTreeMap<String, String>> {
    let Some(ct) = enc else { return Ok(BTreeMap::new()) };
    let plain = secrets.open(ct, &dest_aad(account_id, id))?;
    Ok(serde_json::from_slice(&plain)?)
}

fn row_to_destination(
    secrets: &SecretBox,
    row: &tokio_postgres::Row,
) -> Result<ObservabilityDestinationWithHeaders> {
    let id: String = row.get(0);
    let account_id: String = row.get(1);
    let signals: Vec<String> = serde_json::from_value(row.get(4))?;
    let enc: Option<Vec<u8>> = row.get(7);
    let headers = decode_dest_headers(secrets, &account_id, &id, enc.as_deref())?;
    let header_names = headers.keys().cloned().collect();
    let last_success: Option<SystemTime> = row.get(12);
    let created: SystemTime = row.get(13);
    let updated: SystemTime = row.get(14);
    let destination = ObservabilityDestination {
        id,
        account_id,
        slug: row.get(2),
        kind: row.get(3),
        signals,
        endpoint: row.get(5),
        protocol: row.get(6),
        has_headers: !headers.is_empty(),
        header_names,
        enabled: row.get(8),
        delivered_count: row.get(9),
        failed_count: row.get(10),
        last_error: row.get(11),
        last_success_at: last_success.map(rfc3339),
        created_at: rfc3339(created),
        updated_at: rfc3339(updated),
    };
    Ok(ObservabilityDestinationWithHeaders { destination, headers })
}

impl Db {
    // ---- Partition & Retention Maintenance (O(1) DROP TABLE) ----

    /// Pre-creates UTC daily partitions 7 days ahead and drops partitions older
    /// than `retention_days` for both `worker_invocation_logs` and `worker_trace_spans`.
    pub async fn maintain_observability_partitions(&self, retention_days: i32) -> Result<(i32, i32)> {
        let retention = retention_days.clamp(1, 365);
        let c = self.client().await?;
        c.execute("SELECT selvedge_ensure_daily_partitions('worker_invocation_logs', 1, 7)", &[]).await?;
        c.execute("SELECT selvedge_ensure_daily_partitions('worker_trace_spans', 1, 7)", &[]).await?;
        let dropped_logs: i32 = c
            .query_one(
                "SELECT selvedge_drop_expired_daily_partitions('worker_invocation_logs', $1)",
                &[&retention],
            )
            .await?
            .get(0);
        let dropped_spans: i32 = c
            .query_one(
                "SELECT selvedge_drop_expired_daily_partitions('worker_trace_spans', $1)",
                &[&retention],
            )
            .await?
            .get(0);
        Ok((dropped_logs, dropped_spans))
    }

    // ---- Batch Ingestion (UNNEST single-statement bulk insert) ----

    /// Inserts a batch of Worker invocation logs in a single PostgreSQL round-trip.
    pub async fn insert_worker_invocation_logs(&self, items: &[WorkerInvocationLogInput]) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let n = items.len();
        let mut ids = Vec::with_capacity(n);
        let mut account_ids = Vec::with_capacity(n);
        let mut script_names = Vec::with_capacity(n);
        let mut version_ids = Vec::with_capacity(n);
        let mut trace_ids = Vec::with_capacity(n);
        let mut span_ids = Vec::with_capacity(n);
        let mut event_types = Vec::with_capacity(n);
        let mut outcomes = Vec::with_capacity(n);
        let mut methods = Vec::with_capacity(n);
        let mut hosts = Vec::with_capacity(n);
        let mut paths = Vec::with_capacity(n);
        let mut statuses = Vec::with_capacity(n);
        let mut durations = Vec::with_capacity(n);
        let mut cold_starts = Vec::with_capacity(n);
        let mut has_exceptions = Vec::with_capacity(n);
        let mut max_levels = Vec::with_capacity(n);
        let mut request_metas = Vec::with_capacity(n);
        let mut logs_jsons = Vec::with_capacity(n);
        let mut exceptions_jsons = Vec::with_capacity(n);
        let mut truncateds = Vec::with_capacity(n);
        let mut occurred_ats = Vec::with_capacity(n);

        for item in items {
            ids.push(item.id.as_str());
            account_ids.push(item.account_id.as_str());
            script_names.push(item.script_name.as_str());
            version_ids.push(item.version_id.as_deref());
            trace_ids.push(item.trace_id.as_deref());
            span_ids.push(item.span_id.as_deref());
            event_types.push(item.event_type.as_str());
            outcomes.push(item.outcome.as_str());
            methods.push(item.method.as_deref());
            hosts.push(item.host.as_deref());
            paths.push(item.path.as_deref());
            statuses.push(item.status);
            durations.push(item.duration_ms);
            cold_starts.push(item.cold_start);
            has_exceptions.push(item.has_exception);
            max_levels.push(item.max_log_level.as_deref());
            request_metas.push(&item.request_meta);
            logs_jsons.push(&item.logs_json);
            exceptions_jsons.push(&item.exceptions_json);
            truncateds.push(item.truncated);
            occurred_ats.push(clamp_occurred_at(item.occurred_at_ms));
        }

        let c = self.client().await?;
        let inserted = c
            .execute(
                "INSERT INTO worker_invocation_logs (
                    id, account_id, script_name, version_id, trace_id, span_id,
                    event_type, outcome, method, host, path, status, duration_ms,
                    cold_start, has_exception, max_log_level, request_meta,
                    logs_json, exceptions_json, truncated, occurred_at
                 )
                 SELECT * FROM UNNEST(
                    $1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[],
                    $7::text[], $8::text[], $9::text[], $10::text[], $11::text[], $12::int2[], $13::int4[],
                    $14::bool[], $15::bool[], $16::text[], $17::jsonb[],
                    $18::jsonb[], $19::jsonb[], $20::bool[], $21::timestamptz[]
                 )
                 ON CONFLICT (id, occurred_at) DO NOTHING",
                &[
                    &ids,
                    &account_ids,
                    &script_names,
                    &version_ids,
                    &trace_ids,
                    &span_ids,
                    &event_types,
                    &outcomes,
                    &methods,
                    &hosts,
                    &paths,
                    &statuses,
                    &durations,
                    &cold_starts,
                    &has_exceptions,
                    &max_levels,
                    &request_metas,
                    &logs_jsons,
                    &exceptions_jsons,
                    &truncateds,
                    &occurred_ats,
                ],
            )
            .await?;
        Ok(inserted as usize)
    }

    /// Inserts a batch of distributed trace spans in a single PostgreSQL round-trip.
    pub async fn insert_worker_trace_spans(&self, spans: &[WorkerTraceSpanInput]) -> Result<usize> {
        if spans.is_empty() {
            return Ok(0);
        }
        let n = spans.len();
        let mut trace_ids = Vec::with_capacity(n);
        let mut span_ids = Vec::with_capacity(n);
        let mut parent_span_ids = Vec::with_capacity(n);
        let mut account_ids = Vec::with_capacity(n);
        let mut script_names = Vec::with_capacity(n);
        let mut service_names = Vec::with_capacity(n);
        let mut operations = Vec::with_capacity(n);
        let mut status_codes = Vec::with_capacity(n);
        let mut start_times = Vec::with_capacity(n);
        let mut durations = Vec::with_capacity(n);
        let mut attributes = Vec::with_capacity(n);
        let mut occurred_ats = Vec::with_capacity(n);

        for s in spans {
            trace_ids.push(s.trace_id.as_str());
            span_ids.push(s.span_id.as_str());
            parent_span_ids.push(s.parent_span_id.as_deref());
            account_ids.push(s.account_id.as_str());
            script_names.push(s.script_name.as_str());
            service_names.push(s.service_name.as_str());
            operations.push(s.operation.as_str());
            status_codes.push(s.status_code.as_str());
            start_times.push(s.start_time_us);
            durations.push(s.duration_us);
            attributes.push(&s.attributes);
            occurred_ats.push(clamp_occurred_at(s.start_time_us / 1000));
        }

        let c = self.client().await?;
        let inserted = c
            .execute(
                "INSERT INTO worker_trace_spans (
                    trace_id, span_id, parent_span_id, account_id, script_name,
                    service_name, operation, status_code, start_time_us, duration_us,
                    attributes, occurred_at
                 )
                 SELECT * FROM UNNEST(
                    $1::text[], $2::text[], $3::text[], $4::text[], $5::text[],
                    $6::text[], $7::text[], $8::text[], $9::int8[], $10::int8[],
                    $11::jsonb[], $12::timestamptz[]
                 )
                 ON CONFLICT (trace_id, span_id, occurred_at) DO NOTHING",
                &[
                    &trace_ids,
                    &span_ids,
                    &parent_span_ids,
                    &account_ids,
                    &script_names,
                    &service_names,
                    &operations,
                    &status_codes,
                    &start_times,
                    &durations,
                    &attributes,
                    &occurred_ats,
                ],
            )
            .await?;
        Ok(inserted as usize)
    }

    /// Counts persisted invocation logs written for `account_id` today (UTC),
    /// pruned to today's single daily partition.
    pub async fn count_account_logs_today(&self, account_id: &str) -> Result<i64> {
        let c = self.client().await?;
        let row = c
            .query_one(
                "SELECT COUNT(*) FROM worker_invocation_logs
                 WHERE account_id = $1
                   AND occurred_at >= date_trunc('day', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC'",
                &[&account_id],
            )
            .await?;
        Ok(row.get(0))
    }

    // ---- Query Builder ----

    pub async fn query_worker_logs(
        &self,
        account_id: &str,
        q: &TelemetryQuery,
    ) -> Result<TelemetryQueryResult> {
        let now_ms = system_time_to_ms(SystemTime::now());
        let from_ms = q.from_ms.unwrap_or_else(|| now_ms - 24 * 3600 * 1000);
        let to_ms = q.to_ms.unwrap_or(now_ms + 60_000);
        let from_ts = system_time_from_ms(from_ms);
        let to_ts = system_time_from_ms(to_ms);
        let view = q.view.as_deref().unwrap_or("invocations").to_ascii_lowercase();
        let limit = q.limit.unwrap_or(100).clamp(1, 500);
        let offset = q.offset.unwrap_or(0).max(0);

        let mut where_sql = String::from("account_id = $1 AND occurred_at >= $2 AND occurred_at <= $3");
        let mut owned_strings: Vec<String> = Vec::new();
        let mut owned_i16: Vec<i16> = Vec::new();
        let mut owned_i32: Vec<i32> = Vec::new();
        let mut owned_bool: Vec<bool> = Vec::new();

        #[derive(Clone, Copy)]
        enum ParamRef {
            Str(usize),
            I16(usize),
            I32(usize),
            Bool(usize),
        }
        let mut extra_params: Vec<ParamRef> = Vec::new();

        let push_str = |s: String, owned: &mut Vec<String>, extra: &mut Vec<ParamRef>| -> usize {
            let idx = owned.len();
            owned.push(s);
            extra.push(ParamRef::Str(idx));
            3 + extra.len()
        };

        if let Some(script) = q.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = push_str(script.to_owned(), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(" AND script_name = ${p}"));
        }
        if let Some(status) = q.status {
            let idx = owned_i16.len();
            owned_i16.push(status);
            extra_params.push(ParamRef::I16(idx));
            let p = 3 + extra_params.len();
            where_sql.push_str(&format!(" AND status = ${p}"));
        } else if let Some(cls) = q.status_class.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match cls {
                "2xx" => where_sql.push_str(" AND status >= 200 AND status < 300"),
                "3xx" => where_sql.push_str(" AND status >= 300 AND status < 400"),
                "4xx" => where_sql.push_str(" AND status >= 400 AND status < 500"),
                "5xx" => where_sql.push_str(" AND status >= 500"),
                _ => {}
            }
        }
        if let Some(outcome) = q.outcome.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = push_str(outcome.to_owned(), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(" AND outcome = ${p}"));
        }
        if let Some(level) = q.level.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = push_str(level.to_ascii_lowercase(), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(" AND max_log_level = ${p}"));
        }
        if let Some(trace_id) = q.trace_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = push_str(trace_id.to_owned(), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(" AND trace_id = ${p}"));
        }
        if let Some(method) = q.method.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = push_str(method.to_ascii_uppercase(), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(" AND method = ${p}"));
        }
        if let Some(prefix) = q.path_prefix.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let escaped = prefix.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let p = push_str(format!("{escaped}%"), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(" AND path LIKE ${p} ESCAPE '\\'"));
        }
        if let Some(search) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let escaped = search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let p = push_str(format!("%{escaped}%"), &mut owned_strings, &mut extra_params);
            where_sql.push_str(&format!(
                " AND (path ILIKE ${p} ESCAPE '\\' OR script_name ILIKE ${p} ESCAPE '\\' \
                 OR logs_json::text ILIKE ${p} ESCAPE '\\' OR exceptions_json::text ILIKE ${p} ESCAPE '\\')"
            ));
        }
        if let Some(min_dur) = q.min_duration_ms {
            let idx = owned_i32.len();
            owned_i32.push(min_dur);
            extra_params.push(ParamRef::I32(idx));
            let p = 3 + extra_params.len();
            where_sql.push_str(&format!(" AND duration_ms >= ${p}"));
        }
        if let Some(has_exc) = q.has_exception {
            let idx = owned_bool.len();
            owned_bool.push(has_exc);
            extra_params.push(ParamRef::Bool(idx));
            let p = 3 + extra_params.len();
            where_sql.push_str(&format!(" AND has_exception = ${p}"));
        }

        let mut base_params: Vec<&(dyn ToSql + Sync)> = Vec::with_capacity(3 + extra_params.len());
        base_params.push(&account_id);
        base_params.push(&from_ts);
        base_params.push(&to_ts);
        for r in &extra_params {
            match *r {
                ParamRef::Str(i) => base_params.push(&owned_strings[i]),
                ParamRef::I16(i) => base_params.push(&owned_i16[i]),
                ParamRef::I32(i) => base_params.push(&owned_i32[i]),
                ParamRef::Bool(i) => base_params.push(&owned_bool[i]),
            }
        }

        let c = self.client().await?;

        let count_sql = format!("SELECT COUNT(*) FROM worker_invocation_logs WHERE {where_sql}");
        let total: i64 = c.query_one(&count_sql, &base_params).await?.get(0);

        if view == "calculations" {
            let group_expr = match q.group_by.as_deref().unwrap_or("hour") {
                "script" => "script_name",
                "status" => "COALESCE(status::text, 'none')",
                "outcome" => "outcome",
                _ => {
                    "to_char(date_trunc('hour', occurred_at AT TIME ZONE 'UTC'), 'YYYY-MM-DD\"T\"HH24:00:00Z')"
                }
            };
            let order_expr =
                if matches!(q.group_by.as_deref(), None | Some("hour")) { "1 ASC" } else { "2 DESC" };
            let calc_sql = format!(
                "SELECT {group_expr} AS grp,
                        COUNT(*) AS cnt,
                        COUNT(*) FILTER (WHERE has_exception OR status >= 500) AS errs,
                        COALESCE(AVG(duration_ms)::float8, 0.0) AS avg_ms,
                        COALESCE(percentile_cont(0.50) WITHIN GROUP (ORDER BY duration_ms)::float8, 0.0) AS p50,
                        COALESCE(percentile_cont(0.95) WITHIN GROUP (ORDER BY duration_ms)::float8, 0.0) AS p95,
                        COALESCE(percentile_cont(0.99) WITHIN GROUP (ORDER BY duration_ms)::float8, 0.0) AS p99
                 FROM worker_invocation_logs
                 WHERE {where_sql}
                 GROUP BY 1
                 ORDER BY {order_expr}
                 LIMIT 200"
            );
            let rows = c.query(&calc_sql, &base_params).await?;
            let calculations = rows
                .into_iter()
                .map(|r| TelemetryCalculationBucket {
                    group: r.get(0),
                    count: r.get(1),
                    errors: r.get(2),
                    avg_duration_ms: r.get(3),
                    p50_duration_ms: r.get(4),
                    p95_duration_ms: r.get(5),
                    p99_duration_ms: r.get(6),
                })
                .collect();
            return Ok(TelemetryQueryResult { view, invocations: Vec::new(), calculations, total });
        }

        let p_lim = 3 + extra_params.len() + 1;
        let p_off = p_lim + 1;
        let list_sql = format!(
            "SELECT id, account_id, script_name, version_id, trace_id, span_id,
                    event_type, outcome, method, host, path, status, duration_ms,
                    cold_start, has_exception, max_log_level, request_meta,
                    logs_json, exceptions_json, truncated, occurred_at
             FROM worker_invocation_logs
             WHERE {where_sql}
             ORDER BY occurred_at DESC, id DESC
             LIMIT ${p_lim} OFFSET ${p_off}"
        );
        let mut list_params = base_params;
        list_params.push(&limit);
        list_params.push(&offset);
        let rows = c.query(&list_sql, &list_params).await?;
        let invocations = rows.iter().map(row_to_invocation).collect();
        Ok(TelemetryQueryResult { view, invocations, calculations: Vec::new(), total })
    }

    /// Fetches one invocation log by ID. When `id` is a UUIDv7, extracts its
    /// timestamp to prune directly to the single matching daily partition.
    pub async fn get_worker_invocation_log(
        &self,
        account_id: &str,
        id: &str,
    ) -> Result<Option<WorkerInvocationLog>> {
        let c = self.client().await?;
        let row = if let Some(ts_ms) = uuid_v7_timestamp_ms(id) {
            let start = system_time_from_ms(ts_ms.saturating_sub(24 * 3600 * 1000));
            let end = system_time_from_ms(ts_ms.saturating_add(24 * 3600 * 1000));
            c.query_opt(
                "SELECT id, account_id, script_name, version_id, trace_id, span_id,
                        event_type, outcome, method, host, path, status, duration_ms,
                        cold_start, has_exception, max_log_level, request_meta,
                        logs_json, exceptions_json, truncated, occurred_at
                 FROM worker_invocation_logs
                 WHERE account_id = $1 AND id = $2 AND occurred_at >= $3 AND occurred_at <= $4
                 LIMIT 1",
                &[&account_id, &id, &start, &end],
            )
            .await?
        } else {
            c.query_opt(
                "SELECT id, account_id, script_name, version_id, trace_id, span_id,
                        event_type, outcome, method, host, path, status, duration_ms,
                        cold_start, has_exception, max_log_level, request_meta,
                        logs_json, exceptions_json, truncated, occurred_at
                 FROM worker_invocation_logs
                 WHERE account_id = $1 AND id = $2
                 LIMIT 1",
                &[&account_id, &id],
            )
            .await?
        };
        Ok(row.as_ref().map(row_to_invocation))
    }

    // ---- Traces ----

    pub async fn list_trace_summaries(
        &self,
        account_id: &str,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
        script: Option<&str>,
        limit: i64,
    ) -> Result<Vec<TraceSummary>> {
        let now_ms = system_time_to_ms(SystemTime::now());
        let from_ts = system_time_from_ms(from_ms.unwrap_or_else(|| now_ms - 24 * 3600 * 1000));
        let to_ts = system_time_from_ms(to_ms.unwrap_or(now_ms + 60_000));
        let limit = limit.clamp(1, 200);
        let c = self.client().await?;
        let rows = if let Some(s) = script.map(str::trim).filter(|s| !s.is_empty()) {
            c.query(
                "SELECT trace_id,
                        MIN(script_name) AS script_name,
                        COALESCE((ARRAY_AGG(service_name ORDER BY (parent_span_id IS NOT NULL), start_time_us ASC))[1], 'gateway') AS root_service,
                        COALESCE((ARRAY_AGG(operation ORDER BY (parent_span_id IS NOT NULL), start_time_us ASC))[1], 'request') AS root_operation,
                        CASE WHEN BOOL_OR(status_code = 'error') THEN 'error' ELSE 'ok' END AS status_code,
                        COUNT(*) AS span_count,
                        MIN(start_time_us) AS start_us,
                        GREATEST(MAX(start_time_us + duration_us) - MIN(start_time_us), MAX(duration_us)) AS total_us,
                        MIN(occurred_at) AS occurred_at
                 FROM worker_trace_spans
                 WHERE account_id = $1 AND occurred_at >= $2 AND occurred_at <= $3 AND script_name = $4
                 GROUP BY trace_id
                 ORDER BY MIN(start_time_us) DESC
                 LIMIT $5",
                &[&account_id, &from_ts, &to_ts, &s, &limit],
            )
            .await?
        } else {
            c.query(
                "SELECT trace_id,
                        MIN(script_name) AS script_name,
                        COALESCE((ARRAY_AGG(service_name ORDER BY (parent_span_id IS NOT NULL), start_time_us ASC))[1], 'gateway') AS root_service,
                        COALESCE((ARRAY_AGG(operation ORDER BY (parent_span_id IS NOT NULL), start_time_us ASC))[1], 'request') AS root_operation,
                        CASE WHEN BOOL_OR(status_code = 'error') THEN 'error' ELSE 'ok' END AS status_code,
                        COUNT(*) AS span_count,
                        MIN(start_time_us) AS start_us,
                        GREATEST(MAX(start_time_us + duration_us) - MIN(start_time_us), MAX(duration_us)) AS total_us,
                        MIN(occurred_at) AS occurred_at
                 FROM worker_trace_spans
                 WHERE account_id = $1 AND occurred_at >= $2 AND occurred_at <= $3
                 GROUP BY trace_id
                 ORDER BY MIN(start_time_us) DESC
                 LIMIT $4",
                &[&account_id, &from_ts, &to_ts, &limit],
            )
            .await?
        };
        Ok(rows
            .into_iter()
            .map(|r| {
                let occurred: SystemTime = r.get(8);
                TraceSummary {
                    trace_id: r.get(0),
                    script_name: r.get(1),
                    root_service: r.get(2),
                    root_operation: r.get(3),
                    status_code: r.get(4),
                    span_count: r.get(5),
                    start_time_us: r.get(6),
                    total_duration_us: r.get(7),
                    occurred_at: rfc3339(occurred),
                }
            })
            .collect())
    }

    pub async fn get_trace_detail(&self, account_id: &str, trace_id: &str) -> Result<TraceDetail> {
        let c = self.client().await?;
        let span_rows = c
            .query(
                "SELECT trace_id, span_id, parent_span_id, account_id, script_name,
                        service_name, operation, status_code, start_time_us, duration_us,
                        attributes, occurred_at
                 FROM worker_trace_spans
                 WHERE account_id = $1 AND trace_id = $2
                 ORDER BY start_time_us ASC
                 LIMIT 500",
                &[&account_id, &trace_id],
            )
            .await?;
        let log_rows = c
            .query(
                "SELECT id, account_id, script_name, version_id, trace_id, span_id,
                        event_type, outcome, method, host, path, status, duration_ms,
                        cold_start, has_exception, max_log_level, request_meta,
                        logs_json, exceptions_json, truncated, occurred_at
                 FROM worker_invocation_logs
                 WHERE account_id = $1 AND trace_id = $2
                 ORDER BY occurred_at ASC
                 LIMIT 100",
                &[&account_id, &trace_id],
            )
            .await?;
        Ok(TraceDetail {
            trace_id: trace_id.to_owned(),
            spans: span_rows.iter().map(row_to_span).collect(),
            invocations: log_rows.iter().map(row_to_invocation).collect(),
        })
    }

    // ---- Issues (Automatic Error Clustering) ----

    pub async fn upsert_worker_issue(&self, input: &WorkerIssueUpsert) -> Result<WorkerIssueUpsertOutcome> {
        let c = self.client().await?;
        let id = new_uuid_v7();
        let occurred = clamp_occurred_at(input.occurred_at_ms);
        let existing_status: Option<String> = c
            .query_opt(
                "SELECT status FROM worker_issues
                 WHERE account_id = $1 AND script_name = $2 AND fingerprint = $3",
                &[&input.account_id, &input.script_name, &input.fingerprint],
            )
            .await?
            .map(|r| r.get(0));
        let regressed = existing_status.as_deref() == Some("resolved");
        let row = c
            .query_one(
                "INSERT INTO worker_issues (
                    id, account_id, script_name, fingerprint, exception_name,
                    message_sample, stack_sample, status, occurrences,
                    first_seen_at, last_seen_at, last_invocation_id
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'open', 1, $8, $8, $9)
                 ON CONFLICT (account_id, script_name, fingerprint) DO UPDATE SET
                    occurrences = worker_issues.occurrences + 1,
                    last_seen_at = GREATEST(worker_issues.last_seen_at, EXCLUDED.last_seen_at),
                    last_invocation_id = EXCLUDED.last_invocation_id,
                    message_sample = EXCLUDED.message_sample,
                    stack_sample = COALESCE(EXCLUDED.stack_sample, worker_issues.stack_sample),
                    status = CASE WHEN worker_issues.status = 'resolved' THEN 'open' ELSE worker_issues.status END
                 RETURNING id, account_id, script_name, fingerprint, exception_name,
                           message_sample, stack_sample, status, occurrences,
                           first_seen_at, last_seen_at, last_invocation_id",
                &[
                    &id,
                    &input.account_id,
                    &input.script_name,
                    &input.fingerprint,
                    &input.exception_name,
                    &input.message_sample,
                    &input.stack_sample,
                    &occurred,
                    &input.invocation_id,
                ],
            )
            .await?;
        Ok(WorkerIssueUpsertOutcome { issue: row_to_issue(&row), regressed })
    }

    pub async fn list_worker_issues(
        &self,
        account_id: &str,
        status: Option<&str>,
        script: Option<&str>,
        limit: i64,
    ) -> Result<Vec<WorkerIssue>> {
        let limit = limit.clamp(1, 200);
        let c = self.client().await?;
        let status_filter = status.map(str::trim).filter(|s| !s.is_empty() && *s != "all");
        let script_filter = script.map(str::trim).filter(|s| !s.is_empty());
        let rows = match (status_filter, script_filter) {
            (Some(st), Some(sc)) => {
                c.query(
                    "SELECT id, account_id, script_name, fingerprint, exception_name,
                            message_sample, stack_sample, status, occurrences,
                            first_seen_at, last_seen_at, last_invocation_id
                     FROM worker_issues
                     WHERE account_id = $1 AND status = $2 AND script_name = $3
                     ORDER BY last_seen_at DESC LIMIT $4",
                    &[&account_id, &st, &sc, &limit],
                )
                .await?
            }
            (Some(st), None) => {
                c.query(
                    "SELECT id, account_id, script_name, fingerprint, exception_name,
                            message_sample, stack_sample, status, occurrences,
                            first_seen_at, last_seen_at, last_invocation_id
                     FROM worker_issues
                     WHERE account_id = $1 AND status = $2
                     ORDER BY last_seen_at DESC LIMIT $3",
                    &[&account_id, &st, &limit],
                )
                .await?
            }
            (None, Some(sc)) => {
                c.query(
                    "SELECT id, account_id, script_name, fingerprint, exception_name,
                            message_sample, stack_sample, status, occurrences,
                            first_seen_at, last_seen_at, last_invocation_id
                     FROM worker_issues
                     WHERE account_id = $1 AND script_name = $2
                     ORDER BY last_seen_at DESC LIMIT $3",
                    &[&account_id, &sc, &limit],
                )
                .await?
            }
            (None, None) => {
                c.query(
                    "SELECT id, account_id, script_name, fingerprint, exception_name,
                            message_sample, stack_sample, status, occurrences,
                            first_seen_at, last_seen_at, last_invocation_id
                     FROM worker_issues
                     WHERE account_id = $1
                     ORDER BY last_seen_at DESC LIMIT $2",
                    &[&account_id, &limit],
                )
                .await?
            }
        };
        Ok(rows.iter().map(row_to_issue).collect())
    }

    pub async fn update_worker_issue_status(
        &self,
        account_id: &str,
        issue_id: &str,
        status: &str,
    ) -> Result<Option<WorkerIssue>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "UPDATE worker_issues SET status = $3
                 WHERE account_id = $1 AND id = $2
                 RETURNING id, account_id, script_name, fingerprint, exception_name,
                           message_sample, stack_sample, status, occurrences,
                           first_seen_at, last_seen_at, last_invocation_id",
                &[&account_id, &issue_id, &status],
            )
            .await?;
        Ok(row.as_ref().map(row_to_issue))
    }

    // ---- OTLP Destinations ----

    pub async fn list_observability_destinations(
        &self,
        secrets: &SecretBox,
        account_id: &str,
    ) -> Result<Vec<ObservabilityDestination>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, slug, kind, signals, endpoint, protocol, headers_enc,
                        enabled, delivered_count, failed_count, last_error, last_success_at,
                        created_at, updated_at
                 FROM observability_destinations
                 WHERE account_id = $1 ORDER BY slug ASC",
                &[&account_id],
            )
            .await?;
        rows.iter().map(|r| Ok(row_to_destination(secrets, r)?.destination)).collect()
    }

    pub async fn get_observability_destination_by_slug(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        slug: &str,
    ) -> Result<Option<ObservabilityDestinationWithHeaders>> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT id, account_id, slug, kind, signals, endpoint, protocol, headers_enc,
                        enabled, delivered_count, failed_count, last_error, last_success_at,
                        created_at, updated_at
                 FROM observability_destinations
                 WHERE account_id = $1 AND slug = $2",
                &[&account_id, &slug],
            )
            .await?;
        row.as_ref().map(|r| row_to_destination(secrets, r)).transpose()
    }

    pub async fn list_enabled_observability_destinations_by_slugs(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        slugs: &[String],
        signal: &str,
    ) -> Result<Vec<ObservabilityDestinationWithHeaders>> {
        if slugs.is_empty() {
            return Ok(Vec::new());
        }
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, slug, kind, signals, endpoint, protocol, headers_enc,
                        enabled, delivered_count, failed_count, last_error, last_success_at,
                        created_at, updated_at
                 FROM observability_destinations
                 WHERE account_id = $1 AND enabled = TRUE AND slug = ANY($2)",
                &[&account_id, &slugs],
            )
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let d = row_to_destination(secrets, r)?;
            if d.destination.signals.iter().any(|s| s == signal) {
                out.push(d);
            }
        }
        Ok(out)
    }

    pub async fn create_observability_destination(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        input: &ObservabilityDestinationInput,
    ) -> Result<ObservabilityDestination> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let headers_enc = match &input.headers {
            Some(h) if !h.is_empty() => {
                let raw = serde_json::to_vec(h)?;
                Some(secrets.seal(&raw, &dest_aad(account_id, &id))?)
            }
            _ => None,
        };
        let signals = serde_json::to_value(&input.signals)?;
        let row = c
            .query_one(
                "INSERT INTO observability_destinations
                    (id, account_id, slug, kind, signals, endpoint, protocol, headers_enc, enabled)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 RETURNING id, account_id, slug, kind, signals, endpoint, protocol, headers_enc,
                           enabled, delivered_count, failed_count, last_error, last_success_at,
                           created_at, updated_at",
                &[
                    &id,
                    &account_id,
                    &input.slug,
                    &input.kind,
                    &signals,
                    &input.endpoint,
                    &input.protocol,
                    &headers_enc,
                    &input.enabled,
                ],
            )
            .await?;
        Ok(row_to_destination(secrets, &row)?.destination)
    }

    pub async fn update_observability_destination(
        &self,
        secrets: &SecretBox,
        account_id: &str,
        slug: &str,
        input: &ObservabilityDestinationInput,
    ) -> Result<Option<ObservabilityDestination>> {
        let c = self.client().await?;
        let Some(existing) = c
            .query_opt(
                "SELECT id, headers_enc FROM observability_destinations WHERE account_id = $1 AND slug = $2",
                &[&account_id, &slug],
            )
            .await?
        else {
            return Ok(None);
        };
        let id: String = existing.get(0);
        let headers_enc: Option<Vec<u8>> = match &input.headers {
            None => existing.get(1),
            Some(h) if h.is_empty() => None,
            Some(h) => {
                let raw = serde_json::to_vec(h)?;
                Some(secrets.seal(&raw, &dest_aad(account_id, &id))?)
            }
        };
        let signals = serde_json::to_value(&input.signals)?;
        let row = c
            .query_opt(
                "UPDATE observability_destinations
                 SET signals = $3, endpoint = $4, protocol = $5, headers_enc = $6,
                     enabled = $7, updated_at = now()
                 WHERE account_id = $1 AND slug = $2
                 RETURNING id, account_id, slug, kind, signals, endpoint, protocol, headers_enc,
                           enabled, delivered_count, failed_count, last_error, last_success_at,
                           created_at, updated_at",
                &[
                    &account_id,
                    &slug,
                    &signals,
                    &input.endpoint,
                    &input.protocol,
                    &headers_enc,
                    &input.enabled,
                ],
            )
            .await?;
        row.as_ref().map(|r| Ok(row_to_destination(secrets, r)?.destination)).transpose()
    }

    pub async fn delete_observability_destination(&self, account_id: &str, slug: &str) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM observability_destinations WHERE account_id = $1 AND slug = $2",
                &[&account_id, &slug],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn record_observability_destination_delivery(
        &self,
        id: &str,
        delivered: i64,
        error: Option<&str>,
    ) -> Result<()> {
        let c = self.client().await?;
        match error {
            None => {
                c.execute(
                    "UPDATE observability_destinations
                     SET delivered_count = delivered_count + $2,
                         last_error = NULL,
                         last_success_at = now(),
                         updated_at = now()
                     WHERE id = $1",
                    &[&id, &delivered],
                )
                .await?;
            }
            Some(err) => {
                c.execute(
                    "UPDATE observability_destinations
                     SET failed_count = failed_count + 1,
                         last_error = $2,
                         updated_at = now()
                     WHERE id = $1",
                    &[&id, &err],
                )
                .await?;
            }
        }
        Ok(())
    }

    // ---- Saved Queries ----

    pub async fn list_saved_observability_queries(
        &self,
        account_id: &str,
    ) -> Result<Vec<SavedObservabilityQuery>> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT id, account_id, name, query_json, created_by, created_at
                 FROM observability_saved_queries
                 WHERE account_id = $1 ORDER BY created_at DESC LIMIT 100",
                &[&account_id],
            )
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let ts: SystemTime = r.get(5);
                SavedObservabilityQuery {
                    id: r.get(0),
                    account_id: r.get(1),
                    name: r.get(2),
                    query_json: r.get(3),
                    created_by: r.get(4),
                    created_at: rfc3339(ts),
                }
            })
            .collect())
    }

    pub async fn create_saved_observability_query(
        &self,
        account_id: &str,
        name: &str,
        query_json: &Value,
        created_by: Option<&str>,
    ) -> Result<SavedObservabilityQuery> {
        let c = self.client().await?;
        let id = HexId::random().to_string();
        let row = c
            .query_one(
                "INSERT INTO observability_saved_queries (id, account_id, name, query_json, created_by)
                 VALUES ($1, $2, $3, $4, $5)
                 RETURNING id, account_id, name, query_json, created_by, created_at",
                &[&id, &account_id, &name, query_json, &created_by],
            )
            .await?;
        let ts: SystemTime = row.get(5);
        Ok(SavedObservabilityQuery {
            id: row.get(0),
            account_id: row.get(1),
            name: row.get(2),
            query_json: row.get(3),
            created_by: row.get(4),
            created_at: rfc3339(ts),
        })
    }

    pub async fn delete_saved_observability_query(&self, account_id: &str, id: &str) -> Result<bool> {
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM observability_saved_queries WHERE account_id = $1 AND id = $2",
                &[&account_id, &id],
            )
            .await?;
        Ok(n > 0)
    }
}
