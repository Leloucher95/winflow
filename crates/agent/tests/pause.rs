//! The pause: nothing runs, what arrives is held, and nothing is decided without the user.

use chrono::{DateTime, Local, TimeDelta, TimeZone, Utc};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use winflow_agent::app::{run_with_power, AgentConfig};
use winflow_agent::dispatcher::{Dispatcher, JobResult};
use winflow_agent::pause::{pause_label, Pauser, ERR_DURATION, RESUMED_TITLE};
use winflow_agent::power::PowerRunner;
use winflow_agent::scheduler::{state_value, tick, SchedulerCtx};
use winflow_agent::{QueueOpts, StabilityOpts};
use winflow_core::script::ScriptRunner;
use winflow_core::testing::RecordingNotifier;
use winflow_core::{Action, Flow, PowerMode, Rule, Trigger};
use winflow_ipc::{request_on, PauseInfo, Request, Response};
use winflow_store::Store;

struct NoScript;
impl ScriptRunner for NoScript {
    fn run(
        &self,
        _: &str,
        _: Option<&std::path::Path>,
        _: &str,
        _: Duration,
    ) -> Result<(), String> {
        panic!("no script may run during a pause");
    }
}

struct Fx {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    dispatcher: Arc<Dispatcher>,
    power: Arc<PowerRunner>,
    notifier: Arc<RecordingNotifier>,
    powered: Arc<AtomicUsize>,
    pauser: Pauser,
}

fn stability() -> StabilityOpts {
    StabilityOpts {
        poll: Duration::from_millis(20),
        ..StabilityOpts::default()
    }
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("in")).unwrap();
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let notifier = Arc::new(RecordingNotifier::default());
    let powered = Arc::new(AtomicUsize::new(0));
    let count = powered.clone();
    let power = Arc::new(PowerRunner::with_tick(
        Arc::new(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
        notifier.clone(),
        store.clone(),
        Arc::new(|| 0),
        Duration::from_millis(5),
        CancellationToken::new(),
    ));
    let dispatcher = Dispatcher::new(
        store.clone(),
        None,
        notifier.clone(),
        stability(),
        QueueOpts::default(),
    );
    dispatcher.set_power_runner(power.clone());
    dispatcher.set_script_runner(Arc::new(NoScript));
    let pauser = Pauser::new(
        store.clone(),
        dispatcher.clone(),
        power.clone(),
        notifier.clone(),
    );
    Fx {
        dir,
        store,
        dispatcher,
        power,
        notifier,
        powered,
        pauser,
    }
}

impl Fx {
    fn write(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join("in").join(name);
        fs::write(&path, "x").unwrap();
        path
    }

    fn moved(&self, name: &str) -> bool {
        self.dir.path().join("out").join(name).exists()
    }

    fn add(&self, trigger: Trigger, actions: Vec<Action>) -> i64 {
        let store = self.store.lock().unwrap();
        let rule = store
            .save_rule(&Rule {
                id: None,
                name: "Tri".into(),
                enabled: true,
                trigger,
                flow: Flow::line(actions),
            })
            .unwrap();
        self.dispatcher.set_rules(store.list_rules().unwrap());
        rule.id.unwrap()
    }

    fn sorting(&self) -> i64 {
        self.add(
            Trigger::FileAppeared {
                folders: vec![self.dir.path().join("in")],
                recursive: false,
                changes: false,
                replace: false,
            },
            vec![self.to_out()],
        )
    }

    fn to_out(&self) -> Action {
        Action::Move {
            destination: self.dir.path().join("out"),
        }
    }

    fn told(&self) -> Vec<String> {
        let calls = self.notifier.calls().into_iter();
        calls
            .filter(|(title, _)| title == RESUMED_TITLE)
            .map(|(_, body)| body)
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn files_of_the_pause_wait_for_a_decision() {
    let fx = fx();
    fx.sorting();
    let before = fx.write("avant.txt");
    fx.dispatcher.enqueue_path(&before).unwrap();
    fx.pauser.pause(Some(15), Utc::now()).unwrap();
    fx.dispatcher
        .enqueue_path(&fx.write("pendant.txt"))
        .unwrap();
    assert!(fx.dispatcher.drain().await.is_empty());
    assert!(before.exists());

    // Resumed: what was queued before goes on, what came during the pause is asked about.
    fx.pauser.resume(false, Utc::now()).unwrap();
    fx.pauser.tick(Utc::now());
    assert_eq!(fx.dispatcher.drain().await.len(), 1);
    assert!(fx.moved("avant.txt") && !fx.moved("pendant.txt"));
    assert_eq!(fx.pauser.held(), 1);
    assert!(fx.told()[0].starts_with("1 fichier(s) arrivé(s) pendant la pause"));
    fx.dispatcher.enqueue_path(&fx.write("après.txt")).unwrap();
    fx.dispatcher.drain().await;
    assert!(fx.moved("après.txt") && !fx.moved("pendant.txt"));

    fx.pauser.decide(true).unwrap();
    fx.dispatcher.drain().await;
    assert!(fx.moved("pendant.txt"));
    assert_eq!(fx.pauser.held(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn ignored_files_are_left_alone_for_good() {
    let fx = fx();
    fx.sorting();
    fx.pauser.pause(None, Utc::now()).unwrap();
    let file = fx.write("a.txt");
    fx.dispatcher.enqueue_path(&file).unwrap();
    fx.pauser.resume(false, Utc::now()).unwrap();
    fx.pauser.tick(Utc::now());
    fx.pauser.decide(false).unwrap();
    // Even if the startup catch-up sees it again.
    assert_eq!(fx.dispatcher.enqueue_path(&file), None);
    assert!(fx.dispatcher.drain().await.is_empty());
    assert!(file.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_ends_by_itself_and_says_so() {
    let fx = fx();
    fx.sorting();
    let now = Utc::now();
    fx.pauser.pause(Some(15), now).unwrap();
    fx.pauser.tick(now + TimeDelta::minutes(14));
    assert!(fx.dispatcher.is_paused());
    // Longer after all.
    fx.pauser.pause(Some(30), now).unwrap();
    fx.pauser.tick(now + TimeDelta::minutes(16));
    assert!(fx.dispatcher.is_paused());
    fx.pauser.tick(now + TimeDelta::minutes(31));
    assert!(!fx.dispatcher.is_paused());
    assert_eq!(fx.told(), ["Les règles s'appliquent de nouveau."]);
    // Without an end, it lasts.
    fx.pauser.pause(None, now).unwrap();
    fx.pauser.tick(now + TimeDelta::days(400));
    assert!(fx.dispatcher.is_paused());
    // Someone resumes, with nothing to decide: nothing to say.
    fx.pauser.resume(false, Utc::now()).unwrap();
    fx.pauser.tick(Utc::now());
    assert_eq!(fx.told().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_sorted_by_hand_during_the_pause_ask_for_nothing() {
    let fx = fx();
    fx.sorting();
    fx.pauser.pause(Some(15), Utc::now()).unwrap();
    let file = fx.write("photo.jpg");
    fx.dispatcher.enqueue_path(&file).unwrap();
    fs::remove_file(&file).unwrap();
    fx.pauser.resume(false, Utc::now()).unwrap();
    fx.pauser.tick(Utc::now());
    assert_eq!(fx.told(), Vec::<String>::new());
    // The queue does not keep them either, once it is sure: a save may take its file away for an instant.
    assert_eq!(fx.store.lock().unwrap().held_jobs().unwrap().len(), 1);
    fx.pauser.tick(Utc::now() + TimeDelta::seconds(6));
    assert_eq!(fx.store.lock().unwrap().held_jobs().unwrap(), []);
    // Back later, it is a new file.
    fs::write(&file, "x").unwrap();
    fx.dispatcher.enqueue_path(&file).unwrap();
    assert!(matches!(
        fx.dispatcher.drain().await[..],
        [JobResult::Done(_)]
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_length_is_refused() {
    let fx = fx();
    for minutes in [0, 7 * 24 * 60 + 1, u32::MAX] {
        let refused = fx.pauser.pause(Some(minutes), Utc::now());
        assert_eq!(refused, Err(ERR_DURATION.to_string()));
    }
    assert!(!fx.dispatcher.is_paused());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_cancels_a_countdown_and_none_starts() {
    let fx = fx();
    let power = Action::Power {
        mode: PowerMode::Shutdown,
        countdown_secs: 60,
    };
    let daily = |folders| Trigger::AtTime {
        time: "10:00".into(),
        days: vec![],
        date: None,
        folders,
        recursive: false,
    };
    let system = fx.add(
        daily(vec![]),
        vec![
            Action::RunScript {
                script: "x".into(),
                timeout_secs: 5,
            },
            power.clone(),
        ],
    );
    let folder = fx.add(
        daily(vec![fx.dir.path().join("in")]),
        vec![fx.to_out(), power],
    );
    let rule = fx.dispatcher.rules().remove(0);
    let countdown = Duration::from_secs(60);
    assert!(fx
        .power
        .request(&rule, PowerMode::Shutdown, countdown, false));
    fx.pauser.pause(None, Utc::now()).unwrap();
    assert_eq!(fx.power.pending(), None);

    // Both times come during the pause.
    let ctx = SchedulerCtx::new(
        fx.store.clone(),
        fx.dispatcher.clone(),
        fx.power.clone(),
        fx.notifier.clone(),
        Arc::new(NoScript),
    );
    let at = |h, m| Local.with_ymd_and_hms(2026, 12, 24, h, m, 0).unwrap();
    for id in [system, folder] {
        let trigger = fx
            .store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .trigger;
        let state = state_value(&trigger, at(9, 59));
        let key = format!("schedule:{id}");
        fx.store
            .lock()
            .unwrap()
            .set_agent_value(&key, &state)
            .unwrap();
    }
    fx.write("a.txt");
    tick(&ctx, at(10, 0));
    fx.pauser.tick(Utc::now());
    assert_eq!(fx.pauser.held(), 1);
    fx.pauser.resume(false, Utc::now()).unwrap();
    fx.pauser.tick(Utc::now());
    fx.pauser.decide(true).unwrap();
    fx.dispatcher.drain().await;
    assert!(fx.moved("a.txt"));
    // The files are sorted, the PC stays on; and nothing is left to catch up.
    tick(&ctx, at(10, 1));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(fx.power.pending(), None);
    assert_eq!(fx.powered.load(Ordering::SeqCst), 0);
}

#[test]
fn label_tells_the_day_only_when_it_is_another() {
    let now = Local.with_ymd_and_hms(2026, 12, 24, 23, 50, 0).unwrap();
    let until = |t: Option<DateTime<Local>>| {
        let until = t.map(|t| t.to_rfc3339());
        pause_label(&PauseInfo { until }, now)
    };
    assert_eq!(until(None), "en pause");
    let end = Local.with_ymd_and_hms(2026, 12, 24, 23, 59, 0).unwrap();
    assert_eq!(until(Some(end)), "en pause jusqu'à 23:59");
    let end = Local.with_ymd_and_hms(2026, 12, 25, 0, 5, 0).unwrap();
    assert_eq!(until(Some(end)), "en pause jusqu'au 25/12 à 00:05");
}

/// The whole agent: the pause and the files it held outlive a restart, and so does the question.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (inp, out) = (dir.path().join("in"), dir.path().join("out"));
    fs::create_dir(&inp).unwrap();
    Store::open(&dir.path().join("winflow.db"))
        .unwrap()
        .save_rule(&Rule {
            id: None,
            name: "Tri".into(),
            enabled: true,
            trigger: Trigger::FileAppeared {
                folders: vec![inp.clone()],
                recursive: false,
                changes: false,
                replace: false,
            },
            flow: Flow::line(vec![Action::Move {
                destination: out.clone(),
            }]),
        })
        .unwrap();
    let start = || {
        let socket = format!("winflow-test-{}", uuid::Uuid::new_v4());
        let stop = CancellationToken::new();
        let agent = tokio::spawn(run_with_power(
            AgentConfig {
                data_dir: dir.path().to_path_buf(),
                socket_name: socket.clone(),
                stability: stability(),
                queue: QueueOpts {
                    poll: Duration::from_millis(50),
                    ..QueueOpts::default()
                },
            },
            None,
            Arc::new(RecordingNotifier::default()),
            Arc::new(|_| panic!("the real power call must never run in tests")),
            Arc::new(|| u64::MAX),
            stop.clone(),
        ));
        (socket, stop, agent)
    };
    async fn until(socket: &str, held: usize, paused: bool) {
        for _ in 0..200 {
            if let Ok(Response::Status(s)) = request_on(socket, &Request::Status).await {
                if s.held_files == held
                    && s.pause.is_some() == paused
                    && !s.watched_folders.is_empty()
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never {held} held, paused {paused}");
    }

    let (socket, stop, agent) = start();
    until(&socket, 0, false).await;
    let answer = request_on(&socket, &Request::Pause { minutes: None }).await;
    assert_eq!(answer.unwrap(), Response::Ok);
    fs::write(inp.join("1.txt"), "x").unwrap();
    until(&socket, 1, true).await;
    stop.cancel();
    agent.await.unwrap().unwrap();

    // While the agent is down, still paused: caught up, and held too.
    fs::write(inp.join("2.txt"), "x").unwrap();
    let (socket, stop, agent) = start();
    until(&socket, 2, true).await;
    request_on(&socket, &Request::Resume).await.unwrap();
    until(&socket, 2, false).await;
    fs::write(inp.join("3.txt"), "x").unwrap();
    for _ in 0..100 {
        if out.join("3.txt").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(out.join("3.txt").exists());
    assert!(inp.join("1.txt").exists() && inp.join("2.txt").exists());

    let answer = request_on(&socket, &Request::DecideHeld { process: true }).await;
    assert_eq!(answer.unwrap(), Response::Ok);
    for _ in 0..100 {
        if out.join("1.txt").exists() && out.join("2.txt").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(out.join("1.txt").exists() && out.join("2.txt").exists());
    until(&socket, 0, false).await;
    stop.cancel();
    agent.await.unwrap().unwrap();
}

/// Asleep, or between two passes: the pause was over before anyone looked at the clock.
#[tokio::test(flavor = "multi_thread")]
async fn a_time_that_came_during_a_pause_already_over_fires_nothing() {
    let fx = fx();
    let ctx = SchedulerCtx::new(
        fx.store.clone(),
        fx.dispatcher.clone(),
        fx.power.clone(),
        fx.notifier.clone(),
        Arc::new(NoScript),
    );
    let trigger = Trigger::AtTime {
        time: "22:00".into(),
        days: vec![],
        date: None,
        folders: vec![],
        recursive: false,
    };
    let power = Action::Power {
        mode: PowerMode::Shutdown,
        countdown_secs: 60,
    };
    let id = fx.add(trigger.clone(), vec![power]);
    let at = |h, m| Local.with_ymd_and_hms(2026, 12, 24, h, m, 0).unwrap();
    let set = |t| {
        let state = state_value(&trigger, t);
        let store = fx.store.lock().unwrap();
        store
            .set_agent_value(&format!("schedule:{id}"), &state)
            .unwrap();
    };
    fx.pauser.pause(Some(60), at(21, 5).to_utc()).unwrap();
    fx.pauser.tick(at(22, 6).to_utc());
    assert!(!fx.dispatcher.is_paused());
    set(at(21, 59));
    tick(&ctx, at(22, 6));
    assert_eq!(fx.power.pending(), None);
    // The pause ended at 22:05: a time after it is a time like any other.
    fx.pauser.pause(Some(5), at(21, 50).to_utc()).unwrap();
    fx.pauser.tick(at(22, 6).to_utc());
    set(at(21, 59));
    tick(&ctx, at(22, 6));
    assert!(fx.power.pending().is_some());
    fx.power.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_held_since_yesterday_never_powers_off() {
    let fx = fx();
    let ctx = SchedulerCtx::new(
        fx.store.clone(),
        fx.dispatcher.clone(),
        fx.power.clone(),
        fx.notifier.clone(),
        Arc::new(NoScript),
    );
    let trigger = Trigger::AtTime {
        time: "22:00".into(),
        days: vec![],
        date: None,
        folders: vec![fx.dir.path().join("in")],
        recursive: false,
    };
    let power = Action::Power {
        mode: PowerMode::Shutdown,
        countdown_secs: 600,
    };
    let id = fx.add(trigger.clone(), vec![fx.to_out(), power]);
    let at = |d, h, m| Local.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap();
    let state = state_value(&trigger, at(21, 21, 59));
    let key = format!("schedule:{id}");
    fx.store
        .lock()
        .unwrap()
        .set_agent_value(&key, &state)
        .unwrap();
    fx.write("a.txt");
    fx.pauser.pause(None, Utc::now()).unwrap();
    tick(&ctx, at(21, 22, 0));
    // Resumed long before the next evening, as this clock sees it.
    fx.pauser.tick(Utc::now());
    fx.pauser.resume(false, at(21, 22, 10).to_utc()).unwrap();
    // The next evening, nothing new: its own power off is not held back by the undecided file.
    tick(&ctx, at(22, 22, 0));
    assert!(fx.power.pending().is_some());
    fx.power.cancel();
    fx.pauser.decide(true).unwrap();
    fx.dispatcher.drain().await;
    assert!(fx.moved("a.txt"));
    assert_eq!(fx.power.pending(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn run_now_is_a_decision_for_held_files() {
    let fx = fx();
    let id = fx.sorting();
    fx.pauser.pause(None, Utc::now()).unwrap();
    let (asked, other) = (fx.write("a.txt"), fx.write("b.txt"));
    fx.dispatcher.enqueue_path(&asked).unwrap();
    fx.dispatcher.enqueue_path(&other).unwrap();
    let print = winflow_core::paths::fingerprint_path(&asked).unwrap();
    let store = fx.store.clone();
    let queued = store
        .lock()
        .unwrap()
        .enqueue_pinned_job(&asked, &print, id, Utc::now());
    assert!(matches!(queued.unwrap(), winflow_store::Enqueued::New(_)));
    fx.pauser.resume(false, Utc::now()).unwrap();
    fx.dispatcher.drain().await;
    assert!(fx.moved("a.txt") && !fx.moved("b.txt"));
}

/// On waking up the pause is often over before the scheduler looks at the time it missed.
#[tokio::test(flavor = "multi_thread")]
async fn files_held_after_the_pause_are_told_too() {
    let fx = fx();
    fx.sorting();
    let now = Utc::now();
    fx.pauser.pause(Some(15), now).unwrap();
    fx.pauser.tick(now + TimeDelta::minutes(16));
    let file = fx.write("a.txt");
    let held = winflow_store::Arrival {
        held: true,
        ..Default::default()
    };
    fx.store
        .lock()
        .unwrap()
        .enqueue_arrival(&file, "f", held, now)
        .unwrap();
    for later in [20, 30, 40] {
        fx.pauser
            .tick(now + TimeDelta::minutes(16) + TimeDelta::seconds(later));
    }
    assert_eq!(fx.told().len(), 2);
    assert!(fx.told()[1].starts_with("1 fichier(s) arrivé(s) pendant la pause"));
}
