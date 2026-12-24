use chrono::Local;
use std::fs;
use std::path::Path;
use winflow_core::actions::ActionContext;
use winflow_core::engine::*;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, Condition, MatchMode, Rule, RuleV1, Trigger};

fn trigger(folder: &Path, recursive: bool) -> Trigger {
    Trigger::FileAppeared {
        folders: vec![folder.to_path_buf()],
        recursive,
        changes: false,
        replace: false,
    }
}

fn rule(folder: &Path, conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
    RuleV1 {
        id: Some(7),
        name: "Test".into(),
        enabled: true,
        trigger: trigger(folder, false),
        match_mode: MatchMode::All,
        conditions,
        actions,
    }
    .into()
}

fn with_ctx<T>(f: impl FnOnce(&ActionContext) -> T) -> T {
    let notifier = RecordingNotifier::default();
    let converter = FakeConverter::default();
    let ctx = ActionContext {
        now: Local::now(),
        converter: Some(&converter),
        notifier: &notifier,
        script: None,
        rule_name: "",
    };
    f(&ctx)
}

#[test]
fn trigger_covers_direct_children_only() {
    let d = tempfile::tempdir().unwrap();
    let t = trigger(d.path(), false);
    assert!(trigger_covers(&t, &d.path().join("a.txt")));
    assert!(!trigger_covers(&t, &d.path().join("sub").join("a.txt")));
    assert!(!trigger_covers(
        &t,
        &std::env::temp_dir().join("autre").join("a.txt")
    ));
}

#[test]
fn trigger_covers_nested_when_recursive() {
    let d = tempfile::tempdir().unwrap();
    assert!(trigger_covers(
        &trigger(d.path(), true),
        &d.path().join("sub").join("a.txt")
    ));
}

#[cfg(windows)]
#[test]
fn trigger_is_case_insensitive_on_windows() {
    let t = Trigger::FileAppeared {
        folders: vec![r"C:\Entree".into()],
        recursive: false,
        changes: false,
        replace: false,
    };
    assert!(trigger_covers(&t, Path::new(r"c:\ENTREE\a.txt")));
}

#[test]
fn skipped_when_conditions_fail() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("a.txt");
    fs::write(&file, "x").unwrap();
    let r = rule(
        d.path(),
        vec![Condition::Extension {
            any_of: vec!["pdf".into()],
        }],
        vec![Action::Move {
            destination: d.path().join("out"),
        }],
    );
    let report = with_ctx(|ctx| run_rule(&r, &file, ctx));
    assert_eq!(report.status, RunStatus::Skipped);
    assert!(report.steps.is_empty());
    assert!(file.exists());
    assert_eq!(report.final_path, None);
}

fn rename_then_move(d: &Path) -> Vec<Action> {
    vec![
        Action::Rename {
            template: "renamed".into(),
        },
        Action::Move {
            destination: d.join("out"),
        },
    ]
}

#[test]
fn runs_actions_in_sequence() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("a.pdf");
    fs::write(&file, "x").unwrap();
    let r = rule(d.path(), vec![], rename_then_move(d.path()));
    let report = with_ctx(|ctx| run_rule(&r, &file, ctx));
    let expected = d.path().join("out").join("renamed.pdf");
    assert_eq!(report.status, RunStatus::Success);
    assert_eq!(report.final_path, Some(expected.clone()));
    assert_eq!(report.steps.len(), 2);
    assert_eq!(report.steps[0].action, "rename");
    assert!(report.produced.contains(&expected));
    assert_eq!(report.rule_id, Some(7));
    assert_eq!(report.rule_name, "Test");
}

#[test]
fn run_chain_works_without_a_rule() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("a.pdf");
    fs::write(&file, "x").unwrap();
    let chain = with_ctx(|ctx| run_chain(&rename_then_move(d.path()), &file, ctx));
    let expected = d.path().join("out").join("renamed.pdf");
    assert_eq!(chain.error, None);
    assert_eq!(chain.final_path, expected);
    assert_eq!(chain.steps.len(), 2);
    assert!(chain.produced.contains(&expected));
}

#[test]
fn stops_at_first_failure() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("a.png");
    fs::write(&file, "x").unwrap();
    let r = rule(
        d.path(),
        vec![],
        vec![
            Action::ConvertToPdf { keep_source: true },
            Action::Move {
                destination: d.path().join("out"),
            },
        ],
    );
    let report = with_ctx(|ctx| run_rule(&r, &file, ctx));
    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(report.steps.len(), 1);
    assert!(report.steps[0].error.is_some());
    assert_eq!(report.error, report.steps[0].error);
    assert!(file.exists());
}

#[test]
fn scheduled_folder_is_covered_by_folder_covers_only() {
    let d = tempfile::tempdir().unwrap();
    let t = Trigger::AtTime {
        time: "22:00".into(),
        days: vec![],
        date: None,
        folders: vec![d.path().to_path_buf()],
        recursive: false,
    };
    let f = d.path().join("a.txt");
    assert!(folder_covers(&t, &f));
    assert!(!trigger_covers(&t, &f));
    assert!(!folder_covers(
        &Trigger::Idle {
            minutes: 5,
            max_network_kib_per_s: None,
            max_cpu_percent: None
        },
        &f
    ));
}
