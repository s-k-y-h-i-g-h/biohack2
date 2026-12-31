//! spec-004 T321 / FR-056: cross-source conflict detection for vitals.
//!
//! B3: a user with both a watch and a ring sees both readings for the same
//! night - each labelled, never silently averaged. Detection is pure (no DB):
//! callers pass `VitalsEntry` rows (e.g. from `db::get_vitals_entries`) and
//! get back the conflicts to render. `db::find_vitals_conflicts` is the thin
//! async wrapper.
//!
//! Semantics:
//! - A conflict is two or more readings of the same metric, from two or more
//!   distinct sources, whose timestamps fall in one overlap window.
//! - Clustering is anchored, not chained: readings join the window of the
//!   first reading in the group (max span = window), so a 12-hour window
//!   groups "the same night" without chaining across consecutive days.
//! - Source identity is the `source` label; `None` (manually recorded rows)
//!   is its own identity. Two readings from one source are not a conflict.
//! - Values are never merged (FR-056): every reading keeps its own source,
//!   value, and timestamp, and `merged` is always false so the detail view
//!   (T322 / AC-2) can state that verbatim.
//! - Numeric metric columns only; `sleep_quality` (enum) and `custom_metrics`
//!   (free-form JSON) are out of scope for T321.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::VitalsEntry;

/// Default overlap window: 12 hours. A watch reporting resting HR at 22:00
/// and a ring at 05:00 the next morning are "the same night" (B3); a daily
/// cadence stays separate because the next night anchors a full cycle away.
pub const DEFAULT_CONFLICT_WINDOW_MINUTES: i64 = 720;

/// One reading inside a conflict - keeps its own source label, value, and
/// timestamp. Never averaged into another reading.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VitalsConflictReading {
    pub entry_id: Uuid,
    /// `None` = manually recorded row.
    pub source: Option<String>,
    pub value: f64,
    pub timestamp: DateTime<Utc>,
}

/// A surfaced conflict for one metric in one overlap window (FR-056).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VitalsConflict {
    /// Canonical metric/column name, e.g. `heart_rate`.
    pub metric: String,
    /// Timestamp of the first (oldest) reading in the window.
    pub window_start: DateTime<Utc>,
    /// Overlap window the clustering used (minutes).
    pub window_minutes: i64,
    /// Every reading, oldest first, each labelled with its source.
    pub readings: Vec<VitalsConflictReading>,
    /// Always false: the app does not merge conflicting readings (FR-056).
    /// The detail view (T322 / AC-2) states this verbatim.
    pub merged: bool,
}

type MetricGetter = fn(&VitalsEntry) -> Option<f64>;

/// Numeric vitals metrics eligible for conflict detection (T321).
fn metric_getters() -> Vec<(&'static str, MetricGetter)> {
    vec![
        ("bp_systolic", |e| e.bp_systolic.map(|v| v as f64)),
        ("bp_diastolic", |e| e.bp_diastolic.map(|v| v as f64)),
        ("heart_rate", |e| e.heart_rate.map(|v| v as f64)),
        ("weight", |e| e.weight),
        ("blood_glucose", |e| e.blood_glucose),
        ("temperature", |e| e.temperature),
        ("spo2", |e| e.spo2.map(|v| v as f64)),
        ("hrv", |e| e.hrv),
    ]
}
type Reading = (DateTime<Utc>, Option<String>, f64, Uuid);

/// Detect cross-source conflicts across `entries` (FR-056).
///
/// Pure: no DB, no I/O. Entries may be in any order. Conflicts come back
/// sorted by metric name, then window start, for deterministic rendering.
pub fn detect_vitals_conflicts(
    entries: &[VitalsEntry],
    window_minutes: i64,
) -> Vec<VitalsConflict> {
    let mut conflicts = Vec::new();
    for (metric, getter) in metric_getters() {
        let mut readings: Vec<Reading> = entries
            .iter()
            .filter_map(|e| getter(e).map(|v| (e.timestamp, e.source.clone(), v, e.id)))
            .collect();
        readings.sort_by(|a, b| a.0.cmp(&b.0));

        let mut window: Vec<&Reading> = Vec::new();
        let mut anchor: Option<DateTime<Utc>> = None;
        for reading in &readings {
            let starts_new = match anchor {
                Some(a) => (reading.0 - a).num_minutes() > window_minutes,
                None => false,
            };
            if starts_new {
                if let Some(c) = emit_conflict(metric, window_minutes, &window) {
                    conflicts.push(c);
                }
                window.clear();
            }
            if anchor.is_none() {
                anchor = Some(reading.0);
            }
            window.push(reading);
        }
        if let Some(c) = emit_conflict(metric, window_minutes, &window) {
            conflicts.push(c);
        }
    }
    conflicts.sort_by(|a, b| {
        a.metric
            .cmp(&b.metric)
            .then(a.window_start.cmp(&b.window_start))
    });
    conflicts
}

/// Build a conflict for one window iff it holds two or more distinct source
/// identities. Single-source windows and empty windows produce nothing.
fn emit_conflict(metric: &str, window_minutes: i64, window: &[&Reading]) -> Option<VitalsConflict> {
    let mut identities: Vec<Option<&str>> = Vec::new();
    for r in window {
        let id = r.1.as_deref();
        if !identities.contains(&id) {
            identities.push(id);
        }
    }
    if identities.len() < 2 {
        return None;
    }
    let readings = window
        .iter()
        .map(|r| VitalsConflictReading {
            entry_id: r.3,
            source: r.1.clone(),
            value: r.2,
            timestamp: r.0,
        })
        .collect();
    Some(VitalsConflict {
        metric: metric.to_string(),
        window_start: window.first()?.0,
        window_minutes,
        readings,
        merged: false,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn hr_entry(ts: &str, source: Option<&str>, hr: i32) -> VitalsEntry {
        VitalsEntry {
            id: Uuid::nil(),
            user_id: "u1".into(),
            timestamp: utc(ts),
            bp_systolic: None,
            bp_diastolic: None,
            heart_rate: Some(hr),
            weight: None,
            blood_glucose: None,
            temperature: None,
            spo2: None,
            hrv: None,
            sleep_quality: None,
            custom_metrics: None,
            notes: None,
            source: source.map(|s| s.to_string()),
        }
    }

    #[test]
    fn two_sources_same_night_is_a_conflict() {
        let entries = vec![
            hr_entry("2026-11-17T22:00:00Z", Some("watch-1"), 61),
            hr_entry("2026-11-18T05:00:00Z", Some("ring-1"), 58),
        ];
        let conflicts = detect_vitals_conflicts(&entries, DEFAULT_CONFLICT_WINDOW_MINUTES);
        assert_eq!(conflicts.len(), 1);
        let c = &conflicts[0];
        assert_eq!(c.metric, "heart_rate");
        assert!(!c.merged, "FR-056: conflicts are never merged");
        assert_eq!(c.readings.len(), 2);
        let sources: Vec<Option<&str>> = c.readings.iter().map(|r| r.source.as_deref()).collect();
        assert!(sources.contains(&Some("watch-1")));
        assert!(sources.contains(&Some("ring-1")));
        assert_eq!(c.window_start, utc("2026-11-17T22:00:00Z"));
        assert!(c.readings.iter().all(|r| r.value > 0.0));
    }

    #[test]
    fn different_nights_do_not_conflict() {
        let entries = vec![
            hr_entry("2026-11-17T22:00:00Z", Some("watch-1"), 61),
            hr_entry("2026-11-18T22:30:00Z", Some("ring-1"), 58),
        ];
        assert!(detect_vitals_conflicts(&entries, DEFAULT_CONFLICT_WINDOW_MINUTES).is_empty());
    }
    #[test]
    fn same_source_twice_is_not_a_conflict() {
        let entries = vec![
            hr_entry("2026-11-17T22:00:00Z", Some("watch-1"), 61),
            hr_entry("2026-11-17T23:00:00Z", Some("watch-1"), 62),
        ];
        assert!(detect_vitals_conflicts(&entries, DEFAULT_CONFLICT_WINDOW_MINUTES).is_empty());
    }

    #[test]
    fn manual_row_conflicts_with_labelled_source() {
        let entries = vec![
            hr_entry("2026-11-17T22:00:00Z", None, 61),
            hr_entry("2026-11-18T01:00:00Z", Some("watch-1"), 58),
        ];
        let conflicts = detect_vitals_conflicts(&entries, DEFAULT_CONFLICT_WINDOW_MINUTES);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].readings.len(), 2);
    }

    #[test]
    fn different_metrics_do_not_conflict() {
        let watch = hr_entry("2026-11-17T22:00:00Z", Some("watch-1"), 61);
        let mut ring = hr_entry("2026-11-17T23:00:00Z", Some("ring-1"), 60);
        ring.heart_rate = None;
        ring.weight = Some(68.2);
        assert!(
            detect_vitals_conflicts(&[watch, ring], DEFAULT_CONFLICT_WINDOW_MINUTES).is_empty()
        );
    }

    #[test]
    fn window_anchors_at_first_reading_not_chained() {
        // 00:00 watch + 11:00 ring join the first window (11h <= 12h).
        // 23:00 watch is 14h from the 00:00 anchor -> new window; chaining
        // would have swallowed it at 12h from 11:00.
        let entries = vec![
            hr_entry("2026-11-17T00:00:00Z", Some("watch-1"), 61),
            hr_entry("2026-11-17T11:00:00Z", Some("ring-1"), 58),
            hr_entry("2026-11-17T23:00:00Z", Some("watch-1"), 60),
        ];
        let conflicts = detect_vitals_conflicts(&entries, DEFAULT_CONFLICT_WINDOW_MINUTES);
        assert_eq!(
            conflicts.len(),
            1,
            "second window is single-source: not a conflict"
        );
        assert_eq!(conflicts[0].window_start, utc("2026-11-17T00:00:00Z"));
        assert_eq!(conflicts[0].readings.len(), 2);
    }
}
