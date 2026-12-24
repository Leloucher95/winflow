//! Shared fixtures for winflow-core integration tests.
#![allow(dead_code)]

use std::path::PathBuf;
use winflow_core::*;

pub fn folder() -> PathBuf {
    std::env::temp_dir().join("entree")
}

pub fn sample_rule() -> Rule {
    sample_v1().into()
}

pub fn sample_v1() -> RuleV1 {
    RuleV1 {
        id: None,
        name: "Factures".into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folders: vec![folder()],
            recursive: false,
            changes: false,
            replace: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![Condition::Extension {
            any_of: vec!["pdf".into()],
        }],
        actions: vec![Action::Move {
            destination: std::env::temp_dir().join("classes"),
        }],
    }
}

pub fn edge(from: &str, port: &str, to: &str) -> Edge {
    Edge {
        from: from.into(),
        port: port.into(),
        to: to.into(),
    }
}

pub fn act(id: &str, action: Action) -> Node {
    Node {
        id: id.into(),
        position: None,
        kind: NodeKind::Action { action },
    }
}

pub fn branch(id: &str, cases: Vec<Case>) -> Node {
    Node {
        id: id.into(),
        position: None,
        kind: NodeKind::Branch { cases },
    }
}

pub fn case(id: &str, label: &str, conditions: Vec<Condition>) -> Case {
    Case {
        id: id.into(),
        label: label.into(),
        match_mode: MatchMode::All,
        conditions: conditions.into_iter().map(Check::from).collect(),
    }
}

pub fn ext(e: &str) -> Condition {
    Condition::Extension {
        any_of: vec![e.into()],
    }
}

pub fn contains(text: &str) -> Condition {
    Condition::NameContains {
        text: text.into(),
        case_sensitive: false,
    }
}

pub fn mv(to: &std::path::Path) -> Action {
    Action::Move {
        destination: to.to_path_buf(),
    }
}

pub fn rename(template: &str) -> Action {
    Action::Rename {
        template: template.into(),
    }
}

pub fn notify() -> Action {
    Action::Notify {
        title: "Rangé".into(),
        body: "{name}.{ext}".into(),
    }
}

/// trigger → « Images » (jpg): move to `photos` ; « Factures »: rename ; both then notify. « Sinon »: nothing.
pub fn tri(photos: &std::path::Path) -> Flow {
    Flow {
        trigger_position: None,
        nodes: vec![
            branch(
                "b",
                vec![
                    case("c1", "Images", vec![ext("jpg")]),
                    case("c2", "Factures", vec![contains("facture")]),
                ],
            ),
            act("photo", mv(photos)),
            act("nom", rename("F_{name}")),
            act("fin", notify()),
        ],
        edges: vec![
            edge("trigger", "out", "b"),
            edge("b", "c1", "photo"),
            edge("b", "c2", "nom"),
            edge("photo", "out", "fin"),
            edge("nom", "out", "fin"),
        ],
    }
}

/// Watches [`folder`] with this flow.
pub fn flow_rule(flow: Flow) -> Rule {
    Rule {
        flow,
        ..sample_rule()
    }
}
