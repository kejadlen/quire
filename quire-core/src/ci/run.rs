//! Run-level metadata for CI execution.
//!
//! The full `Run` lifecycle (state machine, db rows, log files) lives
//! in the server-side orchestration, currently removed pending the
//! rearchitecture (`docs/plans/2026-08-12-ci-rearchitecture.md`).
//! This module carries the immutable push facts every executor needs.

use jiff::Timestamp;

/// Immutable metadata for a CI run.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunMeta {
    /// The commit SHA that triggered this run.
    pub sha: String,
    /// The full ref name (e.g. `refs/heads/main`).
    pub r#ref: String,
    /// When the push occurred.
    pub pushed_at: Timestamp,
}
