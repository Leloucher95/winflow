//! Step journal (spec §6.6.5): what an action is about to do is recorded before it touches the disk, so a
//! chain interrupted by a crash can be reconciled. The agent implements [`Journal`] on its store.

use crate::engine::StepRecord;
use crate::model::Action;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IntentPhase {
    /// The target may or may not have been created yet.
    Planned,
    /// `Extract` only: the work folder is full, it may or may not have been renamed to the target yet.
    Filled,
    /// `ConvertToPdf` and `Compress`: the result is in place, the original may not have been deleted yet.
    Placed,
}

/// What a step is about to create: everything reconciliation needs (spec §6.6.5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepIntent {
    pub index: usize,
    /// The flow node being run. `None` in jobs started by v0.3 (the store then finds it by rank).
    #[serde(default)]
    pub node_id: Option<String>,
    pub action: Action,
    pub input: PathBuf,
    /// The candidate name about to be created.
    pub target: PathBuf,
    /// The work file the step may write its bytes to before placing them at `target`.
    pub partial: Option<PathBuf>,
    pub phase: IntentPhase,
    /// `ConvertToPdf`: fingerprint of the original as it was converted. `None` in intents older than v0.5.
    #[serde(default)]
    pub made_from: Option<String>,
}

/// Durable record of a chain's progress. An `Err` stops the step before any further disk change.
pub trait Journal {
    /// Before creating `i.target` (every candidate name) and before creating `i.partial`.
    fn intent(&self, i: &StepIntent) -> Result<(), String>;
    /// `ConvertToPdf`, `Compress`: the result is placed, the original is not deleted yet.
    fn placed(&self, i: &StepIntent) -> Result<(), String>;
    /// The step is over: `next` is the path handed to the following step.
    fn step_done(
        &self,
        index: usize,
        record: &StepRecord,
        produced: &[PathBuf],
        next: &Path,
    ) -> Result<(), String>;
}

/// For runs outside the durable queue (tests, direct calls): records nothing.
pub struct NoJournal;

impl Journal for NoJournal {
    fn intent(&self, _: &StepIntent) -> Result<(), String> {
        Ok(())
    }

    fn placed(&self, _: &StepIntent) -> Result<(), String> {
        Ok(())
    }

    fn step_done(&self, _: usize, _: &StepRecord, _: &[PathBuf], _: &Path) -> Result<(), String> {
        Ok(())
    }
}

/// The work file of step `index` of job `token`: `dir/.winflow-{token}-{index}.partial`. Deterministic, so it
/// is known (and journaled) before it is created.
pub fn partial_path(dir: &Path, token: &str, index: usize) -> PathBuf {
    dir.join(format!(".winflow-{token}-{index}.partial"))
}

/// A token unique within this process, `p{pid}-{n}`, for runs that have no job id.
pub fn unique_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "p{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
