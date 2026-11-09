//! Running a rule on one file (spec §6.1-5 to 7). The chain runner is the building block a future
//! graph editor reuses for each branch (spec §14.3).

use crate::actions::{apply_with, ActionContext};
use crate::conditions::{matches, FileFacts};
use crate::model::{Action, Rule, Trigger};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RunStatus {
    Success,
    Failed,
    /// Conditions were not met: nothing ran, nothing is recorded.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StepRecord {
    /// `Action::kind()`.
    pub action: String,
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunReport {
    pub rule_id: Option<i64>,
    pub rule_name: String,
    pub source: PathBuf,
    pub final_path: Option<PathBuf>,
    pub status: RunStatus,
    pub error: Option<String>,
    pub steps: Vec<StepRecord>,
    pub produced: Vec<PathBuf>,
    pub started_at: DateTime<Local>,
    pub finished_at: DateTime<Local>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainOutcome {
    pub steps: Vec<StepRecord>,
    pub produced: Vec<PathBuf>,
    /// Where the file is after the last step that ran.
    pub final_path: PathBuf,
    pub error: Option<String>,
}

/// Whether `path` is inside the trigger's folder (directly, or at any depth when recursive).
pub fn trigger_covers(trigger: &Trigger, path: &Path) -> bool {
    let Trigger::FileAppeared { folder, recursive } = trigger;
    let folder = normalize(folder);
    let path = normalize(path);
    if *recursive {
        path != folder && path.starts_with(&folder)
    } else {
        path.parent() == Some(folder.as_path())
    }
}

/// Paths are case-insensitive on Windows.
fn normalize(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    } else {
        path.to_path_buf()
    }
}

/// Runs actions in sequence; each one receives the path produced by the previous one. Stops at the first error.
pub fn run_chain(actions: &[Action], start: &Path, ctx: &ActionContext) -> ChainOutcome {
    run_chain_with(actions, start, ctx, &|_| {})
}

/// [`run_chain`] that reports every path an action is about to create (see `apply_with`).
pub fn run_chain_with(
    actions: &[Action],
    start: &Path,
    ctx: &ActionContext,
    on_target: &dyn Fn(&Path),
) -> ChainOutcome {
    let mut outcome = ChainOutcome {
        steps: Vec::with_capacity(actions.len()),
        produced: Vec::new(),
        final_path: start.to_path_buf(),
        error: None,
    };
    for action in actions {
        let input = outcome.final_path.clone();
        match apply_with(action, &input, ctx, on_target) {
            Ok(step) => {
                outcome.steps.push(StepRecord {
                    action: action.kind().into(),
                    input,
                    output: Some(step.output.clone()),
                    error: None,
                });
                outcome.produced.extend(step.produced);
                outcome.final_path = step.output;
            }
            Err(e) => {
                let message = e.to_string();
                outcome.steps.push(StepRecord {
                    action: action.kind().into(),
                    input,
                    output: None,
                    error: Some(message.clone()),
                });
                outcome.error = Some(message);
                break;
            }
        }
    }
    outcome
}

/// Evaluates the rule's conditions on `path`, then runs its actions.
pub fn run_rule(rule: &Rule, path: &Path, ctx: &ActionContext) -> RunReport {
    run_rule_with(rule, path, ctx, &|_| {})
}

/// [`run_rule`] that reports every path an action is about to create (see `apply_with`).
pub fn run_rule_with(
    rule: &Rule,
    path: &Path,
    ctx: &ActionContext,
    on_target: &dyn Fn(&Path),
) -> RunReport {
    let started_at = Local::now();
    let mut report = RunReport {
        rule_id: rule.id,
        rule_name: rule.name.clone(),
        source: path.to_path_buf(),
        final_path: None,
        status: RunStatus::Skipped,
        error: None,
        steps: vec![],
        produced: vec![],
        started_at,
        finished_at: started_at,
    };

    match FileFacts::from_path(path) {
        Err(e) => {
            report.status = RunStatus::Failed;
            report.error = Some(format!("Lecture du fichier impossible : {e}"));
        }
        Ok(facts) if !matches(rule.match_mode, &rule.conditions, &facts) => {}
        Ok(_) => {
            let chain = run_chain_with(&rule.actions, path, ctx, on_target);
            report.status = if chain.error.is_some() {
                RunStatus::Failed
            } else {
                RunStatus::Success
            };
            report.final_path = Some(chain.final_path);
            report.error = chain.error;
            report.steps = chain.steps;
            report.produced = chain.produced;
        }
    }
    report.finished_at = Local::now();
    report
}
