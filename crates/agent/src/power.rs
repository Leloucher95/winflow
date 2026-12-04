//! The one pending system action (shutdown, restart, sleep, hibernate) and its cancellable countdown
//! (spec « Actions système »).

use chrono::{Local, SecondsFormat};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use winflow_core::engine::{RunReport, RunStatus, StepRecord};
use winflow_core::notifier::Notifier;
use winflow_core::{PowerMode, Rule};
use winflow_ipc::PendingPower;
use winflow_store::Store;

pub const CANCELLED: &str = "Annulé par l'utilisateur";

pub type Executor = Arc<dyn Fn(PowerMode) -> io::Result<()> + Send + Sync>;
/// Seconds since the last keyboard or mouse input.
pub type InputProbe = Arc<dyn Fn() -> u64 + Send + Sync>;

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
    ) -> PowerRunner {
        PowerRunner::with_tick(
            executor,
            notifier,
            store,
            input_probe,
            Duration::from_secs(1),
        )
    }

    /// `tick` is the length of one countdown second: tests shorten it.
    pub fn with_tick(
        executor: Executor,
        notifier: Arc<dyn Notifier>,
        store: Arc<Mutex<Store>>,
        input_probe: InputProbe,
        tick: Duration,
    ) -> PowerRunner {
        PowerRunner {
            inner: Arc::new(Inner {
                executor,
                notifier,
                store,
                input_probe,
                tick,
                state: Mutex::new(None),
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
        let inner = self.inner.clone();
        let token = CancellationToken::new();
        let secs = countdown.as_secs();
        {
            let mut state = lock(&inner.state);
            if state.is_some() {
                tracing::warn!(rule = %rule.name, "action système ignorée : une autre est en attente");
                return false;
            }
            let at = Local::now() + countdown;
            *state = Some(Pending {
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
            let outcome = runner.countdown(mode, secs, cancel_on_input, token).await;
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
                }],
                produced: vec![],
                started_at,
                finished_at: Local::now(),
                undo: None,
            };
            if let Err(e) = lock(&runner.inner.store).insert_run(&report) {
                tracing::error!("historique : {e}");
            }
        });
        true
    }

    /// Waits for the end of the countdown, then executes. `Err` carries the text for the history.
    async fn countdown(
        &self,
        mode: PowerMode,
        secs: u64,
        cancel_on_input: bool,
        token: CancellationToken,
    ) -> Result<(), String> {
        let mut elapsed = 0;
        while elapsed < secs && !token.is_cancelled() {
            tokio::select! {
                _ = token.cancelled() => {}
                _ = tokio::time::sleep(self.inner.tick) => {
                    elapsed += 1;
                    let by_tray = TRAY_LINK.cancel_requested.swap(false, Ordering::SeqCst);
                    // Input newer than the start of the countdown: the user is back.
                    let by_input = cancel_on_input && (self.inner.input_probe)() < elapsed;
                    if by_tray || by_input {
                        self.cancel();
                    }
                }
            }
        }
        // `cancel` holds the lock while it cancels: from here on the decision is final.
        let fire = {
            let mut state = lock(&self.inner.state);
            if token.is_cancelled() {
                false
            } else {
                *state = None;
                TRAY_LINK.pending.store(false, Ordering::SeqCst);
                true
            }
        };
        if !fire {
            return Err(CANCELLED.into());
        }
        let executor = self.inner.executor.clone();
        match tokio::task::spawn_blocking(move || executor(mode)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(e.to_string()),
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

    pub fn pending(&self) -> Option<PendingPower> {
        lock(&self.inner.state).as_ref().map(|p| p.info.clone())
    }
}
