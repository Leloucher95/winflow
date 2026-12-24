#[path = "../../core/tests/common/mod.rs"]
mod common;

use chrono::{DateTime, Local, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winflow_agent::dispatcher::{Dispatcher, JobResult};
use winflow_agent::power::{Executor, InputProbe, PowerRunner, RULE_GONE};
use winflow_agent::queue::QueueOpts;
use winflow_agent::scheduler::{
    forget_disabled, idle_tick, needs_keep_awake, state_value, tick, SchedulerCtx,
};
use winflow_agent::StabilityOpts;
use winflow_core::schedule::{IdleTracker, Sample};
use winflow_core::script::ScriptRunner;
use winflow_core::testing::RecordingNotifier;
use winflow_core::{Action, Flow, MatchMode, PowerMode, Rule, RuleV1, Trigger};
use winflow_store::Store;

fn at(d: u32, h: u32, m: u32, s: u32) -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 12, d, h, m, s).unwrap()
}

/// Records the scripts it is given; a script containing `FAIL` fails.
#[derive(Default)]
struct FakeScript {
    ran: Mutex<Vec<(String, Option<std::path::PathBuf>)>>,
    /// `BLOCK` waits for a message on it; `PANIC` panics.
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl ScriptRunner for FakeScript {
    fn run(
        &self,
        script: &str,
        file: Option<&std::path::Path>,
        _rule_name: &str,
        _timeout: Duration,
    ) -> Result<(), String> {
        self.ran
            .lock()
            .unwrap()
            .push((script.into(), file.map(Into::into)));
        if script == "BLOCK" {
            let gate = self.gate.lock().unwrap().take().unwrap();
            gate.recv().ok();
        }
        if script == "PANIC" {
            panic!("boom");
        }
        // Like `Add-Content "$env:WINFLOW_FILE.log" 'vu'`: a new file next to the one being handled.
        if script == "WRITE" {
            let file = file.unwrap();
            std::fs::write(format!("{}.log", file.display()), "vu").unwrap();
        }
        if script.contains("FAIL") || file.is_some_and(|f| f.to_string_lossy().contains("FAIL")) {
            return Err("Le script a échoué (code 2) : boom".into());
        }
        Ok(())
    }
}

struct Fx {
    scripts: Arc<FakeScript>,
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    calls: Arc<AtomicUsize>,
    notifier: Arc<RecordingNotifier>,
    ctx: SchedulerCtx,
}

/// A fake executor (never the real power call), a 2 ms "second", and an input probe that reports `probe_secs`.
fn fx(probe_secs: u64) -> Fx {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let executor: Executor = Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let probe: InputProbe = Arc::new(move || probe_secs);
    let notifier = Arc::new(RecordingNotifier::default());
    let power = Arc::new(PowerRunner::with_tick(
        executor,
        notifier.clone(),
        store.clone(),
        probe,
        Duration::from_millis(2),
        CancellationToken::new(),
    ));
    let dispatcher = Dispatcher::new(
        store.clone(),
        None,
        notifier.clone(),
        StabilityOpts {
            poll: Duration::from_millis(20),
            ..StabilityOpts::default()
        },
        QueueOpts::default(),
    );
    let dir = tempfile::tempdir().unwrap();
    let scripts = Arc::new(FakeScript::default());
    dispatcher.set_power_runner(power.clone());
    dispatcher.set_script_runner(scripts.clone());
    Fx {
        scripts: scripts.clone(),
        dir,
        store: store.clone(),
        calls,
        notifier: notifier.clone(),
        ctx: SchedulerCtx::new(store, dispatcher, power, notifier, scripts),
    }
}

impl Fx {
    fn add(&self, trigger: Trigger, actions: Vec<Action>) -> i64 {
        let rule = self
            .store
            .lock()
            .unwrap()
            .save_rule(
                &RuleV1 {
                    id: None,
                    name: "Planifiée".into(),
                    enabled: true,
                    trigger,
                    match_mode: MatchMode::All,
                    conditions: vec![],
                    actions,
                }
                .into(),
            )
            .unwrap();
        let rules = self.store.lock().unwrap().list_rules().unwrap();
        self.ctx.dispatcher.set_rules(rules);
        rule.id.unwrap()
    }

    fn set_last(&self, id: i64, last: DateTime<Local>) {
        let trigger = self.ctx.dispatcher.rules()[0].trigger.clone();
        self.store
            .lock()
            .unwrap()
            .set_agent_value(&format!("schedule:{id}"), &state_value(&trigger, last))
            .unwrap();
    }

    fn last(&self, id: i64) -> Option<String> {
        self.store
            .lock()
            .unwrap()
            .agent_value(&format!("schedule:{id}"))
            .unwrap()
    }

    fn jobs(&self) -> usize {
        self.store.lock().unwrap().list_active_jobs().unwrap().len()
    }

    async fn wait_calls(&self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.calls.load(Ordering::SeqCst) < n && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Long enough for a wrongly repeated call to show up.
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(self.calls.load(Ordering::SeqCst), n);
    }
}

fn at_time(time: &str, date: Option<&str>, folder: Option<std::path::PathBuf>) -> Trigger {
    Trigger::AtTime {
        time: time.into(),
        days: vec![],
        date: date.map(Into::into),
        folders: folder.into_iter().collect(),
        recursive: false,
    }
}

fn power() -> Vec<Action> {
    vec![Action::Power {
        mode: PowerMode::Shutdown,
        countdown_secs: 30,
    }]
}

fn script(s: &str) -> Action {
    Action::RunScript {
        script: s.into(),
        timeout_secs: 5,
    }
}

impl Fx {
    async fn wait_runs(&self, n: usize) -> Vec<winflow_store::RunRow> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let runs = self.store.lock().unwrap().list_runs(10).unwrap();
            if runs.len() >= n || Instant::now() > deadline {
                return runs;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn system_rule_runs_scripts_then_power() {
    let fx = fx(u64::MAX);
    let mut actions = vec![script("one"), script("two")];
    actions.extend(power());
    let id = fx.add(at_time("22:00", None, None), actions);
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_calls(1).await;
    let ran = fx.scripts.ran.lock().unwrap().clone();
    assert_eq!(
        ran,
        vec![("one".to_string(), None), ("two".to_string(), None)]
    );
    // Scripts as their own run, then the power run.
    let runs = fx.wait_runs(2).await;
    assert_eq!(runs.len(), 2);
    let scripts = runs
        .iter()
        .find(|r| r.steps[0].action == "runScript")
        .unwrap();
    assert_eq!(scripts.status, "success");
    assert_eq!(scripts.steps.len(), 2);
    assert_eq!(scripts.source_path, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn system_rule_script_failure_blocks_power() {
    let fx = fx(u64::MAX);
    let mut actions = vec![script("FAIL"), script("never")];
    actions.extend(power());
    let id = fx.add(at_time("22:00", Some("2026-12-04"), None), actions);
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    let runs = fx.wait_runs(1).await;
    fx.wait_calls(0).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "failed");
    assert_eq!(
        runs[0].error.as_deref(),
        Some("Le script a échoué (code 2) : boom")
    );
    assert_eq!(fx.scripts.ran.lock().unwrap().len(), 1);
    assert!(fx.ctx.power.pending().is_none());
    // The one-off rule is over all the same.
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx
        .store
        .lock()
        .unwrap()
        .get_rule(id)
        .unwrap()
        .unwrap()
        .enabled
        && Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        !fx.store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .enabled
    );
}

impl Fx {
    /// Makes the next `BLOCK` script wait; returns the key that releases it.
    fn gate(&self) -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        *self.scripts.gate.lock().unwrap() = Some(rx);
        tx
    }

    async fn wait_ran(&self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.scripts.ran.lock().unwrap().len() < n && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn wait_disabled(&self, id: i64) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self
            .store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .enabled
            && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            !self
                .store
                .lock()
                .unwrap()
                .get_rule(id)
                .unwrap()
                .unwrap()
                .enabled
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_removed_while_scripts_run_stops_everything() {
    let fx = fx(u64::MAX);
    let tx = fx.gate();
    let mut actions = vec![script("BLOCK"), script("second")];
    actions.extend(power());
    let id = fx.add(at_time("22:00", Some("2026-12-04"), None), actions);
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_ran(1).await;
    fx.ctx.dispatcher.set_rules(vec![]);
    tx.send(()).unwrap();
    // on_done ran (the one-off rule is disabled), without a countdown nor the second script.
    fx.wait_disabled(id).await;
    fx.wait_calls(0).await;
    assert!(fx.ctx.power.pending().is_none());
    assert_eq!(fx.scripts.ran.lock().unwrap().len(), 1);
    let runs = fx.wait_runs(1).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].steps.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn panicking_script_is_a_failed_run_and_calls_on_done() {
    let fx = fx(u64::MAX);
    let mut actions = vec![script("PANIC")];
    actions.extend(power());
    let id = fx.add(at_time("22:00", Some("2026-12-04"), None), actions);
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_disabled(id).await;
    let runs = fx.wait_runs(1).await;
    assert_eq!(runs[0].status, "failed");
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn system_rule_with_scripts_and_no_power_records_and_finishes() {
    let fx = fx(u64::MAX);
    let id = fx.add(
        at_time("22:00", Some("2026-12-04"), None),
        vec![script("a")],
    );
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_disabled(id).await;
    let runs = fx.wait_runs(1).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "success");
    assert!(fx.ctx.power.pending().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn second_firing_while_scripts_run_is_skipped() {
    let fx = fx(u64::MAX);
    let tx = fx.gate();
    let mut actions = vec![script("BLOCK")];
    actions.extend(power());
    let id = fx.add(at_time("22:00", None, None), actions);
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_ran(1).await;
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 20));
    tx.send(()).unwrap();
    fx.wait_calls(1).await;
    assert_eq!(fx.scripts.ran.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_rule_skips_power_when_the_user_came_back_during_scripts() {
    // The probe reports input just now: it is after the scripts started.
    let fx = fx(0);
    let mut actions = vec![script("a")];
    actions.extend(power());
    fx.add(
        Trigger::Idle {
            minutes: 5,
            max_network_kib_per_s: None,
            max_cpu_percent: None,
        },
        actions,
    );
    let mut trackers: HashMap<i64, IdleTracker> = HashMap::new();
    let t0 = Utc::now();
    let sample = |secs: i64| Sample {
        at: t0 + chrono::TimeDelta::seconds(secs),
        input_idle_secs: 1000,
        net_bytes: 0,
        cpu_busy: 0,
        cpu_total: 0,
    };
    idle_tick(&mut trackers, &sample(0), &fx.ctx);
    idle_tick(&mut trackers, &sample(301), &fx.ctx);
    let runs = fx.wait_runs(1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(fx.ctx.power.pending().is_none());
    let runs2 = fx.store.lock().unwrap().list_runs(10).unwrap();
    assert_eq!((runs.len(), runs2.len()), (1, 1));
    assert_eq!(runs2[0].steps[0].action, "runScript");
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn first_sight_does_not_fire() {
    let fx = fx(u64::MAX);
    let id = fx.add(at_time("22:00", None, None), power());
    tick(&fx.ctx, at(4, 22, 5, 0));
    assert!(fx.last(id).is_some());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_system_rule_fires_once() {
    // Input just now: an AtTime action must still run (it is not cancelled by input).
    let fx = fx(0);
    let id = fx.add(at_time("22:00", None, None), power());
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    assert!(fx.ctx.power.pending().is_some());
    tick(&fx.ctx, at(4, 22, 0, 40));
    fx.wait_calls(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missed_system_time_is_skipped() {
    let fx = fx(u64::MAX);
    let id = fx.add(at_time("22:00", None, None), power());
    fx.set_last(id, at(3, 21, 0, 0));
    let now = at(4, 8, 0, 0);
    tick(&fx.ctx, now);
    assert!(fx.ctx.power.pending().is_none());
    assert_eq!(
        DateTime::parse_from_rfc3339(fx.last(id).unwrap().split('|').next().unwrap()).unwrap(),
        now
    );
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missed_folder_time_runs_once() {
    let fx = fx(u64::MAX);
    std::fs::write(fx.dir.path().join("a.txt"), "a").unwrap();
    let id = fx.add(
        at_time("22:00", None, Some(fx.dir.path().to_path_buf())),
        vec![Action::Notify {
            title: "t".into(),
            body: "b".into(),
        }],
    );
    fx.set_last(id, at(3, 21, 0, 0));
    tick(&fx.ctx, at(4, 8, 0, 0));
    assert_eq!(fx.jobs(), 1);
    tick(&fx.ctx, at(4, 8, 0, 10));
    assert_eq!(fx.jobs(), 1);
    assert!(
        fx.store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .enabled
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_folder_rule_enqueues_pinned_jobs() {
    let fx = fx(u64::MAX);
    for n in ["a.txt", "b.txt"] {
        std::fs::write(fx.dir.path().join(n), n).unwrap();
    }
    let id = fx.add(
        at_time("22:00", None, Some(fx.dir.path().to_path_buf())),
        vec![Action::Notify {
            title: "t".into(),
            body: "b".into(),
        }],
    );
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    let jobs = fx.store.lock().unwrap().list_active_jobs().unwrap();
    assert_eq!(jobs.len(), 2);
    for j in jobs {
        let job = fx.store.lock().unwrap().get_job(j.id).unwrap().unwrap();
        assert_eq!(job.pinned_rule_id, Some(id));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_off_rule_disables_itself() {
    let fx = fx(u64::MAX);
    let id = fx.add(at_time("22:00", Some("2026-12-04"), None), power());
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    // Still enabled while the countdown runs: a reload must not cancel it.
    assert!(
        fx.store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .enabled
    );
    fx.wait_calls(1).await;
    assert!(
        !fx.store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .enabled
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_rule_requests_power_with_cancel_on_input() {
    // The probe reports input just now: an idle action is cancelled at its first second.
    let fx = fx(0);
    fx.add(
        Trigger::Idle {
            minutes: 5,
            max_network_kib_per_s: None,
            max_cpu_percent: None,
        },
        power(),
    );
    let mut trackers: HashMap<i64, IdleTracker> = HashMap::new();
    let t0 = Utc::now();
    let sample = |secs: i64| Sample {
        at: t0 + chrono::TimeDelta::seconds(secs),
        input_idle_secs: 1000,
        net_bytes: 0,
        cpu_busy: 0,
        cpu_total: 0,
    };
    idle_tick(&mut trackers, &sample(0), &fx.ctx);
    assert!(fx.ctx.power.pending().is_none());
    idle_tick(&mut trackers, &sample(301), &fx.ctx);
    assert!(fx.ctx.power.pending().is_some());
    fx.wait_calls(0).await;
    assert!(fx.ctx.power.pending().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn edited_rule_is_first_sight() {
    let fx = fx(u64::MAX);
    let id = fx.add(at_time("09:00", None, None), power());
    fx.set_last(id, at(4, 7, 0, 0));
    // Saved at 08:05 with the time moved to 08:00: no catch-up of 08:00.
    let rule = fx.store.lock().unwrap().get_rule(id).unwrap().unwrap();
    let edited = Rule {
        trigger: at_time("08:00", None, None),
        ..rule
    };
    fx.store.lock().unwrap().save_rule(&edited).unwrap();
    let rules = fx.store.lock().unwrap().list_rules().unwrap();
    fx.ctx.dispatcher.set_rules(rules);
    tick(&fx.ctx, at(4, 8, 5, 0));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
    // Tomorrow it runs.
    tick(&fx.ctx, at(5, 8, 0, 10));
    assert!(fx.ctx.power.pending().is_some());
    fx.wait_calls(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn re_enabled_rule_is_first_sight() {
    let fx = fx(u64::MAX);
    let id = fx.add(at_time("08:00", None, None), power());
    fx.set_last(id, at(3, 7, 0, 0));
    fx.store.lock().unwrap().set_enabled(id, false).unwrap();
    let rules = fx.store.lock().unwrap().list_rules().unwrap();
    forget_disabled(&fx.store.lock().unwrap(), &rules);
    fx.store.lock().unwrap().set_enabled(id, true).unwrap();
    let rules = fx.store.lock().unwrap().list_rules().unwrap();
    fx.ctx.dispatcher.set_rules(rules);
    tick(&fx.ctx, at(4, 8, 5, 0));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn too_many_files_notifies() {
    let fx = fx(u64::MAX);
    for i in 0..=1000 {
        std::fs::File::create(fx.dir.path().join(format!("f{i}.txt"))).unwrap();
    }
    let id = fx.add(
        at_time("22:00", None, Some(fx.dir.path().to_path_buf())),
        vec![Action::Notify {
            title: "t".into(),
            body: "b".into(),
        }],
    );
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    assert_eq!(fx.jobs(), 0);
    assert_eq!(
        fx.notifier.calls(),
        vec![(
            "Winflow — Planifiée".to_string(),
            "Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier."
                .to_string()
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_off_folder_rule_survives_a_reload_until_its_jobs_finish() {
    let fx = fx(u64::MAX);
    std::fs::write(fx.dir.path().join("a.txt"), "a").unwrap();
    let id = fx.add(
        at_time(
            "22:00",
            Some("2026-12-04"),
            Some(fx.dir.path().to_path_buf()),
        ),
        vec![Action::Notify {
            title: "t".into(),
            body: "b".into(),
        }],
    );
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    assert_eq!(fx.jobs(), 1);
    let enabled = |fx: &Fx| {
        fx.store
            .lock()
            .unwrap()
            .get_rule(id)
            .unwrap()
            .unwrap()
            .enabled
    };
    // Not disabled while its job waits, and a reload keeps the rule for the dispatcher.
    tick(&fx.ctx, at(4, 22, 1, 0));
    assert!(enabled(&fx));
    let rules = fx.store.lock().unwrap().list_rules().unwrap();
    fx.ctx.dispatcher.set_rules(rules);
    let stop = CancellationToken::new();
    let queue = fx.ctx.dispatcher.spawn_scheduler(stop.clone());
    let deadline = Instant::now() + Duration::from_secs(10);
    while fx.jobs() > 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.cancel();
    queue.await.unwrap();
    assert_eq!(fx.jobs(), 0);
    // The job ran (it was selected, not ignored).
    assert_eq!(fx.store.lock().unwrap().list_runs(10).unwrap().len(), 1);
    tick(&fx.ctx, at(4, 22, 2, 0));
    assert!(!enabled(&fx));
}

// --- Final review: power safety -------------------------------------------------------------------------------

fn notify() -> Action {
    Action::Notify {
        title: "t".into(),
        body: "b".into(),
    }
}

fn then_power(mut actions: Vec<Action>) -> Vec<Action> {
    actions.extend(power());
    actions
}

fn file_rule(fx: &Fx) -> Trigger {
    Trigger::FileAppeared {
        folders: vec![fx.dir.path().to_path_buf()],
        recursive: false,
        changes: false,
        replace: false,
    }
}

/// trigger → « Vidéos » (mkv): notify, then power off ; « Images » (jpg): `other` ; « Sinon »: nothing.
/// With `join`, the images power off too.
fn videos_then_power(other: Action, join: bool) -> Flow {
    use common::{act, branch, case, edge, ext};
    let mut flow = Flow {
        trigger_position: None,
        nodes: vec![
            branch(
                "b",
                vec![
                    case("c1", "Vidéos", vec![ext("mkv")]),
                    case("c2", "Images", vec![ext("jpg")]),
                ],
            ),
            act("video", notify()),
            act("image", other),
            act("off", power().remove(0)),
        ],
        edges: vec![
            edge("trigger", "out", "b"),
            edge("b", "c1", "video"),
            edge("b", "c2", "image"),
            edge("video", "out", "off"),
        ],
    };
    if join {
        flow.edges.push(edge("image", "out", "off"));
    }
    flow
}

impl Fx {
    /// A scheduled folder rule with this flow, fired on time over `files`. Returns the batch's jobs.
    fn fire_batch(&self, flow: Flow, files: &[&str]) -> Vec<i64> {
        for f in files {
            self.file(f);
        }
        let folder = Some(self.dir.path().to_path_buf());
        let id = self.add(at_time("22:00", None, folder), vec![notify()]);
        let mut rule = self.store.lock().unwrap().get_rule(id).unwrap().unwrap();
        rule.flow = flow;
        self.store.lock().unwrap().save_rule(&rule).unwrap();
        let rules = self.store.lock().unwrap().list_rules().unwrap();
        self.ctx.dispatcher.set_rules(rules);
        self.set_last(id, at(4, 21, 59, 0));
        tick(&self.ctx, at(4, 22, 0, 5));
        self.job_ids()
    }

    /// Active job ids, ordered by source file name.
    fn job_ids(&self) -> Vec<i64> {
        let mut jobs = self.store.lock().unwrap().list_active_jobs().unwrap();
        jobs.sort_by(|a, b| a.source_path.cmp(&b.source_path));
        jobs.into_iter().map(|j| j.id).collect()
    }

    /// Claims job `id` at `at` and runs it to its outcome.
    async fn run_one_at(&self, id: i64, at: DateTime<Utc>) -> JobResult {
        let owner = self.ctx.dispatcher.owner().to_string();
        let job = self
            .store
            .lock()
            .unwrap()
            .claim_job(id, &owner, at)
            .unwrap()
            .unwrap();
        self.ctx.dispatcher.run_job(job).await
    }

    async fn run_one(&self, id: i64) -> JobResult {
        self.run_one_at(id, Utc::now()).await
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, name).unwrap();
        path
    }

    fn replace_rule(&self, id: i64, actions: Vec<Action>) {
        let mut rule = self.store.lock().unwrap().get_rule(id).unwrap().unwrap();
        rule.flow = Flow::line(actions);
        self.store.lock().unwrap().save_rule(&rule).unwrap();
        let rules = self.store.lock().unwrap().list_rules().unwrap();
        self.ctx.dispatcher.set_rules(rules);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn missed_folder_time_runs_its_files_but_never_powers_off() {
    let fx = fx(u64::MAX);
    fx.file("a.txt");
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(at_time("22:00", None, folder), then_power(vec![notify()]));
    fx.set_last(id, at(3, 21, 0, 0));
    tick(&fx.ctx, at(4, 8, 0, 0));
    assert_eq!(fx.jobs(), 1);
    let results = fx.ctx.dispatcher.drain().await;
    assert!(matches!(results[0], JobResult::Done(_)), "{results:?}");
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missed_empty_folder_requests_nothing() {
    let fx = fx(u64::MAX);
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(at_time("22:00", None, folder), then_power(vec![notify()]));
    fx.set_last(id, at(3, 21, 0, 0));
    tick(&fx.ctx, at(4, 8, 0, 0));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_batch_powers_off_after_its_last_file_only() {
    let fx = fx(u64::MAX);
    fx.file("a.txt");
    fx.file("b.txt");
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(at_time("22:00", None, folder), then_power(vec![notify()]));
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    let ids = fx.job_ids();
    assert_eq!(ids.len(), 2);
    assert!(matches!(fx.run_one(ids[0]).await, JobResult::Done(_)));
    assert!(
        fx.ctx.power.pending().is_none(),
        "power requested before the batch is over"
    );
    assert!(matches!(fx.run_one(ids[1]).await, JobResult::Done(_)));
    assert!(fx.ctx.power.pending().is_some());
    fx.wait_calls(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_batch_whose_last_file_is_ignored_still_powers_off() {
    let fx = fx(u64::MAX);
    fx.file("a.txt");
    let b = fx.file("b.txt");
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(at_time("22:00", None, folder), then_power(vec![notify()]));
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    let ids = fx.job_ids();
    assert!(matches!(fx.run_one(ids[0]).await, JobResult::Done(_)));
    std::fs::remove_file(b).unwrap();
    assert_eq!(fx.run_one(ids[1]).await, JobResult::Ignored);
    assert!(fx.ctx.power.pending().is_some());
    fx.wait_calls(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_file_keeps_the_batch_from_powering_off() {
    let fx = fx(u64::MAX);
    fx.file("a-FAIL.txt");
    fx.file("b.txt");
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(
        at_time("22:00", None, folder),
        then_power(vec![script("x")]),
    );
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    let ids = fx.job_ids();
    assert!(matches!(fx.run_one(ids[0]).await, JobResult::Failed(_)));
    assert!(matches!(fx.run_one(ids[1]).await, JobResult::Done(_)));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_time_empty_folder_still_powers_off() {
    let fx = fx(u64::MAX);
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(at_time("22:00", None, folder), then_power(vec![notify()]));
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    assert!(fx.ctx.power.pending().is_some());
    fx.wait_calls(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_off_folder_rule_is_not_disabled_during_its_countdown() {
    let fx = fx(u64::MAX);
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(
        at_time("22:00", Some("2026-12-04"), folder),
        vec![
            notify(),
            Action::Power {
                mode: PowerMode::Shutdown,
                countdown_secs: 30, // 600 ticks are too slow at the CI runner's ~15 ms timer resolution
            },
        ],
    );
    fx.set_last(id, at(4, 21, 59, 0));
    tick(&fx.ctx, at(4, 22, 0, 5));
    assert!(fx.ctx.power.pending().is_some());
    // Disabling it now would cancel its own countdown.
    tick(&fx.ctx, at(4, 22, 0, 30));
    assert!(fx.ctx.power.pending().is_some());
    fx.wait_calls(1).await;
    tick(&fx.ctx, at(4, 22, 1, 0));
    fx.wait_disabled(id).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn file_job_begun_before_the_agent_started_never_powers_off() {
    let fx = fx(u64::MAX);
    fx.add(file_rule(&fx), then_power(vec![notify()]));
    let file = fx.file("a.txt");
    let earlier = Utc::now() - chrono::TimeDelta::hours(1);
    let meta = std::fs::metadata(&file).unwrap();
    let enqueued = fx
        .store
        .lock()
        .unwrap()
        .enqueue_job(&file, &winflow_core::paths::fingerprint(&meta), earlier)
        .unwrap();
    let winflow_store::Enqueued::New(job) = enqueued else {
        panic!("{enqueued:?}")
    };
    // Claimed by the previous agent, then resumed by this one.
    let owner = fx.ctx.dispatcher.owner().to_string();
    fx.store
        .lock()
        .unwrap()
        .claim_job(job, &owner, earlier)
        .unwrap();
    fx.store.lock().unwrap().requeue_orphans(earlier).unwrap();
    assert!(matches!(fx.run_one(job).await, JobResult::Done(_)));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_enqueued_before_the_agent_started_never_powers_off() {
    let fx = fx(u64::MAX);
    let folder = Some(fx.dir.path().to_path_buf());
    let id = fx.add(at_time("22:00", None, folder), then_power(vec![notify()]));
    let file = fx.file("a.txt");
    let earlier = Utc::now() - chrono::TimeDelta::hours(1);
    let meta = std::fs::metadata(&file).unwrap();
    let enqueued = fx
        .store
        .lock()
        .unwrap()
        .enqueue_pinned_job(&file, &winflow_core::paths::fingerprint(&meta), id, earlier)
        .unwrap();
    let winflow_store::Enqueued::New(job) = enqueued else {
        panic!("{enqueued:?}")
    };
    // Never claimed before the restart: its first claim is this agent's.
    assert!(matches!(fx.run_one(job).await, JobResult::Done(_)));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn file_rule_edited_during_its_job_loses_power() {
    let fx = fx(u64::MAX);
    let id = fx.add(file_rule(&fx), then_power(vec![notify()]));
    let file = fx.file("a.txt");
    let meta = std::fs::metadata(&file).unwrap();
    let enqueued = fx
        .store
        .lock()
        .unwrap()
        .enqueue_job(&file, &winflow_core::paths::fingerprint(&meta), Utc::now())
        .unwrap();
    let winflow_store::Enqueued::New(job) = enqueued else {
        panic!("{enqueued:?}")
    };
    // The job froze the rule with its power action...
    let owner = fx.ctx.dispatcher.owner().to_string();
    let claimed = fx
        .store
        .lock()
        .unwrap()
        .claim_job(job, &owner, Utc::now())
        .unwrap()
        .unwrap();
    let frozen = fx.ctx.dispatcher.rules()[0].clone();
    fx.store
        .lock()
        .unwrap()
        .freeze_rule(job, &owner, &frozen, Utc::now())
        .unwrap();
    // ...then the user removed it before the job ended.
    fx.replace_rule(id, vec![notify()]);
    let claimed = winflow_store::Job {
        rule_snapshot: Some(frozen),
        ..claimed
    };
    assert!(matches!(
        fx.ctx.dispatcher.run_job(claimed).await,
        JobResult::Done(_)
    ));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn power_removed_during_scripts_is_not_requested() {
    let fx = fx(u64::MAX);
    let tx = fx.gate();
    let id = fx.add(
        at_time("22:00", None, None),
        then_power(vec![script("BLOCK")]),
    );
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_ran(1).await;
    fx.replace_rule(id, vec![script("BLOCK")]);
    tx.send(()).unwrap();
    fx.wait_runs(1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn power_mode_changed_during_scripts_uses_the_current_one() {
    let fx = fx(u64::MAX);
    let tx = fx.gate();
    let id = fx.add(
        at_time("22:00", None, None),
        then_power(vec![script("BLOCK")]),
    );
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_ran(1).await;
    fx.replace_rule(
        id,
        vec![
            script("BLOCK"),
            Action::Power {
                mode: PowerMode::Sleep,
                countdown_secs: 600,
            },
        ],
    );
    tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fx.ctx.power.pending().is_none() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(fx.ctx.power.pending().unwrap().mode, PowerMode::Sleep);
    fx.ctx.power.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn countdown_ends_when_its_rule_is_removed() {
    let fx = fx(u64::MAX);
    let id = fx.add(
        at_time("22:00", None, None),
        vec![Action::Power {
            mode: PowerMode::Shutdown,
            countdown_secs: 600,
        }],
    );
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    assert!(fx.ctx.power.pending().is_some());
    fx.ctx.dispatcher.set_rules(vec![]);
    let runs = fx.wait_runs(1).await;
    assert_eq!(runs[0].error.as_deref(), Some(RULE_GONE));
    assert!(fx.ctx.power.pending().is_none());
    fx.wait_calls(0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_rule_keeps_the_others() {
    let fx = fx(u64::MAX);
    let a = fx.add(at_time("22:00", None, None), power());
    let b = fx.add(at_time("23:00", None, None), power());
    fx.ctx.dispatcher.remove_rule(a);
    let ids: Vec<_> = fx.ctx.dispatcher.rules().iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![Some(b)]);
}

#[test]
fn keep_awake_only_while_an_idle_tracker_is_armed() {
    let idle: Rule = RuleV1 {
        id: Some(1),
        name: "Inactif".into(),
        enabled: true,
        trigger: Trigger::Idle {
            minutes: 5,
            max_network_kib_per_s: None,
            max_cpu_percent: None,
        },
        match_mode: MatchMode::All,
        conditions: vec![],
        actions: power(),
    }
    .into();
    let mut trackers: HashMap<i64, IdleTracker> = HashMap::new();
    // No tracker yet: it starts armed.
    assert!(needs_keep_awake(&trackers, std::slice::from_ref(&idle)));
    assert!(!needs_keep_awake(&trackers, &[]));
    let t0 = Utc::now();
    let quiet = |secs: i64, input_idle_secs: u64| Sample {
        at: t0 + chrono::TimeDelta::seconds(secs),
        input_idle_secs,
        net_bytes: 0,
        cpu_busy: 0,
        cpu_total: 0,
    };
    let tracker = trackers.entry(1).or_insert(IdleTracker::new(5, None, None));
    tracker.observe(&quiet(0, 1000));
    assert!(tracker.observe(&quiet(301, 1000)));
    // Fired: waiting for the user to come back, Windows may sleep.
    assert!(!needs_keep_awake(&trackers, std::slice::from_ref(&idle)));
    trackers.get_mut(&1).unwrap().observe(&quiet(316, 0));
    assert!(needs_keep_awake(&trackers, std::slice::from_ref(&idle)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_written_by_the_rules_script_does_not_retrigger_it() {
    let fx = fx(u64::MAX);
    fx.add(file_rule(&fx), vec![script("WRITE")]);
    let file = fx.file("a.txt");
    let first = fx.ctx.dispatcher.enqueue_path(&file).unwrap();
    assert!(matches!(fx.run_one(first).await, JobResult::Done(_)));
    let log = fx.dir.path().join("a.txt.log");
    assert!(log.exists());
    // The watcher reports the script's output: it must not start the rule again (a.txt.log.log, …).
    let second = fx.ctx.dispatcher.enqueue_path(&log).unwrap();
    let second = fx.run_one(second).await;
    assert!(matches!(second, JobResult::Ignored), "{second:?}");
    assert_eq!(fx.scripts.ran.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_power_follows_the_branches() {
    for (files, fires) in [
        (vec!["a.jpg", "b.mkv"], true),  // one file reached it
        (vec!["a.jpg", "b.jpg"], false), // all handled, elsewhere
        (vec!["a.txt"], true),           // no file taken: nothing to tidy tonight
        (vec!["a.jpg", "b.txt"], false), // the only file taken went elsewhere
    ] {
        let fx = fx(u64::MAX);
        for id in fx.fire_batch(videos_then_power(notify(), false), &files) {
            fx.run_one(id).await;
        }
        assert_eq!(fx.ctx.power.pending().is_some(), fires, "{files:?}");
        fx.wait_calls(usize::from(fires)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn merged_power_fires_once_per_batch() {
    let fx = fx(u64::MAX);
    let ids = fx.fire_batch(
        videos_then_power(notify(), true),
        &["a.jpg", "b.mkv", "c.jpg"],
    );
    for id in &ids[..2] {
        fx.run_one(*id).await;
        assert!(fx.ctx.power.pending().is_none(), "before the batch is over");
    }
    fx.run_one(ids[2]).await;
    fx.wait_calls(1).await;
    let runs = fx.store.lock().unwrap().list_runs(100).unwrap();
    let systems = runs.iter().filter(|r| r.source_path.is_empty()).count();
    assert_eq!(systems, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn system_rule_runs_scripts_in_link_order() {
    let fx = fx(u64::MAX);
    let mut actions = vec![script("one"), script("two")];
    actions.extend(power());
    let id = fx.add(at_time("22:00", None, None), actions);
    let mut rule = fx.store.lock().unwrap().get_rule(id).unwrap().unwrap();
    rule.flow.nodes.reverse();
    fx.store.lock().unwrap().save_rule(&rule).unwrap();
    fx.ctx.dispatcher.set_rules(vec![rule]);
    fx.set_last(id, at(4, 21, 59, 30));
    tick(&fx.ctx, at(4, 22, 0, 10));
    fx.wait_calls(1).await;
    let ran = fx.scripts.ran.lock().unwrap().clone();
    assert_eq!(ran, [("one".to_string(), None), ("two".to_string(), None)]);
    let runs = fx.wait_runs(2).await;
    let scripts = runs
        .iter()
        .find(|r| r.steps[0].action == "runScript")
        .unwrap();
    assert_eq!(scripts.steps[1].node_id.as_deref(), Some("n2"));
}

/// What 0.4 stored has the trigger in its old shape: an update must not make it look like an edited rule.
#[tokio::test(flavor = "multi_thread")]
async fn a_state_written_by_v04_is_still_understood() {
    let fx = fx(0);
    let id = fx.add(at_time("22:00", None, None), power());
    let old = format!(
        r#"{}|{{"type":"atTime","time":"22:00","days":[],"date":null,"folder":null,"recursive":false}}"#,
        at(4, 21, 59, 0).to_rfc3339()
    );
    let key = format!("schedule:{id}");
    fx.store
        .lock()
        .unwrap()
        .set_agent_value(&key, &old)
        .unwrap();
    tick(&fx.ctx, at(4, 22, 0, 30));
    fx.wait_calls(1).await;
}
