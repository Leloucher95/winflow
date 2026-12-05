use chrono::{Local, TimeZone};
use std::fs;
use std::path::{Path, PathBuf};
use winflow_core::actions::ActionContext;
use winflow_core::engine::run_rule;
use winflow_core::simulate::*;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, Condition, MatchMode, Rule, Trigger};

fn now() -> chrono::DateTime<Local> {
    Local.with_ymd_and_hms(2026, 3, 5, 10, 0, 0).unwrap()
}

fn setup() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let scan = d.path().join("scan.pdf");
    fs::write(&scan, "x").unwrap();
    (d, scan)
}

fn rule(conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
    Rule {
        id: Some(1),
        name: "Essai".into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folder: std::env::temp_dir().join("ailleurs"),
            recursive: false,
        },
        match_mode: MatchMode::All,
        conditions,
        actions,
    }
}

fn rename_then_move(d: &Path) -> Vec<Action> {
    vec![
        Action::Rename {
            template: "{date}_{name}".into(),
        },
        Action::Move {
            destination: d.join("out"),
        },
    ]
}

fn entries(d: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn simulation_does_not_touch_disk() {
    let (d, scan) = setup();
    let sim = simulate_rule(&rule(vec![], rename_then_move(d.path())), &scan, now());
    assert!(sim.matched);
    assert!(scan.exists());
    assert!(!d.path().join("out").exists());
    assert_eq!(entries(d.path()), ["scan.pdf"]);
}

#[test]
fn simulation_matches_real_run() {
    let (d, scan) = setup();
    let r = rule(vec![], rename_then_move(d.path()));
    let sim = simulate_rule(&r, &scan, now());
    let notifier = RecordingNotifier::default();
    let converter = FakeConverter::default();
    let ctx = ActionContext {
        now: now(),
        converter: Some(&converter),
        notifier: &notifier,
        script: None,
        rule_name: "",
    };
    let report = run_rule(&r, &scan, &ctx);
    assert_eq!(sim.final_path, report.final_path);
    assert_eq!(sim.steps.len(), report.steps.len());
    assert_eq!(
        sim.final_path,
        Some(d.path().join("out").join("2026-03-05_scan.pdf"))
    );
}

#[test]
fn skipped_when_conditions_fail() {
    let (d, scan) = setup();
    let docx = vec![Condition::Extension {
        any_of: vec!["docx".into()],
    }];
    let sim = simulate_rule(&rule(docx, rename_then_move(d.path())), &scan, now());
    assert!(!sim.matched);
    assert!(sim.steps.is_empty());
    assert_eq!(sim.final_path, None);
    assert_eq!(sim.error, None);
}

#[test]
fn avoids_existing_names() {
    let (d, scan) = setup();
    fs::create_dir_all(d.path().join("out")).unwrap();
    fs::write(d.path().join("out").join("scan.pdf"), "old").unwrap();
    let sim = simulate_rule(
        &rule(
            vec![],
            vec![Action::Move {
                destination: d.path().join("out"),
            }],
        ),
        &scan,
        now(),
    );
    assert_eq!(
        sim.steps[0].target,
        d.path().join("out").join("scan (1).pdf")
    );
}

#[test]
fn copy_passes_original_path_on() {
    let (d, scan) = setup();
    let sim = simulate_rule(
        &rule(
            vec![],
            vec![Action::Copy {
                destination: d.path().join("drive"),
            }],
        ),
        &scan,
        now(),
    );
    assert_eq!(sim.steps[0].target, d.path().join("drive").join("scan.pdf"));
    assert_eq!(sim.steps[0].next, scan);
    assert_eq!(sim.final_path, Some(scan.clone()));
}

#[test]
fn rename_without_change_is_noted() {
    let (_d, scan) = setup();
    let sim = simulate_rule(
        &rule(
            vec![],
            vec![Action::Rename {
                template: "{name}".into(),
            }],
        ),
        &scan,
        now(),
    );
    assert_eq!(sim.steps[0].target, scan);
    assert_eq!(sim.steps[0].note.as_deref(), Some("Nom inchangé"));
}

#[test]
fn convert_is_planned_not_run() {
    let (d, _scan) = setup();
    let docx = d.path().join("rapport.docx");
    fs::write(&docx, "doc").unwrap();
    let sim = simulate_rule(
        &rule(vec![], vec![Action::ConvertToPdf { keep_source: false }]),
        &docx,
        now(),
    );
    assert_eq!(sim.steps[0].target, d.path().join("rapport.pdf"));
    assert!(!d.path().join("rapport.pdf").exists());
    assert!(docx.exists());
    assert!(sim.steps[0].note.as_deref().unwrap().contains("supprimé"));
}

#[test]
fn unsupported_conversion_reports_error() {
    let (d, _scan) = setup();
    let png = d.path().join("image.png");
    fs::write(&png, "png").unwrap();
    let actions = vec![
        Action::ConvertToPdf { keep_source: true },
        Action::Move {
            destination: d.path().join("out"),
        },
    ];
    let sim = simulate_rule(&rule(vec![], actions), &png, now());
    assert!(sim.error.is_some());
    assert!(sim.steps.is_empty());
    assert_eq!(sim.final_path, None);
}

#[test]
fn chain_uses_previous_step_output() {
    let (d, scan) = setup();
    let actions = vec![
        Action::Rename {
            template: "a".into(),
        },
        Action::Move {
            destination: d.path().join("out"),
        },
    ];
    let sim = simulate_rule(&rule(vec![], actions), &scan, now());
    assert_eq!(sim.steps[1].input, d.path().join("a.pdf"));
    assert!(!d.path().join("a.pdf").exists());
}

#[test]
fn convert_of_a_pdf_is_noted_as_already_pdf() {
    let (d, scan) = setup();
    let actions = vec![
        Action::ConvertToPdf { keep_source: false },
        Action::Move {
            destination: d.path().join("out"),
        },
    ];
    let sim = simulate_rule(&rule(vec![], actions), &scan, now());
    assert_eq!(sim.error, None);
    assert_eq!(sim.steps[0].target, scan);
    assert_eq!(sim.steps[0].note.as_deref(), Some("Déjà au format PDF"));
    assert_eq!(sim.final_path, Some(d.path().join("out").join("scan.pdf")));
}

#[test]
fn simulation_of_change_extension_matches_run() {
    let (d, scan) = setup();
    let r = rule(
        vec![],
        vec![Action::ChangeExtension {
            extension: "cbz".into(),
        }],
    );
    let sim = simulate_rule(&r, &scan, now());
    let notifier = RecordingNotifier::default();
    let converter = FakeConverter::default();
    let ctx = ActionContext {
        now: now(),
        converter: Some(&converter),
        notifier: &notifier,
        script: None,
        rule_name: "",
    };
    let report = run_rule(&r, &scan, &ctx);
    assert_eq!(sim.final_path, Some(d.path().join("scan.cbz")));
    assert_eq!(sim.final_path, report.final_path);
}

#[test]
fn simulation_marks_script_not_run() {
    let (d, scan) = setup();
    let r = rule(
        vec![],
        vec![Action::RunScript {
            script: "Remove-Item *".into(),
            timeout_secs: 300,
        }],
    );
    let sim = simulate_rule(&r, &scan, now());
    assert_eq!(sim.error, None);
    assert_eq!(sim.steps[0].action, "runScript");
    assert_eq!(
        sim.steps[0].note.as_deref(),
        Some("Script non exécuté en simulation")
    );
    assert_eq!(sim.steps[0].next, scan);
    assert_eq!(sim.final_path, Some(scan));
    assert_eq!(entries(d.path()), ["scan.pdf"]);
}
