//! A rule's flow (spec §14): nodes linked from the trigger. A file always walks a single path: a branch picks
//! exactly one of its ports, so a run stays a linear list of steps.

use crate::conditions::{matches, FileFacts};
use crate::model::{Action, Condition, MatchMode, PowerMode};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use ts_rs::TS;

/// `Edge::from` of the link that leaves the trigger.
pub const TRIGGER: &str = "trigger";
/// The only port of the trigger and of an action.
pub const OUT: &str = "out";
/// The port of a branch taken when no case holds.
pub const ELSE: &str = "else";
pub const ELSE_LABEL: &str = "Sinon";
/// `StepRecord::action` and `PlannedStep::action` of a crossed branch.
pub const BRANCH: &str = "branch";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Flow {
    pub trigger_position: Option<Position>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Node {
    /// Unique in the rule and stable from one save to the next.
    pub id: String,
    /// `None`: the editor lays it out.
    pub position: Option<Position>,
    pub kind: NodeKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum NodeKind {
    Action {
        action: Action,
    },
    /// One port per case, plus [`ELSE`].
    Branch {
        cases: Vec<Case>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Case {
    /// Also the name of its port.
    pub id: String,
    pub label: String,
    pub match_mode: MatchMode,
    pub conditions: Vec<Check>,
}

/// A condition, or its opposite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Check {
    pub negate: bool,
    pub condition: Condition,
}

impl From<Condition> for Check {
    fn from(condition: Condition) -> Check {
        Check {
            negate: false,
            condition,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Edge {
    pub from: String,
    pub port: String,
    pub to: String,
}

/// The first case that holds, top to bottom, as (port, label).
pub fn choose<'a>(cases: &'a [Case], facts: &FileFacts) -> (&'a str, &'a str) {
    cases
        .iter()
        .find(|c| matches(c.match_mode, &c.conditions, facts))
        .map_or((ELSE, ELSE_LABEL), |c| (&c.id, &c.label))
}

/// Whether one of these cases looks inside archives.
pub fn look_inside(cases: &[Case]) -> bool {
    cases
        .iter()
        .flat_map(|c| &c.conditions)
        .any(|c| matches!(c.condition, Condition::ArchiveContent { .. }))
}

impl Flow {
    /// Whether some branch looks inside archives.
    pub fn looks_inside(&self) -> bool {
        self.nodes
            .iter()
            .any(|n| matches!(&n.kind, NodeKind::Branch { cases } if look_inside(cases)))
    }

    /// `actions` chained from the trigger, with ids `n1`, `n2`...
    pub fn line(actions: Vec<Action>) -> Flow {
        let mut flow = Flow::default();
        flow.append(TRIGGER, OUT, actions);
        flow
    }

    /// Adds `actions` as a chain leaving `port` of `from`.
    pub(crate) fn append(&mut self, from: &str, port: &str, actions: Vec<Action>) {
        let (mut from, mut port) = (from.to_string(), port.to_string());
        for action in actions {
            let id = format!("n{}", self.nodes.len() + 1);
            self.edges.push(Edge {
                from,
                port,
                to: id.clone(),
            });
            self.nodes.push(Node {
                id: id.clone(),
                position: None,
                kind: NodeKind::Action { action },
            });
            (from, port) = (id, OUT.to_string());
        }
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The node `port` of `from` leads to; `None`: the path ends there.
    pub fn next(&self, from: &str, port: &str) -> Option<&Node> {
        let edge = self
            .edges
            .iter()
            .find(|e| e.from == from && e.port == port)?;
        self.node(&edge.to)
    }

    pub fn actions(&self) -> impl Iterator<Item = (&Node, &Action)> {
        self.nodes.iter().filter_map(|n| match &n.kind {
            NodeKind::Action { action } => Some((n, action)),
            NodeKind::Branch { .. } => None,
        })
    }

    /// Whether this file reaches an action from the trigger.
    pub fn takes(&self, facts: &FileFacts) -> bool {
        let mut node = self.next(TRIGGER, OUT);
        // Bounded: a corrupt flow with a loop ends too.
        for _ in 0..self.nodes.len() {
            match node.map(|n| (&n.id, &n.kind)) {
                None => return false,
                Some((_, NodeKind::Action { .. })) => return true,
                Some((id, NodeKind::Branch { cases })) => {
                    node = self.next(id, choose(cases, facts).0);
                }
            }
        }
        false
    }

    /// Whether the file the trigger gives stays where it is, whatever way it takes.
    pub fn leaves_the_file(&self) -> bool {
        let mut todo = vec![TRIGGER];
        let mut seen = HashSet::new();
        while let Some(from) = todo.pop() {
            for edge in self.edges.iter().filter(|e| e.from == from) {
                let kind = self.node(&edge.to).map(|n| &n.kind);
                if let Some(NodeKind::Action { action }) = kind {
                    match action {
                        Action::Rename { .. }
                        | Action::Move { .. }
                        | Action::ChangeExtension { .. }
                        | Action::ConvertToPdf { keep_source: false }
                        | Action::Compress { keep_source: false } => return false,
                        // The way goes on with another file.
                        Action::ConvertToPdf { .. } | Action::Compress { .. } => continue,
                        Action::Copy { .. }
                        | Action::Extract
                        | Action::Notify { .. }
                        | Action::Power { .. }
                        | Action::RunScript { .. } => {}
                    }
                }
                if seen.insert(&edge.to) {
                    todo.push(&edge.to);
                }
            }
        }
        true
    }

    /// Every node after all those that lead to it; `None` if the links form a loop.
    pub(crate) fn sorted(&self) -> Option<Vec<&Node>> {
        let mut incoming: HashMap<&str, usize> = HashMap::new();
        for e in self.edges.iter().filter(|e| e.from != TRIGGER) {
            *incoming.entry(&e.to).or_default() += 1;
        }
        let mut sorted: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|n| !incoming.contains_key(n.id.as_str()))
            .collect();
        let mut at = 0;
        while let Some(node) = sorted.get(at).copied() {
            at += 1;
            for e in self.edges.iter().filter(|e| e.from == node.id) {
                let left = incoming.entry(&e.to).or_default();
                *left = left.saturating_sub(1);
                if *left == 0 {
                    sorted.extend(self.node(&e.to));
                }
            }
        }
        (sorted.len() == self.nodes.len()).then_some(sorted)
    }

    /// The rule's only `Power` action, wherever it is.
    pub fn power(&self) -> Option<(PowerMode, u32)> {
        self.actions().find_map(|(_, a)| match a {
            Action::Power {
                mode,
                countdown_secs,
            } => Some((*mode, *countdown_secs)),
            _ => None,
        })
    }

    /// The nodes in link order when no branch is met; `None` with a branch (or a loop).
    pub fn as_line(&self) -> Option<Vec<&Node>> {
        let mut line = vec![];
        let mut next = self.next(TRIGGER, OUT);
        while let Some(node) = next {
            if line.len() == self.nodes.len() || matches!(node.kind, NodeKind::Branch { .. }) {
                return None;
            }
            line.push(node);
            next = self.next(&node.id, OUT);
        }
        Some(line)
    }
}
