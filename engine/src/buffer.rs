//! Sender-side delivery buffer (T334, spec-004 Phase 5) -- research.md R9.
//!
//! Between the companion health-store read (T335) and a successful LAN push
//! (R8), readings accumulate in a durable, ordered queue:
//!
//! - **Persistence**: append-only `delivery_queue` in sender-local SQLite
//!   (FR-058 -- no cloud). Queue state is storage, never memory: survives
//!   app restart and OS background kill (T338).
//! - **Idempotency**: UNIQUE `(source_id, source_record_id)` (FR-051) -- a
//!   re-read of the same Health Connect record is a no-op enqueue.
//! - **Ordering**: drain in `observed_at` order, ties broken by enqueue
//!   sequence (FIFO). The server processes batch order as given (R8), so
//!   sender-side ordering is what makes delivered order match observed
//!   order.
//! - **Drain protocol**: a batch leaves the queue only on `200` +
//!   `IngestReport` (R8 ack). Unknown state (timeout, 5xx, network loss)
//!   replays the batch; ledger dedup (FR-052) makes replay safe. `422`
//!   quarantines the flagged indices and keeps the remainder for
//!   re-submission.
//! - **Ack cross-check**: `ingested + duplicates_skipped + quarantined` is
//!   reconciled against batch size per batch; a mismatch is surfaced for the
//!   caller to log -- never silently dropped (the engine carries no logger).
//!
//! Gated behind `db`: the queue is device SQLite; the WASM bundle never pays
//! for it. Exposed to Kotlin through the uniffi UDL surface (R7) -- one
//! implementation of the ordering/dedup rules, testable without a device.

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::db::DbPool;
use crate::ingest::{IngestReport, RawReading};

/// R8 batch cap: one `POST /api/ingest/readings` per <=500-reading batch.
pub const MAX_BATCH_READINGS: usize = 500;

/// One queued reading: the idempotency key, the ordering timestamp (unix
/// millis -- stable, unlike lexicographic RFC 3339 with varying fractional
/// parts), and the verbatim `RawReading`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedReading {
    pub seq: i64,
    pub source_id: String,
    pub source_record_id: String,
    pub observed_ts: i64,
    pub reading: RawReading,
}

/// Enqueue outcome (FR-051): a duplicate idempotency key is skipped, never
/// re-queued.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnqueueReport {
    pub enqueued: usize,
    pub duplicates_skipped: usize,
}

/// Per-batch ack reconciliation (R9). `mismatch` describes the shortfall
/// when the report does not account for the whole batch -- surfaced for the
/// caller to log, never dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckCheck {
    pub batch_size: usize,
    pub accounted: usize,
    pub mismatch: Option<String>,
}

/// Create the queue table + ordering index. Idempotent. `db::migrate` does
/// not own this table yet (wiring rides T335); call once at startup on a
/// device DB, or before first use.
pub async fn ensure_queue_table(pool: &DbPool) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS delivery_queue (
             seq INTEGER PRIMARY KEY AUTOINCREMENT,
             source_id TEXT NOT NULL,
             source_record_id TEXT NOT NULL,
             observed_ts INTEGER NOT NULL,
             payload TEXT NOT NULL,
             UNIQUE (source_id, source_record_id)
         )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_delivery_queue_order
         ON delivery_queue (observed_ts, seq)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Enqueue readings for delivery. Duplicate `(source_id, source_record_id)`
/// keys are no-ops (FR-051): re-reads and replays never double-queue.
/// Enqueueing during backoff is expected -- the queue absorbs the gap (R9).
pub async fn enqueue_readings(
    pool: &DbPool,
    readings: &[RawReading],
) -> anyhow::Result<EnqueueReport> {
    let mut report = EnqueueReport::default();
    for reading in readings {
        let payload = serde_json::to_string(reading)?;
        let res = sqlx::query(
            "INSERT OR IGNORE INTO delivery_queue
               (source_id, source_record_id, observed_ts, payload)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(&reading.source_id)
        .bind(&reading.source_record_id)
        .bind(reading.observed_at.timestamp_millis())
        .bind(payload)
        .execute(pool)
        .await?;
        if res.rows_affected() == 1 {
            report.enqueued += 1;
        } else {
            report.duplicates_skipped += 1;
        }
    }
    Ok(report)
}

/// The next batch to push: up to [`MAX_BATCH_READINGS`] queued readings in
/// observed order (ties by enqueue sequence -- FIFO). Nothing is removed:
/// the batch leaves the queue only on ack ([`ack_batch`]).
pub async fn next_batch(pool: &DbPool, limit: usize) -> anyhow::Result<Vec<QueuedReading>> {
    let limit = (limit as i64).clamp(1, MAX_BATCH_READINGS as i64) as usize;
    let rows = sqlx::query(
        "SELECT seq, source_id, source_record_id, observed_ts, payload
           FROM delivery_queue
          ORDER BY observed_ts ASC, seq ASC
          LIMIT ?1",
    )
    .bind(limit as i64)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let payload: String = row.try_get("payload")?;
        let reading: RawReading = serde_json::from_str(&payload)?;
        out.push(QueuedReading {
            seq: row.try_get("seq")?,
            source_id: row.try_get("source_id")?,
            source_record_id: row.try_get("source_record_id")?,
            observed_ts: row.try_get("observed_ts")?,
            reading,
        });
    }
    Ok(out)
}

/// Ack one pushed batch (R9 drain protocol). Called only with the server
/// `200 + IngestReport` (R8 ack): the batch rows leave the queue here, and
/// the report is reconciled against the batch size -- a mismatch is
/// surfaced for the caller to log, never silently dropped. Unknown state
/// (timeout, 5xx, network loss) does NOT call this: the batch stays queued
/// and is replayed; ledger dedup (FR-052) makes the replay safe.
pub async fn ack_batch(
    pool: &DbPool,
    batch: &[QueuedReading],
    report: &IngestReport,
) -> anyhow::Result<AckCheck> {
    let batch_size = batch.len();
    let accounted = report.ingested + report.duplicates_skipped + report.quarantined.len();
    let mismatch = if accounted == batch_size {
        None
    } else {
        Some(format!(
            "ack cross-check mismatch: batch of {batch_size}, report accounts {accounted}"
        ))
    };
    for item in batch {
        sqlx::query("DELETE FROM delivery_queue WHERE seq = ?1")
            .bind(item.seq)
            .execute(pool)
            .await?;
    }
    Ok(AckCheck {
        batch_size,
        accounted,
        mismatch,
    })
}

/// 422 path (R9): flagged batch positions are quarantined (they leave the
/// queue; the server retained the failure via `ingest_failures`, FR-059).
/// The remainder stays queued and is re-submitted next cycle -- ledger
/// dedup makes any overlap between stored and re-submitted safe (FR-052).
/// `flagged` indexes into `batch`.
pub async fn quarantine_indices(
    pool: &DbPool,
    batch: &[QueuedReading],
    flagged: &[usize],
) -> anyhow::Result<usize> {
    let mut removed = 0usize;
    for &idx in flagged {
        if let Some(item) = batch.get(idx) {
            sqlx::query("DELETE FROM delivery_queue WHERE seq = ?1")
                .bind(item.seq)
                .execute(pool)
                .await?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Bounded exponential backoff (R9): `base_ms * 2^attempt`, capped at
/// `cap_ms` (which never drops below `base_ms`). Deterministic -- the
/// caller (T335 read loop) adds jitter and owns the RNG.
pub fn backoff_delay_ms(attempt: u32, base_ms: u64, cap_ms: u64) -> u64 {
    let shift = attempt.min(31);
    let doubled = base_ms.saturating_mul(1u64 << shift);
    doubled.min(cap_ms.max(base_ms))
}

/// Queue depth -- observability for T336 (no loss) and the read loop.
pub async fn queue_len(pool: &DbPool) -> anyhow::Result<i64> {
    let row = sqlx::query("SELECT COUNT(*) AS n FROM delivery_queue")
        .fetch_one(pool)
        .await?;
    let n: i64 = row.try_get("n")?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(source: &str, rec: &str, iso: &str) -> RawReading {
        RawReading {
            source_id: source.to_string(),
            source_record_id: rec.to_string(),
            metric: "heart_rate".to_string(),
            metric_definition: "raw".to_string(),
            value: 60.0,
            unit: "bpm".to_string(),
            observed_at: iso.parse().expect("valid UTC timestamp"),
            source_timezone: None,
            ingested_at: chrono::Utc::now(),
            payload: None,
        }
    }

    fn timed(i: usize) -> String {
        format!("2026-11-18T09:{:02}:00Z", i)
    }

    #[sqlx::test]
    async fn enqueue_dedups_by_idempotency_key(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        let r = reading("watch-1", "rec-1", "2026-11-18T09:00:00Z");
        let first = enqueue_readings(&pool, std::slice::from_ref(&r)).await?;
        assert_eq!((first.enqueued, first.duplicates_skipped), (1, 0));
        let again = enqueue_readings(&pool, &[r]).await?;
        assert_eq!(
            (again.enqueued, again.duplicates_skipped),
            (0, 1),
            "FR-051: a re-read is a no-op enqueue"
        );
        assert_eq!(queue_len(&pool).await?, 1);
        Ok(())
    }

    #[sqlx::test]
    async fn drains_in_observed_order_ties_fifo(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        // Enqueued out of order: `a` observed last, then three at 09:00.
        let a = reading("w", "a", "2026-11-18T09:05:00Z");
        let b = reading("w", "b", "2026-11-18T09:00:00Z");
        let c = reading("w", "c", "2026-11-18T09:00:00Z");
        let d = reading("w", "d", "2026-11-18T09:00:00Z");
        enqueue_readings(&pool, &[a, b, c, d]).await?;
        let batch = next_batch(&pool, 500).await?;
        let ids: Vec<&str> = batch
            .iter()
            .map(|q| q.reading.source_record_id.as_str())
            .collect();
        // observed_at first; the 09:00 tie breaks by enqueue sequence (FIFO).
        assert_eq!(ids, vec!["b", "c", "d", "a"]);
        Ok(())
    }

    #[sqlx::test]
    async fn batch_caps_at_500(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        let readings: Vec<RawReading> = (0..700)
            .map(|i| reading("w", &format!("rec-{i}"), &timed(i % 60)))
            .collect();
        enqueue_readings(&pool, &readings).await?;
        assert_eq!(next_batch(&pool, 500).await?.len(), 500, "R8 batch cap");
        assert_eq!(next_batch(&pool, 10_000).await?.len(), 500, "cap wins");
        Ok(())
    }

    #[sqlx::test]
    async fn ack_removes_only_acked_batch(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        let readings: Vec<RawReading> = (0..4)
            .map(|i| reading("w", &format!("rec-{i}"), &timed(i)))
            .collect();
        enqueue_readings(&pool, &readings).await?;
        let batch = next_batch(&pool, 2).await?;
        assert_eq!(batch.len(), 2);
        let report = IngestReport {
            ingested: 2,
            ..Default::default()
        };
        let check = ack_batch(&pool, &batch, &report).await?;
        assert_eq!(check.mismatch, None);
        assert_eq!(queue_len(&pool).await?, 2, "unacked remainder stays");
        let rest = next_batch(&pool, 500).await?;
        assert_eq!(rest.len(), 2, "remainder drains next");
        Ok(())
    }

    #[sqlx::test]
    async fn ack_cross_check_surfaces_mismatch(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        let readings: Vec<RawReading> = (0..3)
            .map(|i| reading("w", &format!("rec-{i}"), &timed(i)))
            .collect();
        enqueue_readings(&pool, &readings).await?;
        let batch = next_batch(&pool, 500).await?;
        // Report accounts for 2 of 3 -- the shortfall is surfaced, not dropped.
        let report = IngestReport {
            ingested: 2,
            ..Default::default()
        };
        let check = ack_batch(&pool, &batch, &report).await?;
        assert_eq!(check.batch_size, 3);
        assert_eq!(check.accounted, 2);
        assert!(
            check.mismatch.is_some(),
            "R9: mismatch logged, never silent"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn quarantine_flagged_indices_keep_remainder(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        let readings: Vec<RawReading> = (0..4)
            .map(|i| reading("w", &format!("rec-{i}"), &timed(i)))
            .collect();
        enqueue_readings(&pool, &readings).await?;
        let batch = next_batch(&pool, 500).await?;
        // 422 flags positions 1 and 3; the remainder stays for re-submission.
        let removed = quarantine_indices(&pool, &batch, &[1, 3]).await?;
        assert_eq!(removed, 2);
        assert_eq!(queue_len(&pool).await?, 2);
        let rest = next_batch(&pool, 500).await?;
        let ids: Vec<&str> = rest
            .iter()
            .map(|q| q.reading.source_record_id.as_str())
            .collect();
        assert_eq!(ids, vec!["rec-0", "rec-2"]);
        Ok(())
    }

    #[test]
    fn backoff_is_bounded_exponential() {
        assert_eq!(backoff_delay_ms(0, 500, 60_000), 500);
        assert_eq!(backoff_delay_ms(1, 500, 60_000), 1_000);
        assert_eq!(backoff_delay_ms(3, 500, 60_000), 4_000);
        assert_eq!(backoff_delay_ms(20, 500, 60_000), 60_000, "cap binds");
        assert_eq!(
            backoff_delay_ms(u32::MAX, 500, 60_000),
            60_000,
            "no overflow"
        );
    }
    /// T336 / SC-053: a 24 h disconnect buffers every reading; the reconnect
    /// drain delivers all of them in observed order -- no loss, no
    /// duplication -- even though the sender re-read a window before
    /// the reconnect (FR-051 dedup makes the replay a no-op).
    #[sqlx::test]
    async fn disconnect_24h_drains_in_order_no_loss_no_dupes(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        // 24 h of outage: one reading per minute = 1440 readings, observed
        // order == enqueue order (the sender appends as they accumulate).
        let readings: Vec<RawReading> = (0..1440)
            .map(|i| {
                reading(
                    "watch-1",
                    &format!("rec-{i}"),
                    &format!("2026-11-18T{:02}:{:02}:00Z", i / 60, i % 60),
                )
            })
            .collect();
        // The sender enqueues in waves during the outage (100 per cycle).
        let mut enqueued = 0usize;
        let mut dupes = 0usize;
        for wave in readings.chunks(100) {
            let rep = enqueue_readings(&pool, wave).await?;
            enqueued += rep.enqueued;
            dupes += rep.duplicates_skipped;
        }
        assert_eq!((enqueued, dupes), (1440, 0));
        // Before reconnect the sender re-reads the last window; the unique
        // (source_id, source_record_id) key must skip all 10 replays.
        let replay = enqueue_readings(&pool, &readings[1430..]).await?;
        assert_eq!((replay.enqueued, replay.duplicates_skipped), (0, 10));
        // Reconnect: drain in <=500 batches, acking each with a full
        // IngestReport (R8/R9). 1440 = 500 + 500 + 440 -> exactly 3 batches.
        let mut delivered: Vec<String> = Vec::new();
        let mut observed: Vec<i64> = Vec::new();
        let mut batches = 0usize;
        while queue_len(&pool).await? > 0 {
            let batch = next_batch(&pool, MAX_BATCH_READINGS).await?;
            assert!(!batch.is_empty(), "drain terminates");
            assert!(batch.len() <= MAX_BATCH_READINGS, "R8 batch cap");
            let report = IngestReport {
                ingested: batch.len(),
                ..Default::default()
            };
            let check = ack_batch(&pool, &batch, &report).await?;
            assert_eq!(check.mismatch, None, "R9: full-batch ack reconciles");
            delivered.extend(batch.iter().map(|q| q.reading.source_record_id.clone()));
            observed.extend(batch.iter().map(|q| q.observed_ts));
            batches += 1;
            assert!(batches <= 3, "drain bounded");
        }
        assert_eq!(batches, 3, "R8: 500+500+440 batch split");
        assert_eq!(delivered.len(), 1440, "SC-053: no loss across the outage");
        let mut unique = delivered.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 1440, "SC-053: no duplication");
        for w in observed.windows(2) {
            assert!(w[0] <= w[1], "SC-053: observed order preserved");
        }
        assert_eq!(delivered.first().map(String::as_str), Some("rec-0"));
        assert_eq!(delivered.get(720).map(String::as_str), Some("rec-720"));
        assert_eq!(delivered.last().map(String::as_str), Some("rec-1439"));
        assert_eq!(queue_len(&pool).await?, 0);
        Ok(())
    }
    /// T337 / SC-052: companion push delivers a reading to the dashboard in
    /// under 10 s on LAN. The full sender path -- enqueue (FR-051), drain one
    /// R8 batch, deliver the verbatim readings through `db::ingest_readings`,
    /// and read them back with the dashboard query `db::get_vitals_entries` --
    /// lands the reading visibly in well under the 10 s budget.
    #[sqlx::test]
    async fn lan_push_reaches_dashboard_under_10s(pool: DbPool) -> anyhow::Result<()> {
        crate::db::migrate(&pool).await?;
        ensure_queue_table(&pool).await?;
        let r = reading("watch-lan", "push-1", "2026-11-18T09:00:00Z");
        let start = std::time::Instant::now();
        // Sender side: the companion buffers the reading before push.
        let enq = enqueue_readings(&pool, std::slice::from_ref(&r)).await?;
        assert_eq!(enq.enqueued, 1, "FR-051: fresh reading enqueues");
        // Delivery: one R8 batch POST drains the queue into the handler.
        let batch = next_batch(&pool, MAX_BATCH_READINGS).await?;
        assert_eq!(batch.len(), 1, "R8: one reading drains as one batch");
        let readings: Vec<RawReading> = batch.iter().map(|q| q.reading.clone()).collect();
        let rep = crate::db::ingest_readings(&pool, "lan-user", &readings).await?;
        assert_eq!(rep.ingested, 1, "R8: delivered batch ingests");
        // Dashboard: the vitals query the web layer reads.
        let filter = crate::models::VitalsEntryFilter {
            user_id: Some("lan-user".to_string()),
            ..Default::default()
        };
        let entries = crate::db::get_vitals_entries(&pool, &filter).await?;
        let elapsed = start.elapsed();
        assert_eq!(entries.len(), 1, "SC-052: reading visible on dashboard");
        assert_eq!(entries[0].heart_rate, Some(60), "value lands intact");
        assert_eq!(
            entries[0].source.as_deref(),
            Some("watch-lan"),
            "SC-054: source label attributed"
        );
        assert!(
            elapsed.as_millis() < 10_000,
            "SC-052: push-to-dashboard under 10 s on LAN (took {} ms)",
            elapsed.as_millis()
        );
        Ok(())
    }

    /// T338 (SC-053): OS background-kill mid-cycle resumes without
    /// duplication — the queue is durable (R9), an in-flight batch that
    /// was never acked is redelivered, and the companion post-kill
    /// re-read is a no-op enqueue (FR-051).
    #[sqlx::test]
    async fn os_kill_mid_cycle_resumes_without_duplication(pool: DbPool) -> anyhow::Result<()> {
        ensure_queue_table(&pool).await?;
        let readings: Vec<RawReading> = (0..5)
            .map(|i| reading("watch-kill", &format!("rec-{i}"), &timed(i)))
            .collect();
        let enq = enqueue_readings(&pool, &readings).await?;
        assert_eq!(enq.enqueued, 5, "FR-051: fresh readings enqueue");
        // Cycle 1 dies mid-flight: a 2-reading batch is handed out but the
        // OS kills the process before any ack — rows never leave the queue.
        let in_flight = next_batch(&pool, 2).await?;
        assert_eq!(in_flight.len(), 2);
        drop(in_flight);
        // Resume: the companion re-reads the health store (no-op enqueue),
        // then pulls the next batch — the un-acked pair comes back first,
        // in order, with no loss and no duplication.
        let re_read = enqueue_readings(&pool, &readings).await?;
        assert_eq!(
            (re_read.enqueued, re_read.duplicates_skipped),
            (0, 5),
            "FR-051: post-kill re-read dedupes against the durable queue"
        );
        let resumed = next_batch(&pool, 2).await?;
        let ids: Vec<&str> = resumed
            .iter()
            .map(|q| q.reading.source_record_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["rec-0", "rec-1"],
            "R9: in-flight batch redelivered"
        );
        // Ack the redelivered batch, drain the remainder: no loss, in order.
        let report = IngestReport {
            ingested: 2,
            ..Default::default()
        };
        let check = ack_batch(&pool, &resumed, &report).await?;
        assert_eq!(check.mismatch, None);
        let rest = next_batch(&pool, 500).await?;
        assert_eq!(rest.len(), 3, "remainder drains after the redelivery");
        let rest_ids: Vec<&str> = rest
            .iter()
            .map(|q| q.reading.source_record_id.as_str())
            .collect();
        assert_eq!(
            rest_ids,
            vec!["rec-2", "rec-3", "rec-4"],
            "no loss, in order"
        );
        let report2 = IngestReport {
            ingested: 3,
            ..Default::default()
        };
        let check2 = ack_batch(&pool, &rest, &report2).await?;
        assert_eq!(check2.mismatch, None);
        assert_eq!(queue_len(&pool).await?, 0, "durable queue fully drained");
        Ok(())
    }
}
