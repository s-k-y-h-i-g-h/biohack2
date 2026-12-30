//! Usage-pattern + intensity-rating tests (PWJ-inspired feature).

use chrono::{DateTime, Duration, Utc};
use engine::models::{ItemType, LogEntry};
use engine::usage::{INTENSITY_KEY, entry_intensity, set_intensity, usage_patterns};

/// All helpers anchor on an explicit `now` so tests control day boundaries
/// exactly — capturing Utc::now() inside the helper drifts microseconds past
/// the test's own `now` and floors `num_days()` low.
fn make_log_at(now: DateTime<Utc>, name: &str, item_type: ItemType, days_ago: i64) -> LogEntry {
    LogEntry {
        id: uuid::Uuid::new_v4(),
        user_id: "test".to_string(),
        item_type,
        item_id: None,
        name: name.to_string(),
        quantity: None,
        unit: None,
        route: None,
        timestamp: now - Duration::days(days_ago),
        stack_id: None,
        notes: None,
        acknowledged_interaction: false,
        custom_fields: None,
    }
}

fn dosed_at(now: DateTime<Utc>, name: &str, qty: f64, unit: &str, days_ago: i64) -> LogEntry {
    let mut e = make_log_at(now, name, ItemType::Supplement, days_ago);
    e.quantity = Some(qty);
    e.unit = Some(unit.to_string());
    e
}

// ── Intensity rating round-trip ──────────────────────────────────────────────

#[test]
fn intensity_round_trips_through_custom_fields() {
    let mut e = make_log_at(Utc::now(), "Caffeine", ItemType::Supplement, 0);
    assert_eq!(entry_intensity(&e), None, "fresh entry has no rating");
    set_intensity(&mut e, 4);
    assert_eq!(entry_intensity(&e), Some(4));
    // the rating is a plain JSON number under the documented key
    let v = e.custom_fields.as_ref().unwrap();
    assert_eq!(v[INTENSITY_KEY], serde_json::json!(4));
}

#[test]
fn intensity_clamps_out_of_range_and_preserves_other_keys() {
    let mut e = make_log_at(Utc::now(), "Caffeine", ItemType::Supplement, 0);
    e.custom_fields = Some(serde_json::json!({"source": "manual"}));
    set_intensity(&mut e, 9);
    assert_eq!(entry_intensity(&e), Some(5), "above-range clamps to 5");
    assert_eq!(e.custom_fields.as_ref().unwrap()["source"], "manual");
    set_intensity(&mut e, 0);
    assert_eq!(entry_intensity(&e), Some(1), "below-range clamps to 1");
}

#[test]
fn intensity_ignores_non_object_custom_fields() {
    let mut e = make_log_at(Utc::now(), "Caffeine", ItemType::Supplement, 0);
    e.custom_fields = Some(serde_json::json!([1, 2, 3]));
    set_intensity(&mut e, 3);
    assert_eq!(
        entry_intensity(&e),
        Some(3),
        "array custom_fields replaced by object"
    );
}

// ── Usage patterns ───────────────────────────────────────────────────────────

#[test]
fn usage_patterns_single_dose_stats() {
    let now = Utc::now();
    let entries = vec![dosed_at(now, "Caffeine", 100.0, "mg", 3)];
    let p = usage_patterns(&entries, now, 30);
    assert_eq!(p.len(), 1);
    let u = &p[0];
    assert_eq!(u.substance, "Caffeine");
    assert_eq!(u.days_since_last, 3);
    assert_eq!(u.doses_in_window, 1);
    assert_eq!(u.total_doses, 1);
    assert!((u.doses_per_week - 7.0 / 30.0).abs() < 1e-9);
    assert_eq!(u.avg_quantity, Some(100.0));
    assert_eq!(u.quantity_unit.as_deref(), Some("mg"));
    assert_eq!(u.avg_intensity, None);
}

#[test]
fn usage_patterns_weekly_normalisation() {
    let now = Utc::now();
    // 7 doses in 7 days -> exactly 1 per day -> 7 per week
    let entries: Vec<LogEntry> = (0..7)
        .map(|i| dosed_at(now, "Ashwagandha", 500.0, "mg", i))
        .collect();
    let p = usage_patterns(&entries, now, 7);
    assert_eq!(p.len(), 1);
    assert!(
        (p[0].doses_per_week - 7.0).abs() < 1e-9,
        "got {}",
        p[0].doses_per_week
    );
    assert_eq!(p[0].doses_in_window, 7);
    // a 30-day window dilutes the same log
    let p30 = usage_patterns(&entries, now, 30);
    assert!((p30[0].doses_per_week - 7.0 * 7.0 / 30.0).abs() < 1e-9);
}

#[test]
fn usage_patterns_mixed_units_report_no_average() {
    let now = Utc::now();
    let entries = vec![
        dosed_at(now, "Vitamin D3", 5000.0, "IU", 2),
        dosed_at(now, "Vitamin D3", 2.0, "mcg", 5),
    ];
    let p = usage_patterns(&entries, now, 30);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].avg_quantity, None, "mixed units must not average");
    assert_eq!(p[0].quantity_unit, None);
    assert_eq!(p[0].total_doses, 2);
}

#[test]
fn usage_patterns_same_unit_averages() {
    let now = Utc::now();
    let entries = vec![
        dosed_at(now, "Magnesium", 200.0, "mg", 1),
        dosed_at(now, "Magnesium", 400.0, "mg", 4),
    ];
    let p = usage_patterns(&entries, now, 30);
    assert_eq!(p[0].avg_quantity, Some(300.0));
    assert_eq!(p[0].quantity_unit.as_deref(), Some("mg"));
}

#[test]
fn usage_patterns_average_intensity() {
    let now = Utc::now();
    let mut a = dosed_at(now, "L-Theanine", 200.0, "mg", 2);
    set_intensity(&mut a, 4);
    let mut b = dosed_at(now, "L-Theanine", 200.0, "mg", 6);
    set_intensity(&mut b, 2);
    let c = dosed_at(now, "L-Theanine", 200.0, "mg", 9); // unrated
    let p = usage_patterns(&[a, b, c], now, 30);
    assert_eq!(p[0].avg_intensity, Some(3.0));
    assert_eq!(p[0].total_doses, 3, "unrated entries still count as doses");
}

#[test]
fn usage_patterns_excludes_food_groups_by_normalised_name() {
    let now = Utc::now();
    let mut entries = vec![
        dosed_at(now, "Caffeine", 100.0, "mg", 1),
        make_log_at(now, "Coffee", ItemType::Food, 1),
        dosed_at(now, "caffeine ", 50.0, "mg", 4), // whitespace variant, same substance
    ];
    // display name comes from the most recent entry
    let p = usage_patterns(&entries, now, 30);
    assert_eq!(p.len(), 1, "food excluded; caffeine variants grouped");
    assert_eq!(p[0].substance, "Caffeine");
    assert_eq!(p[0].total_doses, 2);
    assert_eq!(p[0].avg_quantity, Some(75.0));
    let _ = &mut entries;
}

#[test]
fn usage_patterns_window_excludes_old_doses_from_counts() {
    let now = Utc::now();
    let entries = vec![
        dosed_at(now, "Melatonin", 1.0, "mg", 2),
        dosed_at(now, "Melatonin", 1.0, "mg", 45),
    ];
    let p = usage_patterns(&entries, now, 30);
    assert_eq!(p[0].doses_in_window, 1);
    assert_eq!(p[0].total_doses, 2, "total counts all time");
    assert_eq!(p[0].days_since_last, 2);
}

#[test]
fn usage_patterns_sorts_most_recent_first_with_name_tiebreak() {
    let now = Utc::now();
    let entries = vec![
        dosed_at(now, "Zinc", 15.0, "mg", 10),
        dosed_at(now, "Alpha", 1.0, "mg", 10),
        dosed_at(now, "Beta", 1.0, "mg", 10),
        dosed_at(now, "Fresh", 1.0, "mg", 0),
    ];
    let p = usage_patterns(&entries, now, 30);
    let names: Vec<&str> = p.iter().map(|u| u.substance.as_str()).collect();
    assert_eq!(names, vec!["Fresh", "Alpha", "Beta", "Zinc"]);
}

#[test]
fn usage_patterns_empty_log_is_empty() {
    let p = usage_patterns(&[], Utc::now(), 30);
    assert!(p.is_empty());
}

#[test]
fn usage_patterns_action_items_included() {
    let now = Utc::now();
    let entries = vec![make_log_at(now, "Cold plunge", ItemType::Action, 1)];
    let p = usage_patterns(&entries, now, 30);
    assert_eq!(p.len(), 1, "actions are part of the protocol pattern");
    assert_eq!(p[0].substance, "Cold plunge");
}
