//! Per-account and per-worker hourly traffic, status and latency analytics
//! (RFC 0008).

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use selvedge_core::AccountId;
use serde::{Deserialize, Serialize};

use crate::Db;
use crate::repo::rfc3339;

/// One incremental rollup bucket flushed by a gateway replica.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnalyticsDelta {
    pub account_id: String,
    pub script_name: String,
    /// UTC hour boundary as UNIX epoch seconds (multiple of 3600).
    pub bucket_hour_unix: i64,
    pub requests: i64,
    pub status_2xx: i64,
    pub status_3xx: i64,
    pub status_4xx: i64,
    pub status_5xx: i64,
    pub rate_limited: i64,
    pub access_denied: i64,
    pub total_duration_ms: i64,
    pub max_duration_ms: i64,
}

impl AnalyticsDelta {
    pub fn record(&mut self, status: u16, duration_ms: i64, rate_limited: bool, access_denied: bool) {
        self.requests += 1;
        match status {
            200..=299 => self.status_2xx += 1,
            300..=399 => self.status_3xx += 1,
            400..=499 => self.status_4xx += 1,
            500..=599 => self.status_5xx += 1,
            _ => {}
        }
        if rate_limited {
            self.rate_limited += 1;
        }
        if access_denied {
            self.access_denied += 1;
        }
        let d = duration_ms.max(0);
        self.total_duration_ms += d;
        if d > self.max_duration_ms {
            self.max_duration_ms = d;
        }
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.requests += other.requests;
        self.status_2xx += other.status_2xx;
        self.status_3xx += other.status_3xx;
        self.status_4xx += other.status_4xx;
        self.status_5xx += other.status_5xx;
        self.rate_limited += other.rate_limited;
        self.access_denied += other.access_denied;
        self.total_duration_ms += other.total_duration_ms;
        if other.max_duration_ms > self.max_duration_ms {
            self.max_duration_ms = other.max_duration_ms;
        }
    }
}

/// Floors a UNIX timestamp (seconds) to its UTC hour boundary.
pub fn floor_hour_unix(unix_secs: i64) -> i64 {
    unix_secs - unix_secs.rem_euclid(3600)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnalyticsTotals {
    pub requests: i64,
    pub status_2xx: i64,
    pub status_3xx: i64,
    pub status_4xx: i64,
    pub status_5xx: i64,
    pub rate_limited: i64,
    pub access_denied: i64,
    pub avg_duration_ms: f64,
    pub max_duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsBucket {
    pub bucket: String,
    pub requests: i64,
    pub status_2xx: i64,
    pub status_3xx: i64,
    pub status_4xx: i64,
    pub status_5xx: i64,
    pub rate_limited: i64,
    pub access_denied: i64,
    pub avg_duration_ms: f64,
    pub max_duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsScriptSummary {
    pub script: String,
    pub requests: i64,
    pub status_2xx: i64,
    pub status_3xx: i64,
    pub status_4xx: i64,
    pub status_5xx: i64,
    pub rate_limited: i64,
    pub access_denied: i64,
    pub avg_duration_ms: f64,
    pub max_duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsReport {
    pub hours: u32,
    pub totals: AnalyticsTotals,
    pub series: Vec<AnalyticsBucket>,
    pub by_script: Vec<AnalyticsScriptSummary>,
}

fn avg_ms(total_ms: i64, requests: i64) -> f64 {
    if requests <= 0 { 0.0 } else { ((total_ms as f64 / requests as f64) * 10.0).round() / 10.0 }
}

impl Db {
    /// Atomically merges a batch of gateway rollup deltas into PostgreSQL.
    /// Rows for deleted accounts are skipped cleanly.
    pub async fn ingest_analytics(&self, batch: &[AnalyticsDelta]) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        for d in batch {
            if d.requests <= 0 || d.script_name.is_empty() {
                continue;
            }
            let hour_secs = floor_hour_unix(d.bucket_hour_unix).max(0) as u64;
            let bucket_time = UNIX_EPOCH + Duration::from_secs(hour_secs);
            tx.execute(
                "INSERT INTO worker_analytics_hourly (
                    account_id, script_name, bucket_hour,
                    requests, status_2xx, status_3xx, status_4xx, status_5xx,
                    rate_limited, access_denied, total_duration_ms, max_duration_ms
                 )
                 SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12
                 WHERE EXISTS (SELECT 1 FROM accounts WHERE id = $1)
                 ON CONFLICT (account_id, script_name, bucket_hour) DO UPDATE SET
                    requests = worker_analytics_hourly.requests + EXCLUDED.requests,
                    status_2xx = worker_analytics_hourly.status_2xx + EXCLUDED.status_2xx,
                    status_3xx = worker_analytics_hourly.status_3xx + EXCLUDED.status_3xx,
                    status_4xx = worker_analytics_hourly.status_4xx + EXCLUDED.status_4xx,
                    status_5xx = worker_analytics_hourly.status_5xx + EXCLUDED.status_5xx,
                    rate_limited = worker_analytics_hourly.rate_limited + EXCLUDED.rate_limited,
                    access_denied = worker_analytics_hourly.access_denied + EXCLUDED.access_denied,
                    total_duration_ms = worker_analytics_hourly.total_duration_ms + EXCLUDED.total_duration_ms,
                    max_duration_ms = GREATEST(worker_analytics_hourly.max_duration_ms, EXCLUDED.max_duration_ms)",
                &[
                    &d.account_id,
                    &d.script_name,
                    &bucket_time,
                    &d.requests,
                    &d.status_2xx,
                    &d.status_3xx,
                    &d.status_4xx,
                    &d.status_5xx,
                    &d.rate_limited,
                    &d.access_denied,
                    &d.total_duration_ms,
                    &d.max_duration_ms,
                ],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn account_analytics(
        &self,
        account: &AccountId,
        script: Option<&str>,
        hours: u32,
    ) -> Result<AnalyticsReport> {
        let hours = hours.clamp(1, 720);
        let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let end_hour = floor_hour_unix(now_secs);
        let start_hour = end_hour - i64::from(hours - 1) * 3600;
        let since = UNIX_EPOCH + Duration::from_secs(start_hour.max(0) as u64);

        let rows = self
            .client()
            .await?
            .query(
                "SELECT script_name, bucket_hour,
                        requests, status_2xx, status_3xx, status_4xx, status_5xx,
                        rate_limited, access_denied, total_duration_ms, max_duration_ms
                 FROM worker_analytics_hourly
                 WHERE account_id = $1
                   AND bucket_hour >= $2
                   AND ($3::text IS NULL OR script_name = $3)
                 ORDER BY bucket_hour ASC",
                &[&account.as_str(), &since, &script],
            )
            .await?;

        #[derive(Default)]
        struct Acc {
            requests: i64,
            s2: i64,
            s3: i64,
            s4: i64,
            s5: i64,
            rl: i64,
            ad: i64,
            dur: i64,
            max_dur: i64,
        }
        impl Acc {
            #[allow(clippy::too_many_arguments)]
            fn add(
                &mut self,
                req: i64,
                s2: i64,
                s3: i64,
                s4: i64,
                s5: i64,
                rl: i64,
                ad: i64,
                dur: i64,
                max_dur: i64,
            ) {
                self.requests += req;
                self.s2 += s2;
                self.s3 += s3;
                self.s4 += s4;
                self.s5 += s5;
                self.rl += rl;
                self.ad += ad;
                self.dur += dur;
                if max_dur > self.max_dur {
                    self.max_dur = max_dur;
                }
            }
        }

        let mut total = Acc::default();
        let mut by_hour = BTreeMap::<i64, Acc>::new();
        for i in 0..i64::from(hours) {
            by_hour.insert(start_hour + i * 3600, Acc::default());
        }
        let mut by_script_map = BTreeMap::<String, Acc>::new();

        for r in rows {
            let script_name: String = r.get(0);
            let ts: SystemTime = r.get(1);
            let h = floor_hour_unix(ts.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0));
            let req: i64 = r.get(2);
            let s2: i64 = r.get(3);
            let s3: i64 = r.get(4);
            let s4: i64 = r.get(5);
            let s5: i64 = r.get(6);
            let rl: i64 = r.get(7);
            let ad: i64 = r.get(8);
            let dur: i64 = r.get(9);
            let max_dur: i64 = r.get(10);

            total.add(req, s2, s3, s4, s5, rl, ad, dur, max_dur);
            by_hour.entry(h).or_default().add(req, s2, s3, s4, s5, rl, ad, dur, max_dur);
            by_script_map.entry(script_name).or_default().add(req, s2, s3, s4, s5, rl, ad, dur, max_dur);
        }

        let series = by_hour
            .into_iter()
            .map(|(h, a)| AnalyticsBucket {
                bucket: rfc3339(UNIX_EPOCH + Duration::from_secs(h.max(0) as u64)),
                requests: a.requests,
                status_2xx: a.s2,
                status_3xx: a.s3,
                status_4xx: a.s4,
                status_5xx: a.s5,
                rate_limited: a.rl,
                access_denied: a.ad,
                avg_duration_ms: avg_ms(a.dur, a.requests),
                max_duration_ms: a.max_dur,
            })
            .collect();

        let mut by_script: Vec<AnalyticsScriptSummary> = by_script_map
            .into_iter()
            .map(|(script, a)| AnalyticsScriptSummary {
                script,
                requests: a.requests,
                status_2xx: a.s2,
                status_3xx: a.s3,
                status_4xx: a.s4,
                status_5xx: a.s5,
                rate_limited: a.rl,
                access_denied: a.ad,
                avg_duration_ms: avg_ms(a.dur, a.requests),
                max_duration_ms: a.max_dur,
            })
            .collect();
        by_script.sort_by(|a, b| b.requests.cmp(&a.requests).then_with(|| a.script.cmp(&b.script)));

        Ok(AnalyticsReport {
            hours,
            totals: AnalyticsTotals {
                requests: total.requests,
                status_2xx: total.s2,
                status_3xx: total.s3,
                status_4xx: total.s4,
                status_5xx: total.s5,
                rate_limited: total.rl,
                access_denied: total.ad,
                avg_duration_ms: avg_ms(total.dur, total.requests),
                max_duration_ms: total.max_dur,
            },
            series,
            by_script,
        })
    }

    pub async fn purge_old_analytics(&self, retention_days: u32) -> Result<u64> {
        let days = i32::try_from(retention_days.max(1)).unwrap_or(30);
        let n = self
            .client()
            .await?
            .execute(
                "DELETE FROM worker_analytics_hourly WHERE bucket_hour < now() - make_interval(days => $1)",
                &[&days],
            )
            .await?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_recording_and_hour_flooring() {
        assert_eq!(floor_hour_unix(3600), 3600);
        assert_eq!(floor_hour_unix(3601), 3600);
        assert_eq!(floor_hour_unix(7199), 3600);
        assert_eq!(floor_hour_unix(7200), 7200);

        let mut d = AnalyticsDelta {
            account_id: "acct".into(),
            script_name: "app".into(),
            bucket_hour_unix: 3600,
            ..Default::default()
        };
        d.record(200, 12, false, false);
        d.record(429, 2, true, false);
        d.record(502, 85, false, false);
        assert_eq!(d.requests, 3);
        assert_eq!(d.status_2xx, 1);
        assert_eq!(d.status_4xx, 1);
        assert_eq!(d.status_5xx, 1);
        assert_eq!(d.rate_limited, 1);
        assert_eq!(d.total_duration_ms, 99);
        assert_eq!(d.max_duration_ms, 85);
        assert_eq!(avg_ms(d.total_duration_ms, d.requests), 33.0);
    }
}
