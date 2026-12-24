//! Crash-point harness (spec §6.6.1, §6.6.5): a chain stopped at any journal boundary, then resumed from
//! what the journal recorded, ends in the same result as an uninterrupted run.

use chrono::Local;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use winflow_core::actions::ActionContext;
use winflow_core::convert::{ConvertError, PdfConverter};
use winflow_core::engine::{run_flow_durable, ChainOutcome, ChainState};
use winflow_core::testing::{
    CrashingJournal, FakeConverter, JournalCall, RecordingJournal, RecordingNotifier,
};
use winflow_core::{Action, Flow, Journal, NoJournal};

const TOKEN: &str = "job1";

struct Fx {
    dir: TempDir,
}

impl Fx {
    fn new() -> Fx {
        let fx = Fx {
            dir: tempfile::tempdir().unwrap(),
        };
        for d in ["in", "out", "out2"] {
            fs::create_dir(fx.p(d)).unwrap();
        }
        fx
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn start(&self) -> PathBuf {
        let a = self.p("in").join("a.docx");
        fs::write(&a, "contenu de a").unwrap();
        a
    }

    fn chain(&self) -> Vec<Action> {
        vec![
            Action::Rename {
                template: "{name}_x".into(),
            },
            Action::Copy {
                destination: self.p("out2"),
            },
            Action::Move {
                destination: self.p("out"),
            },
            Action::ConvertToPdf { keep_source: false },
            Action::Notify {
                title: "Fini".into(),
                body: "{name}".into(),
            },
        ]
    }

    /// File names in `rel`, sorted.
    fn names(&self, rel: &str) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.p(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn relative(&self, p: &Path) -> PathBuf {
        p.strip_prefix(self.dir.path()).unwrap().to_path_buf()
    }
}

fn run(
    actions: &[Action],
    state: ChainState,
    journal: &dyn Journal,
    converter: &dyn PdfConverter,
    notifier: &RecordingNotifier,
) -> ChainOutcome {
    let ctx = ActionContext {
        now: Local::now(),
        converter: Some(converter),
        notifier,
        script: None,
        rule_name: "",
    };
    run_flow_durable(
        &Flow::line(actions.to_vec()),
        state,
        &ctx,
        journal,
        TOKEN,
        None,
        &|_| {},
    )
}

fn fresh(start: &Path) -> ChainState {
    ChainState {
        next_index: 0,
        current: start.to_path_buf(),
        after: None,
        intent: None,
    }
}

#[test]
fn every_crash_point_resumes_to_the_same_result() {
    // Reference run, no crash.
    let reference = Fx::new();
    let start = reference.start();
    let journal = RecordingJournal::default();
    let outcome = run(
        &reference.chain(),
        fresh(&start),
        &journal,
        &FakeConverter::default(),
        &RecordingNotifier::default(),
    );
    assert_eq!(outcome.error, None);
    assert!(!outcome.transient);
    let final_rel = reference.relative(&outcome.final_path);
    assert_eq!(final_rel, Path::new("out").join("a_x.pdf"));
    let (out_ref, out2_ref) = (reference.names("out"), reference.names("out2"));
    assert_eq!(out_ref, ["a_x.pdf"]);
    assert_eq!(out2_ref, ["a_x.docx"]);
    let total = journal.calls().len();
    assert_eq!(total, 10, "{:#?}", journal.calls());

    // Committed: the store holds the crashing call (commit, then kill). Lost: it does not (kill before the
    // commit), so a finished step is still journaled as started and reconciliation must find it done.
    let modes = [("committed", true), ("lost", false)];
    let mut found_done = 0;
    for (crash_at, (mode, committed)) in
        (1..=total).flat_map(|n| modes.iter().map(move |m| (n, *m)))
    {
        let fx = Fx::new();
        let start = fx.start();
        let actions = fx.chain();
        let crashing = if committed {
            CrashingJournal::new(crash_at)
        } else {
            CrashingJournal::before_commit(crash_at)
        };
        let crash_at = format!("{crash_at} ({mode})");
        let crashed = run(
            &actions,
            fresh(&start),
            &crashing,
            &FakeConverter::default(),
            &RecordingNotifier::default(),
        );
        assert!(crashed.error.is_some(), "crash_at={crash_at}: no error");
        assert!(
            crashed.transient,
            "crash_at={crash_at}: journal errors are transient"
        );

        let state = crashing.resume_state(&start);
        let skipped = state.next_index;
        let had_intent = state.intent.is_some();
        let resumed_journal = RecordingJournal::default();
        let resumed = run(
            &actions,
            state,
            &resumed_journal,
            &FakeConverter::default(),
            &RecordingNotifier::default(),
        );
        assert_eq!(resumed.error, None, "crash_at={crash_at}");
        // The interrupted step was found finished: its step_done comes before any new intent.
        if had_intent
            && matches!(resumed_journal.calls().first(), Some(JournalCall::StepDone { index, next, .. })
                if *index == skipped && Some(next) == resumed.steps[0].output.as_ref())
        {
            found_done += 1;
        }
        assert_eq!(
            fx.relative(&resumed.final_path),
            final_rel,
            "crash_at={crash_at}"
        );
        assert_eq!(
            resumed.steps.len(),
            actions.len() - skipped,
            "crash_at={crash_at}: only this call's steps"
        );
        assert_eq!(fx.names("out"), out_ref, "crash_at={crash_at}");
        assert_eq!(fx.names("out2"), out2_ref, "crash_at={crash_at}");
        assert!(
            fx.names("in").is_empty(),
            "crash_at={crash_at}: {:?}",
            fx.names("in")
        );
    }
    // committed: placed (8). lost: step_done of rename, copy, move, convert (2, 4, 6, 9) and placed (8).
    assert_eq!(found_done, 6);
}

#[test]
fn crashing_journal_stops_after_the_crash() {
    let journal = CrashingJournal::new(2);
    let fx = Fx::new();
    let start = fx.start();
    let crashed = run(
        &fx.chain(),
        fresh(&start),
        &journal,
        &FakeConverter::default(),
        &RecordingNotifier::default(),
    );
    // The 2nd call is the rename's step_done: recorded, then refused.
    assert_eq!(journal.calls().len(), 2);
    assert_eq!(crashed.steps.len(), 1);
    let state = journal.resume_state(&start);
    assert_eq!(state.next_index, 1);
    assert_eq!(state.current, fx.p("in").join("a_x.docx"));
    assert_eq!(state.intent, None);
}

#[test]
fn resume_state_keeps_a_placed_intent() {
    // Calls: 1 intent, 2 done, 3 intent, 4 done, 5 intent, 6 done, 7 intent(pdf), 8 placed.
    let journal = CrashingJournal::new(8);
    let fx = Fx::new();
    let start = fx.start();
    run(
        &fx.chain(),
        fresh(&start),
        &journal,
        &FakeConverter::default(),
        &RecordingNotifier::default(),
    );
    let state = journal.resume_state(&start);
    assert_eq!(state.next_index, 3);
    assert_eq!(state.current, fx.p("out").join("a_x.docx"));
    let intent = state.intent.expect("placed intent");
    assert_eq!(intent.phase, winflow_core::IntentPhase::Placed);
    assert_eq!(intent.target, fx.p("out").join("a_x.pdf"));
}

#[test]
fn resume_skips_completed_steps() {
    let fx = Fx::new();
    let start = fx.start();
    let actions = vec![
        Action::ConvertToPdf { keep_source: true },
        Action::Notify {
            title: "un".into(),
            body: "{name}".into(),
        },
        Action::Notify {
            title: "trois".into(),
            body: "{name}".into(),
        },
        Action::Copy {
            destination: fx.p("out2"),
        },
    ];
    let converter = FakeConverter::default();
    let notifier = RecordingNotifier::default();
    let journal = RecordingJournal::default();
    let outcome = run(
        &actions,
        ChainState {
            next_index: 2,
            current: start.clone(),
            after: Some(("n2".into(), "out".into())),
            intent: None,
        },
        &journal,
        &converter,
        &notifier,
    );
    assert_eq!(outcome.error, None);
    assert_eq!(converter.calls(), 0);
    assert_eq!(notifier.calls(), [("trois".to_string(), "a".to_string())]);
    assert_eq!(outcome.steps.len(), 2);
    assert_eq!(outcome.final_path, start);
    assert_eq!(fx.names("out2"), ["a.docx"]);
    assert_eq!(fx.names("in"), ["a.docx"]);
}

struct TimeoutConverter;

impl PdfConverter for TimeoutConverter {
    fn name(&self) -> &'static str {
        "Timeout"
    }

    fn convert(&self, _: &Path, _: &Path) -> Result<PathBuf, ConvertError> {
        Err(ConvertError::Timeout)
    }
}

#[test]
fn transient_flag_reflects_error() {
    let fx = Fx::new();
    let start = fx.start();
    let convert = [Action::ConvertToPdf { keep_source: false }];
    let timeout = run(
        &convert,
        fresh(&start),
        &NoJournal,
        &TimeoutConverter,
        &RecordingNotifier::default(),
    );
    assert_eq!(timeout.error, Some(ConvertError::Timeout.to_string()));
    assert!(timeout.transient);
    assert!(start.exists());

    let txt = fx.p("in").join("b.txt");
    fs::write(&txt, "b").unwrap();
    let unsupported = run(
        &convert,
        fresh(&txt),
        &NoJournal,
        &FakeConverter::default(),
        &RecordingNotifier::default(),
    );
    assert!(unsupported.error.is_some());
    assert!(!unsupported.transient);
}

#[test]
fn reconciled_source_missing_stops_the_chain() {
    let fx = Fx::new();
    let gone = fx.p("in").join("gone.docx");
    let actions = [Action::Move {
        destination: fx.p("out"),
    }];
    let intent = winflow_core::StepIntent {
        index: 0,
        node_id: Some("n1".into()),
        action: actions[0].clone(),
        input: gone.clone(),
        target: fx.p("out").join("gone.docx"),
        partial: None,
        phase: winflow_core::IntentPhase::Planned,
        made_from: None,
    };
    let journal = RecordingJournal::default();
    let outcome = run(
        &actions,
        ChainState {
            next_index: 0,
            current: gone.clone(),
            after: None,
            intent: Some(intent),
        },
        &journal,
        &FakeConverter::default(),
        &RecordingNotifier::default(),
    );
    assert_eq!(
        outcome.error,
        Some(winflow_core::actions::ActionError::SourceMissing(gone).to_string())
    );
    assert!(!outcome.transient);
    assert_eq!(outcome.steps.len(), 1);
    assert!(journal.calls().is_empty());
}

#[test]
fn durable_script_failure_is_permanent_and_never_replayed() {
    use std::sync::Mutex;
    use winflow_core::script::ScriptRunner;

    struct Failing(Mutex<u32>);
    impl ScriptRunner for Failing {
        fn run(
            &self,
            _: &str,
            _: Option<&Path>,
            _: &str,
            _: std::time::Duration,
        ) -> Result<(), String> {
            *self.0.lock().unwrap() += 1;
            Err("Le script a échoué (code 1) : boum".into())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x").unwrap();
    let actions = [Action::RunScript {
        script: "exit 1".into(),
        timeout_secs: 60,
    }];
    let runner = Failing(Mutex::new(0));
    let notifier = RecordingNotifier::default();
    let ctx = ActionContext {
        now: Local::now(),
        converter: None,
        notifier: &notifier,
        script: Some(&runner),
        rule_name: "r",
    };
    let journal = RecordingJournal::default();
    let out = run_flow_durable(
        &Flow::line(actions.to_vec()),
        fresh(&file),
        &ctx,
        &journal,
        TOKEN,
        None,
        &|_| {},
    );
    assert_eq!(
        out.error.as_deref(),
        Some("Le script a échoué (code 1) : boum")
    );
    assert!(!out.transient);
    assert_eq!(*runner.0.lock().unwrap(), 1);
    let intent = journal
        .calls()
        .into_iter()
        .find_map(|c| match c {
            JournalCall::Intent(i) => Some(i),
            _ => None,
        })
        .expect("the start of the script is journaled");
    assert_eq!(intent.index, 0);

    // The same job resumed with that intent (agent restart): reconciled, never run again.
    let state = ChainState {
        next_index: 0,
        current: file.clone(),
        after: None,
        intent: Some(intent),
    };
    let out = run_flow_durable(
        &Flow::line(actions.to_vec()),
        state,
        &ctx,
        &journal,
        TOKEN,
        None,
        &|_| {},
    );
    assert!(out.error.unwrap().starts_with("Le script a été interrompu"));
    assert!(!out.transient);
    assert_eq!(*runner.0.lock().unwrap(), 1);
}
