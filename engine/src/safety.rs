//! Safety protocol engine.
//!
//! Implements 3 deterministic protocols ported from the biohack CLI:
//! 1. Stimulant tachycardia (HR > 100 + stimulant within 4h)
//! 2. Hypertensive urgency (SBP >= 180 or DBP >= 120)
//! 3. Serotonin syndrome risk (multiple serotonergic agents)

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::models::{
    Alert, AlertSeverity, AlertType, CatalogItem, ItemType, LogEntry, SleepQuality, VitalsEntry,
};

/// Normalize a substance name for identity comparison: lowercase, punctuation
/// → space, collapse whitespace. Same normalization as [`is_serotonergic_name`],
/// so "St. John's Wort" and "st john's wort" compare equal.
pub fn normalize_substance(name: &str) -> String {
    let cleaned: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Represents a recent substance log for context-aware alerting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentSubstance {
    pub name: String,
    pub category: ItemType,
    pub taken_at: chrono::DateTime<Utc>,
    pub is_stimulant: bool,
    pub is_serotonergic: bool,
}

impl RecentSubstance {
    /// Classify a [`LogEntry`] for context-aware safety alerting.
    ///
    /// The single source of this mapping: every caller (server handler and
    /// the WASM vitals page) must go through here so the stimulant/
    /// serotonergic classification cannot drift between the two.
    pub fn from_log_entry(log: &LogEntry) -> Self {
        Self {
            name: log.name.clone(),
            category: log.item_type,
            taken_at: log.timestamp,
            is_stimulant: is_stimulant_name(&log.name),
            is_serotonergic: is_serotonergic_name(&log.name),
        }
    }

    /// Classify a slice of log entries, e.g. recent history for a vitals check.
    pub fn from_log_entries(logs: &[LogEntry]) -> Vec<Self> {
        logs.iter().map(Self::from_log_entry).collect()
    }
}

/// Stable message prefixes for the vitals protocols emitted by
/// [`SafetyEngine::check_vitals`].
///
/// These are a wire contract, not prose: the ingest safety scan
/// (spec-004 T325/T329, `db::ingest_readings`) coalesces repeat episodes by
/// matching these prefixes against stored alert messages. A new vitals
/// protocol must register its prefix here or it will not be coalesced.
pub const PROTOCOL_TACHYCARDIA_PREFIX: &str = "Stimulant-associated tachycardia";
pub const PROTOCOL_HYPERTENSIVE_PREFIX: &str = "Hypertensive urgency";

/// Results from running safety protocols against vitals.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetyResult {
    pub alerts: Vec<Alert>,
    pub protocols_triggered: Vec<String>,
}

/// The safety protocol engine.
pub struct SafetyEngine {
    tachycardia_threshold: i32,
    hypertensive_sbp_threshold: i32,
    hypertensive_dbp_threshold: i32,
    stimulant_window_hours: u64,
    serotonergic_count_threshold: u32,
}

impl Default for SafetyEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SafetyEngine {
    /// Creates a new safety engine with default thresholds.
    pub fn new() -> Self {
        Self {
            tachycardia_threshold: 100,
            hypertensive_sbp_threshold: 180,
            hypertensive_dbp_threshold: 120,
            stimulant_window_hours: 4,
            serotonergic_count_threshold: 2,
        }
    }

    /// Checks vitals against all safety protocols.
    ///
    /// Returns alerts for any triggered protocols.
    pub fn check_vitals(
        &self,
        entry: &VitalsEntry,
        recent_substances: &[RecentSubstance],
    ) -> SafetyResult {
        let mut alerts = Vec::new();
        let mut triggered = Vec::new();

        // Protocol 1: Stimulant tachycardia
        if let Some(alert) = self.check_stimulant_tachycardia(entry, recent_substances) {
            alerts.push(alert);
            triggered.push("stimulant_tachycardia".to_string());
        }

        // Protocol 2: Hypertensive urgency
        if let Some(alert) = self.check_hypertensive_urgency(entry) {
            alerts.push(alert);
            triggered.push("hypertensive_urgency".to_string());
        }

        SafetyResult {
            alerts,
            protocols_triggered: triggered,
        }
    }

    /// Checks for dangerous drug/supplement interactions.
    ///
    /// Two layers, both deterministic:
    /// 1. Protocol 3 — serotonin syndrome risk from multiple serotonergic agents
    ///    (the original name-substring check, kept for custom entries).
    /// 2. Mechanism-class pair rules (`mechanisms::pair_rules`) — catches
    ///    additive antiplatelet load, CYP inhibition (inhibitor × substrate),
    ///    additive stimulant/CNS/thyroid/hypoglycemic load. The name-substring
    ///    lists structurally cannot see these.
    ///
    /// Tags are resolved from substance NAMES via `mechanisms::tag_for_name`
    /// (canonical seed table + substring fallback), so this stays callable from
    /// WASM with no catalog lookup and no network.
    pub fn check_interactions(
        &self,
        new_entry: &LogEntry,
        existing_entries: &[LogEntry],
    ) -> Vec<Alert> {
        let mut alerts = Vec::new();

        // Check for serotonin syndrome risk.
        //
        // Counts DISTINCT serotonergic substances, not log entries: four kratom
        // doses in one window are one agent, not four. Repeated dosing is a dose
        // question; this protocol is about combining *different* serotonergics.
        let serotonergic_count = self.count_serotonergic_agents(new_entry, existing_entries);
        let serotonin_protocol_fired = serotonergic_count >= self.serotonergic_count_threshold;
        if serotonin_protocol_fired {
            alerts.push(Alert {
                id: uuid::Uuid::new_v4(),
                user_id: new_entry.user_id.clone(),
                alert_type: AlertType::Interaction,
                severity: AlertSeverity::Critical,
                message: format!(
                    "Serotonin syndrome risk: {} distinct serotonergic agents detected",
                    serotonergic_count
                ),
                recommendation: Some(
                    "Monitor for: clonus, hyperreflexia, hyperthermia, diaphoresis, agitation. \
                     Seek emergency care if symptoms develop."
                        .to_string(),
                ),
                is_acknowledged: false,
                linked_entry_id: Some(new_entry.id),
                generated_at: Utc::now(),
                resolved_at: None,
            });
        }

        // Mechanism-class pair rules against every entry in the 24h window.
        //
        // Two guards keep the volume honest:
        // * Self-pairs are skipped. A second dose of the same substance is a dose
        //   question, not an interaction — "kratom + kratom: two stimulants in the
        //   same window" is noise, and it dominated the alert stream.
        // * Hits are deduplicated by (unordered substance pair, rule code), so a
        //   standing stack fires each rule once per save, not once per log entry.
        let window_start = Utc::now() - Duration::hours(24);
        let new_tags = crate::mechanisms::tag_for_name(&new_entry.name);
        let new_key = normalize_substance(&new_entry.name);
        let mut seen: HashSet<(String, String, &'static str)> = HashSet::new();
        for entry in existing_entries {
            if entry.timestamp < window_start {
                continue;
            }
            let other_key = normalize_substance(&entry.name);
            if other_key == new_key {
                continue; // same substance: a dose question, not an interaction
            }
            let other_tags = crate::mechanisms::tag_for_name(&entry.name);
            for hit in crate::mechanisms::pair_rules(&new_tags, &other_tags) {
                // The serotonergic case is covered by the protocol above with a
                // richer message — but only when that protocol actually fired.
                // When it does not fire (fewer than two distinct serotonergic
                // substances), the pair rule is the ONLY signal that reaches a
                // tagged serotonergic combination (e.g. kratom + rhodiola, which
                // the name-substring list cannot see), so it must not be dropped.
                if hit.code == "serotonergic_pair" && serotonin_protocol_fired {
                    continue;
                }
                let pair_key = if new_key <= other_key {
                    (new_key.clone(), other_key.clone(), hit.code)
                } else {
                    (other_key.clone(), new_key.clone(), hit.code)
                };
                if !seen.insert(pair_key) {
                    continue; // this pair + rule already alerted this save
                }
                alerts.push(Alert {
                    id: uuid::Uuid::new_v4(),
                    user_id: new_entry.user_id.clone(),
                    alert_type: AlertType::Interaction,
                    severity: hit.severity.clone(),
                    message: format!("{} + {}: {}", new_entry.name, entry.name, hit.message),
                    recommendation: Some(hit.recommendation.to_string()),
                    is_acknowledged: false,
                    linked_entry_id: Some(new_entry.id),
                    generated_at: Utc::now(),
                    resolved_at: None,
                });
            }
        }

        alerts
    }

    // ── Protocol Implementations ──────────────────────────────────────────────

    /// Checks a logged dose against the catalog's dosage range.
    ///
    /// Deterministic and conservative: fires only when the quantity exceeds the
    /// catalog maximum *in matching units*. Items with no catalog entry, no
    /// range, a zero max, or a unit mismatch stay silent — an unknown unit is
    /// not a dose violation.
    ///
    /// Severity scales with the ratio to the catalog max: above 1.5x is a
    /// warning, above 5x is critical. Note the limit of this rule: ratio alone
    /// cannot see therapeutic index. 10x the catalog max on L-theanine (a
    /// benign, wide-index compound) and 9x on a prescription medication are
    /// not the same clinical event; the number is a prompt to confirm intent,
    /// not a verdict on safety.
    pub fn check_dose(&self, entry: &LogEntry, catalog: &[CatalogItem]) -> Vec<Alert> {
        let Some(quantity) = entry.quantity else {
            return Vec::new();
        };
        let key = normalize_substance(&entry.name);
        let Some(item) = catalog.iter().find(|c| normalize_substance(&c.name) == key) else {
            return Vec::new();
        };
        let Some(range) = item.dosage_range.as_ref() else {
            return Vec::new();
        };
        if range.max <= 0.0 {
            return Vec::new();
        }
        // A log entry with no unit is read in the catalog's unit; a *different*
        // stated unit means we are comparing unlike quantities — stay silent.
        let entry_unit = entry.unit.as_deref().unwrap_or(&range.unit);
        if entry_unit != range.unit.as_str() {
            return Vec::new();
        }
        if quantity <= range.max {
            return Vec::new();
        }
        let ratio = quantity / range.max;
        if ratio < 1.5 {
            return Vec::new();
        }
        let severity = if ratio >= 5.0 {
            AlertSeverity::Critical
        } else {
            AlertSeverity::Warning
        };
        vec![Alert {
            id: uuid::Uuid::new_v4(),
            user_id: entry.user_id.clone(),
            alert_type: AlertType::Interaction,
            severity,
            message: format!(
                "{}: {} {} is {:.1}x the catalog maximum ({} {})",
                entry.name, quantity, range.unit, ratio, range.min, range.unit
            ),
            recommendation: Some(format!(
                "Confirm this dose is intentional. Catalog range: {}-{} {}. \
                 The catalog range reflects studied doses — exceeding it is a \
                 deliberate choice, not a catalog error, and the ratio alone \
                 does not account for therapeutic index.",
                range.min, range.max, range.unit
            )),
            is_acknowledged: false,
            linked_entry_id: Some(entry.id),
            generated_at: Utc::now(),
            resolved_at: None,
        }]
    }

    /// Substances where dose instability is itself the hazard: drops risk
    /// withdrawal/rebound, increases re-escalate. Encoded from the Nov 2026
    /// withdrawal playcard (freeze-don't-retreat taper framework).
    pub const TAPER_WATCHLIST: &'static [&'static str] = &["memantine", "kratom"];

    /// Flags dose *changes* on taper-watchlist substances that break the
    /// agreed framework: >25% down within 48h (a retreat, not a taper step)
    /// or >25% up within 48h (going back up, which the framework forbids).
    /// Plan-paced steps (days apart, <=25%) and first-ever logs stay silent.
    pub fn check_taper(&self, entry: &LogEntry, existing: &[LogEntry]) -> Vec<Alert> {
        let key = normalize_substance(&entry.name);
        if !Self::TAPER_WATCHLIST.contains(&key.as_str()) {
            return Vec::new();
        }
        let Some(new_qty) = entry.quantity else {
            return Vec::new();
        };
        // Most recent prior log of the same substance, compatible units.
        let Some(prev) = existing
            .iter()
            .filter(|e| e.id != entry.id && normalize_substance(&e.name) == key)
            .filter(|e| e.unit == entry.unit)
            .filter(|e| e.timestamp < entry.timestamp)
            .max_by_key(|e| e.timestamp)
        else {
            return Vec::new();
        };
        let Some(prev_qty) = prev.quantity else {
            return Vec::new();
        };
        if prev_qty <= 0.0 {
            return Vec::new();
        }
        let age_h = (entry.timestamp - prev.timestamp).num_minutes() as f64 / 60.0;
        if age_h > 48.0 {
            return Vec::new();
        }
        let change = (new_qty - prev_qty) / prev_qty;
        if change.abs() <= 0.25 {
            return Vec::new();
        }
        let unit = entry.unit.as_deref().unwrap_or("");
        let (message, recommendation) = if change < 0.0 {
            (
                format!(
                    "{} down {:.0}% ({} → {} {}) within {:.0}h — faster than the taper plan allows",
                    entry.name,
                    change.abs() * 100.0,
                    prev_qty,
                    new_qty,
                    unit,
                    age_h
                ),
                "Playcard rule: freeze, don't retreat. Step changes belong on the plan's \
                             schedule (days per step); a >25% drop in 48h is a retreat and invites \
                             rebound. Holding the current dose on a bad day is always allowed."
                    .to_string(),
            )
        } else {
            (
                            format!(
                                "{} up {:.0}% ({} → {} {}) within {:.0}h — the taper framework says never go back up",
                                entry.name,
                                change * 100.0,
                                prev_qty,
                                new_qty,
                                unit,
                                age_h
                            ),
                            "Before re-escalating: was the last step taken on a bad day? Freeze at the \
                             last held dose instead. If withdrawal symptoms are unbearable, that is a \
                             conversation, not a dose."
                                .to_string(),
                        )
        };
        vec![Alert {
            id: uuid::Uuid::new_v4(),
            user_id: entry.user_id.clone(),
            alert_type: AlertType::Warning,
            severity: AlertSeverity::Warning,
            message,
            recommendation: Some(recommendation),
            is_acknowledged: false,
            linked_entry_id: Some(entry.id),
            generated_at: Utc::now(),
            resolved_at: None,
        }]
    }

    fn check_stimulant_tachycardia(
        &self,
        entry: &VitalsEntry,
        recent_substances: &[RecentSubstance],
    ) -> Option<Alert> {
        let hr = entry.heart_rate?;
        if hr <= self.tachycardia_threshold {
            return None;
        }

        // Check if any stimulant was taken within the window
        let window_start = Utc::now() - Duration::hours(self.stimulant_window_hours as i64);
        let has_recent_stimulant = recent_substances
            .iter()
            .any(|s| s.is_stimulant && s.taken_at >= window_start);

        if !has_recent_stimulant {
            return None;
        }

        Some(Alert {
            id: uuid::Uuid::new_v4(),
            user_id: entry.user_id.clone(),
            alert_type: AlertType::Vital,
            severity: AlertSeverity::Critical,
            message: format!(
                "{}: HR {} bpm with recent stimulant use",
                PROTOCOL_TACHYCARDIA_PREFIX, hr
            ),
            recommendation: Some(
                "Consider: cold face immersion (30s), hydrate with electrolytes, \
                 magnesium glycinate 400mg, L-theanine 200-400mg. \
                 No further stimulants for 6 hours."
                    .to_string(),
            ),
            is_acknowledged: false,
            linked_entry_id: Some(entry.id),
            generated_at: entry.timestamp,
            resolved_at: None,
        })
    }

    fn check_hypertensive_urgency(&self, entry: &VitalsEntry) -> Option<Alert> {
        let sbp = entry.bp_systolic?;
        let dbp = entry.bp_diastolic?;

        let is_hypertensive =
            sbp >= self.hypertensive_sbp_threshold || dbp >= self.hypertensive_dbp_threshold;

        if !is_hypertensive {
            return None;
        }

        Some(Alert {
            id: uuid::Uuid::new_v4(),
            user_id: entry.user_id.clone(),
            alert_type: AlertType::Vital,
            severity: AlertSeverity::Critical,
            message: format!(
                "{}: BP {}/{} mmHg (threshold: {}/{})",
                PROTOCOL_HYPERTENSIVE_PREFIX,
                sbp,
                dbp,
                self.hypertensive_sbp_threshold,
                self.hypertensive_dbp_threshold
            ),
            recommendation: Some(
                "Seek medical attention if symptoms present (chest pain, dyspnea, \
                 neuro symptoms, vision changes). Otherwise: slow breathing (6/min for 5min), \
                 hydrate, avoid caffeine/stimulants/NSAIDs, recheck in 30 minutes."
                    .to_string(),
            ),
            is_acknowledged: false,
            linked_entry_id: Some(entry.id),
            generated_at: entry.timestamp,
            resolved_at: None,
        })
    }

    /// Counts DISTINCT serotonergic substances in the 24h window (including the
    /// new entry). Repeated doses of one substance count once: the protocol is
    /// about combining different serotonergics, not about how often one was taken.
    fn count_serotonergic_agents(&self, new_entry: &LogEntry, existing: &[LogEntry]) -> u32 {
        let window_start = Utc::now() - Duration::hours(24);
        let mut agents: HashSet<String> = HashSet::new();

        if is_serotonergic_item(new_entry) {
            agents.insert(normalize_substance(&new_entry.name));
        }

        for entry in existing {
            if entry.timestamp >= window_start && is_serotonergic_item(entry) {
                agents.insert(normalize_substance(&entry.name));
            }
        }

        agents.len() as u32
    }
}

/// Returns true if the log entry represents a serotonergic substance.
fn is_serotonergic_item(entry: &LogEntry) -> bool {
    is_serotonergic_name(&entry.name)
}

/// Returns true if the name matches a serotonergic substance.
pub fn is_serotonergic_name(name: &str) -> bool {
    // Normalize: lowercase, punctuation → space, collapse runs of spaces
    // so "St. John's Wort" → "st john s wort" (matches "st john")
    let cleaned: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let n = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    n.contains("ssri")
        || n.contains("snri")
        || n.contains("mao")
        || n.contains("tryptophan")
        || n.contains("5-htp")
        || n.contains("tramadol")
        || n.contains("dextromethorphan")
        || n.contains("st john")
        || n.contains("fluoxetine")
        || n.contains("sertraline")
        || n.contains("paroxetine")
        || n.contains("kratom")
        || n.contains("mitragynine")
}

/// Returns true if the name matches a stimulant substance.
pub fn is_stimulant_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("caffeine")
        || n.contains("coffee")
        || n.contains("espresso")
        || n.contains("tea")
        || n.contains("energy drink")
        || n.contains("ephedrine")
        || n.contains("amphetamine")
        || n.contains("adderall")
        || n.contains("ritalin")
        || n.contains("methylphenidate")
        || n.contains("modafinil")
        || n.contains("armodafinil")
        || n.contains("nicotine")
        || n.contains("yohimbine")
        || n.contains("synephrine")
        || n.contains("cyclazodone")
        || n.contains("pemoline")
        || n.contains("focalin")
        || n.contains("vyvanse")
        || n.contains("lisdexamfetamine")
        || n.contains("kratom")
}

/// Runs all safety checks for a vitals entry.
pub fn run_safety_check(
    entry: &VitalsEntry,
    recent_substances: &[RecentSubstance],
) -> SafetyResult {
    let engine = SafetyEngine::new();
    engine.check_vitals(entry, recent_substances)
}

/// Advisory thresholds for recovery context (B4/FR-009 extension). These are
/// talking points for the advice text, not medical diagnoses: crossing them
/// only earns a citation in the alert's context line.
pub const LOW_SLEEP_THRESHOLD_HOURS: f64 = 6.0;
pub const LOW_HRV_THRESHOLD_MS: f64 = 25.0;

/// Measured recovery data available when an alert is rendered (spec-004
/// B4/T327): sleep and HRV as *measured*, with provenance. Built from a
/// [`VitalsEntry`] plus the ledger-derived sources behind it, so advice can
/// cite "measured sleep 4.2 h on 18 Nov (from whoop)" instead of guessing
/// from the log.
#[derive(Debug, Clone)]
pub struct RecoveryContext {
    pub sleep_hours: Option<f64>,
    pub sleep_quality: Option<SleepQuality>,
    pub hrv: Option<f64>,
    pub measured_at: DateTime<Utc>,
    pub sources: Vec<String>,
}

impl RecoveryContext {
    /// Extract recovery fields from a vitals row. Sleep duration follows the
    /// custom-metric contract: any `custom_metrics` key containing
    /// `sleep_hours` (the `{metric}:{definition}` shape from
    /// [`crate::ingest::custom_key`]); minutes/seconds units are converted.
    /// Returns `None` when the row carries no recovery signal at all — that
    /// is what makes advice fall back to log-derived context unchanged
    /// (B4/AC-2, T328).
    pub fn from_entry(entry: &VitalsEntry, sources: &[&str]) -> Option<Self> {
        let sleep_hours = entry.custom_metrics.as_ref().and_then(|cm| {
            cm.as_object()?.iter().find_map(|(k, v)| {
                if !k.to_lowercase().contains("sleep_hours") {
                    return None;
                }
                let value = v.get("value")?.as_f64()?;
                let unit = v.get("unit").and_then(|u| u.as_str()).unwrap_or("h");
                Some(match unit.to_lowercase().as_str() {
                    "min" | "mins" | "minutes" => value / 60.0,
                    "s" | "sec" | "secs" | "seconds" => value / 3600.0,
                    _ => value,
                })
            })
        });
        if sleep_hours.is_none() && entry.hrv.is_none() && entry.sleep_quality.is_none() {
            return None;
        }
        Some(Self {
            sleep_hours,
            sleep_quality: entry.sleep_quality.clone(),
            hrv: entry.hrv,
            measured_at: entry.timestamp,
            sources: sources.iter().map(|s| s.to_string()).collect(),
        })
    }

    /// One sentence citing whichever measured values are in deficit. Returns
    /// `None` when everything measured is within advisory bounds — recovery
    /// data that is fine earns no comment.
    pub fn deficit_clause(&self) -> Option<String> {
        let provenance = if self.sources.is_empty() {
            String::new()
        } else {
            format!(" (from {})", self.sources.join(", "))
        };
        let date = self.measured_at.format("%d %b");
        let mut bits = Vec::new();
        if let Some(h) = self.sleep_hours.filter(|h| *h < LOW_SLEEP_THRESHOLD_HOURS) {
            bits.push(format!(
                "measured sleep {h:.1} h on {date}{provenance} — insufficient sleep elevates resting heart rate and blood pressure"
            ));
        }
        if matches!(self.sleep_quality, Some(SleepQuality::Poor)) {
            bits.push(format!(
                "sleep quality logged as poor on {date}{provenance}"
            ));
        }
        if let Some(hrv) = self.hrv.filter(|v| *v < LOW_HRV_THRESHOLD_MS) {
            bits.push(format!(
                "measured HRV {hrv:.0} ms on {date}{provenance} — low HRV indicates impaired recovery"
            ));
        }
        if bits.is_empty() {
            return None;
        }
        Some(format!("Recovery context: {}", bits.join("; ")))
    }
}

/// Contextual advice derived from the user's recent consumption log (FR-009).
///
/// Cross-references recent supplements/medications/actions to enrich an
/// alert's recommendation with log-derived context (e.g. "no magnesium this
/// week" for hypertension, "recent stimulant use" for tachycardia).
pub fn contextual_advice(alert: &Alert, recent_substances: &[RecentSubstance]) -> Option<String> {
    contextual_advice_with_recovery(alert, recent_substances, None)
}

/// [`contextual_advice`] plus measured recovery context (B4/T327). With
/// `recovery: None` — or recovery data within advisory bounds — the output is
/// identical to the log-only advice of today (B4/AC-2, T328).
pub fn contextual_advice_with_recovery(
    alert: &Alert,
    recent_substances: &[RecentSubstance],
    recovery: Option<&RecoveryContext>,
) -> Option<String> {
    let now = Utc::now();
    let week_ago = now - Duration::days(7);

    let taken_last_week: Vec<&RecentSubstance> = recent_substances
        .iter()
        .filter(|s| s.taken_at >= week_ago)
        .collect();

    let msg = alert.message.to_lowercase();
    let recovery_clause = recovery.and_then(|r| r.deficit_clause());

    // Hypertension → check magnesium (relaxation of vascular smooth muscle)
    if msg.contains("hypertens") {
        let has_magnesium = taken_last_week.iter().any(|s| {
            let n = s.name.to_lowercase();
            n.contains("magnesium") || n.contains("mg glycinate") || n.contains("citrate")
        });
        let has_stimulant_use = taken_last_week.iter().any(|s| s.is_stimulant);

        let mut parts = Vec::new();
        if let Some(clause) = recovery_clause {
            parts.push(clause);
        }
        if !has_magnesium {
            parts.push(
                "Your magnesium intake has been low this week — consider magnesium glycinate 200-400mg"
                    .to_string(),
            );
        }
        if has_stimulant_use {
            parts.push(
                "You've used stimulants recently — avoid caffeine and other stimulants until BP normalizes"
                    .to_string(),
            );
        }
        if parts.is_empty() {
            return None;
        }
        return Some(parts.join(". "));
    }

    // Tachycardia → stimulant context, then measured recovery context
    if msg.contains("tachycardia") {
        let mut parts = Vec::new();
        if let Some(clause) = recovery_clause {
            parts.push(clause);
        }
        let recent_stimulants: Vec<&str> = taken_last_week
            .iter()
            .filter(|s| s.is_stimulant)
            .map(|s| s.name.as_str())
            .collect();
        if !recent_stimulants.is_empty() {
            parts.push(format!(
                "Recent stimulants in your log: {}. Allow 6+ hours before any further stimulant use"
                ,
                recent_stimulants.join(", ")
            ));
        }
        if parts.is_empty() {
            return None;
        }
        return Some(parts.join(". "));
    }

    // Interaction alerts → list co-ingested agents
    if msg.contains("serotonin") {
        let serotonergic: Vec<&str> = taken_last_week
            .iter()
            .filter(|s| s.is_serotonergic)
            .map(|s| s.name.as_str())
            .collect();
        if !serotonergic.is_empty() {
            return Some(format!(
                "Serotonergic agents in your recent log: {}.",
                serotonergic.join(", ")
            ));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn make_vitals(hr: Option<i32>, sbp: Option<i32>, dbp: Option<i32>) -> VitalsEntry {
        VitalsEntry {
            id: uuid::Uuid::new_v4(),
            user_id: "test-user".to_string(),
            timestamp: Utc::now(),
            bp_systolic: sbp,
            bp_diastolic: dbp,
            heart_rate: hr,
            weight: None,
            blood_glucose: None,
            temperature: None,
            spo2: None,
            hrv: None,
            sleep_quality: None,
            custom_metrics: None,
            notes: None,
            source: None,
        }
    }

    fn make_substance(name: &str, is_stimulant: bool, _is_serotonergic: bool) -> RecentSubstance {
        RecentSubstance {
            name: name.to_string(),
            category: ItemType::Supplement,
            taken_at: Utc::now() - Duration::hours(1),
            is_stimulant,
            is_serotonergic: false,
        }
    }

    #[test]
    fn test_no_alerts_for_normal_vitals() {
        let engine = SafetyEngine::new();
        let vitals = make_vitals(Some(72), Some(120), Some(80));
        let result = engine.check_vitals(&vitals, &[]);
        assert!(result.alerts.is_empty());
        assert!(result.protocols_triggered.is_empty());
    }

    #[test]
    fn test_tachycardia_alert_with_stimulant() {
        let engine = SafetyEngine::new();
        let vitals = make_vitals(Some(110), None, None);
        let substances = vec![make_substance("Caffeine", true, false)];
        let result = engine.check_vitals(&vitals, &substances);
        assert_eq!(result.alerts.len(), 1);
        assert_eq!(result.protocols_triggered.len(), 1);
        assert!(result.alerts[0].message.contains("tachycardia"));
    }

    #[test]
    fn test_no_tachycardia_alert_without_stimulant() {
        let engine = SafetyEngine::new();
        let vitals = make_vitals(Some(110), None, None);
        let substances = vec![make_substance("Melatonin", false, false)];
        let result = engine.check_vitals(&vitals, &substances);
        assert!(result.alerts.is_empty());
    }

    #[test]
    fn test_hypertensive_urgency_alert() {
        let engine = SafetyEngine::new();
        let vitals = make_vitals(None, Some(185), Some(125));
        let result = engine.check_vitals(&vitals, &[]);
        assert_eq!(result.alerts.len(), 1);
        assert!(
            result.alerts[0]
                .message
                .to_lowercase()
                .contains("hypertensive")
        );
    }

    #[test]
    fn test_no_hypertension_alert_for_normal_bp() {
        let engine = SafetyEngine::new();
        let vitals = make_vitals(None, Some(120), Some(80));
        let result = engine.check_vitals(&vitals, &[]);
        assert!(result.alerts.is_empty());
    }

    #[test]
    fn test_serotonin_syndrome_detection() {
        let engine = SafetyEngine::new();
        let new_entry = LogEntry {
            id: uuid::Uuid::new_v4(),
            user_id: "test".to_string(),
            item_type: ItemType::Medication,
            item_id: None,
            name: "Fluoxetine".to_string(),
            quantity: None,
            unit: None,
            route: None,
            timestamp: Utc::now(),
            stack_id: None,
            notes: None,
            acknowledged_interaction: false,
            custom_fields: None,
        };
        let existing = vec![
            LogEntry {
                id: uuid::Uuid::new_v4(),
                user_id: "test".to_string(),
                item_type: ItemType::Supplement,
                item_id: None,
                name: "5-HTP".to_string(),
                quantity: None,
                unit: None,
                route: None,
                timestamp: Utc::now() - Duration::hours(1),
                stack_id: None,
                notes: None,
                acknowledged_interaction: false,
                custom_fields: None,
            },
            LogEntry {
                id: uuid::Uuid::new_v4(),
                user_id: "test".to_string(),
                item_type: ItemType::Supplement,
                item_id: None,
                name: "St. John's Wort".to_string(),
                quantity: None,
                unit: None,
                route: None,
                timestamp: Utc::now() - Duration::hours(2),
                stack_id: None,
                notes: None,
                acknowledged_interaction: false,
                custom_fields: None,
            },
        ];
        let alerts = engine.check_interactions(&new_entry, &existing);
        assert!(!alerts.is_empty());
        assert_eq!(alerts[0].alert_type, AlertType::Interaction);
    }

    #[test]
    fn test_no_serotonin_alert_for_non_serotonergic() {
        let engine = SafetyEngine::new();
        let new_entry = LogEntry {
            id: uuid::Uuid::new_v4(),
            user_id: "test".to_string(),
            item_type: ItemType::Supplement,
            item_id: None,
            name: "Vitamin D3".to_string(),
            quantity: None,
            unit: None,
            route: None,
            timestamp: Utc::now(),
            stack_id: None,
            notes: None,
            acknowledged_interaction: false,
            custom_fields: None,
        };
        let existing = vec![LogEntry {
            id: uuid::Uuid::new_v4(),
            user_id: "test".to_string(),
            item_type: ItemType::Supplement,
            item_id: None,
            name: "Magnesium".to_string(),
            quantity: None,
            unit: None,
            route: None,
            timestamp: Utc::now() - Duration::hours(1),
            stack_id: None,
            notes: None,
            acknowledged_interaction: false,
            custom_fields: None,
        }];
        let alerts = engine.check_interactions(&new_entry, &existing);
        assert!(alerts.is_empty());
    }
}
