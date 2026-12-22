//! Rules as v0.3 stored them (`schemaVersion` 1): one trigger, one list of conditions, one list of actions.

use crate::flow::{Case, Check, Edge, Flow, Node, NodeKind, OUT, TRIGGER};
use crate::model::{Action, Condition, MatchMode, Trigger};
use serde::Deserialize;

/// Label of the only case of a converted rule.
pub const CONVERTED_LABEL: &str = "Correspond";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleV1 {
    pub id: Option<i64>,
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub match_mode: MatchMode,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
}

impl RuleV1 {
    /// Deterministic: the same rule always gets the same ids. The hidden conditions of a rule with no folder
    /// are dropped: they never applied.
    pub fn into_flow(
        trigger: &Trigger,
        match_mode: MatchMode,
        conditions: Vec<Condition>,
        actions: Vec<Action>,
    ) -> Flow {
        if conditions.is_empty() || trigger.is_system() {
            return Flow::line(actions);
        }
        let case = Case {
            id: "c1".into(),
            label: CONVERTED_LABEL.into(),
            match_mode,
            conditions: conditions.into_iter().map(Check::from).collect(),
        };
        let mut flow = Flow {
            trigger_position: None,
            nodes: vec![Node {
                id: "n1".into(),
                position: None,
                kind: NodeKind::Branch { cases: vec![case] },
            }],
            edges: vec![Edge {
                from: TRIGGER.into(),
                port: OUT.into(),
                to: "n1".into(),
            }],
        };
        flow.append("n1", "c1", actions);
        flow
    }
}
