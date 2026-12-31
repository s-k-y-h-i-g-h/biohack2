use engine::conflicts::{VitalsConflict, VitalsConflictReading};
use leptos::prelude::*;

/// Display label for a canonical metric name (T322 detail view).
pub fn metric_label(metric: &str) -> String {
    match metric {
        "bp_systolic" => "Blood pressure (systolic)",
        "bp_diastolic" => "Blood pressure (diastolic)",
        "heart_rate" => "Heart rate",
        "weight" => "Weight",
        "blood_glucose" => "Blood glucose",
        "temperature" => "Temperature",
        "spo2" => "SpO2",
        "hrv" => "HRV",
        other => other,
    }
    .to_string()
}

/// Unit suffix for display; empty when the metric carries no fixed unit.
pub fn metric_unit(metric: &str) -> &'static str {
    match metric {
        "weight" => "kg",
        "temperature" => "\u{00b0}C",
        "spo2" => "%",
        _ => "",
    }
}

fn format_value(metric: &str, value: f64) -> String {
    let unit = metric_unit(metric);
    if unit.is_empty() {
        format!("{value}")
    } else {
        format!("{value}{unit}")
    }
}

fn format_ts(ts: chrono::DateTime<chrono::Utc>) -> String {
    ts.with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// Conflict detail view (T322 / spec-004 B3 + AC-2): every reading in a
/// cross-source conflict keeps its own source label, value, and timestamp;
/// the view states that the app does NOT merge them — no averaged value is
/// presented as truth (FR-056).
#[component]
pub fn VitalsConflictView(conflicts: Signal<Vec<VitalsConflict>>) -> impl IntoView {
    view! {
        <div class="vitals-conflicts">
            {move || {
                let conflicts = conflicts.get();
                if conflicts.is_empty() {
                    return view! {
                        <p class="empty-state">"No cross-source conflicts."</p>
                    }
                    .into_any();
                }
                conflicts
                    .into_iter()
                    .map(|c| {
                        let label = metric_label(&c.metric);
                        let start = format_ts(c.window_start);
                        let window = c.window_minutes;
                        view! {
                            <div class="conflict-card">
                                <div class="conflict-head">
                                    <span class="conflict-metric">{label}</span>
                                    <span class="note-timestamp">
                                        {format!("overlap window ({window} min) starting {start}")}
                                    </span>
                                </div>
                                <p class="conflict-not-merged">
                                    "Not merged \u{2014} each source keeps its own value."
                                </p>
                                <div class="conflict-readings">
                                    {c.readings
                                        .into_iter()
                                        .map(move |r| reading_row(&c.metric, &r))
                                        .collect_view()}
                                </div>
                            </div>
                        }
                    })
                    .collect_view()
                    .into_any()
            }}
        </div>
    }
}

fn reading_row(metric: &str, r: &VitalsConflictReading) -> impl IntoView + use<> {
    let ts = format_ts(r.timestamp);
    let source = r.source.clone().filter(|s| !s.trim().is_empty());
    let value = format_value(metric, r.value);
    view! {
        <div class="conflict-reading">
            <span class="note-timestamp">{ts}</span>
            <span class="conflict-value">{value}</span>
            {source.map(|s| view! { <span class="vital-source">{s}</span> })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_labels_are_human_readable() {
        assert_eq!(metric_label("heart_rate"), "Heart rate");
        assert_eq!(metric_label("spo2"), "SpO2");
        assert_eq!(metric_label("custom_metric"), "custom_metric");
    }

    #[test]
    fn metric_units_match_dashboard_conventions() {
        assert_eq!(metric_unit("weight"), "kg");
        assert_eq!(metric_unit("temperature"), "\u{00b0}C");
        assert_eq!(metric_unit("spo2"), "%");
        assert_eq!(metric_unit("heart_rate"), "");
    }

    #[test]
    fn formatted_value_carries_unit() {
        assert_eq!(format_value("weight", 82.5), "82.5kg");
        assert_eq!(format_value("heart_rate", 72.0), "72");
    }
}
