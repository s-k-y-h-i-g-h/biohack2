//! Engine library for biohacker tracking platform.
//!
//! Provides:
//! - Core data models (LogEntry, CatalogItem, Stack, VitalsEntry, Alert, Insight)
//! - Safety protocol engine (stimulant tachycardia, hypertensive urgency, serotonin syndrome)
//! - Catalog with 32 substance seed data
//! - SQLite-backed persistence via sqlx (when built natively)
//! - LocalStorage persistence via gloo_storage (when built for WASM)
//!
//! `db` re-exports are gated behind the same `db` feature as the module so the
//! glob never collides with `catalog::seed_catalog` (fn) vs `db::seed_catalog`
//! (async fn) in WASM builds where `db` is absent.

/// Sender-side delivery buffer (T334, R9) -- device SQLite queue for the
/// companion push path; native only (the WASM bundle never pays for it).
#[cfg(feature = "db")]
pub mod buffer;

pub mod candidates;
pub mod catalog;
pub mod conflicts;
pub mod coverage;
pub mod dashboard;
pub mod explain;
pub mod food;
pub mod ingest;
pub mod insights;
pub mod mechanisms;
pub mod models;
pub mod nutrient_ref;
pub mod pharmacokinetics;
pub mod pk_absorption;
pub mod pk_assignments;
pub mod pk_depot;
pub mod pk_parameters;
pub mod pk_params;
pub mod redose;
pub mod safety;
pub mod usage;

#[cfg(feature = "db")]
pub mod db;

pub use catalog::*;
pub use mechanisms::*;
pub use models::*;
pub use safety::*;

// Note: `db` is deliberately NOT glob re-exported — `db::seed_catalog` (async,
// DB insert) would collide with `catalog::seed_catalog` (sync, seed data).
// Consumers use `engine::db::…` paths explicitly.
#[cfg(feature = "db")]
pub use db::DbPool;
