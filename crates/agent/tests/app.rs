use chrono::Utc;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winflow_agent::app::{run, AgentConfig};
use winflow_agent::queue::QueueOpts;
use winflow_agent::StabilityOpts;
use winflow_core::convert::{ConvertError, PdfConverter};
use winflow_core::paths::fingerprint;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, MatchMode, Rule, RuleV1, Trigger};
use winflow_ipc::{request_on, Request, Response};
use winflow_store::{JobState, Store};

fn config(data_dir: &Path) -> AgentConfig {
    AgentConfig {
        data_dir: data_dir.to_path_buf(),
        socket_name: format!("winflow-test-{}", uuid::Uuid::new_v4()),
        stability: StabilityOpts {
            poll: Duration::from_millis(50),
            stable_polls: 2,
            timeout: Duration::from_secs(2),
            max_wait: Duration::from_secs(30),
        },
        queue: QueueOpts {
            poll: Duration::from_millis(50),
            heartbeat: Duration::from_millis(200),
            retry_base: Duration::from_millis(50),
            ..QueueOpts::default()
        },
    }
}

/// The same agent data, on a socket of its own: a restart.
fn restarted(cfg: &AgentConfig) -> AgentConfig {
    AgentConfig {
        socket_name: format!("winflow-test-{}", uuid::Uuid::new_v4()),
        ..cfg.clone()
    }
}

fn spawn_agent(
    cfg: AgentConfig,
) -> (
    CancellationToken,
    tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    let token = CancellationToken::new();
    // No test can reach the real power call.
    let executor: winflow_agent::power::Executor =
        Arc::new(|_| panic!("the real power call must never run in tests"));
    let probe: winflow_agent::power::InputProbe = Arc::new(|| u64::MAX);
    let handle = tokio::spawn(winflow_agent::app::run_with_power(
        cfg,
        Some(Arc::new(FakeConverter::default())),
        Arc::new(RecordingNotifier::default()),
        executor,
        probe,
        token.clone(),
    ));
    (token, handle)
}

async fn wait_for_pong(name: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if matches!(request_on(name, &Request::Ping).await, Ok(Response::Pong)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("agent did not answer");
}

/// The agent answers `Ping` before it loads the rules: waits until it watches a folder, so that a file written
/// next is seen.
async fn wait_until_watching(name: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(Response::Status(s)) = request_on(name, &Request::Status).await {
            if !s.watched_folders.is_empty() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("agent did not start watching");
}

fn move_rule(from: PathBuf, to: PathBuf) -> Rule {
    RuleV1 {
        id: None,
        name: "Tri".into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folders: vec![from],
            recursive: false,
            changes: false,
            replace: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![],
        actions: vec![Action::Move { destination: to }],
    }
    .into()
}

#[tokio::test(flavor = "multi_thread")]
async fn second_instance_exits_immediately() {
    let d = tempfile::tempdir().unwrap();
    let cfg = config(d.path());
    let (token, _first) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;

    let started = Instant::now();
    let second = run(
        cfg,
        None,
        Arc::new(RecordingNotifier::default()),
        CancellationToken::new(),
    );
    tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second instance kept running")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    token.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn status_reports_rules_and_folders() {
    let d = tempfile::tempdir().unwrap();
    let inp = d.path().join("in");
    std::fs::create_dir_all(&inp).unwrap();
    Store::open(&d.path().join("winflow.db"))
        .unwrap()
        .save_rule(&move_rule(inp.clone(), d.path().join("out")))
        .unwrap();

    let cfg = config(d.path());
    let (token, _agent) = spawn_agent(cfg.clone());
    wait_until_watching(&cfg.socket_name).await;
    match request_on(&cfg.socket_name, &Request::Status)
        .await
        .unwrap()
    {
        Response::Status(s) => {
            assert_eq!(s.active_rules, 1);
            assert_eq!(s.watched_folders, vec![inp]);
            assert_eq!(s.version, env!("CARGO_PKG_VERSION"));
            assert_eq!(s.pid, std::process::id());
        }
        other => panic!("{other:?}"),
    }
    token.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_picks_up_new_rule() {
    let d = tempfile::tempdir().unwrap();
    let (inp, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir_all(&inp).unwrap();
    let cfg = config(d.path());
    let (token, _agent) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;

    Store::open(&d.path().join("winflow.db"))
        .unwrap()
        .save_rule(&move_rule(inp.clone(), out.clone()))
        .unwrap();
    assert_eq!(
        request_on(&cfg.socket_name, &Request::Reload)
            .await
            .unwrap(),
        Response::Ok
    );

    std::fs::write(inp.join("x.txt"), "x").unwrap();
    let moved = out.join("x.txt");
    // Generous: watcher + stability + move on a loaded CI runner (5 s was flaky there).
    let deadline = Instant::now() + Duration::from_secs(20);
    while !moved.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(moved.exists());
    token.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_is_clean() {
    let d = tempfile::tempdir().unwrap();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), agent).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
}

fn db(data_dir: &Path) -> Store {
    Store::open(&data_dir.join("winflow.db")).unwrap()
}

/// Waits (at most 5 s) for `done` to hold.
async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Cancels the agent and waits (at most 5 s) for `run` to return.
async fn stop(token: CancellationToken, agent: tokio::task::JoinHandle<anyhow::Result<()>>) {
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), agent).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
}

/// A move rule from `in` to `out` in a fresh data dir.
fn sorting_setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let (inp, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir_all(&inp).unwrap();
    db(d.path())
        .save_rule(&move_rule(inp.clone(), out.clone()))
        .unwrap();
    (d, inp, out)
}

fn success_runs(data_dir: &Path) -> usize {
    db(data_dir)
        .list_runs(100)
        .unwrap()
        .iter()
        .filter(|r| r.status == "success")
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn files_created_while_agent_down_are_processed_at_startup() {
    let (d, inp, out) = sorting_setup();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;
    stop(token, agent).await;

    std::fs::write(inp.join("a.txt"), "a").unwrap();
    std::fs::write(inp.join("b.txt"), "b").unwrap();

    let before = db(d.path()).last_alive().unwrap().expect("no heartbeat");

    let cfg = restarted(&cfg);
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until("both files moved and recorded", || {
        out.join("a.txt").exists() && out.join("b.txt").exists() && success_runs(d.path()) == 2
    })
    .await;
    // The catch-up completed: the heartbeat goes on from there.
    wait_until("last_alive_at advanced", || {
        db(d.path()).last_alive().unwrap().unwrap() > before
    })
    .await;
    stop(token, agent).await;
    assert_eq!(success_runs(d.path()), 2);
}

/// Stopped during its catch-up, the agent keeps the old `last_alive_at`: the next start catches up the rest.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_during_catch_up_keeps_last_alive() {
    let (d, inp, out) = sorting_setup();
    let previous = Utc::now() - chrono::TimeDelta::minutes(5);
    db(d.path()).set_last_alive(previous).unwrap();
    let millis = |t: chrono::DateTime<Utc>| t.timestamp_millis();
    std::fs::write(inp.join("a.txt"), "a").unwrap();
    std::fs::write(inp.join("b.txt"), "b").unwrap();

    let mut cfg = config(d.path());
    cfg.queue.catchup_pause = Duration::from_secs(60);
    let (token, agent) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;
    let alive = db(d.path()).last_alive().unwrap().unwrap();
    assert_eq!(
        millis(alive),
        millis(previous),
        "advanced during the catch-up"
    );
    stop(token, agent).await;
    let alive = db(d.path()).last_alive().unwrap().unwrap();
    assert_eq!(millis(alive), millis(previous), "advanced at exit");

    let cfg = AgentConfig {
        queue: QueueOpts {
            catchup_pause: Duration::ZERO,
            ..cfg.queue.clone()
        },
        ..restarted(&cfg)
    };
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until("both files moved and recorded", || {
        out.join("a.txt").exists() && out.join("b.txt").exists() && success_runs(d.path()) == 2
    })
    .await;
    stop(token, agent).await;
    assert!(db(d.path()).last_alive().unwrap().unwrap() > previous);
}

#[tokio::test(flavor = "multi_thread")]
async fn orphan_running_job_is_resumed_at_startup() {
    let (d, inp, out) = sorting_setup();
    let file = inp.join("orphan.txt");
    std::fs::write(&file, "x").unwrap();
    let id = {
        let store = db(d.path());
        let print = fingerprint(&std::fs::metadata(&file).unwrap());
        store.enqueue_job(&file, &print, Utc::now()).unwrap();
        let claimed = store.claim_due_jobs("ancienne", Utc::now(), 10).unwrap();
        assert_eq!(claimed.len(), 1);
        claimed[0].id
    };

    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until("orphan processed", || {
        out.join("orphan.txt").exists()
            && db(d.path()).get_job(id).unwrap().unwrap().state == JobState::Done
    })
    .await;
    stop(token, agent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn graceful_shutdown_releases_waiting_jobs_without_consuming_attempt() {
    let (d, inp, out) = sorting_setup();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until_watching(&cfg.socket_name).await;

    // A file that keeps growing: never stable.
    let file = inp.join("grow.bin");
    std::fs::write(&file, "x").unwrap();
    let writing = Arc::new(AtomicBool::new(true));
    let writer = {
        let (file, writing) = (file.clone(), writing.clone());
        std::thread::spawn(move || {
            while writing.load(Ordering::SeqCst) {
                if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&file) {
                    let _ = f.write_all(b"x");
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        })
    };
    let mut id = None;
    wait_until("job claimed, waiting for stability", || {
        let jobs = db(d.path()).list_active_jobs().unwrap();
        id = jobs.first().map(|j| j.id);
        jobs.first().is_some_and(|j| j.state == "running")
    })
    .await;
    let id = id.unwrap();

    stop(token, agent).await;
    let job = db(d.path()).get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.attempts, 0);
    assert_eq!(job.owner, None);

    writing.store(false, Ordering::SeqCst);
    writer.join().unwrap();
    let cfg = restarted(&cfg);
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until("released job processed after restart", || {
        out.join("grow.bin").exists()
            && db(d.path()).get_job(id).unwrap().unwrap().state == JobState::Done
    })
    .await;
    stop(token, agent).await;
    assert!(!file.exists());
}

/// The UI starts a second agent when `Ping` goes unanswered for 2 s. During a long catch-up the first agent must
/// already answer, so the second one quits at once instead of requeuing the first one's live jobs.
#[tokio::test(flavor = "multi_thread")]
async fn second_agent_during_catch_up_exits_without_touching_jobs() {
    let (d, inp, _out) = sorting_setup();
    let previous = Utc::now() - chrono::TimeDelta::minutes(5);
    db(d.path()).set_last_alive(previous).unwrap();
    // Arrived while the agent was down: the catch-up will see it.
    let late = inp.join("late.txt");
    std::fs::write(&late, "x").unwrap();

    let mut cfg = config(d.path());
    cfg.queue.catchup_pause = Duration::from_secs(60);
    let (token, first) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;
    // The old checkpoint is kept until the catch-up has finished.
    let alive = db(d.path()).last_alive().unwrap().unwrap();
    assert_eq!(alive.timestamp_millis(), previous.timestamp_millis());
    assert_eq!(
        request_on(&cfg.socket_name, &Request::Reload)
            .await
            .unwrap(),
        Response::Ok
    );

    // A job the first agent holds (on a file outside the watched folder: no watcher event races the test).
    let held = d.path().join("held.txt");
    std::fs::write(&held, "x").unwrap();
    let id = {
        let store = db(d.path());
        let print = fingerprint(&std::fs::metadata(&held).unwrap());
        match store.enqueue_job(&held, &print, Utc::now()).unwrap() {
            winflow_store::Enqueued::New(id) => id,
            other => panic!("{other:?}"),
        }
    };
    db(d.path())
        .claim_job(id, "premier", Utc::now())
        .unwrap()
        .unwrap();

    let second = run(
        cfg.clone(),
        None,
        Arc::new(RecordingNotifier::default()),
        CancellationToken::new(),
    );
    tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second instance kept running")
        .unwrap();

    let job = db(d.path()).get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Running);
    assert_eq!(job.owner.as_deref(), Some("premier"));
    assert_eq!(job.attempts, 1);
    // The first agent is still in its catch-up: nothing enqueued yet.
    let active = db(d.path()).list_active_jobs().unwrap();
    assert_eq!(active.len(), 1, "{active:?}");

    // Shutdown during the catch-up: it stops early and enqueues nothing more.
    stop(token, first).await;
    let active = db(d.path()).list_active_jobs().unwrap();
    assert_eq!(active.len(), 1, "{active:?}");
    assert!(late.exists());
}

/// Signals that the conversion started, then waits for the test to let it go (at most 30 s, so a failing test
/// never hangs). Once released, behaves like `FakeConverter`.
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
        let _ = self
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30));
        FakeConverter::default().convert(input, out_dir)
    }
}

/// Graceful shutdown waits for a running chain (spec §6.6.4): on FAT32/exFAT the final placement is a plain
/// copy, and killing it would leave a truncated file under its real name. Meanwhile the agent still answers
/// `Ping`, so a second agent started then quits at once.
#[tokio::test(flavor = "multi_thread")]
async fn graceful_shutdown_waits_for_running_chain() {
    let d = tempfile::tempdir().unwrap();
    let inp = d.path().join("in");
    std::fs::create_dir_all(&inp).unwrap();
    let rule = Rule {
        flow: winflow_core::Flow::line(vec![Action::ConvertToPdf { keep_source: false }]),
        ..move_rule(inp.clone(), d.path().join("out"))
    };
    db(d.path()).save_rule(&rule).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let cfg = config(d.path());
    let token = CancellationToken::new();
    let agent = tokio::spawn(run(
        cfg.clone(),
        Some(Arc::new(BlockingConverter {
            started: Mutex::new(started_tx),
            release: Mutex::new(release_rx),
        })),
        Arc::new(RecordingNotifier::default()),
        token.clone(),
    ));
    wait_until_watching(&cfg.socket_name).await;

    let source = inp.join("a.docx");
    std::fs::write(&source, "x").unwrap();
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .expect("the chain started converting");

    token.cancel();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!agent.is_finished(), "run returned with a chain running");
    assert_eq!(
        request_on(&cfg.socket_name, &Request::Ping).await.unwrap(),
        Response::Pong
    );
    let second = run(
        cfg.clone(),
        None,
        Arc::new(RecordingNotifier::default()),
        CancellationToken::new(),
    );
    tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second instance kept running")
        .unwrap();
    assert!(!agent.is_finished());

    let released_at = Utc::now();
    release_tx.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), agent).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
    let pdf = inp.join("a.pdf");
    assert_eq!(std::fs::read_to_string(&pdf).unwrap(), "%PDF-fake");
    assert!(!source.exists());
    let store = db(d.path());
    assert!(store.list_active_jobs().unwrap().is_empty());
    assert_eq!(success_runs(d.path()), 1);
    let runs = store.list_runs(10).unwrap();
    let job = store.get_job(runs[0].job_id.unwrap()).unwrap().unwrap();
    assert_eq!(job.state, JobState::Done);
    // The watcher stopped at the shutdown request: the last heartbeat is not later, so the next catch-up covers
    // the files that arrived during the wait.
    let alive = store.last_alive().unwrap().unwrap();
    assert!(alive < released_at, "{alive} >= {released_at}");
    // Down for good: no more `Ping`.
    assert!(!matches!(
        request_on(&cfg.socket_name, &Request::Ping).await,
        Ok(Response::Pong)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn heartbeat_writes_last_alive() {
    let d = tempfile::tempdir().unwrap();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let alive = db(d.path())
        .last_alive()
        .unwrap()
        .expect("no last_alive_at");
    let age = Utc::now() - alive;
    assert!(
        age >= chrono::TimeDelta::zero() && age < chrono::TimeDelta::seconds(1),
        "last_alive_at is {age} old"
    );
    stop(token, agent).await;
}

/// Moves `in/a.zip` to `out/a.zip` through a real agent; returns the id of the run.
async fn moved_by_agent(d: &Path, inp: &Path, out: &Path) -> i64 {
    std::fs::write(inp.join("a.zip"), "zip").unwrap();
    wait_until("moved and recorded", || {
        out.join("a.zip").exists() && success_runs(d) == 1
    })
    .await;
    db(d).list_runs(10).unwrap()[0].id
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_run_restores_and_marks_undone() {
    let (d, inp, out) = sorting_setup();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until_watching(&cfg.socket_name).await;
    let id = moved_by_agent(d.path(), &inp, &out).await;
    assert!(db(d.path()).list_runs(10).unwrap()[0].can_undo);

    let answer = request_on(&cfg.socket_name, &Request::UndoRun { run_id: id }).await;
    assert!(matches!(answer, Ok(Response::Ok)), "{answer:?}");
    assert!(inp.join("a.zip").exists());
    assert!(!out.join("a.zip").exists());
    let row = db(d.path()).list_runs(10).unwrap().remove(0);
    assert!(row.undone_at.is_some() && !row.can_undo);

    // The restored file is not picked up again by the watcher (loop guard).
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(db(d.path()).list_runs(10).unwrap().len(), 1);
    assert!(inp.join("a.zip").exists());

    // A second undo is refused.
    let again = request_on(&cfg.socket_name, &Request::UndoRun { run_id: id }).await;
    assert!(
        matches!(&again, Ok(Response::Error { message }) if message == "Exécution déjà annulée."),
        "{again:?}"
    );
    stop(token, agent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_refused_while_job_active() {
    let (d, inp, out) = sorting_setup();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_until_watching(&cfg.socket_name).await;
    let id = moved_by_agent(d.path(), &inp, &out).await;
    // A job on the file the undo would touch, claimed by another owner: the agent never finishes it.
    let store = db(d.path());
    let job = match store
        .enqueue_job(&out.join("a.zip"), "fp", Utc::now())
        .unwrap()
    {
        winflow_store::Enqueued::New(id) => id,
        other => panic!("{other:?}"),
    };
    store
        .claim_job(job, "other-owner", Utc::now())
        .unwrap()
        .unwrap();
    let answer = request_on(&cfg.socket_name, &Request::UndoRun { run_id: id }).await;
    assert!(
        matches!(&answer, Ok(Response::Error { message }) if message == "Un traitement est en cours sur ce fichier."),
        "{answer:?}"
    );
    assert!(out.join("a.zip").exists());
    stop(token, agent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_unknown_run_is_refused() {
    let (d, _inp, _out) = sorting_setup();
    let cfg = config(d.path());
    let (token, agent) = spawn_agent(cfg.clone());
    wait_for_pong(&cfg.socket_name).await;
    let answer = request_on(&cfg.socket_name, &Request::UndoRun { run_id: 999 }).await;
    assert!(
        matches!(&answer, Ok(Response::Error { message }) if message == "Cette exécution ne peut pas être annulée."),
        "{answer:?}"
    );
    stop(token, agent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_over_ipc() {
    use std::sync::atomic::AtomicUsize;
    use winflow_agent::app::run_with_power;
    use winflow_agent::power::{Executor, InputProbe};
    use winflow_core::PowerMode;

    let d = tempfile::tempdir().unwrap();
    let inp = d.path().join("in");
    std::fs::create_dir_all(&inp).unwrap();
    let mut rule = move_rule(inp.clone(), d.path().join("out"));
    let mut actions: Vec<Action> = rule.flow.actions().map(|(_, a)| a.clone()).collect();
    actions.push(Action::Power {
        mode: PowerMode::Shutdown,
        countdown_secs: 600,
    });
    rule.flow = winflow_core::Flow::line(actions);
    Store::open(&d.path().join("winflow.db"))
        .unwrap()
        .save_rule(&rule)
        .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    // Fake executor: the real power call is never reachable from tests.
    let executor: Executor = Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let probe: InputProbe = Arc::new(|| u64::MAX);
    let cfg = config(d.path());
    let token = CancellationToken::new();
    let agent = tokio::spawn(run_with_power(
        cfg.clone(),
        None,
        Arc::new(RecordingNotifier::default()),
        executor,
        probe,
        token.clone(),
    ));
    wait_until_watching(&cfg.socket_name).await;
    std::fs::write(inp.join("a.txt"), "x").unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let pending = loop {
        if let Ok(Response::Status(s)) = request_on(&cfg.socket_name, &Request::Status).await {
            if let Some(p) = s.pending_power {
                break p;
            }
        }
        assert!(Instant::now() < deadline, "no pending power action");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(pending.mode, PowerMode::Shutdown);
    assert_eq!(pending.rule_name, "Tri");

    let answer = request_on(&cfg.socket_name, &Request::CancelPower).await;
    assert_eq!(answer.unwrap(), Response::Ok);
    // Nothing pending any more.
    assert!(matches!(
        request_on(&cfg.socket_name, &Request::CancelPower).await,
        Ok(Response::Error { .. })
    ));
    match request_on(&cfg.socket_name, &Request::Status)
        .await
        .unwrap()
    {
        Response::Status(s) => assert!(s.pending_power.is_none()),
        other => panic!("unexpected {other:?}"),
    }
    let store = Store::open(&d.path().join("winflow.db")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.list_runs(10).unwrap().len() < 2 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let runs = store.list_runs(10).unwrap();
    assert!(runs.iter().any(
        |r| r.source_path.is_empty() && r.error.as_deref() == Some("Annulé par l'utilisateur")
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    token.cancel();
    let _ = agent.await;
}
