//! Consumption-pattern statistics — PWJ-style usage insights.
//!
//! Two duties, both deterministic and offline like the rest of the engine:
//!
//! 1. A subjective 1–5 effect rating on log entries. The rating lives in
//!    `LogEntry::custom_fields` under [`INTENSITY_KEY`], so it rides the
//!    existing JSON extension column: no schema migration, and old entries
//!    deserialize unchanged.
//! 2. Per-substance usage summaries ([`usage_patterns`]): when the user last
//!    dosed, how often they dose, how much, and how it has felt. Food is
//!    excluded (it has its own aggregation in `food.rs`); actions such as
//!    exercise and meditation are included — they are part of the protocol.
//!
//! Day/week normalisation is explicit: `doses_per_week` scales the window
//! count to a 7-day week so windows of different lengths stay comparable.

use crate::models::{ItemType, LogEntry};
use crate::safety::normalize_substance;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Key under which the subjective 1–5 effect rating is stored in
/// `LogEntry::custom_fields`.
pub const INTENSITY_KEY: &str = "intensity";

/// Attach (or replace) a 1–5 intensity rating on a log entry.
/// Ratings outside 1..=5 clamp into range; other custom_fields keys survive.
pub fn set_intensity(entry: &mut LogEntry, rating: u8) {
    let mut map = match entry.custom_fields.take() {
        Some(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    map.insert(
        INTENSITY_KEY.to_string(),
        serde_json::Value::from(rating.clamp(1, 5)),
    );
    entry.custom_fields = Some(serde_json::Value::Object(map));
}

/// Read the 1–5 intensity rating off a log entry, if one was given.
pub fn entry_intensity(entry: &LogEntry) -> Option<u8> {
    match entry.custom_fields.as_ref()? {
        serde_json::Value::Object(m) => m
            .get(INTENSITY_KEY)
            .and_then(|v| v.as_u64())
            .and_then(|v| u8::try_from(v).ok()),
        _ => None,
    }
}

/// Per-substance consumption summary derived from the log.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubstanceUsage {
    /// Display name taken from the most recent entry for the substance.
    pub substance: String,
    pub last_dose: DateTime<Utc>,
    pub days_since_last: i64,
    pub doses_in_window: usize,
    /// `doses_in_window` normalised to a 7-day week.
    pub doses_per_week: f64,
    /// Mean dose, only when every dosed entry for the substance shares one
    /// unit; mixed units report `None` rather than averageing apples and mg.
    pub avg_quantity: Option<f64>,
    pub quantity_unit: Option<String>,
    /// Mean 1–5 rating across rated entries; `None` when nothing was rated.
    pub avg_intensity: Option<f64>,
    /// Every dose ever logged for the substance, not just the window.
    pub total_doses: usize,
}

/// Deterministic consumption-pattern statistics over the log.
///
/// Entries are grouped by `normalize_substance` (case/whitespace-insensitive);
/// food entries are excluded. `window_days` sets the recency window for
/// `doses_in_window` / `doses_per_week`; `days_since_last` and `total_doses`
/// are window-independent. Results sort by most-recent dose first, with the
/// substance name as a deterministic tiebreak.
pub fn usage_patterns(
    entries: &[LogEntry],
    now: DateTime<Utc>,
    window_days: i64,
) -> Vec<SubstanceUsage> {
    let window_days = window_days.max(1);
    let cutoff = now - Duration::days(window_days);

    // Group by normalised substance, keeping the most recent entry's display
    // name and every entry for the aggregate maths.
    let mut order: Vec<String> = Vec::new();
    let mut groups: Vec<(String, Vec<&LogEntry>)> = Vec::new();
    for e in entries {
        if e.item_type == ItemType::Food {
            continue;
        }
        let key = normalize_substance(&e.name);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(e),
            None => {
                order.push(key.clone());
                groups.push((key, vec![e]));
            }
        }
    }

    let mut out: Vec<SubstanceUsage> = Vec::new();
    for (_, members) in &groups {
        // Most recent entry first (timestamps can tie; stable order keeps the
        // first-seen display name then, which is deterministic for a given log).
        let mut sorted: Vec<&LogEntry> = members.clone();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        let last = sorted[0];
        let last_dose = last.timestamp;

        let doses_in_window = members.iter().filter(|e| e.timestamp > cutoff).count();
        let doses_per_week = doses_in_window as f64 * 7.0 / window_days as f64;

        // Average dose only when every dosed entry shares one unit.
        let dosed: Vec<(f64, &str)> = members
            .iter()
            .filter_map(|e| e.quantity.map(|q| (q, e.unit.as_deref().unwrap_or(""))))
            .collect();
        let (avg_quantity, quantity_unit) = if dosed.is_empty() {
            (None, None)
        } else {
            let unit = dosed[0].1;
            if dosed.iter().all(|(_, u)| *u == unit) {
                let sum: f64 = dosed.iter().map(|(q, _)| *q).sum();
                (Some(sum / dosed.len() as f64), Some(unit.to_string()))
            } else {
                (None, None)
            }
        };

        let ratings: Vec<f64> = members
            .iter()
            .filter_map(|e| entry_intensity(e))
            .map(|r| r as f64)
            .collect();
        let avg_intensity = if ratings.is_empty() {
            None
        } else {
            Some(ratings.iter().sum::<f64>() / ratings.len() as f64)
        };

        out.push(SubstanceUsage {
            substance: last.name.clone(),
            last_dose,
            days_since_last: (now - last_dose).num_days(),
            doses_in_window,
            doses_per_week,
            avg_quantity,
            quantity_unit,
            avg_intensity,
            total_doses: members.len(),
        });
    }

    out.sort_by(|a, b| {
        b.last_dose
            .cmp(&a.last_dose)
            .then(a.substance.cmp(&b.substance))
    });
    out
}
