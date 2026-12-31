//! Core data models for the biohacker tracking platform.
//!
//! All types are serializable with serde and map directly to SQLite tables.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ── Enums ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ItemType {
    #[default]
    Supplement,
    Medication,
    Drug,
    Food,
    Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteType {
    Oral,
    Sublingual,
    Topical,
    Inhalation,
    Injectable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SleepQuality {
    Poor,
    Fair,
    Good,
    Excellent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AlertType {
    #[default]
    Vital,
    Interaction,
    Warning,
    /// spec-003 FR-034: simulated band fell below a configured target band.
    Redose,
    /// spec-003 FR-035: rolling-24 h intake exceeds the catalog daily max.
    CumulativeLoad,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    Info,
    #[default]
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InsightType {
    #[default]
    Correlation,
    Trend,
    Pattern,
}

// ── Canonical enum <-> bare-string mapping ────────────────────────────────────
//
// SQLite stores these as bare words ('supplement', 'info', ...) and the schema
// CHECK constraints match on exactly those words. serde's JSON representation
// QUOTES them ("\"supplement\""), which is a different string and never matches
// the constraint — so DB (de)serialization must NOT go through serde_json.
// Every site converts through these methods instead.

impl ItemType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Supplement => "supplement",
            Self::Medication => "medication",
            Self::Drug => "drug",
            Self::Food => "food",
            Self::Action => "action",
        }
    }

    // Parsers return Option (no rich error type); inherent methods by design.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "supplement" => Some(Self::Supplement),
            "medication" => Some(Self::Medication),
            "drug" => Some(Self::Drug),
            "food" => Some(Self::Food),
            "action" => Some(Self::Action),
            _ => None,
        }
    }
}

impl RouteType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Oral => "oral",
            Self::Sublingual => "sublingual",
            Self::Topical => "topical",
            Self::Inhalation => "inhalation",
            Self::Injectable => "injectable",
        }
    }

    // Parsers return Option (no rich error type); inherent methods by design.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "oral" => Some(Self::Oral),
            "sublingual" => Some(Self::Sublingual),
            "topical" => Some(Self::Topical),
            "inhalation" => Some(Self::Inhalation),
            "injectable" => Some(Self::Injectable),
            _ => None,
        }
    }
}

impl SleepQuality {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Poor => "poor",
            Self::Fair => "fair",
            Self::Good => "good",
            Self::Excellent => "excellent",
        }
    }

    // Parsers return Option (no rich error type); inherent methods by design.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "poor" => Some(Self::Poor),
            "fair" => Some(Self::Fair),
            "good" => Some(Self::Good),
            "excellent" => Some(Self::Excellent),
            _ => None,
        }
    }
}

impl AlertType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Vital => "vital",
            Self::Interaction => "interaction",
            Self::Warning => "warning",
            Self::Redose => "redose",
            Self::CumulativeLoad => "cumulative_load",
        }
    }

    // Parsers return Option (no rich error type); inherent methods by design.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "vital" => Some(Self::Vital),
            "interaction" => Some(Self::Interaction),
            "warning" => Some(Self::Warning),
            "redose" => Some(Self::Redose),
            "cumulative_load" => Some(Self::CumulativeLoad),
            _ => None,
        }
    }
}

impl AlertSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }

    // Parsers return Option (no rich error type); inherent methods by design.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }
}

impl InsightType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Correlation => "correlation",
            Self::Trend => "trend",
            Self::Pattern => "pattern",
        }
    }

    // Parsers return Option (no rich error type); inherent methods by design.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "correlation" => Some(Self::Correlation),
            "trend" => Some(Self::Trend),
            "pattern" => Some(Self::Pattern),
            _ => None,
        }
    }
}

// ── Value Objects ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DosageRange {
    pub min: f64,
    pub max: f64,
    pub unit: String,
}

// ── Pharmacokinetics (spec 003) ───────────────────────────────────────────────

/// How a substance's active-dose curve is modelled (spec 003, FR-030).
/// `none` is explicit, not a silent default: every catalog item must be
/// assigned a class, and unmodelled ones carry a logged reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelClass {
    /// One-compartment first-order decay.
    Decay,
    /// Absorption (lag/rise) phase followed by decay.
    OralAbsorption,
    /// Injectable depot (IM/SC): first-order depot release followed by
    /// decay. Shares the Bateman kernel with `OralAbsorption` but the
    /// release parameter is depot residence, not gut absorption — the
    /// two must never share a provenance table (#183).
    ImDepotAbsorption,
    /// Saturating uptake with a ceiling (e.g. creatine).
    Plateau,
    /// Multi-day rise toward steady state (e.g. SSRIs, fat-soluble vitamins).
    Accumulation,
    /// Not modelled — no numeric curve is produced.
    None,
}

// ── Entities ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub id: Uuid,
    pub user_id: String,
    pub item_type: ItemType,
    pub item_id: Option<Uuid>,
    pub name: String,
    pub quantity: Option<f64>,
    pub unit: Option<String>,
    pub route: Option<RouteType>,
    pub timestamp: DateTime<Utc>,
    pub stack_id: Option<Uuid>,
    pub notes: Option<String>,
    pub acknowledged_interaction: bool,
    pub custom_fields: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: Uuid,
    pub name: String,
    pub category: ItemType,
    pub dosage_range: Option<DosageRange>,
    pub half_life: Option<String>,
    pub contraindications: Vec<String>,
    pub warnings: Vec<String>,
    /// Mechanism-class tags for interaction detection (see `mechanisms.rs`).
    /// `serde(default)` so catalog entries persisted BEFORE this field existed
    /// still deserialize from localStorage/SQLite — old rows get an empty tag
    /// list and simply participate in no class-pair rules.
    #[serde(default)]
    pub mechanism_tags: Vec<crate::mechanisms::MechanismClass>,
    /// Numeric half-life in hours, single-value form (spec 003 T200).
    /// `serde(default)` so pre-existing persisted rows deserialize unchanged.
    /// Populated from `half_life` by `pharmacokinetics::parse_half_life`;
    /// never invented — unparsed strings leave this `None`.
    #[serde(default)]
    pub half_life_hours: Option<f64>,
    /// Numeric half-life in hours, range form (low, high) (spec 003 T200).
    /// A range does NOT collapse to a midpoint: bands are computed from
    /// endpoints downstream (FR-033).
    #[serde(default)]
    pub half_life_range: Option<(f64, f64)>,
    pub is_custom: bool,
    pub source: Option<String>,
    pub version: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stack {
    pub id: Uuid,
    pub user_id: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub items: Vec<StackItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackItem {
    pub item_id: Uuid,
    pub quantity: Option<f64>,
    pub unit: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VitalsEntry {
    pub id: Uuid,
    pub user_id: String,
    pub timestamp: DateTime<Utc>,
    pub bp_systolic: Option<i32>,
    pub bp_diastolic: Option<i32>,
    pub heart_rate: Option<i32>,
    pub weight: Option<f64>,
    pub blood_glucose: Option<f64>,
    pub temperature: Option<f64>,
    pub spo2: Option<i32>,
    pub hrv: Option<f64>,
    pub sleep_quality: Option<SleepQuality>,
    pub custom_metrics: Option<serde_json::Value>,
    pub notes: Option<String>,
    /// Source label for ingested rows (T320/SC-054): the ingest source's
    /// device label, or the source id when no labelled source record
    /// exists. `None` for manually recorded rows.
    #[serde(default)]
    pub source: Option<String>,
}

/// spec-003 T225 / FR-034: a user-configured therapeutic target for the
/// simulated on-board amount of a substance. The simulation must stay
/// inside `[low, high]`; a crossing below `low` raises a redose alert.
/// `window_hours` is the horizon over which the target is evaluated when
/// projecting the series ahead (how far the app looks for a crossing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TargetBand {
    pub substance: String,
    pub low: f64,
    pub high: f64,
    pub window_hours: f64,
    pub updated_at: DateTime<Utc>,
}

impl TargetBand {
    pub fn validate(&self) -> Result<(), String> {
        if self.substance.trim().is_empty() {
            return Err("target band needs a substance name".into());
        }
        if !(self.low.is_finite() && self.high.is_finite() && self.window_hours.is_finite()) {
            return Err("target band values must be finite".into());
        }
        if self.low < 0.0 || self.high < self.low {
            return Err(format!(
                "target band needs 0 <= low <= high, got low={} high={}",
                self.low, self.high
            ));
        }
        if self.window_hours <= 0.0 {
            return Err(format!(
                "target band window_hours must be > 0, got {}",
                self.window_hours
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alert {
    pub id: Uuid,
    pub user_id: String,
    pub alert_type: AlertType,
    pub severity: AlertSeverity,
    pub message: String,
    pub recommendation: Option<String>,
    pub is_acknowledged: bool,
    pub linked_entry_id: Option<Uuid>,
    pub generated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Insight {
    pub id: Uuid,
    pub user_id: String,
    pub insight_type: InsightType,
    pub title: String,
    pub description: String,
    pub confidence: f64,
    pub supporting_data_points: i32,
    pub generated_at: DateTime<Utc>,
    pub related_entry_ids: Vec<Uuid>,
}

/// Standalone free-text note (realization, observation) logged at a point in time.
/// A first-class entry like LogEntry and VitalsEntry — NOT an attachment to another entry.
/// The `notes` field on LogEntry is deprecated; new notes MUST be Note entities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: Uuid,
    pub user_id: String,
    pub content: String,
    pub timestamp: DateTime<Utc>,
    /// Optional reference to a LogEntry for context
    pub linked_entry_id: Option<Uuid>,
}

// ── Query Types ───────────────────────────────────────────────────────────────

#[derive(Debug, Default, Clone)]
pub struct LogEntryFilter {
    pub user_id: Option<String>,
    pub stack_id: Option<Uuid>,
    pub start_date: Option<DateTime<Utc>>,
    pub end_date: Option<DateTime<Utc>>,
    pub category: Option<ItemType>,
}

#[derive(Debug, Default, Clone)]
pub struct VitalsEntryFilter {
    pub user_id: Option<String>,
    pub start_date: Option<DateTime<Utc>>,
    pub end_date: Option<DateTime<Utc>>,
}

#[derive(Debug, Default, Clone)]
pub struct AlertFilter {
    pub user_id: Option<String>,
    pub acknowledged: Option<bool>,
}

// ── Sync merge support ────────────────────────────────────────────────────────

/// Uniform id/timestamp accessors so the web sync layer can merge any
/// entity collection by id without per-type closures.
pub trait SortableEntry {
    fn sort_id(&self) -> Uuid;
    fn sort_time(&self) -> chrono::DateTime<chrono::Utc>;
}

impl SortableEntry for LogEntry {
    fn sort_id(&self) -> Uuid {
        self.id
    }
    fn sort_time(&self) -> chrono::DateTime<chrono::Utc> {
        self.timestamp
    }
}

impl SortableEntry for VitalsEntry {
    fn sort_id(&self) -> Uuid {
        self.id
    }
    fn sort_time(&self) -> chrono::DateTime<chrono::Utc> {
        self.timestamp
    }
}

impl SortableEntry for Alert {
    fn sort_id(&self) -> Uuid {
        self.id
    }
    fn sort_time(&self) -> chrono::DateTime<chrono::Utc> {
        self.generated_at
    }
}

impl SortableEntry for Note {
    fn sort_id(&self) -> Uuid {
        self.id
    }
    fn sort_time(&self) -> chrono::DateTime<chrono::Utc> {
        self.timestamp
    }
}

impl SortableEntry for Stack {
    fn sort_id(&self) -> Uuid {
        self.id
    }
    fn sort_time(&self) -> chrono::DateTime<chrono::Utc> {
        self.updated_at
    }
}
