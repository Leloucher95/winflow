//! The dispatcher on the durable queue (spec §6.6.4 to §6.6.6): retries, dead jobs, resumed chains.

#[path = "../../core/tests/common/mod.rs"]
mod common;

use chrono::Utc;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winflow_agent::dispatcher::{Dispatcher, JobResult, FAILURE_TITLE};
use winflow_agent::queue::{instance_id, retry_delay, QueueOpts};
use winflow_agent::StabilityOpts;
use winflow_core::convert::{ConvertError, PdfConverter};
use winflow_core::engine::StepRecord;
use winflow_core::testing::{FakeConverter, FlakyConverter, RecordingNotifier};
use winflow_core::{
    partial_path, Action, Flow, IntentPhase, MatchMode, Rule, RuleV1, StepIntent, Trigger,
};
use winflow_store::{JobState, Store};

struct Fx {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    notifier: Arc<RecordingNotifier>,
}

fn stability() -> StabilityOpts {
    StabilityOpts {
        poll: Duration::from_millis(50),
        stable_polls: 2,
        timeout: Duration::from_secs(2),
        max_wait: Duration::from_secs(30),
    }
}

fn queue_opts() -> QueueOpts {
    QueueOpts {
        retry_base: Duration::from_millis(50),
        retry_factor: 2,
        ..QueueOpts::default()
    }
}

impl Fx {
    fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["in", "out", "other"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        let store = Store::open(&dir.path().join("winflow.db")).unwrap();
        Fx {
            dir,
            store: Arc::new(Mutex::new(store)),
            notifier: Arc::new(RecordingNotifier::default()),
        }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn db(&self) -> PathBuf {
        self.p("winflow.db")
    }

    fn rule(&self, actions: Vec<Action>) -> Rule {
        let r: Rule = RuleV1 {
            id: None,
            name: "Règle".into(),
            enabled: true,
            trigger: Trigger::FileAppeared {
                folders: vec![self.p("in")],
                recursive: false,
                changes: false,
                replace: false,
            },
            match_mode: MatchMode::All,
            conditions: vec![],
            actions,
        }
        .into();
        self.store.lock().unwrap().save_rule(&r).unwrap()
    }

    fn dispatcher(&self, converter: Arc<dyn PdfConverter>, rules: Vec<Rule>) -> Arc<Dispatcher> {
        let d = Dispatcher::new(
            self.store.clone(),
            Some(converter),
            self.notifier.clone(),
            stability(),
            queue_opts(),
        );
        d.set_rules(rules);
        d
    }

    fn write(&self, rel: &str) -> PathBuf {
        let p = self.p(rel);
        std::fs::write(&p, "x").unwrap();
        p
    }

    fn runs(&self) -> Vec<winflow_store::RunRow> {
        self.store.lock().unwrap().list_runs(100).unwrap()
    }

    fn failure_notifications(&self) -> Vec<(String, String)> {
        self.notifier
            .calls()
            .into_iter()
            .filter(|(title, _)| title == FAILURE_TITLE)
            .collect()
    }

    fn files_in(&self, rel: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.p(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// Drains the queue until `done` accepts a result, for at most 5 s. Returns every result seen.
async fn drain_until(d: &Arc<Dispatcher>, done: impl Fn(&JobResult) -> bool) -> Vec<JobResult> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = vec![];
    while Instant::now() < deadline {
        let results = d.drain().await;
        let finished = results.iter().any(&done);
        seen.extend(results);
        if finished {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no final result within 5 s: {seen:?}");
}

#[test]
fn retry_delay_follows_spec() {
    let opts = QueueOpts::default();
    let delays: Vec<u64> = (1..=4).map(|n| retry_delay(&opts, n).as_secs()).collect();
    assert_eq!(delays, vec![30, 120, 480, 1920]);
}

/// Two dispatchers in one process (the kill test) must never share an owner.
#[test]
fn instance_ids_are_unique_and_start_with_the_pid() {
    let ids: Vec<String> = (0..50).map(|_| instance_id()).collect();
    let prefix = format!("{}-", std::process::id());
    assert!(ids.iter().all(|id| id.starts_with(&prefix)), "{ids:?}");
    let unique: std::collections::HashSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn transient_failure_is_retried_then_succeeds() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::ConvertToPdf { keep_source: false }]);
    let d = fx.dispatcher(
        Arc::new(FlakyConverter::new(2, ConvertError::Timeout)),
        vec![rule],
    );
    let id = d.enqueue_path(&fx.write("in/a.docx")).unwrap();

    let results = drain_until(&d, |r| matches!(r, JobResult::Done(_))).await;
    let retries = results
        .iter()
        .filter(|r| matches!(r, JobResult::Retry { .. }))
        .count();
    assert_eq!(retries, 2, "{results:?}");

    let runs = fx.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "success");
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.attempts, 3);
    assert!(fx.failure_notifications().is_empty());
    assert!(fx.p("in/a.pdf").exists());
    assert!(!fx.p("in/a.docx").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn poison_job_goes_dead_after_max_attempts() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::ConvertToPdf { keep_source: false }]);
    let d = fx.dispatcher(
        Arc::new(FlakyConverter::new(
            usize::MAX,
            ConvertError::Failed("COM".into()),
        )),
        vec![rule],
    );
    let id = d.enqueue_path(&fx.write("in/a.docx")).unwrap();

    let results = drain_until(&d, |r| matches!(r, JobResult::Dead(_))).await;
    assert_eq!(results.len(), 5, "{results:?}");
    let Some(JobResult::Dead(report)) = results.last() else {
        panic!("{results:?}");
    };
    assert!(report
        .error
        .as_deref()
        .unwrap()
        .ends_with("(abandonné après 5 tentatives)"));

    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Dead);
    assert_eq!(job.attempts, 5);
    let notes = fx.failure_notifications();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].1.ends_with("(abandonné après 5 tentatives)"),
        "{}",
        notes[0].1
    );
    let runs = fx.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "failed");
    assert!(fx.p("in/a.docx").exists());
}

/// Spec §6.6.4: a file that kills the agent on every attempt reaches `dead` instead of looping. Each crash
/// leaves the job `running` with its attempt counted; the claim after the last allowed attempt ends it.
#[tokio::test(flavor = "multi_thread")]
async fn crash_looping_job_goes_dead_without_running() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::ConvertToPdf { keep_source: false }]);
    let fake = Arc::new(FakeConverter::default());
    let d = fx.dispatcher(fake.clone(), vec![rule]);
    let id = d.enqueue_path(&fx.write("in/a.docx")).unwrap();
    for _ in 0..5 {
        let store = fx.store.lock().unwrap();
        assert_eq!(
            store
                .claim_due_jobs("ancienne", Utc::now(), 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store.requeue_orphans(Utc::now()).unwrap(), 1);
    }

    let results = d.drain().await;
    let [JobResult::Dead(report)] = results.as_slice() else {
        panic!("{results:?}");
    };
    assert_eq!(
        report.error.as_deref(),
        Some("L'agent s'est arrêté pendant le traitement de ce fichier (abandonné après 5 tentatives)")
    );
    assert_eq!(fake.calls(), 0);
    assert!(fx.p("in/a.docx").exists());
    let runs = fx.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "failed");
    assert!(runs[0]
        .error
        .as_deref()
        .unwrap()
        .ends_with("(abandonné après 5 tentatives)"));
    assert_eq!(fx.failure_notifications().len(), 1);
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Dead);
    assert_eq!(job.attempts, 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn definitive_failure_is_not_retried() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::ConvertToPdf { keep_source: true }]);
    let d = fx.dispatcher(Arc::new(FakeConverter::default()), vec![rule]);
    let id = d.enqueue_path(&fx.write("in/a.png")).unwrap();

    let results = d.drain().await;
    assert!(
        matches!(results.as_slice(), [JobResult::Failed(_)]),
        "{results:?}"
    );
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.attempts, 1);
    assert_eq!(fx.failure_notifications().len(), 1);
    assert_eq!(fx.runs().len(), 1);
}

/// Signals that the conversion started, then waits for the test to let it go (ruling 3: a converter blocking
/// forever would hang the test runtime on drop). Once released, behaves like `FakeConverter`.
struct BlockingConverter {
    started: Mutex<mpsc::Sender<()>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl PdfConverter for BlockingConverter {
    fn name(&self) -> &'static str {
        "Blocking"
    }

    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
        let _ = self.started.lock().unwrap().send(());
        // A disconnected sender (the test panicked) also releases the thread.
        let _ = self
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30));
        FakeConverter::default().convert(input, out_dir)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_mid_chain_then_restart_resumes() {
    let fx = Fx::new();
    let rule = fx.rule(vec![
        Action::Rename {
            template: "{name}_r".into(),
        },
        Action::ConvertToPdf { keep_source: false },
    ]);
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let a = fx.dispatcher(
        Arc::new(BlockingConverter {
            started: Mutex::new(started_tx),
            release: Mutex::new(release_rx),
        }),
        vec![rule.clone()],
    );
    let file = fx.write("in/x.docx");
    let task_a = {
        let a = a.clone();
        tokio::spawn(async move { a.handle_path(file).await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .expect("A started converting");
    // Step 0 is journaled as done; A is inside the conversion of step 1.
    assert!(fx.p("in/x_r.docx").exists());
    let id = {
        let store = fx.store.lock().unwrap();
        let jobs = store.list_active_jobs().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].step_index, 1);
        jobs[0].id
    };

    // « Kill » A: its task is gone; its blocked thread will only wake up after B is done.
    task_a.abort();
    let _ = task_a.await;

    // Restart: another instance on the same database file.
    let fake = Arc::new(FakeConverter::default());
    let b = Dispatcher::new(
        Arc::new(Mutex::new(Store::open(&fx.db()).unwrap())),
        Some(fake.clone()),
        fx.notifier.clone(),
        stability(),
        queue_opts(),
    );
    b.set_rules(vec![rule]);
    assert_eq!(
        Store::open(&fx.db())
            .unwrap()
            .requeue_orphans(Utc::now())
            .unwrap(),
        1
    );
    let results = b.drain().await;
    let [JobResult::Done(report)] = results.as_slice() else {
        panic!("{results:?}");
    };
    assert_eq!(report.steps.len(), 2, "{:?}", report.steps);
    assert_eq!(
        report.final_path.as_deref(),
        Some(fx.p("in/x_r.pdf").as_path())
    );
    assert_eq!(fake.calls(), 1);
    assert_eq!(fx.files_in("in"), vec!["x_r.pdf".to_string()]);
    let runs = fx.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "success");
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.attempts, 2);

    // Release A: its next journal write is refused (the job is no longer its own), so it touches nothing.
    release_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&a) > 1 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        Arc::strong_count(&a),
        1,
        "A's engine thread is still running"
    );
    assert_eq!(fx.files_in("in"), vec!["x_r.pdf".to_string()]);
    assert_eq!(fx.runs().len(), 1);
    let after = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(after, job);
}

/// Killed between the link `I → T` of a Move and `step_done`: the resumed job reconciles the started step
/// (spec §6.6.5) and finishes without moving the file twice.
#[tokio::test(flavor = "multi_thread")]
async fn resumed_job_with_pending_move_intent_finishes() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::Move {
        destination: fx.p("out"),
    }]);
    let d = fx.dispatcher(Arc::new(FakeConverter::default()), vec![rule.clone()]);
    let input = fx.write("in/a.txt");
    let target = fx.p("out").join("a.txt");
    let id = d.enqueue_path(&input).unwrap();
    {
        let store = fx.store.lock().unwrap();
        let now = Utc::now();
        store.claim_job(id, "ancienne", now).unwrap().unwrap();
        store.freeze_rule(id, "ancienne", &rule, now).unwrap();
        let intent = StepIntent {
            index: 0,
            node_id: Some("n1".into()),
            action: common::mv(&fx.p("out")),
            input: input.clone(),
            target: target.clone(),
            partial: Some(partial_path(&fx.p("out"), &id.to_string(), 0)),
            phase: IntentPhase::Planned,
            made_from: None,
        };
        store.record_intent(id, "ancienne", &intent, now).unwrap();
        std::fs::hard_link(&input, &target).unwrap();
        assert_eq!(store.requeue_orphans(Utc::now()).unwrap(), 1);
    }

    let results = d.drain().await;
    let [JobResult::Done(report)] = results.as_slice() else {
        panic!("{results:?}");
    };
    assert_eq!(report.steps.len(), 1, "{:?}", report.steps);
    assert_eq!(report.final_path.as_deref(), Some(target.as_path()));
    assert!(!input.exists());
    assert!(target.exists());
    assert!(fx.files_in("in").is_empty());
    assert_eq!(fx.files_in("out"), vec!["a.txt".to_string()]);
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.step_intent, None);
    let runs = fx.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "success");
    assert_eq!(runs[0].steps.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_deleted_while_queued_is_ignored() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::Move {
        destination: fx.p("out"),
    }]);
    let d = fx.dispatcher(Arc::new(FakeConverter::default()), vec![rule]);
    let file = fx.write("in/a.txt");
    let id = d.enqueue_path(&file).unwrap();
    d.set_rules(vec![]);

    let results = d.drain().await;
    assert_eq!(results, vec![JobResult::Ignored]);
    assert!(fx.runs().is_empty());
    assert!(file.exists());
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Ignored);
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_edited_mid_chain_finishes_with_frozen_rule() {
    let fx = Fx::new();
    let rename = Action::Rename {
        template: "{name}_r".into(),
    };
    let frozen = fx.rule(vec![
        rename.clone(),
        Action::Move {
            destination: fx.p("out"),
        },
    ]);
    let d = fx.dispatcher(Arc::new(FakeConverter::default()), vec![frozen.clone()]);
    let file = fx.write("in/a.txt");
    let id = d.enqueue_path(&file).unwrap();

    // A previous instance claimed the job, froze the rule and finished step 0.
    let renamed = fx.p("in/a_r.txt");
    {
        let store = fx.store.lock().unwrap();
        let now = Utc::now();
        store.claim_job(id, "ancienne", now).unwrap().unwrap();
        store.freeze_rule(id, "ancienne", &frozen, now).unwrap();
        std::fs::rename(&file, &renamed).unwrap();
        let record = StepRecord {
            action: rename.kind().into(),
            input: file.clone(),
            output: Some(renamed.clone()),
            error: None,
            ..Default::default()
        };
        store
            .record_step(
                id,
                "ancienne",
                &record,
                std::slice::from_ref(&renamed),
                &renamed,
                now,
            )
            .unwrap();
        // The rule is edited before the restart.
        let mut edited = frozen.clone();
        edited.flow = Flow::line(vec![rename.clone(), common::mv(&fx.p("other"))]);
        store.save_rule(&edited).unwrap();
        d.set_rules(store.list_rules().unwrap());
        assert_eq!(store.requeue_orphans(Utc::now()).unwrap(), 1);
    }

    let results = d.drain().await;
    assert!(
        matches!(results.as_slice(), [JobResult::Done(_)]),
        "{results:?}"
    );
    assert!(fx.p("out/a_r.txt").exists());
    assert!(fx.files_in("other").is_empty());
    assert!(!renamed.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduler_cancelled_before_start_claims_nothing() {
    let fx = Fx::new();
    let rule = fx.rule(vec![Action::Move {
        destination: fx.p("out"),
    }]);
    let file = fx.write("in/a.txt");
    // A resumed job, due now: its rule is frozen, so it gets a run slot without any stability wait.
    let id = {
        let store = fx.store.lock().unwrap();
        let print = winflow_core::paths::fingerprint(&std::fs::metadata(&file).unwrap());
        let id = match store.enqueue_job(&file, &print, Utc::now()).unwrap() {
            winflow_store::Enqueued::New(id) => id,
            other => panic!("{other:?}"),
        };
        store
            .claim_job(id, "ancienne", Utc::now())
            .unwrap()
            .unwrap();
        store
            .freeze_rule(id, "ancienne", &rule, Utc::now())
            .unwrap();
        assert_eq!(store.requeue_orphans(Utc::now()).unwrap(), 1);
        id
    };
    // A fresh job, never claimed: a claim would leave `first_started_at`, even once given back.
    let fresh = fx.write("in/b.txt");
    let fresh_id = {
        let store = fx.store.lock().unwrap();
        let print = winflow_core::paths::fingerprint(&std::fs::metadata(&fresh).unwrap());
        match store.enqueue_job(&fresh, &print, Utc::now()).unwrap() {
            winflow_store::Enqueued::New(id) => id,
            other => panic!("{other:?}"),
        }
    };
    let d = fx.dispatcher(Arc::new(FakeConverter::default()), vec![rule]);
    // A stored wake permit, as left by any enqueue during startup.
    d.wake();

    let shutdown = tokio_util::sync::CancellationToken::new();
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), d.spawn_scheduler(shutdown))
        .await
        .expect("scheduler did not stop")
        .unwrap();
    // Gives a chain started by mistake the time to show.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.attempts, 1);
    assert!(file.exists());
    let never = fx.store.lock().unwrap().get_job(fresh_id).unwrap().unwrap();
    assert_eq!(never.state, JobState::Queued);
    assert_eq!(never.attempts, 0);
    assert_eq!(never.first_started_at, None, "claimed after shutdown");
    assert!(fresh.exists());
    assert!(fx.runs().is_empty());
}

/// Killed while the photo is being converted inside its branch: the other branch is never taken, and nothing
/// is done twice.
#[tokio::test(flavor = "multi_thread")]
async fn kill_inside_a_branch_then_restart_resumes() {
    use common::{act, branch, case, contains, edge, flow_rule, mv, rename};
    let fx = Fx::new();
    let mut rule = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![
            branch("b", vec![case("c1", "Factures", vec![contains("facture")])]),
            // The new name no longer satisfies the case: crossing the branch again would go elsewhere.
            act("nom", rename("x")),
            act("pdf", Action::ConvertToPdf { keep_source: false }),
            act("autre", mv(&fx.p("other"))),
            act("fin", mv(&fx.p("out"))),
        ],
        edges: vec![
            edge("trigger", "out", "b"),
            edge("b", "c1", "nom"),
            edge("nom", "out", "pdf"),
            edge("pdf", "out", "fin"),
            edge("b", "else", "autre"),
        ],
    });
    rule.trigger = fx.rule(vec![rename("x")]).trigger;
    let rule = fx.store.lock().unwrap().save_rule(&rule).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let a = fx.dispatcher(
        Arc::new(BlockingConverter {
            started: Mutex::new(started_tx),
            release: Mutex::new(release_rx),
        }),
        vec![rule.clone()],
    );
    let file = fx.write("in/facture.docx");
    let task_a = {
        let a = a.clone();
        tokio::spawn(async move { a.handle_path(file).await })
    };
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .expect("A started converting");
    task_a.abort();
    let _ = task_a.await;

    let b = Dispatcher::new(
        Arc::new(Mutex::new(Store::open(&fx.db()).unwrap())),
        Some(Arc::new(FakeConverter::default())),
        fx.notifier.clone(),
        stability(),
        queue_opts(),
    );
    b.set_rules(vec![rule]);
    Store::open(&fx.db())
        .unwrap()
        .requeue_orphans(Utc::now())
        .unwrap();
    let results = b.drain().await;
    let [JobResult::Done(report)] = results.as_slice() else {
        panic!("{results:?}");
    };
    let walked: Vec<&str> = report
        .steps
        .iter()
        .filter_map(|s| s.node_id.as_deref())
        .collect();
    assert_eq!(walked, ["b", "nom", "pdf", "fin"]);
    assert_eq!(fx.files_in("out"), ["x.pdf"]);
    assert!(fx.files_in("in").is_empty());
    assert!(fx.files_in("other").is_empty());
    assert_eq!(fx.runs().len(), 1);
    let _ = release_tx.send(());
}
