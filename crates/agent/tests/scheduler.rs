use chrono::{DateTime, Local, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winflow_agent::dispatcher::Dispatcher;
use winflow_agent::power::{Executor, InputProbe, PowerRunner};
use winflow_agent::queue::QueueOpts;
use winflow_agent::scheduler::{forget_disabled, idle_tick, state_value, tick, SchedulerCtx};
use winflow_agent::StabilityOpts;
use winflow_core::schedule::{IdleTracker, Sample};
use winflow_core::script::ScriptRunner;
use winflow_core::testing::RecordingNotifier;
use winflow_core::{Action, MatchMode, PowerMode, Rule, Trigger};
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
        if script.contains("FAIL") {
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
            .save_rule(&Rule {
                id: None,
                name: "Planifiée".into(),
                enabled: true,
                trigger,
                match_mode: MatchMode::All,
                conditions: vec![],
                actions,
            })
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
        folder,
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
