use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winflow_agent::app::{run, AgentConfig};
use winflow_agent::StabilityOpts;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, MatchMode, Rule, Trigger};
use winflow_ipc::{request_on, Request, Response};
use winflow_store::Store;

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
    }
}

fn spawn_agent(
    cfg: AgentConfig,
) -> (
    CancellationToken,
    tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    let token = CancellationToken::new();
    let handle = tokio::spawn(run(
        cfg,
        Some(Arc::new(FakeConverter::default())),
        Arc::new(RecordingNotifier::default()),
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

fn move_rule(from: PathBuf, to: PathBuf) -> Rule {
    Rule {
        id: None,
        name: "Tri".into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folder: from,
            recursive: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![],
        actions: vec![Action::Move { destination: to }],
    }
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
    wait_for_pong(&cfg.socket_name).await;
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
    let deadline = Instant::now() + Duration::from_secs(5);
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
