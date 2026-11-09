//! Shared fixtures for winflow-core integration tests.
#![allow(dead_code)]

use std::path::PathBuf;
use winflow_core::*;

pub fn folder() -> PathBuf {
    std::env::temp_dir().join("entree")
}

pub fn sample_rule() -> Rule {
    Rule {
        id: None,
        name: "Factures".into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folder: folder(),
            recursive: false,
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
