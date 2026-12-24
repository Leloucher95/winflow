use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winflow_agent::dispatcher::Dispatcher;
use winflow_agent::watcher::{start_watching, FileEvent, Known};
use winflow_agent::{QueueOpts, StabilityOpts};
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, MatchMode, RuleV1, Trigger};
use winflow_store::Store;

async fn eventually(check: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn setup() -> (tempfile::TempDir, Arc<Dispatcher>) {
    let dir = tempfile::tempdir().unwrap();
    let (inp, out) = (dir.path().join("in"), dir.path().join("out"));
    std::fs::create_dir_all(&inp).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let store = Store::open_in_memory().unwrap();
    let rule = store
        .save_rule(
            &RuleV1 {
                id: None,
                name: "Tri".into(),
                enabled: true,
                trigger: Trigger::FileAppeared {
                    folders: vec![inp],
                    recursive: false,
                    changes: false,
                    replace: false,
                },
                match_mode: MatchMode::All,
                conditions: vec![],
                actions: vec![Action::Move { destination: out }],
            }
            .into(),
        )
        .unwrap();
    let d = Dispatcher::new(
        Arc::new(Mutex::new(store)),
        Some(Arc::new(FakeConverter::default())),
        Arc::new(RecordingNotifier::default()),
        StabilityOpts {
            poll: Duration::from_millis(50),
            stable_polls: 2,
            timeout: Duration::from_secs(2),
            max_wait: Duration::from_secs(30),
        },
        QueueOpts::default(),
    );
    d.set_rules(vec![rule]);
    (dir, d)
}

fn pump(d: Arc<Dispatcher>, mut rx: tokio::sync::mpsc::UnboundedReceiver<FileEvent>) {
    tokio::spawn(async move {
        while let Some(FileEvent { path, .. }) = rx.recv().await {
            let d = d.clone();
            tokio::spawn(async move { d.handle_path(path).await });
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn new_file_is_moved_by_real_watcher() {
    let (dir, d) = setup();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let _watch = start_watching(&[(dir.path().join("in"), false)], Known::default(), tx).unwrap();
    pump(d, rx);
    std::fs::write(dir.path().join("in/b.txt"), "x").unwrap();
    let moved = dir.path().join("out/b.txt");
    let source = dir.path().join("in/b.txt");
    assert!(eventually(|| moved.exists() && !source.exists()).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn renamed_into_folder_triggers() {
    let (dir, d) = setup();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let _watch = start_watching(&[(dir.path().join("in"), false)], Known::default(), tx).unwrap();
    pump(d, rx);
    let partial = dir.path().join("in/c.crdownload");
    std::fs::write(&partial, "x").unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    std::fs::rename(&partial, dir.path().join("in/c.zip")).unwrap();
    let moved = dir.path().join("out/c.zip");
    assert!(eventually(|| moved.exists()).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unwatchable_folder_does_not_stop_the_others() {
    let (dir, d) = setup();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let folders = [
        (dir.path().join("disparu"), false),
        (dir.path().join("in"), false),
    ];
    let _watch = start_watching(&folders, Known::default(), tx).unwrap();
    pump(d, rx);
    std::fs::write(dir.path().join("in/d.txt"), "x").unwrap();
    let moved = dir.path().join("out/d.txt");
    assert!(eventually(|| moved.exists()).await);
}
