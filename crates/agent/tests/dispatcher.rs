#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use winflow_agent::dispatcher::*;
use winflow_agent::queue::QueueOpts;
use winflow_agent::StabilityOpts;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, Condition, Flow, MatchMode, Rule, RuleV1, Trigger};
use winflow_store::Store;

struct Fx {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    notifier: Arc<RecordingNotifier>,
}

impl Fx {
    fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("in")).unwrap();
        std::fs::create_dir_all(dir.path().join("out")).unwrap();
        Fx {
            dir,
            store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())),
            notifier: Arc::new(RecordingNotifier::default()),
        }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn rule(&self, name: &str, conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
        let r: Rule = RuleV1 {
            id: None,
            name: name.into(),
            enabled: true,
            trigger: Trigger::FileAppeared {
                folders: vec![self.p("in")],
                recursive: false,
                changes: false,
                replace: false,
            },
            match_mode: MatchMode::All,
            conditions,
            actions,
        }
        .into();
        self.store.lock().unwrap().save_rule(&r).unwrap()
    }

    fn dispatcher(&self, rules: Vec<Rule>) -> Arc<Dispatcher> {
        let d = Dispatcher::new(
            self.store.clone(),
            Some(Arc::new(FakeConverter::default())),
            self.notifier.clone(),
            StabilityOpts {
                poll: Duration::from_millis(50),
                stable_polls: 2,
                timeout: Duration::from_secs(2),
                max_wait: Duration::from_secs(30),
            },
            queue_opts(),
        );
        d.set_rules(rules);
        d
    }

    fn runs(&self) -> usize {
        self.store.lock().unwrap().list_runs(100).unwrap().len()
    }

    fn write(&self, rel: &str) -> PathBuf {
        let p = self.p(rel);
        std::fs::write(&p, "x").unwrap();
        p
    }
}

fn queue_opts() -> QueueOpts {
    QueueOpts {
        retry_base: Duration::from_millis(50),
        retry_factor: 2,
        ..QueueOpts::default()
    }
}

fn mv(to: &Path) -> Action {
    Action::Move {
        destination: to.to_path_buf(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn first_matching_rule_wins() {
    let fx = Fx::new();
    let r1 = fx.rule("R1", vec![], vec![mv(&fx.p("out"))]);
    let r2 = fx.rule(
        "R2",
        vec![],
        vec![Action::Copy {
            destination: fx.p("copy"),
        }],
    );
    // Given in the wrong order on purpose: selection is by increasing id.
    let d = fx.dispatcher(vec![r2, r1.clone()]);
    let report = d.handle_path(fx.write("in/a.txt")).await.unwrap();
    assert_eq!(report.rule_id, r1.id);
    assert_eq!(fx.runs(), 1);
    assert!(!fx.p("copy").exists());
    assert!(fx.p("out/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn ignores_temp_files() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("R", vec![], vec![mv(&fx.p("out"))])]);
    let tmp = fx.write("in/~$a.docx");
    assert!(d.handle_path(tmp.clone()).await.is_none());
    assert!(tmp.exists());
    assert_eq!(fx.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_match_records_nothing() {
    let fx = Fx::new();
    let pdf_only = vec![Condition::Extension {
        any_of: vec!["pdf".into()],
    }];
    let d = fx.dispatcher(vec![fx.rule("R", pdf_only, vec![mv(&fx.p("out"))])]);
    assert!(d.handle_path(fx.write("in/a.txt")).await.is_none());
    assert_eq!(fx.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_rules_are_ignored() {
    let fx = Fx::new();
    let mut r = fx.rule("R", vec![], vec![mv(&fx.p("out"))]);
    r.enabled = false;
    let d = fx.dispatcher(vec![r]);
    let file = fx.write("in/a.txt");
    assert!(d.handle_path(file.clone()).await.is_none());
    assert!(file.exists());
    assert_eq!(fx.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn own_output_does_not_retrigger() {
    let fx = Fx::new();
    let r = fx.rule(
        "R",
        vec![],
        vec![Action::Rename {
            template: "{name}_ok".into(),
        }],
    );
    let d = fx.dispatcher(vec![r]);
    let report = d.handle_path(fx.write("in/a.txt")).await.unwrap();
    assert_eq!(report.final_path, Some(fx.p("in/a_ok.txt")));
    assert!(d.handle_path(fx.p("in/a_ok.txt")).await.is_none());
    assert_eq!(fx.runs(), 1);
    assert!(fx.p("in/a_ok.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn failure_is_recorded_and_notified() {
    let fx = Fx::new();
    let r = fx.rule(
        "Images",
        vec![],
        vec![Action::ConvertToPdf { keep_source: true }],
    );
    let d = fx.dispatcher(vec![r]);
    d.handle_path(fx.write("in/a.png")).await.unwrap();
    let runs = fx.store.lock().unwrap().list_runs(10).unwrap();
    assert_eq!(runs[0].status, "failed");
    assert!(runs[0].error.is_some());
    let calls = fx.notifier.calls();
    assert_eq!(calls[0].0, "Winflow — échec");
    assert!(calls[0].1.starts_with("Images"), "{}", calls[0].1);
}

#[tokio::test(flavor = "multi_thread")]
async fn vanished_file_is_dropped_silently() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("R", vec![], vec![mv(&fx.p("out"))])]);
    let file = fx.write("in/a.txt");
    std::fs::remove_file(&file).unwrap();
    assert!(d.handle_path(file).await.is_none());
    assert_eq!(fx.runs(), 0);
}

/// Spec §6.1-6: an expired stability wait is a transient error, so the job is scheduled again instead of
/// being recorded as a failed run.
#[tokio::test(flavor = "multi_thread")]
async fn still_writing_schedules_a_retry() {
    use std::io::Write;
    let fx = Fx::new();
    let d = Dispatcher::new(
        fx.store.clone(),
        None,
        fx.notifier.clone(),
        StabilityOpts {
            poll: Duration::from_millis(100),
            // A quiet 400 ms is needed to call the file stable: a writer stalled by a busy CI runner stays "growing".
            stable_polls: 4,
            timeout: Duration::from_secs(2),
            // Still growing when the cap is reached.
            max_wait: Duration::from_millis(600),
        },
        queue_opts(),
    );
    d.set_rules(vec![fx.rule(
        "Gros fichiers",
        vec![],
        vec![mv(&fx.p("out"))],
    )]);
    let file = fx.write("in/big.bin");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (file, stop) = (file.clone(), stop.clone());
        // Keeps growing until the dispatcher has given up, not for a fixed time that a slow runner could outlast.
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&file)
                    .unwrap();
                f.write_all(&[0; 1024]).unwrap();
                drop(f);
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let handled = d.handle_path(file.clone()).await;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
    assert!(handled.is_none());
    let jobs = fx.store.lock().unwrap().list_active_jobs().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].state, "queued");
    assert_eq!(jobs[0].attempts, 1);
    assert_eq!(
        jobs[0].last_error.as_deref(),
        Some("Le fichier est resté en cours d'écriture")
    );
    assert_eq!(fx.runs(), 0);
    assert!(fx.notifier.calls().is_empty());
    assert!(file.exists());
}

/// A second event for a file that already has an active job is absorbed by the queue (spec §6.6.3).
#[tokio::test(flavor = "multi_thread")]
async fn duplicate_event_is_absorbed_by_the_queue() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("R", vec![], vec![mv(&fx.p("out"))])]);
    let file = fx.write("in/a.txt");
    let (first, second) = tokio::join!(d.handle_path(file.clone()), d.handle_path(file.clone()));
    assert_eq!(
        [first.is_some(), second.is_some()],
        [true, false],
        "exactly one event runs"
    );
    assert_eq!(fx.runs(), 1);
    assert!(fx.p("out/a.txt").exists());
}

/// A converter that takes a while, like Word.
struct SlowConverter;
impl winflow_core::convert::PdfConverter for SlowConverter {
    fn name(&self) -> &'static str {
        "Slow"
    }
    fn convert(
        &self,
        input: &Path,
        out_dir: &Path,
    ) -> Result<PathBuf, winflow_core::convert::ConvertError> {
        std::thread::sleep(Duration::from_millis(800));
        let mut name = input.file_stem().unwrap().to_os_string();
        name.push(".pdf");
        let out = out_dir.join(name);
        std::fs::write(&out, "%PDF").unwrap();
        Ok(out)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn renamed_output_is_ignored_while_the_run_is_still_going() {
    let fx = Fx::new();
    let r = fx.rule(
        "Scans",
        vec![Condition::Extension {
            any_of: vec!["docx".into()],
        }],
        vec![
            Action::Rename {
                template: "{name}_ok".into(),
            },
            Action::ConvertToPdf { keep_source: true },
        ],
    );
    let d = Dispatcher::new(
        fx.store.clone(),
        Some(Arc::new(SlowConverter)),
        fx.notifier.clone(),
        StabilityOpts {
            poll: Duration::from_millis(50),
            stable_polls: 2,
            timeout: Duration::from_secs(2),
            max_wait: Duration::from_secs(30),
        },
        queue_opts(),
    );
    d.set_rules(vec![r]);
    let first = {
        let d = d.clone();
        let path = fx.write("in/a.docx");
        tokio::spawn(async move { d.handle_path(path).await })
    };
    // The watcher reports the renamed file while the slow conversion is still running.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(d.handle_path(fx.p("in/a_ok.docx")).await.is_none());
    assert!(first.await.unwrap().is_some());
    assert!(!fx.p("in/a_ok_ok.docx").exists());
    assert_eq!(fx.runs(), 1);
}

fn pin(fx: &Fx, path: &Path, rule: &Rule) {
    let meta = std::fs::metadata(path).unwrap();
    fx.store
        .lock()
        .unwrap()
        .enqueue_pinned_job(
            path,
            &winflow_core::paths::fingerprint(&meta),
            rule.id.unwrap(),
            chrono::Utc::now(),
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pinned_job_runs_its_rule_not_the_first_match() {
    let fx = Fx::new();
    let a = fx.rule("A", vec![], vec![mv(&fx.p("x"))]);
    let b = fx.rule("B", vec![], vec![mv(&fx.p("y"))]);
    let d = fx.dispatcher(vec![a, b.clone()]);
    let file = fx.write("in/a.txt");
    pin(&fx, &file, &b);
    let results = d.drain().await;
    assert_eq!(results.len(), 1);
    assert!(matches!(&results[0], JobResult::Done(r) if r.rule_id == b.id));
    assert!(fx.p("y/a.txt").exists());
    assert!(!fx.p("x").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn pinned_job_ignored_when_rule_disabled() {
    let fx = Fx::new();
    let a = fx.rule("A", vec![], vec![mv(&fx.p("x"))]);
    let b = fx.rule("B", vec![], vec![mv(&fx.p("y"))]);
    // B is not among the active rules.
    let d = fx.dispatcher(vec![a]);
    let file = fx.write("in/a.txt");
    pin(&fx, &file, &b);
    let results = d.drain().await;
    assert!(matches!(results.as_slice(), [JobResult::Ignored]));
    assert!(file.exists());
    assert!(!fx.p("x").exists());
    assert!(!fx.p("y").exists());
    assert_eq!(fx.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn pinned_job_rechecks_conditions() {
    let fx = Fx::new();
    // A comes first and would match: an unpinned selection would run it.
    let a = fx.rule("A", vec![], vec![mv(&fx.p("x"))]);
    let zip_only = vec![Condition::Extension {
        any_of: vec!["zip".into()],
    }];
    let b = fx.rule("B", zip_only, vec![mv(&fx.p("y"))]);
    let d = fx.dispatcher(vec![a, b.clone()]);
    let file = fx.write("in/a.txt");
    pin(&fx, &file, &b);
    let results = d.drain().await;
    assert!(matches!(results.as_slice(), [JobResult::Ignored]));
    assert!(file.exists());
    assert!(!fx.p("x").exists());
    assert!(!fx.p("y").exists());
    assert_eq!(fx.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn exhausted_pinned_job_with_missing_rule_is_ignored() {
    let fx = Fx::new();
    let a = fx.rule("A", vec![], vec![mv(&fx.p("x"))]);
    let b = fx.rule("B", vec![], vec![mv(&fx.p("y"))]);
    let d = fx.dispatcher(vec![a]); // B is not active
    let file = fx.write("in/a.txt");
    pin(&fx, &file, &b);
    // Burn the attempts the way a crashing agent would, so the next claim goes to abandon().
    for _ in 0..winflow_store::MAX_ATTEMPTS {
        let store = fx.store.lock().unwrap();
        assert_eq!(
            store
                .claim_due_jobs("ancienne", chrono::Utc::now(), 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store.requeue_orphans(chrono::Utc::now()).unwrap(), 1);
    }
    let results = d.drain().await;
    assert!(
        matches!(results.as_slice(), [JobResult::Ignored]),
        "{results:?}"
    );
    assert!(file.exists());
    assert!(!fx.p("x").exists());
    assert!(!fx.p("y").exists());
    assert_eq!(fx.runs(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn pinned_still_writing_is_attributed_to_the_pinned_rule() {
    use std::io::Write;
    let fx = Fx::new();
    let a = fx.rule("A", vec![], vec![mv(&fx.p("x"))]);
    let b = fx.rule("B", vec![], vec![mv(&fx.p("y"))]);
    // One attempt only: the timeout is recorded as a run right away.
    let d = Dispatcher::new(
        fx.store.clone(),
        None,
        fx.notifier.clone(),
        StabilityOpts {
            poll: Duration::from_millis(50),
            stable_polls: 2,
            timeout: Duration::from_secs(2),
            max_wait: Duration::from_millis(300),
        },
        QueueOpts {
            max_attempts: 1,
            ..queue_opts()
        },
    );
    d.set_rules(vec![a, b.clone()]);
    let file = fx.write("in/big.bin");
    pin(&fx, &file, &b);
    let writer = {
        let file = file.clone();
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_millis(700) {
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&file)
                    .unwrap();
                f.write_all(&[0; 1024]).unwrap();
                drop(f);
                std::thread::sleep(Duration::from_millis(30));
            }
        })
    };
    d.drain().await;
    writer.join().unwrap();
    let runs = fx.store.lock().unwrap().list_runs(10).unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].rule_id, b.id);
    assert_eq!(runs[0].rule_name, "B");
    assert!(file.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_restored_file_is_not_reprocessed() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("R", vec![], vec![mv(&fx.p("out"))])]);
    let src = fx.write("in/a.zip");
    d.handle_path(src.clone()).await.unwrap();
    let id = fx.store.lock().unwrap().list_runs(10).unwrap()[0].id;
    winflow_agent::undo::undo_run(&fx.store, &d, id).unwrap();
    assert!(src.exists() && !fx.p("out/a.zip").exists());
    assert_eq!(d.enqueue_path(&src), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_refuses_a_run_that_is_not_its_jobs_latest() {
    use winflow_core::engine::{RunReport, RunStatus, StepRecord};
    use winflow_store::{Enqueued, JobEnd};
    let fx = Fx::new();
    let d = fx.dispatcher(vec![]);
    let (src, dst) = (fx.p("in/a.zip"), fx.p("out/a.zip"));
    let report = |status| RunReport {
        rule_id: None,
        rule_name: "R".into(),
        source: src.clone(),
        final_path: Some(dst.clone()),
        status,
        error: None,
        steps: vec![StepRecord {
            action: "move".into(),
            input: src.clone(),
            output: Some(dst.clone()),
            error: None,
            ..Default::default()
        }],
        produced: vec![],
        started_at: chrono::Local::now(),
        finished_at: chrono::Local::now(),
        undo: Some(Default::default()),
    };
    let now = chrono::Utc::now();
    let old = {
        let store = fx.store.lock().unwrap();
        let Enqueued::New(job) = store.enqueue_job(&src, "f", now).unwrap() else {
            panic!("not enqueued")
        };
        store.claim_job(job, "w", now).unwrap().unwrap();
        let old = store
            .finish_job(job, "w", JobEnd::Failed(&report(RunStatus::Failed)), now)
            .unwrap()
            .unwrap();
        store.retry_job(job, now).unwrap();
        store.claim_job(job, "w", now).unwrap().unwrap();
        store
            .finish_job(job, "w", JobEnd::Done(&report(RunStatus::Success)), now)
            .unwrap();
        old
    };
    assert_eq!(
        winflow_agent::undo::undo_run(&fx.store, &d, old),
        Err("Cette exécution ne peut pas être annulée.".into())
    );
}

fn at_time_rule(fx: &Fx, dest: &str) -> Rule {
    let r: Rule = RuleV1 {
        id: None,
        name: "Planifiée".into(),
        enabled: true,
        trigger: Trigger::AtTime {
            time: "22:00".into(),
            days: vec![],
            date: None,
            folders: vec![fx.p("in")],
            recursive: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![],
        actions: vec![mv(&fx.p(dest))],
    }
    .into();
    fx.store.lock().unwrap().save_rule(&r).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_folder_rule_is_never_a_file_event_candidate() {
    let fx = Fx::new();
    let scheduled = at_time_rule(&fx, "x");
    let watching = fx.rule("Y", vec![], vec![mv(&fx.p("y"))]);
    let d = fx.dispatcher(vec![scheduled, watching.clone()]);
    let report = d.handle_path(fx.write("in/a.txt")).await.unwrap();
    assert_eq!(report.rule_id, watching.id);
    assert!(fx.p("y/a.txt").exists());
    assert!(!fx.p("x").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn pinned_job_accepts_scheduled_folder_rule() {
    let fx = Fx::new();
    let scheduled = at_time_rule(&fx, "x");
    let d = fx.dispatcher(vec![scheduled.clone()]);
    let file = fx.write("in/a.txt");
    pin(&fx, &file, &scheduled);
    let results = d.drain().await;
    assert!(matches!(&results[0], JobResult::Done(r) if r.rule_id == scheduled.id));
    assert!(fx.p("x/a.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn file_rule_power_runs_after_job_success() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use winflow_agent::power::{Executor, InputProbe, PowerRunner};
    use winflow_core::PowerMode;

    let fx = Fx::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    // Fake executor and a 5 ms "second": the real power call is never reachable here.
    let executor: Executor = Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let probe: InputProbe = Arc::new(|| u64::MAX);
    let runner = Arc::new(PowerRunner::with_tick(
        executor,
        fx.notifier.clone(),
        fx.store.clone(),
        probe,
        Duration::from_millis(5),
        tokio_util::sync::CancellationToken::new(),
    ));
    let d = fx.dispatcher(vec![fx.rule(
        "Ranger puis éteindre",
        vec![],
        vec![
            mv(&fx.p("out")),
            Action::Power {
                mode: PowerMode::Shutdown,
                countdown_secs: 30,
            },
        ],
    )]);
    d.set_power_runner(runner.clone());
    let report = d.handle_path(fx.write("in/a.txt")).await.unwrap();
    assert!(fx.p("out/a.txt").exists());
    assert!(runner.pending().is_some());
    // The file run, then the system run once the countdown is over.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while fx.runs() < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fx.runs(), 2);
    assert_eq!(report.rule_name, "Ranger puis éteindre");
}

impl Fx {
    /// `flow` on the folder `in`.
    fn flow(&self, name: &str, flow: Flow) -> Rule {
        let mut r = self.rule(name, vec![], vec![mv(&self.p("out"))]);
        r.flow = flow;
        self.store.lock().unwrap().save_rule(&r).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rule_whose_path_ends_early_leaves_the_file_to_the_next_rule() {
    let fx = Fx::new();
    let first = fx.flow("Tri", common::tri(&fx.p("photos")));
    let next = fx.rule("Reste", vec![], vec![mv(&fx.p("out"))]);
    let d = fx.dispatcher(vec![first, next.clone()]);
    let report = d.handle_path(fx.write("in/notes.txt")).await.unwrap();
    assert_eq!(report.rule_id, next.id);
    assert!(fx.p("out/notes.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn branched_rule_sorts_three_files() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.flow("Tri", common::tri(&fx.p("photos")))]);
    d.handle_path(fx.write("in/plage.jpg")).await.unwrap();
    d.handle_path(fx.write("in/facture.pdf")).await.unwrap();
    assert!(d.handle_path(fx.write("in/notes.txt")).await.is_none());
    assert!(fx.p("photos/plage.jpg").exists());
    assert!(fx.p("in/F_facture.pdf").exists());
    assert!(fx.p("in/notes.txt").exists());

    let runs = fx.store.lock().unwrap().list_runs(10).unwrap();
    assert_eq!(runs.len(), 2, "the file nobody took leaves no trace");
    let labels: Vec<_> = runs.iter().map(|r| r.steps[0].label.clone()).collect();
    assert_eq!(labels, [Some("Factures".into()), Some("Images".into())]);
    assert_eq!(runs[1].steps.len(), 3);
    assert!(runs[1].can_undo);
}

/// The file changed between the selection and the run: its path now ends before any action.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_reaches_no_action_is_ignored() {
    let fx = Fx::new();
    let rule = fx.flow("Tri", common::tri(&fx.p("photos")));
    let d = fx.dispatcher(vec![rule.clone()]);
    let file = fx.write("in/notes.txt");
    let id = d.enqueue_path(&file).unwrap();
    let job = {
        let store = fx.store.lock().unwrap();
        let now = chrono::Utc::now();
        store.claim_job(id, d.owner(), now).unwrap().unwrap();
        store.freeze_rule(id, d.owner(), &rule, now).unwrap();
        store.get_job(id).unwrap().unwrap()
    };
    assert_eq!(d.run_job(job).await, JobResult::Ignored);
    assert_eq!(fx.runs(), 0);
    assert!(file.exists());
}

/// Crossing a branch leaves the file where it is: it is not Winflow's own output.
#[tokio::test(flavor = "multi_thread")]
async fn branch_crossing_does_not_hide_a_new_save() {
    use common::{act, branch, case, edge, ext};
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.flow(
        "PDF",
        Flow {
            trigger_position: None,
            nodes: vec![
                branch("b", vec![case("c1", "Textes", vec![ext("txt")])]),
                act("pdf", Action::ConvertToPdf { keep_source: true }),
            ],
            edges: vec![edge("trigger", "out", "b"), edge("b", "c1", "pdf")],
        },
    )]);
    // A .txt cannot be converted: a final failure, right after the branch.
    let file = fx.write("in/a.txt");
    assert!(d.handle_path(file.clone()).await.unwrap().error.is_some());
    std::fs::write(&file, "corrigé, et plus long").unwrap();
    assert!(d.handle_path(file).await.is_some(), "the new save is lost");
    assert_eq!(fx.runs(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn file_rule_power_only_on_its_branch() {
    use common::{act, branch, case, edge, ext};
    use winflow_agent::power::PowerRunner;
    let fx = Fx::new();
    let runner = Arc::new(PowerRunner::with_tick(
        Arc::new(|_| Ok(())), // never the real power call
        fx.notifier.clone(),
        fx.store.clone(),
        Arc::new(|| u64::MAX),
        Duration::from_secs(1),
        tokio_util::sync::CancellationToken::new(),
    ));
    let d = fx.dispatcher(vec![fx.flow(
        "Vidéos puis éteindre",
        Flow {
            trigger_position: None,
            nodes: vec![
                branch("b", vec![case("c1", "Vidéos", vec![ext("mkv")])]),
                act("v", mv(&fx.p("out"))),
                act(
                    "off",
                    Action::Power {
                        mode: winflow_core::PowerMode::Shutdown,
                        countdown_secs: 600,
                    },
                ),
                act("autre", mv(&fx.p("autre"))),
            ],
            edges: vec![
                edge("trigger", "out", "b"),
                edge("b", "c1", "v"),
                edge("v", "out", "off"),
                edge("b", "else", "autre"),
            ],
        },
    )]);
    d.set_power_runner(runner.clone());
    d.handle_path(fx.write("in/a.txt")).await.unwrap();
    assert!(fx.p("autre/a.txt").exists());
    assert!(runner.pending().is_none());
    d.handle_path(fx.write("in/film.mkv")).await.unwrap();
    assert!(runner.pending().is_some());
}
