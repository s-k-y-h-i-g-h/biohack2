//! Gap visibility (T323 / B3 / AC-3) — spec 004 wearable ingest.
//!
//! A disconnected source must render as a gap, never a fill: the UI marks
//! the span without readings explicitly instead of carrying the last known
//! value forward or interpolating across the silence. FR-056's no-merge
//! discipline applied to time — absence of data stays visible as absence.
//!
//! - Source identity is the `source` label; `None` (manually recorded rows,
//!   or blank labels) is its own identity, matching `conflicts`.
//! - A source is disconnected when its newest reading is strictly older than
//!   `stale_after` before `now`; its gap span is `[last_seen, now]`.
//! - Connected sources produce no gap — nothing to mark, nothing to fill.
//! - Derived purely from entries: local storage carries no source ledger,
//!   so the ledger's `last_seen` is not consulted here.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::models::VitalsEntry;

/// Default staleness horizon: 36h covers a nightly wearable cycle plus one
/// fully missed night (B3 night semantics). Older than this = disconnected.
pub const DEFAULT_STALE_AFTER_HOURS: i64 = 36;

/// The span the UI must render as a gap for a disconnected source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GapSpan {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// Per-source coverage of the recorded history (T323 / AC-3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCoverage {
    /// `None` = manually recorded rows (own identity, per `conflicts`).
    pub source: Option<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub reading_count: usize,
    /// True when `last_seen` is strictly older than `stale_after` before `now`.
    pub disconnected: bool,
    /// `[last_seen, now]` for a disconnected source; `None` otherwise.
    pub gap: Option<GapSpan>,
}

/// Compute per-source coverage of `entries` relative to `now`.
///
/// Blank/whitespace-only labels normalise to the manual identity (`None`).
/// Ordered by `last_seen` descending — most recently heard source first.
pub fn compute_coverage(
    entries: &[VitalsEntry],
    now: DateTime<Utc>,
    stale_after_hours: i64,
) -> Vec<SourceCoverage> {
    let stale_secs = stale_after_hours.saturating_mul(3600);
    let mut spans: Vec<(Option<String>, DateTime<Utc>, DateTime<Utc>, usize)> = Vec::new();
    for e in entries {
        let label: Option<String> = e
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match spans.iter_mut().find(|(id, _, _, _)| *id == label) {
            Some((_, first, last, count)) => {
                if e.timestamp < *first {
                    *first = e.timestamp;
                }
                if e.timestamp > *last {
                    *last = e.timestamp;
                }
                *count += 1;
            }
            None => spans.push((label, e.timestamp, e.timestamp, 1)),
        }
    }
    let mut coverage: Vec<SourceCoverage> = spans
        .into_iter()
        .map(|(source, first_seen, last_seen, reading_count)| {
            let disconnected = now.signed_duration_since(last_seen).num_seconds() > stale_secs;
            let gap = disconnected.then(|| GapSpan {
                start: last_seen,
                end: now,
            });
            SourceCoverage {
                source,
                first_seen,
                last_seen,
                reading_count,
                disconnected,
                gap,
            }
        })
        .collect();
    coverage.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
    coverage
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn entry(ts: &str, source: Option<&str>) -> VitalsEntry {
        VitalsEntry {
            id: Uuid::nil(),
            user_id: "u1".into(),
            timestamp: utc(ts),
            bp_systolic: None,
            bp_diastolic: None,
            heart_rate: Some(60),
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
    fn disconnected_source_yields_a_gap_not_a_fill() {
        let entries = vec![
            entry("2026-12-20T22:00:00Z", Some("watch-1")),
            entry("2026-12-27T22:00:00Z", Some("watch-1")),
        ];
        let now = utc("2027-01-01T12:00:00Z");
        let cov = compute_coverage(&entries, now, DEFAULT_STALE_AFTER_HOURS);
        assert_eq!(cov.len(), 1);
        let c = &cov[0];
        assert_eq!(c.source.as_deref(), Some("watch-1"));
        assert!(c.disconnected, "AC-3: stale source is disconnected");
        let gap = c.gap.as_ref().expect("AC-3: gap present, never a fill");
        assert_eq!(gap.start, utc("2026-12-27T22:00:00Z"));
        assert_eq!(gap.end, now);
        assert_eq!(c.reading_count, 2);
        assert_eq!(c.first_seen, utc("2026-12-20T22:00:00Z"));
    }

    #[test]
    fn connected_source_has_no_gap() {
        let entries = vec![entry("2027-01-01T09:00:00Z", Some("ring-1"))];
        let now = utc("2027-01-01T12:00:00Z");
        let cov = compute_coverage(&entries, now, DEFAULT_STALE_AFTER_HOURS);
        assert_eq!(cov.len(), 1);
        assert!(!cov[0].disconnected);
        assert!(cov[0].gap.is_none(), "connected source: nothing to mark");
    }

    #[test]
    fn boundary_exactly_stale_is_still_connected() {
        // Exactly 36h old: strictly-older required, so still connected.
        let entries = vec![entry("2026-12-31T00:00:00Z", Some("watch-1"))];
        let now = utc("2027-01-01T12:00:00Z");
        let cov = compute_coverage(&entries, now, DEFAULT_STALE_AFTER_HOURS);
        assert!(!cov[0].disconnected);
        assert!(cov[0].gap.is_none());
    }

    #[test]
    fn blank_and_none_labels_share_the_manual_identity() {
        let entries = vec![
            entry("2027-01-01T09:00:00Z", None),
            entry("2027-01-01T10:00:00Z", Some("   ")),
        ];
        let now = utc("2027-01-01T12:00:00Z");
        let cov = compute_coverage(&entries, now, DEFAULT_STALE_AFTER_HOURS);
        assert_eq!(cov.len(), 1);
        assert_eq!(cov[0].source, None);
        assert_eq!(cov[0].reading_count, 2);
    }

    #[test]
    fn two_sources_keep_separate_coverage() {
        let entries = vec![
            entry("2026-12-20T22:00:00Z", Some("watch-1")),
            entry("2027-01-01T09:00:00Z", Some("ring-1")),
        ];
        let now = utc("2027-01-01T12:00:00Z");
        let cov = compute_coverage(&entries, now, DEFAULT_STALE_AFTER_HOURS);
        assert_eq!(cov.len(), 2);
        // Ordered most-recently-heard first.
        assert_eq!(cov[0].source.as_deref(), Some("ring-1"));
        assert!(!cov[0].disconnected);
        assert_eq!(cov[1].source.as_deref(), Some("watch-1"));
        assert!(cov[1].disconnected);
        assert!(cov[1].gap.is_some());
    }

    #[test]
    fn empty_history_produces_no_coverage() {
        let cov = compute_coverage(&[], utc("2027-01-01T12:00:00Z"), DEFAULT_STALE_AFTER_HOURS);
        assert!(cov.is_empty());
    }
}
