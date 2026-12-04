use chrono::{DateTime, Local, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winflow_agent::dispatcher::Dispatcher;
use winflow_agent::power::{Executor, InputProbe, PowerRunner};
use winflow_agent::queue::QueueOpts;
use winflow_agent::scheduler::{idle_tick, tick, SchedulerCtx};
use winflow_agent::StabilityOpts;
use winflow_core::schedule::{IdleTracker, Sample};
use winflow_core::testing::RecordingNotifier;
use winflow_core::{Action, MatchMode, PowerMode, Rule, Trigger};
use winflow_store::Store;

fn at(d: u32, h: u32, m: u32, s: u32) -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 12, d, h, m, s).unwrap()
}

struct Fx {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    calls: Arc<AtomicUsize>,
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
        notifier,
        StabilityOpts::default(),
        QueueOpts::default(),
    );
    let dir = tempfile::tempdir().unwrap();
    Fx {
        dir,
        store: store.clone(),
        calls,
        ctx: SchedulerCtx::new(store, dispatcher, power),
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
        self.store
            .lock()
            .unwrap()
            .set_agent_value(&format!("schedule:{id}"), &last.to_rfc3339())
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
    let fx = fx(u64::MAX);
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
        DateTime::parse_from_rfc3339(&fx.last(id).unwrap()).unwrap(),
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
    // Not the same file twice, and nothing new for a tick that is not due.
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
