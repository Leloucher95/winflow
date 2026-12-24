//! Dry run of a rule on a real file (spec §6.5): nothing is written, converted or notified.
//! Known limits: the trigger is ignored (the sample file may be anywhere), and collisions between two steps
//! of the same chain are approximate, because the disk is not modified between steps. For the same reason a
//! branch sees the planned name but the original size. A result the rule would replace (`Trigger::replaces`) still
//! takes its name here.

use crate::actions::{modified_time, plan_action, PlannedStep};
use crate::archive::{file_names, is_archive};
use crate::conditions::FileFacts;
use crate::engine::facts_for;
use crate::flow::{choose, look_inside, NodeKind, BRANCH, OUT, TRIGGER};
use crate::model::{Action, Rule};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Simulation {
    pub file: PathBuf,
    /// Whether the file reaches an action. When it does not, `steps` still lists the branches it crossed.
    pub matched: bool,
    pub steps: Vec<PlannedStep>,
    /// Where the file would end up; `None` when nothing would run or a step would fail.
    pub final_path: Option<PathBuf>,
    pub error: Option<String>,
}

pub fn simulate_rule(rule: &Rule, path: &Path, now: DateTime<Local>) -> Simulation {
    let mut sim = Simulation {
        file: path.to_path_buf(),
        matched: false,
        steps: vec![],
        final_path: None,
        error: None,
    };
    let facts = match facts_for(path, false) {
        Ok(facts) => facts,
        Err(e) => {
            sim.error = Some(format!("Lecture du fichier impossible : {e}"));
            return sim;
        }
    };
    // Read once, from the real file, whatever its name becomes on the way.
    let mut entries = if rule.flow.looks_inside() && is_archive(facts.extension.as_deref()) {
        file_names(path)
    } else {
        Ok(None)
    };
    // Template tokens like {modified} keep referring to the original file at every step.
    let modified = modified_time(path, now);
    let mut current = path.to_path_buf();
    let mut next = rule.flow.next(TRIGGER, OUT);
    // Bounded: a corrupt flow with a loop ends too.
    for _ in 0..rule.flow.nodes.len() {
        let Some(node) = next else { break };
        let step = match &node.kind {
            NodeKind::Branch { cases } => {
                let mut seen = FileFacts::new(current.clone(), facts.size);
                if look_inside(cases) && is_archive(seen.extension.as_deref()) {
                    match &entries {
                        Ok(entries) => seen.entries = entries.clone(),
                        // As in the real run: not a « no ».
                        Err(e) => {
                            sim.error = Some(format!("Lecture du fichier impossible : {e}"));
                            return sim;
                        }
                    }
                }
                let (port, label) = choose(cases, &seen);
                PlannedStep {
                    action: BRANCH.into(),
                    input: current.clone(),
                    target: current.clone(),
                    next: current.clone(),
                    note: None,
                    node_id: None,
                    port: Some(port.into()),
                    label: Some(label.into()),
                }
            }
            NodeKind::Action { action } => {
                sim.matched = true;
                match plan_action(action, &current, modified, now) {
                    Ok(step) => step,
                    Err(e) => {
                        sim.error = Some(e.to_string());
                        return sim;
                    }
                }
            }
        };
        next = rule
            .flow
            .next(&node.id, step.port.as_deref().unwrap_or(OUT));
        if matches!(
            &node.kind,
            NodeKind::Action {
                action: Action::Compress { .. }
            }
        ) && step.next != current
        {
            let name = current.file_name().unwrap_or_default().to_string_lossy();
            entries = Ok(Some(vec![name.into_owned()]));
        }
        current = step.next.clone();
        sim.steps.push(PlannedStep {
            node_id: Some(node.id.clone()),
            ..step
        });
    }
    sim.final_path = sim.matched.then_some(current);
    sim
}
