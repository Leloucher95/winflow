//! Running a rule on one file (spec §6.1-5 to 7). The chain runner is the building block a future
//! graph editor reuses for each branch (spec §14.3).

use crate::actions::{apply_step, ActionContext, ActionError, StepEnv};
use crate::conditions::{matches, FileFacts};
use crate::journal::{unique_token, Journal, NoJournal, StepIntent};
use crate::model::{Action, Rule, Trigger};
use crate::reconcile::{reconcile, Reconciled};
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
    /// What undo needs; filled in by the agent when the run ends.
    pub undo: Option<crate::undo::UndoData>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainOutcome {
    pub steps: Vec<StepRecord>,
    pub produced: Vec<PathBuf>,
    /// Where the file is after the last step that ran.
    pub final_path: PathBuf,
    pub error: Option<String>,
    /// `is_transient()` of the error that stopped the chain (spec §6.6.6); `false` without error.
    pub transient: bool,
}

/// Where a chain stands in the journal (spec §6.6.5): the next step to run, the path it receives, and the
/// intent of a step that was started but not recorded as done (to reconcile first).
#[derive(Debug, Clone, PartialEq)]
pub struct ChainState {
    pub next_index: usize,
    pub current: PathBuf,
    /// Expected to be the intent of step `next_index`.
    pub intent: Option<StepIntent>,
}

/// Whether a file that just appeared is the business of this rule: `FileAppeared` only, and `path` inside its
/// folder. Scheduled folder rules never react to file events.
pub fn trigger_covers(trigger: &Trigger, path: &Path) -> bool {
    matches!(trigger, Trigger::FileAppeared { .. }) && folder_covers(trigger, path)
}

/// Whether `path` is inside the trigger's folder (directly, or at any depth when recursive), whatever the
/// trigger type.
pub fn folder_covers(trigger: &Trigger, path: &Path) -> bool {
    let Some((folder, recursive)) = trigger.folder() else {
        return false;
    };
    let folder = normalize(folder);
    let path = normalize(path);
    if recursive {
        path != folder && path.starts_with(&folder)
    } else {
        path.parent() == Some(folder.as_path())
    }
}

/// Paths are case-insensitive on Windows.
fn normalize(path: &Path) -> PathBuf {
    PathBuf::from(crate::paths::path_key(path))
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
    run_chain_durable(
        actions,
        ChainState {
            next_index: 0,
            current: start.to_path_buf(),
            intent: None,
        },
        ctx,
        &NoJournal,
        &unique_token(),
        on_target,
    )
}

/// Runs `actions` from `state.next_index` on `state.current`, each step framed by `journal` (spec §6.6.5).
/// A started step (`state.intent`) is reconciled first: found finished, it is recorded as done; otherwise
/// it is run again. Stops at the first error, a journal write included. `steps` and `produced` only hold
/// what this call ran or found finished. `token` names the steps' work files: the same job must pass the
/// same token on every attempt.
pub fn run_chain_durable(
    actions: &[Action],
    state: ChainState,
    ctx: &ActionContext,
    journal: &dyn Journal,
    token: &str,
    on_target: &dyn Fn(&Path),
) -> ChainOutcome {
    let mut index = state.next_index;
    let mut outcome = ChainOutcome {
        steps: Vec::with_capacity(actions.len().saturating_sub(index)),
        produced: Vec::new(),
        final_path: state.current,
        error: None,
        transient: false,
    };

    if let Some(intent) = state.intent {
        debug_assert_eq!(intent.index, index, "the intent belongs to the next step");
        match reconcile(&intent) {
            Ok(Reconciled::Redo) => {}
            Ok(Reconciled::Done(step)) => {
                let record = StepRecord {
                    action: intent.action.kind().into(),
                    input: intent.input.clone(),
                    output: Some(step.output.clone()),
                    error: None,
                };
                if !finish_step(
                    &mut outcome,
                    journal,
                    index,
                    record,
                    step.produced,
                    step.output,
                ) {
                    return outcome;
                }
                index += 1;
            }
            Ok(Reconciled::SourceMissing(p)) => {
                fail(
                    &mut outcome,
                    &intent.action,
                    intent.input,
                    ActionError::SourceMissing(p),
                );
                return outcome;
            }
            Err(e) => {
                fail(&mut outcome, &intent.action, intent.input, e);
                return outcome;
            }
        }
    }

    for (index, action) in actions.iter().enumerate().skip(index) {
        let input = outcome.final_path.clone();
        let env = StepEnv {
            index,
            token,
            journal,
            on_target,
        };
        match apply_step(action, &input, ctx, &env) {
            Ok(step) => {
                let record = StepRecord {
                    action: action.kind().into(),
                    input,
                    output: Some(step.output.clone()),
                    error: None,
                };
                if !finish_step(
                    &mut outcome,
                    journal,
                    index,
                    record,
                    step.produced,
                    step.output,
                ) {
                    break;
                }
            }
            Err(e) => {
                fail(&mut outcome, action, input, e);
                break;
            }
        }
    }
    outcome
}

/// Records a finished step in `journal`, then in `outcome`. If the journal refuses it, the step's effects are
/// still reported (they are on disk) with the journal error, and the chain stops: returns `false`.
fn finish_step(
    outcome: &mut ChainOutcome,
    journal: &dyn Journal,
    index: usize,
    mut record: StepRecord,
    produced: Vec<PathBuf>,
    next: PathBuf,
) -> bool {
    let written = journal.step_done(index, &record, &produced, &next);
    outcome.produced.extend(produced);
    outcome.final_path = next;
    match written {
        Ok(()) => {
            outcome.steps.push(record);
            true
        }
        Err(detail) => {
            let e = ActionError::Journal(detail);
            record.error = Some(e.to_string());
            outcome.steps.push(record);
            stop(outcome, &e);
            false
        }
    }
}

/// Records the failed step and stops the chain on `e`.
fn fail(outcome: &mut ChainOutcome, action: &Action, input: PathBuf, e: ActionError) {
    outcome.steps.push(StepRecord {
        action: action.kind().into(),
        input,
        output: None,
        error: Some(e.to_string()),
    });
    stop(outcome, &e);
}

fn stop(outcome: &mut ChainOutcome, e: &ActionError) {
    outcome.error = Some(e.to_string());
    outcome.transient = e.is_transient();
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
        undo: None,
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
