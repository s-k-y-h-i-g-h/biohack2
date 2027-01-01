//! T324 (spec-004 B3): two sources report the same metric on the same night.
//
//! Persistence-level companion to the pure `conflicts::detect_vitals_conflicts`
//! unit tests: through the real SQLite path, both rows must stay visible side
//! by side, each labelled with its source and value (T320/SC-054), and the
//! conflict surface must present both readings verbatim with `merged = false`
//! (FR-056) - no averaged value anywhere presented as truth.
//
//! No `file-ingest` feature needed: entries are constructed directly.

use engine::db::{DbPool, create_vitals_entry, find_vitals_conflicts, get_vitals_entries, migrate};
use engine::models::{VitalsEntry, VitalsEntryFilter};
use uuid::Uuid;

fn utc(s: &str) -> chrono::DateTime<chrono::Utc> {
    s.parse().expect("valid UTC timestamp")
}

fn hr_entry(user_id: &str, ts: &str, source: &str, heart_rate: i32) -> VitalsEntry {
    VitalsEntry {
        id: Uuid::new_v4(),
        user_id: user_id.to_string(),
        timestamp: utc(ts),
        bp_systolic: None,
        bp_diastolic: None,
        heart_rate: Some(heart_rate),
        weight: None,
        blood_glucose: None,
        temperature: None,
        spo2: None,
        hrv: None,
        sleep_quality: None,
        custom_metrics: None,
        notes: None,
        source: Some(source.to_string()),
    }
}

/// T324: watch and ring each report resting HR the same night. Both readings
/// must persist and surface with their own labels and values; nothing is
/// averaged into a single value presented as truth.
#[sqlx::test]
async fn test_two_sources_same_night_both_visible_never_averaged(
    pool: DbPool,
) -> anyhow::Result<()> {
    migrate(&pool).await?;
    // 22:00 watch vs 23:30 ring - 90 min apart, inside the 720-min window (B3).
    let watch = hr_entry("user-1", "2026-11-17T22:00:00Z", "watch-1", 61);
    let ring = hr_entry("user-1", "2026-11-17T23:30:00Z", "ring-1", 58);
    create_vitals_entry(&pool, &watch).await?;
    create_vitals_entry(&pool, &ring).await?;

    let filter = VitalsEntryFilter {
        user_id: Some("user-1".to_string()),
        start_date: None,
        end_date: None,
    };

    // Storage layer: both rows persist side by side, labelled, verbatim.
    let rows = get_vitals_entries(&pool, &filter).await?;
    assert_eq!(rows.len(), 2, "both source rows must persist side by side");
    let mut by_source = std::collections::HashMap::new();
    for r in &rows {
        by_source.insert(r.source.clone(), r.heart_rate.expect("heart_rate set"));
    }
    assert_eq!(by_source.get(&Some("watch-1".to_string())), Some(&61));
    assert_eq!(by_source.get(&Some("ring-1".to_string())), Some(&58));

    // Conflict surface: one conflict, both readings labelled, never merged.
    let conflicts = find_vitals_conflicts(&pool, &filter, 720).await?;
    assert_eq!(
        conflicts.len(),
        1,
        "same-night two-source overlap = one conflict"
    );
    let c = &conflicts[0];
    assert_eq!(c.metric, "heart_rate");
    assert!(!c.merged, "FR-056: conflicting readings are never merged");
    assert_eq!(c.readings.len(), 2);
    let values: Vec<f64> = c.readings.iter().map(|r| r.value).collect();
    assert!(
        values.contains(&61.0) && values.contains(&58.0),
        "each reading keeps its verbatim value"
    );
    assert!(
        !values.contains(&59.5),
        "no averaged value presented as truth (FR-056)"
    );
    let sources: Vec<Option<&str>> = c.readings.iter().map(|r| r.source.as_deref()).collect();
    assert!(sources.contains(&Some("watch-1")));
    assert!(sources.contains(&Some("ring-1")));
    Ok(())
}
