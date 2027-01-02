# Spec 004 — Research & Decisions

Wearable health ingest. One section per decision, each with its verification
basis. Gates in `tasks.md` reference this file; nothing here is a placeholder.

## R1 — Phase 2 route basis (gate FR-060) — 2026-11-18

**Decision**: Phase 2 touches no vendor service. The only route is the user
manually exporting their own data with the vendor's own export feature and
handing the file to `biohack2 ingest`.

| Vendor | Official user export | How biohack2 receives it |
|---|---|---|
| Garmin (Connect) | per-activity FIT/GPX download; account data request (ZIP) | file on disk |
| Withings | account data export (CSV ZIP) | file on disk |
| Oura | CSV/JSON daily metrics export from account settings | file on disk |
| Whoop | CSV/JSON account data export | file on disk |
| Apple Health | manual export → ZIP with XML | out of scope v1 (needs XML mapping, T314 territory) |
| Fitbit | user data export (ZIP of CSVs) | file on disk |

No scraping, no credentials, no programmatic vendor access, no reverse-
engineered companion-app protocols in Phase 2. The data subject initiates
everything, so there is no vendor-terms exposure to review — this document *is*
the FR-060 record for file ingest. Phases 5–6 (companion push, vendor APIs)
each need their own documented basis before their code.

## R2 — Parser library decision (T310), licences verified — 2026-11-18

Verified live against crates.io on 2026-11-18:

| Crate | Version | Licence | Status | Decision |
|---|---|---|---|---|
| `fitparser` | 0.12.0 | **MIT** | updated 2026-11-03, ~107k downloads, edition 2024 | **Adopt** for T312 (FIT → RawReading). Native-only dependency; FIT never needs to run in WASM. |
| `csv` | 1.4.0 | **Unlicense OR MIT** | maintained | **Adopt** for T313 generic CSV parsing. Pure Rust; parsing from in-memory `&[u8]`/`&str` is WASM-safe (no fs in that path). |
| — JSON | — | — | `serde_json` already in engine | Use existing dependency. |

MIT is compatible with this project's licence; dual Unlicense/MIT is public-
domain-equivalent. No copyleft enters the tree.

## R3 — `record_id` synthesis for files with no id column — 2026-11-18

Idempotency (FR-052) needs a stable per-record key. Exports often have none.

**Decision**: if the `record_id` column/field is absent, synthesise
`fnv1a64-<16 hex>` over the trimmed raw record text (the verbatim CSV line or
the JSON object's canonical form).

- **Why FNV-1a/64, not a crypto hash**: this is a dedupe key, not a security
  boundary; FNV is dependency-free and WASM-trivial. Birthday-collision risk
  is negligible at health-record volumes (~4·10⁹ records for 50%).
- **Why content-based, not row-index**: re-ingesting the same export must be a
  no-op (SC-051) even if the user edited unrelated rows above — but note the
  flip side: a *corrected* value produces a new id and re-ingests, which is
  the desired retry semantics (FR-059).
- Duplicate *content* in one file collapses by the (`source_id`,
  `source_record_id`) PK — acceptable: an identical measurement with no id
  carries no new information.

## R4 — Generic column contract (T313) — 2026-11-18

CSV header row required (names case-insensitive); JSON accepts an array of
objects or `{"readings": [...]}`. Extra columns are ignored for mapping but
kept verbatim in `payload`.

| Column | Required | Meaning |
|---|---|---|
| `timestamp` | yes | RFC 3339 **with explicit offset/Z**, or naive ISO **only** with `timezone` supplied. Naive-without-tz is refused (2026-09-09 precedent). |
| `metric` | yes | canonical lower-case name (`heart_rate`, `hrv`, `spo2`, …) |
| `value` | yes | number (JSON numeric or numeric string; dot decimal) |
| `unit` | for native mapping | e.g. `bpm`, `%`, `ms`; missing/unknown ⇒ routes to `custom_metrics`, never guessed |
| `timezone` | for naive timestamps | explicit offset (`+02:00`, `Z`) |
| `definition` | for gated metrics | e.g. `rmssd` vs `sdnn`; absent ⇒ `"unspecified"` ⇒ never lands on a native column |
| `record_id` | no | stable vendor id; absent ⇒ synthesised per R3 |

Design rule inherited from the registry: **definitions are never defaulted to
a "likely" value.** An HRV export without a `definition` column lands in
custom metrics flagged `unspecified` rather than silently polluting the RMSSD
column (FR-055).

## R4b — CLI ingest, IANA zones, failure retention (T315) — 2026-11-18

`cli/src/main.rs` gained `biohack2 ingest <file.csv|.json> --source <id> [--user]`.
Engine features `csv` and `chrono-tz` are both behind `file-ingest`, so the
WASM bundle stays lean (`cargo tree -p web --target wasm32-unknown-unknown`
contains neither).

Smoke-driven decisions:
- **IANA zone names** (`Europe/London`) are resolved via `chrono-tz` when the
  `timezone` column carries a name instead of an offset — real exports do
  this. The offset *applied* is recorded per the T306 contract; DST-ambiguous
  instants are rejected and retained, never guessed.
- **Timestamp grammar**: naive timestamps accept `T`/space separators, optional
  seconds, and fractional seconds; the `timezone` column accepts fixed offsets
  (`+00:00`, `+0000`), IANA names, and the explicit-UTC markers `Z`/`UTC`
  (recorded with offset `None` per the T306 contract).

- **Retained failures** (`ingest_failures`, FR-059) clear in two ways:
  content-keyed rows clear when the same record ingests successfully;
  ordinal-keyed rows (`record-N` from the parser) clear only when a later
  ingest of the same source re-examined position N and it passed
  (`ParseOutcome::records_seen` proves coverage). Positions beyond a shorter
  re-export stay retained. Verified end-to-end: keep / keep-dedupe / clear /
  shorter-file-keeps.

## R5 — WASM/IndexedDB persistence path (T304 remainder) — open


Investigation pending: web crate currently persists via server SQLite over the
sync API; a browser-local ingest path would need the ledger in IndexedDB with
the same PK semantics. Deferred deliberately — file ingest ships through the
native CLI/agent first (Phases 2–3 are native), so the WASM path has no
consumer until companion push (Phase 5) needs browser-resident staging.

## R6 — Android health-store access route (Phase 5 gate, FR-060) — 2027-01-02

**Route (T330)**: Health Connect (`androidx.health.connect`) — the Android
on-device health-data platform, successor to Google Fit. The companion app
(T335 read loop) reads through the Health Connect client library, batches
`RawReading`, and pushes to the server over the LAN pairing token (T332–T334).
The read path never leaves the device: no cloud, no vendor account, no scraping.

**Why not the alternatives**:
- Google Fit REST API — deprecated, cloud/account-bound; fails local-first.
- Vendor APIs (Oura, Whoop, Strava) — separate opt-in routes with their own
  terms basis (T339–T341); not the default Android path.
- Manual export (ZIP/CSV) — the Phase 2 basis already recorded (R1); Phase 5
  companion push needs its own record, and this is it.

**Terms basis (FR-060)**: the Health Connect client library is Apache 2.0
(compatible, no copyleft). Data lives on-device under the user Android
account; access is per-data-type runtime permission
(`android.permission.health.READ_*`), user-granted and revocable at the OS
level — consent is structural, not contractual. On-device reads need no
cloud sign-in; the server side is plain HTTP (no SDK, no terms exposure).
Platform support: Android 8.0+ (API 26) per the androidx client — verify the
current support matrix at implementation (T331/T335).

**Data-type mapping** (spec-004 signals): HeartRateRecord (HR) and
HeartRateVariabilityRecord (HRV), SleepSessionRecord + SleepStageRecord
(sleep stages), OxygenSaturationRecord (SpO2), BodyTemperatureRecord
(temperature), StepCountRecord (steps). Each maps onto existing `RawReading`
kinds — no new data model (SC-055 discipline).

**Gate status**: T330 complete — route + terms basis documented before code,
per FR-060. Unblocks T331 (Rust-Kotlin bridge decision, `uniffi` candidate —
still open) and T332 (push API definition). T331 is the next gate for
Rust-side work.

## R7 — Rust↔Kotlin bridge decision (T331), licence verified — 2027-01-02

**Decision**: `uniffi` (mozilla/uniffi-rs) is the Rust↔Kotlin bridge exposing
the engine to the Android companion app (spec-004 open questions: engine
exposed to Kotlin via a bridge, candidate uniffi). Kotlin calls generated
bindings from a UDL describing the shared surface (RawReading types, ingest
entry points, validation); no hand-written JNI.

**Licence**: MPL-2.0, verified 2027-01-02 via GitHub API
(`gh api repos/mozilla/uniffi-rs` → license.spdx_id = MPL-2.0). File-level
weak copyleft: the obligation attaches to uniffi own files; our UDL and
generated bindings are workspace files — compatible with the
`MIT OR Apache-2.0` dual licence, no GPL exposure.

**Maintenance**: active — 5,284 stars, last push 2026-12-31 (same API call).
Mozilla-maintained; the de-facto standard Rust→Kotlin/Swift binding generator.

**Why not the alternatives**:
- Hand-written JNI — zero extra deps, but a manual binding surface per exposed
  API with no typed contract; error-prone as the surface grows (Phase 5 and
  vendor clients T339–T342 all land through it).
- JSON-only over the LAN push API — covers T332 transport, but does not put
  engine logic (validation, FR-056 conflict rules) on-device; the bridge
  exists so Kotlin and Rust share one implementation, not two.
- No Rust Health Connect client exists (verified 2026-10-11, recorded in R6)
  — the bridge exposes our engine, not a platform SDK; uniffi needs none.

**Gate status**: T331 complete — decision + licence recorded before code,
per FR-060 discipline. Unblocks T332 (push API definition) and the T335
read-loop binding surface.

## R8 — LAN push API definition (T332) — 2027-01-02

**Decision**: companion devices push readings over the LAN to one
batched endpoint on biohack2-server, reusing the file-ingest pipeline
end to end:

- **Endpoint**: `POST /api/ingest/readings`. Body:
  `{"readings": [RawReading, ...]}` — the same envelope shape
  `ParseOutcome.readings` already produces for file ingest
  (engine/src/ingest/generic.rs). `RawReading` is serde-derived, so
  the wire format is the struct verbatim: source_id,
  source_record_id, metric, metric_definition, value, unit,
  observed_at, source_timezone, ingested_at, payload.
- **Auth**: `Authorization: Bearer <pairing-token>` on this route
  only. The token is issued by a one-time pairing handshake (server
  displays it — QR/text in the dashboard, T335 surface), stored in
  the DB, and replaced wholesale on re-pair; missing/stale token →
  401 with no partial ingest. Other LAN routes stay unauthenticated
  (single-user local app, DEFAULT_USER_ID): the device write path is
  the one surface that needs identity.
- **Batch cap**: 500 readings per request — one SQLite transaction
  per batch over LAN RTT; larger sender buffers split client-side
  (T333).
- **Ack**: `200` + `IngestReport` verbatim (ingested,
  duplicates_skipped, quarantined (id+reason), custom_metrics,
  vitals_rows, safety_alerts). Structurally invalid entries → `422`
  with a per-index reason list, nothing stored. `(source_id,
  source_record_id)` is the idempotency key (FR-051): a replayed
  batch is a no-op via the ledger (FR-052) — the no-duplication half
  of SC-053.
- **Handler path**: auth → envelope deserialize → `db::ingest_readings`
  (existing: ledger dedup, timestamp quarantine T307, custom-metric
  routing FR-055, conflict attribution FR-056, safety alerts FR-057)
  → report. No new ingest logic: transport + auth around the
  pipeline the CSV/JSON paths already prove.
- **No cloud**: server already binds 0.0.0.0 for LAN reach
  (server/src/main.rs); the token never leaves the LAN; offline
  buffering and ordered replay are sender-side (T333/T334). Sender
  replays in `observed_at` order; the server processes batch order as
  given; dedup makes replay safe. SC-052 (reading → dashboard < 10 s
  on LAN) is met by batch POST + immediate ingest — no polling
  window.

**Why not the alternatives**: reuse `/sync/push` — that is the
one-time localStorage migration upsert keyed by entity id, not
raw-reading ingest; merging would conflate migration semantics with
ledger idempotency. Token in env/config file — re-pair leaves orphans
and the secret sits outside the DB backup path; a DB-stored token
rides existing export/backup and pairing state survives restarts.

**Gate status**: T332 complete — contract recorded before code, per
FR-060 discipline. Unblocks T333 (sender buffering against this
contract), T334 (ordered, deduplicated delivery), T335 (pairing +
push from the companion read loop).

## R9 — Sender-side buffering (T333) — 2027-01-02

**Decision**: the sender keeps a durable, ordered queue of `RawReading`s
between the health-store read and a successful LAN push; readings
accumulate while biohack2 is unreachable and drain in order on reconnect
(R8 contract, SC-053):

- **Persistence**: append-only queue in sender-local durable storage
  (device SQLite; no cloud, FR-058). Each entry carries the idempotency
  key `(source_id, source_record_id)` (FR-051): a re-read of the same
  Health Connect record is a no-op enqueue; a replayed batch is a no-op
  ingest via the ledger (FR-052). Queue state is storage, never memory —
  survives app restart and OS background kill (T338).
- **Ordering**: drain in `observed_at` order, ties broken by enqueue
  sequence (FIFO). The server processes batch order as given (R8), so
  sender-side ordering is what makes delivered order match observed
  order. Batches split at the 500-reading cap (R8); one
  `POST /api/ingest/readings` per batch.
- **Drain protocol**: a batch leaves the queue only on `200` +
  `IngestReport` (R8 ack). Timeout, 5xx, or network loss = unknown
  state → replay the batch; ledger dedup makes replay safe. `422`
  per-index reasons → quarantine the flagged indices, re-submit the
  remainder (nothing was stored for the flagged ones).
- **Backoff**: unreachable server → exponential backoff with jitter,
  bounded. The read loop keeps enqueueing during backoff (T335); the
  queue absorbs the gap — T336: 24 h disconnect → ordered delivery, no
  loss, no duplication (SC-053).
- **Ack cross-check**: `ingested + duplicates_skipped + quarantined`
  reconciled against batch size per batch; a mismatch is logged, never
  silently dropped.
- **Placement**: buffer semantics in the engine crate (Rust), exposed
  through the uniffi UDL surface (R7) — one implementation of the
  ordering/dedup rules, testable without a device; Kotlin calls
  enqueue/drain through generated bindings.

**Why not the alternatives**: in-memory queue — dies on background kill
(T338), fails the no-loss half of SC-053. Server-side pull (devices
registered, server polls) — needs inbound reachability and device
discovery on the LAN; push keeps the device the initiator (R8) and the
pairing-token model unchanged. Per-reading POST — RTT per reading
instead of per 500-batch; SC-052 (< 10 s) would still hold, but
batching matches the one-SQLite-transaction-per-batch server model
(R8).

**Gate status**: T333 complete — buffering contract recorded against
R8 before code, per FR-060 discipline. Unblocks T334 (ordered,
deduplicated delivery — the drain protocol above is its spec) and T335
(the read loop enqueues into this buffer). T336/T338 test against it.
