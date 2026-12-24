//! Running a branched flow (spec 2026-12-22 « Exécution »), and stopping it anywhere.

mod common;

use chrono::Local;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use winflow_core::actions::{ActionContext, ActionError};
use winflow_core::engine::*;
use winflow_core::testing::{
    CrashingJournal, FakeConverter, JournalCall, RecordingJournal, RecordingNotifier,
};
use winflow_core::*;

struct Fx {
    dir: TempDir,
}

impl Fx {
    fn new() -> Fx {
        let fx = Fx {
            dir: tempfile::tempdir().unwrap(),
        };
        for d in ["in", "a", "b", "copies"] {
            fs::create_dir(fx.p(d)).unwrap();
        }
        fx
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn file(&self, name: &str) -> PathBuf {
        let f = self.p("in").join(name);
        fs::write(&f, format!("contenu de {name}")).unwrap();
        f
    }

    fn names(&self, rel: &str) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.p(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

fn fresh(start: &Path) -> ChainState {
    ChainState {
        next_index: 0,
        current: start.to_path_buf(),
        after: None,
        intent: None,
    }
}

fn run(flow: &Flow, state: ChainState, journal: &dyn Journal) -> ChainOutcome {
    let ctx = ActionContext {
        now: Local::now(),
        converter: Some(&FakeConverter::default()),
        notifier: &RecordingNotifier::default(),
        script: None,
        rule_name: "",
    };
    run_flow_durable(flow, state, &ctx, journal, "job1", None, &|_| {})
}

fn go(flow: &Flow, start: &Path) -> ChainOutcome {
    run(flow, fresh(start), &NoJournal)
}

fn walked(o: &ChainOutcome) -> Vec<&str> {
    o.steps
        .iter()
        .map(|s| s.node_id.as_deref().unwrap())
        .collect()
}

/// `first`, then a branch on `condition`: `a` when it holds, `b` otherwise.
fn then_split(first: Action, condition: Condition, fx: &Fx) -> Flow {
    Flow {
        trigger_position: None,
        nodes: vec![
            act("first", first),
            branch("split", vec![case("c1", "Oui", vec![condition])]),
            act("yes", mv(&fx.p("a"))),
            act("no", mv(&fx.p("b"))),
        ],
        edges: vec![
            edge("trigger", "out", "first"),
            edge("first", "out", "split"),
            edge("split", "c1", "yes"),
            edge("split", "else", "no"),
        ],
    }
}

#[test]
fn each_file_follows_its_own_path() {
    let fx = Fx::new();
    let flow = tri(&fx.p("a"));

    let photo = go(&flow, &fx.file("plage.jpg"));
    assert_eq!(photo.error, None);
    assert_eq!(walked(&photo), ["b", "photo", "fin"]);
    assert_eq!(photo.final_path, fx.p("a").join("plage.jpg"));

    let bill = go(&flow, &fx.file("facture.pdf"));
    assert_eq!(walked(&bill), ["b", "nom", "fin"]);
    assert_eq!(bill.final_path, fx.p("in").join("F_facture.pdf"));

    let other = go(&flow, &fx.file("notes.txt"));
    assert_eq!(other.error, None);
    assert_eq!(walked(&other), ["b"]);
    assert_eq!(other.final_path, fx.p("in").join("notes.txt"));
    assert!(!other.steps.iter().any(is_action));
}

#[test]
fn conditions_see_the_file_after_a_conversion() {
    let fx = Fx::new();
    let flow = then_split(Action::ConvertToPdf { keep_source: false }, ext("pdf"), &fx);
    let o = go(&flow, &fx.file("a.docx"));
    assert_eq!(o.final_path, fx.p("a").join("a.pdf"), "{:?}", o.error);
}

#[test]
fn conditions_see_the_new_name_after_a_rename() {
    let fx = Fx::new();
    let flow = then_split(rename("facture_{name}"), contains("facture"), &fx);
    let o = go(&flow, &fx.file("a.txt"));
    assert_eq!(o.final_path, fx.p("a").join("facture_a.txt"));
}

#[test]
fn after_a_copy_the_branch_sees_the_original() {
    let fx = Fx::new();
    // A name taken in the copy folder: the copy gets another name, the original does not.
    fs::write(fx.p("copies").join("a.txt"), "x").unwrap();
    let flow = then_split(
        Action::Copy {
            destination: fx.p("copies"),
        },
        Condition::NameGlob {
            pattern: "a.txt".into(),
        },
        &fx,
    );
    let o = go(&flow, &fx.file("a.txt"));
    assert_eq!(o.final_path, fx.p("a").join("a.txt"));
}

#[test]
fn crossed_branches_are_recorded() {
    let fx = Fx::new();
    let start = fx.file("plage.jpg");
    let journal = RecordingJournal::default();
    let o = run(&tri(&fx.p("a")), fresh(&start), &journal);
    assert_eq!(
        o.steps[0],
        StepRecord {
            action: "branch".into(),
            input: start.clone(),
            output: Some(start.clone()),
            error: None,
            node_id: Some("b".into()),
            port: Some("c1".into()),
            label: Some("Images".into()),
        }
    );
    assert_eq!(o.steps[1].action, "move");
    assert_eq!(o.steps[1].node_id.as_deref(), Some("photo"));
    assert!(!is_action(&o.steps[0]) && is_action(&o.steps[1]));
    assert_eq!(
        journal.calls()[0],
        JournalCall::StepDone {
            index: 0,
            next: start,
            after: Some(("b".into(), "c1".into())),
        },
        "no intent for a branch"
    );
    let JournalCall::Intent(intent) = &journal.calls()[1] else {
        panic!("expected the move's intent");
    };
    assert_eq!(intent.node_id.as_deref(), Some("photo"));
    assert_eq!(
        position_after(&o.steps),
        Some(("fin".to_string(), "out".to_string()))
    );
    assert_eq!(position_after(&[]), None);
}

#[test]
fn unreadable_file_at_a_branch_fails_with_source_missing() {
    let fx = Fx::new();
    let gone = fx.p("in").join("gone.jpg");
    let o = go(&tri(&fx.p("a")), &gone);
    assert_eq!(o.error, Some(ActionError::SourceMissing(gone).to_string()));
    assert!(!o.transient);
    assert_eq!(o.steps.len(), 1);
    assert_eq!(o.steps[0].action, "branch");
    assert_eq!(o.steps[0].node_id.as_deref(), Some("b"));
}

/// rename → split → (« Oui »: copy → move) → join → convert → notify.
fn joined(fx: &Fx) -> Flow {
    Flow {
        trigger_position: None,
        nodes: vec![
            act("nom", rename("{name}_x")),
            branch("split", vec![case("c1", "Oui", vec![ext("docx")])]),
            act(
                "copie",
                Action::Copy {
                    destination: fx.p("copies"),
                },
            ),
            act("range", mv(&fx.p("a"))),
            act("autre", mv(&fx.p("b"))),
            act("pdf", Action::ConvertToPdf { keep_source: false }),
            act("fin", notify()),
        ],
        edges: vec![
            edge("trigger", "out", "nom"),
            edge("nom", "out", "split"),
            edge("split", "c1", "copie"),
            edge("copie", "out", "range"),
            edge("range", "out", "pdf"),
            edge("split", "else", "autre"),
            edge("autre", "out", "pdf"),
            edge("pdf", "out", "fin"),
        ],
    }
}

#[test]
fn every_crash_point_in_a_branched_flow_resumes_to_the_same_result() {
    let reference = Fx::new();
    let journal = RecordingJournal::default();
    let start = reference.file("a.docx");
    let o = run(&joined(&reference), fresh(&start), &journal);
    assert_eq!(o.error, None);
    let folders = ["in", "a", "b", "copies"];
    let expected: [Vec<String>; 4] = folders.map(|d| reference.names(d));
    assert_eq!(expected[0], Vec::<String>::new());
    assert_eq!(expected[1], ["a_x.pdf"]);
    assert_eq!(expected[2], Vec::<String>::new());
    assert_eq!(expected[3], ["a_x.docx"]);
    let total = journal.calls().len();
    assert_eq!(total, 11, "{:#?}", journal.calls());

    for crash_at in 1..=total {
        for committed in [true, false] {
            let fx = Fx::new();
            let start = fx.file("a.docx");
            let flow = joined(&fx);
            let crashing = if committed {
                CrashingJournal::new(crash_at)
            } else {
                CrashingJournal::before_commit(crash_at)
            };
            let context = format!("crash_at={crash_at} committed={committed}");
            let crashed = run(&flow, fresh(&start), &crashing);
            assert!(crashed.transient, "{context}");
            let resumed = run(&flow, crashing.resume_state(&start), &NoJournal);
            assert_eq!(resumed.error, None, "{context}");
            assert_eq!(folders.map(|d| fx.names(d)), expected, "{context}");
        }
    }
}

#[test]
fn an_intent_wins_over_the_branch_that_led_to_it() {
    // Killed once the file was in `a`, before the step was recorded: the source is gone, so the branch could
    // not even be crossed again.
    let fx = Fx::new();
    let start = fx.file("plage.jpg");
    let target = fx.p("a").join("plage.jpg");
    fs::rename(&start, &target).unwrap();
    let flow = tri(&fx.p("a"));
    let state = ChainState {
        next_index: 1,
        current: start.clone(),
        after: Some(("b".into(), "c2".into())),
        intent: Some(StepIntent {
            index: 1,
            node_id: Some("photo".into()),
            action: mv(&fx.p("a")),
            input: start,
            target: target.clone(),
            partial: None,
            phase: IntentPhase::Planned,
            made_from: None,
        }),
    };
    let o = run(&flow, state, &NoJournal);
    assert_eq!(o.error, None);
    assert_eq!(walked(&o), ["photo", "fin"]);
    assert_eq!(o.final_path, target);
}

#[test]
fn undo_ignores_crossed_branches() {
    let fx = Fx::new();
    let o = go(&tri(&fx.p("a")), &fx.file("plage.jpg"));
    let data = undo::UndoData::capture(Some(&o.final_path), &o.produced);
    let actions: Vec<StepRecord> = o.steps.iter().filter(|s| is_action(s)).cloned().collect();
    let ops = undo::plan(&o.steps, &data);
    assert_eq!(ops, undo::plan(&actions, &data));
    assert_eq!(ops.len(), 1);
}
