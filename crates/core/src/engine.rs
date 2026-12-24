//! Running a rule on one file (spec §6.1-5 to 7). The chain runner is the building block a future
//! graph editor reuses for each branch (spec §14.3).

use crate::actions::{apply_step, ActionContext, ActionError, PreviousResult, StepEnv};
use crate::conditions::FileFacts;
use crate::flow::{choose, look_inside, Flow, Node, NodeKind, BRANCH, OUT, TRIGGER};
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StepRecord {
    /// `Action::kind()`, or `branch` for a crossed branch (then `output == input`).
    pub action: String,
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
    /// The flow node this step ran. `None` in runs older than v0.4.
    #[serde(default)]
    pub node_id: Option<String>,
    /// A crossed branch only: the port taken, and its label.
    #[serde(default)]
    pub port: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

/// Whether a step is an action (progress), not a crossed branch.
pub fn is_action(step: &StepRecord) -> bool {
    step.action != BRANCH
}

/// Where the recorded steps leave the file: the last node, and the port it left by.
pub fn position_after(steps: &[StepRecord]) -> Option<(String, String)> {
    let last = steps.last()?;
    let port = last.port.clone().unwrap_or_else(|| OUT.into());
    Some((last.node_id.clone()?, port))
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

/// Where a chain stands in the journal (spec §6.6.5).
#[derive(Debug, Clone, PartialEq)]
pub struct ChainState {
    /// Steps already recorded, crossed branches included; it names the steps' work files.
    pub next_index: usize,
    pub current: PathBuf,
    /// The last finished node and the port it left by ([`position_after`]); `None`: start at the trigger.
    pub after: Option<(String, String)>,
    /// A step started but not recorded as done. Reconciled first; its node is then the one to run, whatever
    /// `after` says.
    pub intent: Option<StepIntent>,
}

/// Whether a file that just appeared is the business of this rule: `FileAppeared` only, and `path` inside its
/// folder. Scheduled folder rules never react to file events.
pub fn trigger_covers(trigger: &Trigger, path: &Path) -> bool {
    matches!(trigger, Trigger::FileAppeared { .. }) && folder_covers(trigger, path)
}

/// [`trigger_covers`], for a file already there that was saved again when `changed`.
pub fn event_covers(trigger: &Trigger, path: &Path, changed: bool) -> bool {
    (!changed || trigger.takes_changes()) && trigger_covers(trigger, path)
}

/// Whether `path` is inside one of the trigger's folders (directly, or at any depth when recursive), whatever the
/// trigger type.
pub fn folder_covers(trigger: &Trigger, path: &Path) -> bool {
    let (folders, recursive) = trigger.folders();
    let path = normalize(path);
    folders.iter().map(|f| normalize(f)).any(|folder| {
        if recursive {
            path != folder && path.starts_with(&folder)
        } else {
            path.parent() == Some(folder.as_path())
        }
    })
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
    run_fresh(&Flow::line(actions.to_vec()), start, ctx, on_target)
}

/// The whole flow on `start`, outside the durable queue.
fn run_fresh(
    flow: &Flow,
    start: &Path,
    ctx: &ActionContext,
    on_target: &dyn Fn(&Path),
) -> ChainOutcome {
    run_flow_durable(
        flow,
        ChainState {
            next_index: 0,
            current: start.to_path_buf(),
            after: None,
            intent: None,
        },
        ctx,
        &NoJournal,
        &unique_token(),
        None,
        on_target,
    )
}

/// Walks `flow` from where `state` stands, each step framed by `journal` (spec §6.6.5). A branch looks at the
/// file as it is when the walk reaches it, and is recorded as a step of its own. A started action
/// (`state.intent`) is reconciled first: found finished, it is recorded as done; otherwise it is run again.
/// Stops at the first error, a journal write included. `steps` and `produced` only hold what this call ran or
/// found finished. `token` names the steps' work files: the same job must pass the same token on every attempt.
pub fn run_flow_durable(
    flow: &Flow,
    state: ChainState,
    ctx: &ActionContext,
    journal: &dyn Journal,
    token: &str,
    previous: Option<&dyn PreviousResult>,
    on_target: &dyn Fn(&Path),
) -> ChainOutcome {
    let mut index = state.next_index;
    let mut outcome = ChainOutcome {
        steps: Vec::new(),
        produced: Vec::new(),
        final_path: state.current,
        error: None,
        transient: false,
    };
    let mut next = match &state.after {
        Some((from, port)) => flow.next(from, port),
        None => flow.next(TRIGGER, OUT),
    };

    if let Some(intent) = state.intent {
        debug_assert_eq!(intent.index, index, "the intent belongs to the next step");
        next = intent
            .node_id
            .as_deref()
            .and_then(|id| flow.node(id))
            .or(next);
        let node_id = intent.node_id.clone();
        let failed = match reconcile(&intent) {
            Ok(Reconciled::Redo) => None,
            Ok(Reconciled::Done(step)) => {
                let record = StepRecord {
                    action: intent.action.kind().into(),
                    input: intent.input.clone(),
                    output: Some(step.output.clone()),
                    node_id: node_id.clone(),
                    ..Default::default()
                };
                if !finish_step(&mut outcome, journal, index, record, step.produced) {
                    return outcome;
                }
                index += 1;
                next = next.and_then(|n| flow.next(&n.id, OUT));
                None
            }
            Ok(Reconciled::SourceMissing(p)) => Some(ActionError::SourceMissing(p)),
            Err(e) => Some(e),
        };
        if let Some(e) = failed {
            fail(
                &mut outcome,
                intent.action.kind(),
                node_id,
                intent.input,
                &e,
            );
            return outcome;
        }
    }

    // Bounded: a corrupt flow with a loop ends too.
    for index in index..index + flow.nodes.len() {
        let Some(node) = next else { break };
        let input = outcome.final_path.clone();
        let node_id = Some(node.id.clone());
        let kind = match &node.kind {
            NodeKind::Action { action } => action.kind(),
            NodeKind::Branch { .. } => BRANCH,
        };
        let env = StepEnv {
            index,
            node_id: Some(&node.id),
            token,
            journal,
            previous,
            on_target,
        };
        match run_node(node, &input, ctx, &env) {
            Ok((record, produced)) => {
                next = flow.next(&node.id, record.port.as_deref().unwrap_or(OUT));
                if !finish_step(&mut outcome, journal, index, record, produced) {
                    break;
                }
            }
            Err(e) => {
                fail(&mut outcome, kind, node_id, input, &e);
                break;
            }
        }
    }
    outcome
}

/// What the conditions need to know about `path`; what an archive holds only if one asks (`inside`).
pub fn facts_for(path: &Path, inside: bool) -> std::io::Result<FileFacts> {
    let facts = FileFacts::from_path(path)?;
    if inside {
        facts.with_entries()
    } else {
        Ok(facts)
    }
}

/// Runs one node on `input`: the record of the finished step, and the files it created.
fn run_node(
    node: &Node,
    input: &Path,
    ctx: &ActionContext,
    env: &StepEnv,
) -> Result<(StepRecord, Vec<PathBuf>), ActionError> {
    let record = |action: &str, output: PathBuf| StepRecord {
        action: action.into(),
        input: input.to_path_buf(),
        output: Some(output),
        node_id: Some(node.id.clone()),
        ..Default::default()
    };
    match &node.kind {
        NodeKind::Action { action } => {
            let step = apply_step(action, input, ctx, env)?;
            Ok((record(action.kind(), step.output), step.produced))
        }
        NodeKind::Branch { cases } => {
            let facts = facts_for(input, look_inside(cases)).map_err(|e| {
                let gone = e.kind() == std::io::ErrorKind::NotFound;
                let error = ActionError::from(e);
                // Some unreachable shares are reported as `NotFound`: those are worth another try.
                if gone && !error.is_transient() {
                    ActionError::SourceMissing(input.to_path_buf())
                } else {
                    error
                }
            })?;
            let (port, label) = choose(cases, &facts);
            Ok((
                StepRecord {
                    port: Some(port.into()),
                    label: Some(label.into()),
                    ..record(BRANCH, input.to_path_buf())
                },
                vec![],
            ))
        }
    }
}

/// Records a finished step in `journal`, then in `outcome`. If the journal refuses it, the step's effects are
/// still reported (they are on disk) with the journal error, and the chain stops: returns `false`.
fn finish_step(
    outcome: &mut ChainOutcome,
    journal: &dyn Journal,
    index: usize,
    mut record: StepRecord,
    produced: Vec<PathBuf>,
) -> bool {
    let next = record
        .output
        .clone()
        .unwrap_or_else(|| record.input.clone());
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
fn fail(
    outcome: &mut ChainOutcome,
    action: &str,
    node_id: Option<String>,
    input: PathBuf,
    e: &ActionError,
) {
    outcome.steps.push(StepRecord {
        action: action.into(),
        input,
        error: Some(e.to_string()),
        node_id,
        ..Default::default()
    });
    stop(outcome, e);
}

fn stop(outcome: &mut ChainOutcome, e: &ActionError) {
    outcome.error = Some(e.to_string());
    outcome.transient = e.is_transient();
}

/// Sends `path` down the rule's flow; `Skipped` when it reaches no action.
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

    match facts_for(path, rule.flow.looks_inside()) {
        Err(e) => {
            report.status = RunStatus::Failed;
            report.error = Some(format!("Lecture du fichier impossible : {e}"));
        }
        Ok(facts) if !rule.flow.takes(&facts) => {}
        Ok(_) => {
            let chain = run_fresh(&rule.flow, path, ctx, on_target);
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
