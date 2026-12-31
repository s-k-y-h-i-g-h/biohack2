//! File-level ingest fixture tests — spec-004 T317/T318.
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
