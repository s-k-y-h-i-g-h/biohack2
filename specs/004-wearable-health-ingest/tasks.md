# Tasks: Wearable & Health-Platform Data Ingestion

**Input**: Design documents from `/specs/004-wearable-health-ingest/`
**Branch**: `004-wearable-health-ingest`
**Date**: 2026-10-11
**Status**: Proposed — not started. Task numbering starts at T300 (spec 001: T001–T118; spec 003: T200–T257).

## Legend
- `[X]` = Completed and verified
- `[~]` = Partially implemented
- `[ ]` = Not implemented

## Scope

**v1**: source-agnostic ingest layer, file-based ingest (FIT/CSV/JSON), provenance + idempotency, metric definitions, conflict surfacing, existing safety path.
**v2 (deferred)**: Android companion app (Health Connect via Kotlin + Rust bridge), vendor REST APIs (Oura/Whoop/Strava, OAuth), cloud.

**Gate before Phase 2**: per-vendor access route documented with its platform-terms basis (FR-060). Do not build against a route whose terms are unreviewed.

<!-- 2026-11-18: GATE CLEARED. research.md §R1 records the route basis for Phase 2:
file ingest touches no vendor service — the data subject exports with the vendor's
own export feature and hands over a file. No scraping, no credentials, no programmatic
vendor access. Phases 5–6 still need their own basis. -->

---

## Phase 1: Ingest Abstraction

**Purpose**: One pipeline. No vendor-specific code reaches the dashboard, the safety engine, or the data model.

<!-- 2026-11-18: contract + persistence landed. engine/src/ingest.rs
(pure/WASM-safe: RawReading, IngestSource, registry, unit + timestamp
normalisation); engine/src/db.rs (ingest_sources, raw_reading_ledger with
PRIMARY KEY(source_id, source_record_id), ingest_readings with per-
(source, observed_at) grouping and quarantining). Tests: 7 unit tests in
ingest.rs + 4 integration tests (idempotency, merge-on-same-moment,
definition gating, quarantine, source upsert). Remaining: T304 WASM
storage path, T308 retention-for-retry at the caller edge. -->
- [x] T300 Define the ingest contract in `engine/src/ingest.rs`: `RawReading` (source_id, source_record_id, metric, metric_definition, value, unit, observed_at, ingested_at, verbatim payload)
- [x] T301 Define `IngestSource` entity (kind: `file` | `companion` | `api`; device label; platform; first/last seen)
- [x] T302 Implement the metric registry: metric name + definition (`hrv: rmssd` vs `sdnn`; sleep score scale) — FR-055. Values with incompatible definitions must never be compared
- [x] T303 Implement `RawReading` → `VitalsEntry` mapping, with unmappable metrics routed to `custom_metrics` carrying their definition
- [ ] T304 Persist `IngestSource` and the raw-reading ledger (SQLite + WASM storage paths) — SQLite path done; WASM/IndexedDB path pending
- [x] T305 Implement idempotency: unique constraint on (`source_id`, `source_record_id`); re-ingest is a no-op, verified by test (FR-052, SC-051)
- [x] T306 Implement timestamp normalisation: explicit source-timezone → UTC conversion, with the source timezone recorded (edge case; this is the class of bug that broke all write flows 2026-09-09)
- [x] T307 Implement implausible-timestamp quarantine (future, absurdly old) → quarantined + reported, never stored
- [x] T308 Implement failure reporting: file/source + reason, input retained for retry, never silently dropped (FR-059) — `ingest_failures` table retains quarantined payloads; successful retry retires them; `list_ingest_failures` surfaces them
- [x] T309 Unit tests: mapping, idempotency, timezone conversion, quarantine, failure retention

**Checkpoint**: A reading can enter the system through one path, is attributed, is idempotent, and its timezone is explicit.

---

## Phase 2: File-Based Ingest (v1 MVP)

**Purpose**: The route that works with no account, no network, no SDK.

- [x] T310 Record the parser library decision in `research.md` (candidate `fitparser`) with **licence verified** before code — research.md §R2: fitparser 0.12.0 MIT, csv 1.4.0 Unlicense/MIT, both verified on crates.io 2026-11-18
- [x] T311 Implement the inbox watcher: a directory the agent scans for new export files -- `engine/src/ingest/inbox.rs` (feature `file-ingest`): `Inbox::scan` returns unprocessed files sorted (dotfiles/state file/dirs skipped; missing dir scans empty); `mark_processed` keys on name+len+mtime so a changed re-export is new again; corrupt/missing state reads as empty -- db idempotency (FR-051) keeps re-ingest safe; 5 tests, clippy clean
- [ ] T312 Implement FIT parsing → `RawReading` set (HR, HRV, sleep stages, SpO₂, temperature, steps as available)
- [x] T313 Implement CSV/JSON generic parsing with a documented column contract — `engine/src/ingest/generic.rs` (feature `file-ingest`): CSV/JSON → `Vec<RawReading>` + per-record `ParseFailure` with verbatim input; epoch s/ms disambiguation, never-guessed definitions, synthesised `fnv1a64` ids (research.md §R3/§R4). 7 new tests
- [x] T314 Implement per-vendor field mapping tables as **data** (device → metric + definition), not code branches — `engine/src/ingest/vendor_maps.rs`: 15 seed rows (garmin/withings/oura/whoop/fitbit) + normalise+lookup; `generic.rs` parse_generic_{csv,json}_mapped resolve metric, then fill definition/unit only where absent (explicit columns win, miss never guesses); 8 tests, suite rc=0
- [x] T315 Implement the CLI ingest command — `cli/src/main.rs` `biohack2 ingest <file.csv|.json> --source <id>`: counts (ingested/dupes/quarantined/custom/vitals), per-line parse failures with verbatim raw, ordinal-keyed retention cleared only on proven re-examination (research.md §R4b); smoke-verified incl. IANA zones, dedupe, retention lifecycle
- [x] T316 Implement the sync-agent mode (watch inbox, ingest, report) runnable on the LAN host — `biohack2 sync-agent --inbox <dir> [--source <id>] [--user <u>] [--interval <secs>] [--once]`: reuses T311 Inbox::scan/mark_processed + the T315 ingest path; per-cycle report (ok/failed); file-level failures retried next cycle, record failures retained (FR-059); smoke-verified 2026-12-31 (cycle 1: 5 ingested / 2 vitals rows; cycle 2: clean — nothing new; .inbox-state.json keyed; clippy -D warnings + cargo test --workspace green)
- [x] T317 Fixture tests: real-format sample files → expected `VitalsEntry` rows (no network, no device) (engine/tests/ingest_file_tests.rs: csv+json fixtures -> expected VitalsEntry rows, timezone+unit normalisation asserted; 3 tests green 2026-12-31)
- [x] T318 Idempotency test on a real fixture re-ingested twice (SC-051) (SC-051: same fixture re-ingested = full no-op, duplicates_skipped=5; same file, green 2026-12-31)
- [x] T319 Test: a day of export data visible in the vitals dashboard in under 30 s offline (SC-050) — engine/tests/ingest_file_tests.rs: generated 2026-11-17 Europe/Kyiv day (288 heart_rate 5-min + 24 hrv:rmssd + 4 spo2 = 316 records) through the generic CSV contract; parse+ingest+dashboard query shows 288 merged moments newest-first, wall clock inside the 30 s budget; ingest_file_tests 4/4 green, engine suite rc=0, 2026-12-31

**Checkpoint**: Export file → vitals in the app, offline, no account, idempotent.

---

## Phase 3: Provenance & Conflict Surfacing

**Purpose**: The user always knows which device said what, and nothing is silently averaged.

- [x] T320 Surface `source` label on every ingested vitals row in the UI (SC-054) — engine: vitals_entries.source column + ingest label resolution (device_label, source-id fallback) + ledger backfill + serde default passthrough + web row label + history detail; test_ingested_rows_carry_source_label green 2026-12-31
- [x] T321 Implement conflict detection: same metric, overlapping time, different sources -> both shown, labelled - engine: conflicts.rs detect_vitals_conflicts (pure, anchored 12h window, FR-056 never-merged) + db::find_vitals_conflicts wrapper + 6 unit tests; row labelling already shipped in T320; detail view = T322
- [x] T322 Implement the conflict detail view: per-source value + timestamp + explicit "not merged" statement (B3/AC-2)
- [x] T323 Implement gap visibility: disconnected source renders as a gap, not a fill (B3/AC-3)
- [x] T324 Test: two sources, same night, both visible, no averaged value presented as truth - engine/tests/vitals_conflict_tests.rs::test_two_sources_same_night_both_visible_never_averaged; storage + conflict surface both keep per-source verbatim values (61/58, never 59.5), merged=false (FR-056)

**Checkpoint**: Multi-source data is legible as multi-source data.

---

## Phase 4: Safety Path Integration

**Purpose**: Ingested data drives the alerts that already exist. No second alerting system.

- [x] T325 Route ingested readings through `SafetyEngine::check_vitals()` on landing (FR-057) — reuse spec 001's alert path (`db::ingest_readings` → `scan_ingested_vitals_safety`; substance context via `RecentSubstance::from_log_entries`, identical to the server handler and vitals page)
- [x] T326 Test: an ingested out-of-range reading triggers the existing alert banner (`test_ingest_triggers_existing_alert_path`, plus in-range-silent and logged-stimulant tachycardia cases)
- [x] T327 Extend `contextual_advice()` to cite measured sleep/HRV context with source and date (B4, FR-009 extension) — `RecoveryContext::from_entry` + `contextual_advice_with_recovery`; provenance via `db::entry_sources` (ledger); advisory bounds: sleep < 6 h, HRV < 25 ms, poor quality
- [x] T328 Test: advice falls back to log-derived context when no ingest data exists (B4/AC-2) — `test_advice_falls_back_without_recovery_data`; the `contextual_advice()` wrapper delegates with `recovery: None`, so existing call sites are unchanged by construction
- [x] T329 Test: alert volume under continuous ingest is bounded — no alert storm from 288 readings/day (dedup/coalesce policy documented) — policy: **one alert per user, per protocol, per UTC day of observation time**, coalesced by the `PROTOCOL_*_PREFIX` constants in `safety.rs`; unregistered protocols fail open (created uncoalesced). Tested by `test_ingest_alert_storm_coalesced_per_day`

**Checkpoint**: Continuous data makes the existing safety engine a monitor, with bounded alert volume.

---

## Phase 5: Companion App (v2 — deferred, spec'd for shape)

**Purpose**: Continuous push. Heavier: needs a mobile component and a platform bridge.

- [x] T330 Document the Android health-store access route and its terms basis (FR-060) — **gate**
- [x] T331 Record the Rust↔Kotlin bridge decision in `research.md` (candidate `uniffi`) with licence verified
- [x] T332 Define the push API on the server: batched `RawReading` POST, auth by LAN pairing token, no cloud
- [x] T333 Implement sender-side buffering: readings accumulate while biohack2 is unreachable — design: R9 (impl rides T334/T335)
- [x] T334 Implement ordered, deduplicated delivery on reconnect (B2/AC-2, SC-053) -- engine/src/buffer.rs (cfg db): delivery_queue + UNIQUE (source_id, source_record_id) dedup enqueue (FR-051); next_batch drains observed_ts ASC, seq ASC FIFO <=500 (R8); ack_batch removes only on 200+IngestReport with per-batch cross-check (R9); quarantine_indices keeps the 422 remainder; backoff_delay_ms bounded exponential; queue_len observability; 7 tests (6 sqlx + 1 pure)
- [ ] T335 Implement the companion app read loop against the platform health store
- [x] T336 Test: 24 h disconnect → buffered readings delivered in order, no loss, no duplication (SC-053) — engine/src/buffer.rs tests::disconnect_24h_drains_in_order_no_loss_no_dupes: 1440 readings across a 24 h outage, wave enqueues + 10-reading replay deduped (FR-051), 3-batch drain 500+500+440 acked (R8/R9), order/no-loss/no-dupes asserted; 1/1 ok 14.39s
- [x] T337 Test: reading lands in dashboard in under 10 s on LAN (SC-052) — engine/src/buffer.rs tests::lan_push_reaches_dashboard_under_10s: full sender path (enqueue FR-051 → next_batch R8 drain → db::ingest_readings → get_vitals_entries dashboard query) visible + heart_rate/source intact + elapsed <10 s asserted
- [x] T338 Test: OS background-kill mid-cycle resumes without duplication

**Checkpoint**: Continuous ingest with no manual action and no cloud dependency.

---

## Phase 6: Vendor APIs (v2 — deferred)

- [ ] T339 Oura REST API client (OAuth) — requires explicit user opt-in; breaks local-first, so it is opt-in only
- [ ] T340 Whoop API client (OAuth)
- [ ] T341 Strava API client (OAuth) — activity context for insights
- [ ] T342 All API clients land in the same `RawReading` pipeline — no new data model (SC-055)

---

## Sequencing & Dependencies

```
Phase 1 (abstraction) ──┬──> Phase 2 (file ingest, MVP) ──> Phase 3 (provenance) ──> Phase 4 (safety)
                        └──> Phase 5 (companion, v2) ──> Phase 6 (vendor APIs, v2)
```

- Phase 2 is the MVP. Ship it alone; it delivers value with no mobile work.
- Phase 4 is cheap and high-value — do not defer it behind Phase 5.
- Phase 5/6 are v2. Spec'd here so the abstraction in Phase 1 is built to accommodate them (SC-055).

## Critical Constraints (do not violate)

1. **No vendor-specific code above the ingest layer** (FR-050, SC-055). Adding a vendor must not touch dashboard, safety, or models.
2. **Local-first.** No v1 route requires a vendor cloud (FR-058). Health data does not leave the LAN in v1.
3. **Terms before code** (FR-060). Documented per vendor, before implementation.
4. **No merging of conflicting sources** (FR-056). Surfaced, never averaged.
5. **Idempotency is tested** (FR-052). Re-ingest is a no-op, proven by fixture test.
6. **Timezone conversion is explicit and tested** — the 2026-09-09 chrono incident is the precedent.
