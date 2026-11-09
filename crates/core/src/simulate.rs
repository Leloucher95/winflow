//! Dry run of a rule on a real file (spec §6.5): nothing is written, converted or notified.
//! Known limits: the trigger is ignored (the sample file may be anywhere), and collisions between two steps
//! of the same chain are approximate, because the disk is not modified between steps.

use crate::actions::{modified_time, plan_action, PlannedStep};
use crate::conditions::{matches, FileFacts};
use crate::model::Rule;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Simulation {
    pub file: PathBuf,
    /// Whether the conditions hold for this file.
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
    let facts = match FileFacts::from_path(path) {
        Ok(facts) => facts,
        Err(e) => {
            sim.error = Some(format!("Lecture du fichier impossible : {e}"));
            return sim;
        }
    };
    if !matches(rule.match_mode, &rule.conditions, &facts) {
        return sim;
    }
    sim.matched = true;

    // Template tokens like {modified} keep referring to the original file at every step.
    let modified = modified_time(path, now);
    let mut current = path.to_path_buf();
    for action in &rule.actions {
        match plan_action(action, &current, modified, now) {
            Ok(step) => {
                current = step.next.clone();
                sim.steps.push(step);
            }
            Err(e) => {
                sim.error = Some(e.to_string());
                return sim;
            }
        }
    }
    sim.final_path = Some(current);
    sim
}
