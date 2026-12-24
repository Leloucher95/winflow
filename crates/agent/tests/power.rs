use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use winflow_agent::power::TRAY_LINK;
use winflow_agent::power::{
    probe_from, Executor, InputProbe, PowerRunner, CANCELLED, RULE_GONE, STOPPED,
};
use winflow_core::testing::RecordingNotifier;
use winflow_core::{Action, MatchMode, PowerMode, Rule, RuleV1, Trigger};
use winflow_store::{RunRow, Store};

/// `TRAY_LINK` is process-wide: tests that read or set it run one at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fx {
    runner: PowerRunner,
    calls: Arc<AtomicUsize>,
    store: Arc<Mutex<Store>>,
    notifier: Arc<RecordingNotifier>,
    stop: CancellationToken,
}

/// A fake executor (never the real power call) and a 5 ms "second".
fn fx(idle_secs: u64, fail: bool) -> Fx {
    let stop = CancellationToken::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let executor: Executor = Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        if fail {
            Err(std::io::Error::other("refusé par Windows"))
        } else {
            Ok(())
        }
    });
    let probe: InputProbe = Arc::new(move || idle_secs);
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let notifier = Arc::new(RecordingNotifier::default());
    let runner = PowerRunner::with_tick(
        executor,
        notifier.clone(),
        store.clone(),
        probe,
        Duration::from_millis(5),
        stop.clone(),
    );
    Fx {
        runner,
        calls,
        store,
        notifier,
        stop,
    }
}

impl Fx {
    /// Saved: runs reference their rule.
    fn rule(&self) -> Rule {
        self.store
            .lock()
            .unwrap()
            .save_rule(&unsaved_rule())
            .unwrap()
    }
}

fn unsaved_rule() -> Rule {
    RuleV1 {
        id: None,
        name: "Nuit".into(),
        enabled: true,
        trigger: Trigger::AtTime {
            time: "23:00".into(),
            days: vec![],
            date: None,
            folders: vec![],
            recursive: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![],
        actions: vec![Action::Power {
            mode: PowerMode::Shutdown,
            countdown_secs: 30,
        }],
    }
    .into()
}

async fn runs(fx: &Fx, n: usize) -> Vec<RunRow> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = fx.store.lock().unwrap().list_runs(10).unwrap();
        if rows.len() >= n || Instant::now() > deadline {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn power_runs_after_countdown() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, false);
    assert!(fx.runner.request(
        &fx.rule(),
        PowerMode::Shutdown,
        Duration::from_secs(3),
        false
    ));
    assert!(fx.runner.pending().is_some());
    let rows = runs(&fx, 1).await;
    assert_eq!(fx.calls.load(Ordering::SeqCst), 1);
    assert_eq!(rows[0].status, "success");
    assert_eq!(rows[0].source_path, "");
    assert_eq!(rows[0].steps.len(), 1);
    assert_eq!(rows[0].steps[0].action, "power");
    assert!(fx.runner.pending().is_none());
    assert_eq!(
        fx.notifier.calls(),
        vec![(
            "Winflow — Éteindre le PC dans 3 s".to_string(),
            "Ouvrez Winflow ou l'icône de notification pour annuler.".to_string()
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn executor_error_is_recorded() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, true);
    fx.runner
        .request(&fx.rule(), PowerMode::Sleep, Duration::from_secs(1), false);
    let rows = runs(&fx, 1).await;
    assert_eq!(rows[0].status, "failed");
    assert_eq!(rows[0].error.as_deref(), Some("refusé par Windows"));
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_power_is_cancelled_by_input() {
    let _serial = SERIAL.lock().await;
    let fx = fx(0, false);
    fx.runner
        .request(&fx.rule(), PowerMode::Sleep, Duration::from_secs(3), true);
    let rows = runs(&fx, 1).await;
    assert_eq!(fx.calls.load(Ordering::SeqCst), 0);
    assert_eq!(rows[0].status, "failed");
    assert_eq!(rows[0].error.as_deref(), Some(CANCELLED));
    assert!(fx.runner.pending().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_cancel_records_a_failed_run() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, false);
    // A long countdown: only the cancel can end it.
    fx.runner.request(
        &fx.rule(),
        PowerMode::Restart,
        Duration::from_secs(10_000),
        false,
    );
    assert!(fx.runner.cancel());
    assert!(!fx.runner.cancel());
    let rows = runs(&fx, 1).await;
    assert_eq!(fx.calls.load(Ordering::SeqCst), 0);
    assert_eq!(rows[0].error.as_deref(), Some(CANCELLED));
    assert_eq!(rows[0].status, "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn second_request_ignored_while_pending() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, false);
    assert!(fx.runner.request(
        &fx.rule(),
        PowerMode::Shutdown,
        Duration::from_secs(10_000),
        false
    ));
    assert!(!fx
        .runner
        .request(&fx.rule(), PowerMode::Sleep, Duration::from_secs(1), false));
    assert_eq!(fx.runner.pending().unwrap().mode, PowerMode::Shutdown);
    fx.runner.cancel();
    assert_eq!(fx.notifier.calls().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_cancels_pending_and_refuses_new() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, false);
    fx.runner.request(
        &fx.rule(),
        PowerMode::Shutdown,
        Duration::from_secs(10_000),
        false,
    );
    fx.stop.cancel();
    let rows = runs(&fx, 1).await;
    assert_eq!(fx.calls.load(Ordering::SeqCst), 0);
    assert_eq!(rows[0].error.as_deref(), Some(STOPPED));
    assert_eq!(STOPPED, "Annulé : arrêt de l'agent");
    assert!(fx.runner.pending().is_none());
    assert!(!fx
        .runner
        .request(&fx.rule(), PowerMode::Sleep, Duration::from_secs(1), false));
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_tray_click_does_not_cancel_the_next_action() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, false);
    TRAY_LINK.cancel_requested.store(true, Ordering::SeqCst);
    fx.runner.request(
        &fx.rule(),
        PowerMode::Shutdown,
        Duration::from_secs(3),
        false,
    );
    let rows = runs(&fx, 1).await;
    assert_eq!(fx.calls.load(Ordering::SeqCst), 1);
    assert_eq!(rows[0].status, "success");
}

#[tokio::test(flavor = "multi_thread")]
async fn long_idle_does_not_cancel_an_idle_action() {
    let _serial = SERIAL.lock().await;
    let fx = fx(10_000, false);
    fx.runner
        .request(&fx.rule(), PowerMode::Sleep, Duration::from_secs(3), true);
    runs(&fx, 1).await;
    assert_eq!(fx.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn failing_input_probe_counts_as_input() {
    let probe = probe_from(|| Err(std::io::Error::other("sonde")));
    assert_eq!(probe(), 0);
    assert_eq!(probe_from(|| Ok(42))(), 42);
}

#[tokio::test(flavor = "multi_thread")]
async fn countdown_ends_once_its_rule_is_no_longer_live() {
    let _serial = SERIAL.lock().await;
    let fx = fx(u64::MAX, false);
    let rule = fx.rule();
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let seen = live.clone();
    let id = rule.id.unwrap();
    fx.runner.set_liveness(Arc::new(move |rule_id| {
        assert_eq!(rule_id, id);
        seen.load(Ordering::SeqCst)
    }));
    fx.runner.request(
        &rule,
        PowerMode::Shutdown,
        Duration::from_secs(10_000),
        false,
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(fx.runner.pending().is_some());
    live.store(false, Ordering::SeqCst);
    let rows = runs(&fx, 1).await;
    assert_eq!(rows[0].error.as_deref(), Some(RULE_GONE));
    assert_eq!(RULE_GONE, "Annulé : règle supprimée ou désactivée");
    assert!(fx.runner.pending().is_none());
    assert_eq!(fx.calls.load(Ordering::SeqCst), 0);
}
