//! The one pending system action (shutdown, restart, sleep, hibernate) and its cancellable countdown
//! (spec « Actions système »).

use chrono::{Local, SecondsFormat};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use winflow_core::engine::{RunReport, RunStatus, StepRecord};
use winflow_core::notifier::Notifier;
use winflow_core::{PowerMode, Rule};
use winflow_ipc::PendingPower;
use winflow_store::Store;

/// Banner, tray menu or input.
pub const CANCELLED: &str = "Annulé par l'utilisateur";
pub const STOPPED: &str = "Annulé : arrêt de l'agent";
pub const RULE_GONE: &str = "Annulé : règle supprimée ou désactivée";
/// Whether rule `id` still asks for its power action (enabled, still ending with `Power`).
pub type Liveness = Arc<dyn Fn(i64) -> bool + Send + Sync>;

pub type Executor = Arc<dyn Fn(PowerMode) -> io::Result<()> + Send + Sync>;
/// Seconds since the last keyboard or mouse input.
pub type InputProbe = Arc<dyn Fn() -> u64 + Send + Sync>;

/// A probe that cannot read the input state counts as input just now (0 s): the failure cancels an idle action
/// instead of letting it run.
pub fn probe_from(read: impl Fn() -> io::Result<u64> + Send + Sync + 'static) -> InputProbe {
    Arc::new(move || read().unwrap_or(0))
}

/// What the tray thread and the runner tell each other (the menu item lives on the tray thread).
pub struct TrayLink {
    /// A countdown is running: the menu item is enabled.
    pub pending: AtomicBool,
    /// The menu item was clicked; consumed by the countdown.
    pub cancel_requested: AtomicBool,
}

pub static TRAY_LINK: TrayLink = TrayLink {
    pending: AtomicBool::new(false),
    cancel_requested: AtomicBool::new(false),
};

struct Pending {
    id: u64,
    info: PendingPower,
    token: CancellationToken,
}

struct Inner {
    executor: Executor,
    notifier: Arc<dyn Notifier>,
    store: Arc<Mutex<Store>>,
    input_probe: InputProbe,
    /// One nominal second; tests shorten it.
    tick: Duration,
    state: Mutex<Option<Pending>>,
    next_id: AtomicU64,
    /// The agent's shutdown: cancels the pending action and refuses new ones.
    stop: CancellationToken,
    /// Checked every countdown second; unset: every rule is live.
    is_live: OnceLock<Liveness>,
}

pub struct PowerRunner {
    inner: Arc<Inner>,
    handle: tokio::runtime::Handle,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl PowerRunner {
    /// Must be called inside a tokio runtime.
    pub fn new(
        executor: Executor,
        notifier: Arc<dyn Notifier>,
        store: Arc<Mutex<Store>>,
        input_probe: InputProbe,
        stop: CancellationToken,
    ) -> PowerRunner {
        PowerRunner::with_tick(
            executor,
            notifier,
            store,
            input_probe,
            Duration::from_secs(1),
            stop,
        )
    }

    /// `tick` is the length of one countdown second: tests shorten it.
    pub fn with_tick(
        executor: Executor,
        notifier: Arc<dyn Notifier>,
        store: Arc<Mutex<Store>>,
        input_probe: InputProbe,
        tick: Duration,
        stop: CancellationToken,
    ) -> PowerRunner {
        PowerRunner {
            inner: Arc::new(Inner {
                executor,
                notifier,
                store,
                input_probe,
                tick,
                state: Mutex::new(None),
                next_id: AtomicU64::new(0),
                stop,
                is_live: OnceLock::new(),
            }),
            handle: tokio::runtime::Handle::current(),
        }
    }

    /// Starts the countdown; `false` (logged) if an action is already pending.
    pub fn request(
        &self,
        rule: &Rule,
        mode: PowerMode,
        countdown: Duration,
        cancel_on_input: bool,
    ) -> bool {
        self.request_then(rule, mode, countdown, cancel_on_input, None)
    }

    /// [`request`](Self::request); `on_done` runs once the action is over (executed, failed or cancelled), after
    /// its history entry is written. Not called when the request is refused.
    pub fn request_then(
        &self,
        rule: &Rule,
        mode: PowerMode,
        countdown: Duration,
        cancel_on_input: bool,
        on_done: Option<Box<dyn FnOnce() + Send>>,
    ) -> bool {
        let inner = self.inner.clone();
        let token = CancellationToken::new();
        let secs = countdown.as_secs();
        let id = inner.next_id.fetch_add(1, Ordering::SeqCst);
        {
            let mut state = lock(&inner.state);
            if inner.stop.is_cancelled() {
                tracing::warn!(rule = %rule.name, "action système ignorée : l'agent s'arrête");
                return false;
            }
            if state.is_some() {
                tracing::warn!(rule = %rule.name, "action système ignorée : une autre est en attente");
                return false;
            }
            let at = Local::now() + countdown;
            // A click made while nothing was pending must not cancel this one.
            TRAY_LINK.cancel_requested.store(false, Ordering::SeqCst);
            *state = Some(Pending {
                id,
                info: PendingPower {
                    mode,
                    at: at.to_rfc3339_opts(SecondsFormat::Secs, true),
                    rule_name: rule.name.clone(),
                },
                token: token.clone(),
            });
            TRAY_LINK.pending.store(true, Ordering::SeqCst);
        }
        inner.notifier.notify(
            &format!("Winflow — {} dans {secs} s", mode.label()),
            "Ouvrez Winflow ou l'icône de notification pour annuler.",
        );
        let (rule_id, rule_name) = (rule.id, rule.name.clone());
        let runner = PowerRunner {
            inner,
            handle: self.handle.clone(),
        };
        self.handle.spawn(async move {
            let started_at = Local::now();
            let outcome = runner
                .countdown(id, rule_id, mode, secs, cancel_on_input, token)
                .await;
            let (status, error) = match outcome {
                Ok(()) => (RunStatus::Success, None),
                Err(e) => (RunStatus::Failed, Some(e)),
            };
            let report = RunReport {
                rule_id,
                rule_name,
                source: PathBuf::new(),
                final_path: None,
                status,
                error: error.clone(),
                steps: vec![StepRecord {
                    action: "power".into(),
                    input: PathBuf::new(),
                    output: None,
                    error,
                    ..Default::default()
                }],
                produced: vec![],
                started_at,
                finished_at: Local::now(),
                undo: None,
            };
            let mut inserted = lock(&runner.inner.store).insert_run(&report);
            if inserted.is_err() {
                // The rule may be gone (foreign key): keep the record without it.
                let orphan = RunReport {
                    rule_id: None,
                    ..report
                };
                inserted = lock(&runner.inner.store).insert_run(&orphan);
            }
            if let Err(e) = inserted {
                tracing::error!("historique : {e}");
            }
            if let Some(on_done) = on_done {
                on_done();
            }
        });
        true
    }

    /// Waits for the end of the countdown, then executes. `Err` carries the text for the history.
    async fn countdown(
        &self,
        id: u64,
        rule_id: Option<i64>,
        mode: PowerMode,
        secs: u64,
        cancel_on_input: bool,
        token: CancellationToken,
    ) -> Result<(), String> {
        let mut elapsed = 0;
        // What the history says if it ends cancelled; an outside `cancel` is the user's.
        let mut why = CANCELLED;
        let live = || match (rule_id, self.inner.is_live.get()) {
            (Some(rule), Some(is_live)) => is_live(rule),
            _ => true,
        };
        while elapsed < secs && !token.is_cancelled() {
            tokio::select! {
                _ = token.cancelled() => {}
                _ = self.inner.stop.cancelled() => {
                    why = STOPPED;
                    self.cancel_own(id);
                }
                _ = tokio::time::sleep(self.inner.tick) => {
                    elapsed += 1;
                    let by_tray = TRAY_LINK.cancel_requested.swap(false, Ordering::SeqCst);
                    // Input newer than the start of the countdown: the user is back.
                    let by_input = cancel_on_input && (self.inner.input_probe)() < elapsed;
                    if !live() {
                        why = RULE_GONE;
                        self.cancel_own(id);
                    } else if by_tray || by_input {
                        self.cancel_own(id);
                    }
                }
            }
        }
        if self.inner.stop.is_cancelled() && !token.is_cancelled() {
            why = STOPPED;
            self.cancel_own(id);
        }
        // `cancel` holds the lock while it cancels, and a click is read under it: from here on the decision is final.
        let fire = {
            let mut state = lock(&self.inner.state);
            if token.is_cancelled() {
                false
            } else {
                *state = None;
                TRAY_LINK.pending.store(false, Ordering::SeqCst);
                !TRAY_LINK.cancel_requested.swap(false, Ordering::SeqCst)
            }
        };
        if !fire {
            return Err(why.into());
        }
        let executor = self.inner.executor.clone();
        match tokio::task::spawn_blocking(move || executor(mode)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Cancels request `id` if it is still the pending one.
    fn cancel_own(&self, id: u64) {
        let mut state = lock(&self.inner.state);
        if state.as_ref().is_some_and(|p| p.id == id) {
            if let Some(p) = state.take() {
                p.token.cancel();
            }
            TRAY_LINK.pending.store(false, Ordering::SeqCst);
        }
    }

    /// Cancels the pending action; `false` if none.
    pub fn cancel(&self) -> bool {
        let mut state = lock(&self.inner.state);
        match state.take() {
            Some(pending) => {
                pending.token.cancel();
                TRAY_LINK.pending.store(false, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// Sets the check that cancels a countdown whose rule was deleted, disabled or lost its `Power` (once).
    pub fn set_liveness(&self, is_live: Liveness) {
        let _ = self.inner.is_live.set(is_live);
    }

    /// Seconds since the last keyboard or mouse input (0 if unreadable).
    pub fn input_idle_secs(&self) -> u64 {
        (self.inner.input_probe)()
    }

    pub fn pending(&self) -> Option<PendingPower> {
        lock(&self.inner.state).as_ref().map(|p| p.info.clone())
    }
}
