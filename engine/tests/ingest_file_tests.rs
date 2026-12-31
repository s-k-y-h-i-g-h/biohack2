//! File-level ingest fixture tests — spec-004 T317/T318/T319.
//!
//! Real-format sample files (`engine/tests/fixtures/`) run through the generic
//! column contract (`parse_generic_csv` / `parse_generic_json`) into the
//! database and must produce exactly the expected `VitalsEntry` rows — no
//! network, no device. T318 adds the SC-051 guarantee: the same fixture
//! re-ingested is a full no-op.
#![cfg(feature = "file-ingest")]

use engine::db::{DbPool, migrate};
use engine::ingest::generic::{parse_generic_csv, parse_generic_json};
use engine::models::VitalsEntryFilter;

/// Fixed "now" for deterministic parses; dedupe keys come from the fixture's
/// `record_id` column, never from the clock.
fn now() -> chrono::DateTime<chrono::Utc> {
    utc("2026-11-18T12:00:00Z")
}

fn utc(s: &str) -> chrono::DateTime<chrono::Utc> {
    s.parse().expect("valid UTC timestamp")
}

fn fixture(name: &str) -> String {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
    std::fs::read_to_string(format!("{dir}{name}"))
        .unwrap_or_else(|e| panic!("fixture {name} unreadable: {e}"))
}

// ── T317: real-format sample file → expected VitalsEntry rows ───────────────

#[sqlx::test]
async fn test_csv_fixture_produces_expected_vitals_rows(pool: DbPool) -> anyhow::Result<()> {
    migrate(&pool).await?;
    let outcome = parse_generic_csv("watch-1", &fixture("ingest_sample.csv"), now());
    assert!(
        outcome.failures.is_empty(),
        "unexpected parse failures: {:?}",
        outcome.failures
    );
    assert_eq!(outcome.readings.len(), 5);
    assert_eq!(outcome.records_seen, 6, "CSV: header line + 5 records");

    let rep = engine::db::ingest_readings(&pool, "u1", &outcome.readings).await?;
    assert_eq!(rep.ingested, 5);
    assert_eq!(
        rep.vitals_rows, 2,
        "two distinct moments merge into two rows"
    );
    assert_eq!(
        rep.custom_metrics, 0,
        "rmssd + body_weight are native columns"
    );
    assert!(rep.quarantined.is_empty());

    let rows = engine::db::get_vitals_entries(&pool, &VitalsEntryFilter::default()).await?;
    assert_eq!(rows.len(), 2);
    let morning = rows
        .iter()
        .find(|r| r.timestamp == utc("2026-11-17T05:00:00Z"))
        .expect("07:00+02:00 must land as 05:00Z");
    assert_eq!(morning.heart_rate, Some(62));
    assert_eq!(morning.bp_systolic, Some(118));
    assert_eq!(morning.bp_diastolic, Some(76));
    let early = rows
        .iter()
        .find(|r| r.timestamp == utc("2026-11-17T04:30:00Z"))
        .expect("06:30+02:00 must land as 04:30Z");
    assert!(
        (early.weight.unwrap() - 68.0388555).abs() < 1e-6,
        "lb must normalise to kg"
    );
    assert_eq!(early.hrv, Some(42.0));
    Ok(())
}

#[sqlx::test]
async fn test_json_fixture_produces_expected_vitals_rows(pool: DbPool) -> anyhow::Result<()> {
    migrate(&pool).await?;
    let outcome = parse_generic_json("scale-1", &fixture("ingest_sample.json"), now());
    assert!(
        outcome.failures.is_empty(),
        "unexpected parse failures: {:?}",
        outcome.failures
    );
    assert_eq!(outcome.readings.len(), 2);
    assert_eq!(outcome.records_seen, 2, "JSON: 1-based item index");

    let rep = engine::db::ingest_readings(&pool, "u1", &outcome.readings).await?;
    assert_eq!(rep.ingested, 2);
    assert_eq!(
        rep.custom_metrics, 1,
        "unspecified definition routes to custom_metrics"
    );
    assert_eq!(rep.vitals_rows, 1, "same moment merges into one row");

    let rows = engine::db::get_vitals_entries(&pool, &VitalsEntryFilter::default()).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].spo2, Some(98));
    let custom = rows[0]
        .custom_metrics
        .clone()
        .expect("custom metrics present");
    assert_eq!(custom["skin_temperature:unspecified"]["value"], 34.2);
    assert_eq!(
        custom["skin_temperature:unspecified"]["definition"],
        "unspecified"
    );
    Ok(())
}

// ── T318 / SC-051: fixture re-ingested twice is a full no-op ────────────────

#[sqlx::test]
async fn test_csv_fixture_reingest_is_idempotent(pool: DbPool) -> anyhow::Result<()> {
    migrate(&pool).await?;
    let text = fixture("ingest_sample.csv");

    let first = parse_generic_csv("watch-1", &text, now());
    let rep1 = engine::db::ingest_readings(&pool, "u1", &first.readings).await?;
    assert_eq!(rep1.ingested, 5);

    let second = parse_generic_csv("watch-1", &text, now());
    assert_eq!(
        second.readings.len(),
        5,
        "re-parse must yield the same records"
    );
    let rep2 = engine::db::ingest_readings(&pool, "u1", &second.readings).await?;
    assert_eq!(rep2.ingested, 0, "SC-051: nothing new on re-ingest");
    assert_eq!(rep2.duplicates_skipped, 5);
    assert_eq!(rep2.vitals_rows, 0);

    let rows = engine::db::get_vitals_entries(&pool, &VitalsEntryFilter::default()).await?;
    assert_eq!(rows.len(), 2, "re-ingest must not duplicate rows");
    Ok(())
}

// ── T319 / SC-050: a day of export data visible in the vitals dashboard ─────
// offline in under 30 s. The dashboard read path is `get_vitals_entries`
// (user-scoped, date-ranged, newest first) — the same call the server vitals
// endpoint serves. No network, no device: a generated day of watch-export
// data through the generic column contract.

/// One full local day (2026-11-17, Europe/Kyiv, +02:00) of watch-export data
/// in the generic CSV column contract: heart_rate every 5 minutes (288
/// records), hourly HRV rmssd (24), four SpO2 spot checks. Deterministic
/// values; every hrv/spot moment coincides with a heart_rate moment, so the
/// day merges into exactly 288 distinct vitals moments.
fn day_export_csv() -> String {
    let mut out = String::with_capacity(20 * 1024);
    out.push_str("timestamp,metric,value,unit,timezone,definition,record_id\n");
    for m in 0..288 {
        let hh = m / 12;
        let mm = (m % 12) * 5;
        let hr = 55 + (m % 30); // 55-84 bpm: plausible resting-to-active
        out.push_str(&format!(
            "2026-11-17T{hh:02}:{mm:02}:00+02:00,heart_rate,{hr},bpm,Europe/Kyiv,instantaneous,hr-day-{m:03}\n"
        ));
    }
    for h in 0..24 {
        let hrv = 40 + (h % 12); // 40-51 ms rmssd
        out.push_str(&format!(
            "2026-11-17T{h:02}:00:00+02:00,hrv,{hrv},ms,Europe/Kyiv,rmssd,hrv-day-{h:02}\n"
        ));
    }
    for (i, h) in [3, 9, 15, 21].into_iter().enumerate() {
        out.push_str(&format!(
            "2026-11-17T{h:02}:30:00+02:00,spo2,98,%,Europe/Kyiv,pulse_oximetry,ox-day-{i}\n"
        ));
    }
    out
}

#[sqlx::test]
async fn test_day_of_export_visible_in_vitals_under_30s(pool: DbPool) -> anyhow::Result<()> {
    migrate(&pool).await?;
    let csv = day_export_csv();

    // SC-050 budget: export file -> visible in the vitals dashboard, offline.
    let t0 = std::time::Instant::now();
    let outcome = parse_generic_csv("watch-day", &csv, now());
    assert!(
        outcome.failures.is_empty(),
        "unexpected parse failures: {:?}",
        outcome.failures
    );
    assert_eq!(outcome.readings.len(), 316);

    let rep = engine::db::ingest_readings(&pool, "u1", &outcome.readings).await?;
    assert_eq!(rep.ingested, 316);
    assert_eq!(rep.vitals_rows, 288, "288 distinct moments, each merged");
    assert_eq!(
        rep.custom_metrics, 0,
        "hrv:rmssd and spo2 are native columns"
    );
    assert!(rep.quarantined.is_empty());

    // The dashboard read path: one user, one UTC day spanning the local day
    // (00:00+02:00 = 22:00Z the previous day), newest first.
    let day = VitalsEntryFilter {
        user_id: Some("u1".to_string()),
        start_date: Some(utc("2026-11-6T22:00:00Z")),
        end_date: Some(utc("2026-11-17T22:00:00Z")),
    };
    let rows = engine::db::get_vitals_entries(&pool, &day).await?;
    let elapsed = t0.elapsed();

    assert_eq!(rows.len(), 288, "every moment of the day is visible");
    assert!(
        rows.iter().all(|r| r.heart_rate.is_some()),
        "no moment lost its heart_rate"
    );
    assert_eq!(
        rows[0].timestamp,
        utc("2026-11-17T21:55:00Z"),
        "dashboard shows the newest moment first (23:55+02:00)"
    );
    assert!(
        elapsed.as_secs() < 30,
        "SC-050 budget blown: {:?} > 30 s",
        elapsed
    );
    Ok(())
}

// ── T320: every ingested row carries its source label (SC-054) ──────────────

#[sqlx::test]
async fn test_ingested_rows_carry_source_label(pool: DbPool) -> anyhow::Result<()> {
    migrate(&pool).await?;
    // No registered source record: rows fall back to the raw source id.
    let outcome = parse_generic_csv("watch-1", &fixture("ingest_sample.csv"), now());
    let rep = engine::db::ingest_readings(&pool, "u1", &outcome.readings).await?;
    assert_eq!(rep.ingested, 5);
    let rows = engine::db::get_vitals_entries(&pool, &VitalsEntryFilter::default()).await?;
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(
            r.source.as_deref(),
            Some("watch-1"),
            "unlabelled source falls back to the source id"
        );
    }

    // A registered source with a device label: the label wins (FR-051).
    let ts = now();
    engine::db::upsert_ingest_sources(
        &pool,
        &[engine::ingest::IngestSource {
            id: "garmin-1".to_string(),
            kind: engine::ingest::SourceKind::File,
            device_label: Some("Garmin Export".to_string()),
            platform: None,
            first_seen: ts,
            last_seen: ts,
        }],
    )
    .await?;
    let outcome2 = parse_generic_csv("garmin-1", &fixture("ingest_sample.csv"), now());
    engine::db::ingest_readings(&pool, "u1", &outcome2.readings).await?;
    let rows2 = engine::db::get_vitals_entries(&pool, &VitalsEntryFilter::default()).await?;
    assert_eq!(rows2.len(), 4, "second source adds its own rows (FR-056)");
    let labelled = rows2
        .iter()
        .filter(|r| r.source.as_deref() == Some("Garmin Export"))
        .count();
    assert_eq!(labelled, 2, "labelled source rows carry the device label");
    Ok(())
}
