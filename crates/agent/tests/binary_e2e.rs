//! End-to-end tests against the real `winflow-agent` executable: the process is killed for
//! real (`TerminateProcess` on Windows, `SIGKILL` elsewhere), then started again.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winflow_core::{Action, MatchMode, RuleV1, Trigger};
use winflow_ipc::{request_on, Request, Response};
use winflow_store::{JobState, Store};

/// A running agent process, killed and reaped on drop so a failing test never leaks it.
struct Agent {
    child: Child,
}

impl Agent {
    fn start(data_dir: &Path) -> Agent {
        let socket = format!("winflow-test-{}", uuid::Uuid::new_v4());
        let child = Command::new(env!("CARGO_BIN_EXE_winflow-agent"))
            .env("WINFLOW_DATA_DIR", data_dir)
            .env("WINFLOW_SOCKET", &socket)
            .env("WINFLOW_CONVERTER", "none")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("cannot launch winflow-agent");
        let mut agent = Agent { child };
        agent.wait_until_watching(&socket, data_dir);
        agent
    }

    /// The agent answers `Ping` before it loads the rules: wait until it watches a folder (every test here has
    /// a rule), so that a file written next is seen.
    fn wait_until_watching(&mut self, socket: &str, data_dir: &Path) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!("agent exited early ({status}); see {}", log(data_dir));
            }
            if let Ok(Response::Status(s)) = rt.block_on(request_on(socket, &Request::Status)) {
                if !s.watched_folders.is_empty() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("agent did not start watching; see {}", log(data_dir));
    }

    /// Kills the process for real and waits for it to be gone.
    fn kill(mut self) {
        self.child.kill().expect("kill");
        self.child.wait().expect("wait");
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn log(data_dir: &Path) -> String {
    data_dir
        .join("logs")
        .join("agent.log")
        .display()
        .to_string()
}

fn db(data_dir: &Path) -> Store {
    Store::open(&data_dir.join("winflow.db")).unwrap()
}

/// A move rule from `in` to `out` in a fresh data dir.
fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let (inp, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir_all(&inp).unwrap();
    db(d.path())
        .save_rule(
            &RuleV1 {
                id: None,
                name: "Tri".into(),
                enabled: true,
                trigger: Trigger::FileAppeared {
                    folders: vec![inp.clone()],
                    recursive: false,
                    changes: false,
                    replace: false,
                },
                match_mode: MatchMode::All,
                conditions: vec![],
                actions: vec![Action::Move {
                    destination: out.clone(),
                }],
            }
            .into(),
        )
        .unwrap();
    (d, inp, out)
}

/// Waits (at most `secs`) for `done` to hold.
fn wait_until(what: &str, data_dir: &Path, secs: u64, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "timed out: {what}; see {}",
            log(data_dir)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn killed_agent_resumes_job_after_restart() {
    let (d, inp, out) = setup();
    let agent = Agent::start(d.path());

    // A file that keeps growing (progress resets the stability timer): the job stays in flight.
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
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    // The job is claimed (queue poll is 2 s) and waiting for stability.
    wait_until("job claimed by the first agent", d.path(), 15, || {
        db(d.path())
            .list_active_jobs()
            .unwrap()
            .iter()
            .any(|j| j.state == "running")
    });
    std::thread::sleep(Duration::from_secs(1));
    agent.kill();
    writing.store(false, Ordering::SeqCst);
    writer.join().unwrap();
    assert!(file.exists(), "the file must not have been processed yet");

    let _agent = Agent::start(d.path());
    wait_until("file moved after restart", d.path(), 10, || {
        out.join("grow.bin").exists()
    });
    wait_until("a success run is recorded", d.path(), 10, || {
        db(d.path())
            .list_runs(100)
            .unwrap()
            .iter()
            .any(|r| r.status == "success")
    });
    let runs = db(d.path()).list_runs(100).unwrap();
    let job = db(d.path())
        .get_job(runs[0].job_id.expect("run has no job"))
        .unwrap()
        .unwrap();
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.attempts, 2, "claimed once per process");
}

#[test]
fn files_created_while_binary_down_are_processed() {
    let (d, inp, out) = setup();
    // `last_alive_at` is written at startup, before the agent answers anything: killed as soon as it answers,
    // it still leaves the checkpoint the catch-up needs.
    let first = Agent::start(d.path());
    assert!(
        db(d.path()).last_alive().unwrap().is_some(),
        "no heartbeat before the pong"
    );
    first.kill();

    std::fs::write(inp.join("a.txt"), "a").unwrap();
    std::fs::write(inp.join("b.txt"), "b").unwrap();

    let _agent = Agent::start(d.path());
    wait_until("both files moved", d.path(), 10, || {
        out.join("a.txt").exists() && out.join("b.txt").exists()
    });
}
