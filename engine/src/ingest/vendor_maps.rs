//! Per-vendor field mapping tables as DATA (T314).
//!
//! A vendor export names its fields ("Heart Rate [bpm]", "HRV (ms)", ...);
//! the ingest contract speaks canonical metrics. This module is the table
//! between them: (vendor, field) -> canonical metric + definition + unit.
//! Supporting a new vendor or field is a ROW here, never a code branch.
//!
//! Seed rows cover the R1 vendor export table (research.md R1: Garmin,
//! Withings, Oura, Whoop, Fitbit; Apple Health XML is out of scope v1).
//! Extend rows as real export files are inspected; field keys are stored
//! normalised (lowercase, non-alphanumeric runs collapsed to `_`).
//!
//! Discipline: the table fills definition/unit only where the file left
//! them absent - explicit columns always win, and a miss is never a guess
//! (FR-055: "unspecified" routes to custom_metrics).

/// One mapping row: a vendor export field resolves to a canonical metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorField {
    /// Vendor key, normalised (e.g. `garmin`, `oura`).
    pub vendor: &'static str,
    /// Export field name, normalised (e.g. `heart_rate`, `hrv`).
    pub field: &'static str,
    /// Canonical metric name (lowercase snake_case).
    pub metric: &'static str,
    /// Definition text sourced from the vendor export documentation.
    pub definition: &'static str,
    /// Unit the vendor reports in; empty when the export is unitless.
    pub unit: &'static str,
}
/// Seed mapping table (T314). Lookup is a scan - order is irrelevant;
/// rows are grouped by vendor for readability. Field keys are normalised
/// forms; "Heart Rate [bpm]"-style aliases get their own rows when a real
/// export file shows them.
pub const VENDOR_FIELDS: &[VendorField] = &[
    VendorField {
        vendor: "garmin",
        field: "heart_rate",
        metric: "heart_rate",
        definition: "Heart rate in beats per minute (Garmin Connect export)",
        unit: "bpm",
    },
    VendorField {
        vendor: "garmin",
        field: "resting_heart_rate",
        metric: "resting_heart_rate",
        definition: "Resting heart rate in beats per minute (Garmin Connect export)",
        unit: "bpm",
    },
    VendorField {
        vendor: "garmin",
        field: "steps",
        metric: "steps",
        definition: "Step count for the day (Garmin Connect export)",
        unit: "",
    },
    VendorField {
        vendor: "garmin",
        field: "temperature",
        metric: "temperature",
        definition: "Body temperature in degrees Celsius (Garmin Connect export)",
        unit: "°C",
    },
    VendorField {
        vendor: "withings",
        field: "weight",
        metric: "weight",
        definition: "Body weight in kilograms (Withings export)",
        unit: "kg",
    },
    VendorField {
        vendor: "withings",
        field: "heart_rate",
        metric: "heart_rate",
        definition: "Heart rate in beats per minute (Withings export)",
        unit: "bpm",
    },
    VendorField {
        vendor: "oura",
        field: "hrv",
        metric: "hrv",
        definition: "Heart rate variability in milliseconds (Oura export)",
        unit: "ms",
    },
    VendorField {
        vendor: "oura",
        field: "resting_heart_rate",
        metric: "resting_heart_rate",
        definition: "Resting heart rate in beats per minute (Oura export)",
        unit: "bpm",
    },
    VendorField {
        vendor: "oura",
        field: "spo2",
        metric: "spo2",
        definition: "Blood oxygen saturation as a percentage (Oura export)",
        unit: "%",
    },
    VendorField {
        vendor: "oura",
        field: "steps",
        metric: "steps",
        definition: "Step count for the day (Oura export)",
        unit: "",
    },
    VendorField {
        vendor: "whoop",
        field: "hrv",
        metric: "hrv",
        definition: "Heart rate variability in milliseconds (Whoop export)",
        unit: "ms",
    },
    VendorField {
        vendor: "whoop",
        field: "resting_heart_rate",
        metric: "resting_heart_rate",
        definition: "Resting heart rate in beats per minute (Whoop export)",
        unit: "bpm",
    },
    VendorField {
        vendor: "fitbit",
        field: "steps",
        metric: "steps",
        definition: "Step count for the day (Fitbit export)",
        unit: "",
    },
    VendorField {
        vendor: "fitbit",
        field: "heart_rate",
        metric: "heart_rate",
        definition: "Heart rate in beats per minute (Fitbit export)",
        unit: "bpm",
    },
    VendorField {
        vendor: "fitbit",
        field: "sleep_score",
        metric: "sleep_score",
        definition: "Sleep score as reported by the vendor (Fitbit export)",
        unit: "",
    },
];

/// Normalise a field name for matching: trim, lowercase, collapse every run
/// of non-alphanumeric characters to a single `_`, strip edge `_`.
/// "Heart Rate [bpm]" -> "heart_rate_bpm"; "  HRV (ms) " -> "hrv_ms".
pub fn normalize_field(s: &str) -> String {
    let mut out = String::new();
    let mut pending_us = false;
    for c in s.trim().to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            pending_us = false;
        } else if !out.is_empty() && !pending_us {
            out.push('_');
            pending_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

/// Look up a (vendor, field) pair. Both sides are normalised, so casing,
/// spacing and punctuation differences do not matter. A miss is `None`,
/// never a guess.
pub fn lookup(vendor: &str, field: &str) -> Option<&'static VendorField> {
    let v = normalize_field(vendor);
    let f = normalize_field(field);
    VENDOR_FIELDS
        .iter()
        .find(|row| row.vendor == v && row.field == f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_punctuation_and_case() {
        assert_eq!(normalize_field("Heart Rate [bpm]"), "heart_rate_bpm");
        assert_eq!(normalize_field("  HRV (ms)  "), "hrv_ms");
        assert_eq!(normalize_field("Sleep--Score!!"), "sleep_score");
        assert_eq!(normalize_field("___"), "");
        assert_eq!(normalize_field(""), "");
    }

    #[test]
    fn lookup_hits_seeded_rows_case_insensitively() {
        let row = lookup("garmin", "heart_rate").expect("garmin heart_rate is seeded");
        assert_eq!(row.metric, "heart_rate");
        assert_eq!(row.unit, "bpm");
        assert!(!row.definition.is_empty());
        // Casing and punctuation do not matter.
        assert_eq!(lookup("Garmin", "Heart Rate"), Some(row));
        assert_eq!(lookup("OURA", "spo2").map(|r| r.unit), Some("%"));
    }

    #[test]
    fn lookup_misses_are_none_not_guesses() {
        assert_eq!(lookup("garmin", "no_such_field"), None);
        assert_eq!(lookup("zebra", "heart_rate"), None);
        // An unseeded alias does not fuzzy-match its base field.
        assert_eq!(lookup("garmin", "heart_rate_bpm"), None);
    }

    #[test]
    fn table_rows_are_consistent_and_normalised() {
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        for row in VENDOR_FIELDS {
            assert!(!row.metric.is_empty(), "empty metric: {}", row.field);
            assert!(
                !row.definition.is_empty(),
                "empty definition: {}",
                row.field
            );
            assert_eq!(
                row.vendor,
                normalize_field(row.vendor),
                "vendor key not normalised"
            );
            assert_eq!(
                row.field,
                normalize_field(row.field),
                "field key not normalised"
            );
            assert!(
                seen.insert((row.vendor, row.field)),
                "duplicate row: {}",
                row.field
            );
        }
        assert!(seen.len() >= 10, "seed table too small");
    }
}
