//! Agent runtime (spec §8): single instance, startup recovery and catch-up (spec §6.6.4, §6.6.7), watcher +
//! queue scheduler, heartbeat, IPC control, clean shutdown.

use crate::catchup::{catch_up, CatchUp};
use crate::dispatcher::Dispatcher;
use crate::pause::Pauser;
use crate::power::{probe_from, Executor, InputProbe, PowerRunner};
use crate::queue::QueueOpts;
use crate::scheduler::{self, SchedulerCtx};
use crate::stability::StabilityOpts;
use crate::undo::undo_run;
use crate::watcher::{start_watching, watched_folders, FileEvent, Known, WatchHandle};
use anyhow::Context;
use chrono::{DateTime, TimeDelta, Utc};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use winflow_core::convert::PdfConverter;
use winflow_core::notifier::Notifier;
use winflow_ipc::{listen_on, request_on, serve, AgentStatus, Request, Response};
use winflow_platform::PowerShellRunner;
use winflow_store::Store;

/// Finished jobs are purged at startup, then this often (spec §6.6.3).
const PURGE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub data_dir: PathBuf,
    pub socket_name: String,
    pub stability: StabilityOpts,
    pub queue: QueueOpts,
}

struct Agent {
    store: Arc<Mutex<Store>>,
    dispatcher: Arc<Dispatcher>,
    power: Arc<PowerRunner>,
    pauser: Arc<Pauser>,
    schedule: Arc<SchedulerCtx>,
    events: UnboundedSender<FileEvent>,
    /// Held during a whole reload, which may read a large folder: `folders` is for `Status`.
    watching: Mutex<Option<WatchHandle>>,
    folders: Mutex<Vec<PathBuf>>,
    started_at: String,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Agent {
    /// Re-reads the rules from the database and rebuilds the folder watcher. Reloads run one at a time, each
    /// reading the rules under the lock: a `Reload` answered while the startup one runs is never undone by it.
    fn reload(&self) -> anyhow::Result<()> {
        let mut watching = lock(&self.watching);
        let rules = lock(&self.store).list_rules()?;
        let folders = watched_folders(&rules);
        // Read while the old watcher still runs: it can take a while in a large folder.
        let known = Known::of(&rules);
        scheduler::forget_disabled(&lock(&self.store), &rules);
        // A pending action whose rule is gone ends at its next countdown second (its liveness check).
        self.dispatcher.set_rules(rules);
        self.schedule.reloaded.store(true, Ordering::SeqCst);
        // Drop the old watcher before creating the new one.
        *watching = None;
        let handle = start_watching(&folders, known, self.events.clone())?;
        *watching = Some(handle);
        *lock(&self.folders) = folders.into_iter().map(|(f, _)| f).collect();
        tracing::info!(
            rules = self.dispatcher.rules().len(),
            folders = ?lock(&self.folders),
            "règles rechargées"
        );
        Ok(())
    }

    fn status(&self) -> AgentStatus {
        AgentStatus {
            version: env!("CARGO_PKG_VERSION").to_string(),
            pid: std::process::id(),
            started_at: self.started_at.clone(),
            active_rules: self.dispatcher.rules().len(),
            watched_folders: lock(&self.folders).clone(),
            pending_power: self.power.pending(),
            pause: self.pauser.info(),
            held_files: self.pauser.held(),
        }
    }

    fn answer(result: Result<(), String>) -> Response {
        match result {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        }
    }

    async fn handle(self: Arc<Self>, request: Request) -> Response {
        match request {
            Request::Ping => Response::Pong,
            Request::Status => Response::Status(self.status()),
            Request::Pause { minutes } => Agent::answer(self.pauser.pause(minutes, Utc::now())),
            Request::Resume => Agent::answer(self.pauser.resume(false, Utc::now())),
            Request::DecideHeld { process } => Agent::answer(self.pauser.decide(process)),
            Request::CancelPower => {
                if self.power.cancel() {
                    Response::Ok
                } else {
                    Response::Error {
                        message: "Aucune action système en attente.".into(),
                    }
                }
            }
            Request::Reload => {
                let reloaded = tokio::task::spawn_blocking(move || self.reload()).await;
                Agent::answer(match reloaded {
                    Ok(result) => result.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                })
            }
            Request::UndoRun { run_id } => {
                let (store, dispatcher) = (self.store.clone(), self.dispatcher.clone());
                // File work off the async threads: Ping and Status keep answering.
                match tokio::task::spawn_blocking(move || undo_run(&store, &dispatcher, run_id))
                    .await
                {
                    Ok(Ok(())) => Response::Ok,
                    Ok(Err(message)) => Response::Error { message },
                    Err(e) => Response::Error {
                        message: format!("Annulation impossible : {e}"),
                    },
                }
            }
        }
    }
}

/// [`run_with_power`] with the real power call and input probe.
pub async fn run(
    config: AgentConfig,
    converter: Option<Arc<dyn PdfConverter>>,
    notifier: Arc<dyn Notifier>,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    let executor: Executor = Arc::new(winflow_platform::power);
    let probe = probe_from(winflow_platform::input_idle_secs);
    run_with_power(config, converter, notifier, executor, probe, shutdown).await
}

/// Runs until `shutdown` is cancelled. Returns immediately (Ok) if another agent already answers on the socket.
/// `executor` and `input_probe` are what the system actions use: tests give fakes.
pub async fn run_with_power(
    config: AgentConfig,
    converter: Option<Arc<dyn PdfConverter>>,
    notifier: Arc<dyn Notifier>,
    executor: Executor,
    input_probe: InputProbe,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    if let Ok(Response::Pong) = request_on(&config.socket_name, &Request::Ping).await {
        tracing::info!("un agent tourne déjà : arrêt");
        return Ok(());
    }

    std::fs::create_dir_all(&config.data_dir)
        .with_context(|| format!("création de {}", config.data_dir.display()))?;
    // The agent owns its connection; the UI opens its own on the same file (WAL).
    let store = Arc::new(Mutex::new(Store::open(
        &config.data_dir.join("winflow.db"),
    )?));
    let queue = config.queue.clone();

    // Startup order of spec §6.6.4. The previous heartbeat is read first; it is kept until the catch-up has
    // finished, so that a catch-up cut short (crash, shutdown) is done again from the same point.
    let last_alive = lock(&store).last_alive().unwrap_or_else(|e| {
        tracing::error!("lecture du dernier battement : {e}");
        None
    });
    // First start: written before this agent answers `Ping`, so whoever finds it running finds a checkpoint.
    if last_alive.is_none() {
        beat(&store);
    }

    let dispatcher = Dispatcher::new(
        store.clone(),
        converter,
        notifier.clone(),
        config.stability.clone(),
        queue.clone(),
    );
    // `stop` (the shutdown request) also cancels the pending system action and refuses new ones.
    let stop = shutdown.child_token();
    let power = Arc::new(PowerRunner::new(
        executor,
        notifier.clone(),
        store.clone(),
        input_probe,
        stop.clone(),
    ));
    dispatcher.set_power_runner(power.clone());
    let tmp_dir = config.data_dir.join("tmp");
    std::fs::create_dir_all(&tmp_dir)
        .with_context(|| format!("création de {}", tmp_dir.display()))?;
    // Scripts left by a crash, before any job is requeued.
    let script_runner = Arc::new(PowerShellRunner::new(tmp_dir));
    script_runner.purge_stale();
    dispatcher.set_script_runner(script_runner.clone());
    let pauser = Arc::new(Pauser::new(
        store.clone(),
        dispatcher.clone(),
        power.clone(),
        notifier.clone(),
    ));
    let schedule = Arc::new(SchedulerCtx::new(
        store.clone(),
        dispatcher.clone(),
        power.clone(),
        notifier.clone(),
        script_runner,
    ));
    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel::<FileEvent>();
    let agent = Arc::new(Agent {
        store: store.clone(),
        dispatcher: dispatcher.clone(),
        power,
        pauser: pauser.clone(),
        schedule: schedule.clone(),
        events,
        watching: Mutex::new(None),
        folders: Mutex::new(vec![]),
        started_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    });

    // Served from now on, before any job is touched: a second agent started meanwhile (the UI starts one when
    // `Ping` goes unanswered) quits at once instead of requeuing this one's jobs. `Reload` works at any time;
    // the rules are loaded below anyway. `stop` (the shutdown request) ends the catch-up, the watcher, the
    // claims and the heartbeat; `stop_serving` ends the IPC server, only once the running chains are over.
    let stop_serving = CancellationToken::new();
    let server = listen_on(&config.socket_name)?;
    let handler_agent = agent.clone();
    let handler = move |request: Request| {
        let agent = handler_agent.clone();
        async move { agent.handle(request).await }
    };
    let mut serving = tokio::spawn(serve(server, handler, stop_serving.clone()));
    tracing::info!(socket = %config.socket_name, "agent à l'écoute");

    match lock(&store).requeue_orphans(Utc::now()) {
        Ok(0) => {}
        Ok(n) => tracing::info!(jobs = n, "travaux interrompus remis en file"),
        Err(e) => tracing::error!("reprise des travaux interrompus : {e}"),
    }
    purge(&store, &queue);

    // The watcher starts before the catch-up, so that no file falls in between; duplicates are absorbed.
    if let Err(e) = agent.reload() {
        stop.cancel();
        stop_serving.cancel();
        let _ = serving.await;
        return Err(e);
    }
    let pump = {
        let dispatcher = dispatcher.clone();
        tokio::spawn(async move {
            while let Some(FileEvent { path, changed }) = rx.recv().await {
                dispatcher.enqueue(&path, changed);
            }
        })
    };

    if !queue.catchup_pause.is_zero() {
        tokio::select! {
            _ = tokio::time::sleep(queue.catchup_pause) => {}
            _ = stop.cancelled() => {}
        }
    }
    let caught_up = {
        let (dispatcher, queue, stop) = (dispatcher.clone(), queue.clone(), stop.clone());
        tokio::task::spawn_blocking(move || {
            let folders = watched_folders(&dispatcher.rules());
            catch_up(&dispatcher, &folders, last_alive, Utc::now(), &queue, &stop)
        })
        .await
    };
    // Too old, skipped or done: `last_alive_at` may advance. Cut short by shutdown: it keeps its old value.
    let caught_up = match caught_up {
        Ok(CatchUp::Stopped(_)) => false,
        Ok(_) => true,
        Err(e) => {
            // A panic is not a shutdown: keep the heartbeat, as without a catch-up.
            tracing::error!("rattrapage interrompu : {e}");
            true
        }
    };

    let scheduler = dispatcher.spawn_scheduler(stop.clone());
    let timers = scheduler::spawn(schedule, stop.clone());
    let pause_clock = {
        let stop = stop.clone();
        tokio::spawn(async move {
            while !stop.is_cancelled() {
                let pauser = pauser.clone();
                // The held files are looked up on the disk.
                let _ = tokio::task::spawn_blocking(move || pauser.tick(Utc::now())).await;
                tokio::select! {
                    _ = stop.cancelled() => {}
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        })
    };
    let heartbeat = caught_up.then(|| spawn_heartbeat(store.clone(), queue, stop.clone()));
    tracing::info!("agent démarré");
    // Until the shutdown request, or until the IPC server fails.
    let ended_early = tokio::select! {
        _ = stop.cancelled() => None,
        served = &mut serving => Some(served),
    };

    // Clean shutdown (spec §6.6.4): no more events nor claims, waiting jobs given back; the running chains are
    // waited for (bounded) while `Ping` and `Status` are still answered; then the IPC server stops, and a last
    // heartbeat is written unless the catch-up was cut short. That heartbeat is the moment the watcher stopped:
    // the next catch-up covers the files that arrived during the wait.
    let stopped_watching = Utc::now();
    stop.cancel();
    pump.abort();
    *lock(&agent.watching) = None;
    if let Err(e) = scheduler.await {
        tracing::error!("file d'attente : {e}");
    }
    if let Err(e) = timers.await {
        tracing::error!("planificateur : {e}");
    }
    // It may be looking for a file on an unreachable share.
    let _ = tokio::time::timeout(Duration::from_secs(2), pause_clock).await;
    if let Some(heartbeat) = heartbeat {
        if let Err(e) = heartbeat.await {
            tracing::error!("battement : {e}");
        }
    }
    stop_serving.cancel();
    let served = match ended_early {
        Some(served) => served,
        None => serving.await,
    };
    let served = match served {
        Ok(served) => served.map_err(|e| anyhow::anyhow!(e.to_string())),
        Err(e) => Err(anyhow::anyhow!("serveur IPC : {e}")),
    };
    if caught_up {
        beat_at(&store, stopped_watching);
    } else {
        tracing::info!(
            "rattrapage interrompu : dernier battement conservé pour le prochain démarrage"
        );
    }
    tracing::info!("agent arrêté");
    served
}

/// Deletes the jobs finished more than `retention` ago (spec §6.6.3).
fn purge(store: &Mutex<Store>, queue: &QueueOpts) {
    let retention = TimeDelta::from_std(queue.retention).unwrap_or(TimeDelta::MAX);
    let before = Utc::now()
        .checked_sub_signed(retention)
        .unwrap_or(DateTime::<Utc>::MIN_UTC);
    match lock(store).purge_jobs(before) {
        Ok(0) => {}
        Ok(n) => tracing::info!(jobs = n, "travaux terminés purgés"),
        Err(e) => tracing::error!("purge des travaux terminés : {e}"),
    }
}

fn beat(store: &Mutex<Store>) {
    beat_at(store, Utc::now());
}

fn beat_at(store: &Mutex<Store>, at: DateTime<Utc>) {
    if let Err(e) = lock(store).set_last_alive(at) {
        tracing::error!("battement : {e}");
    }
}

/// Writes `last_alive_at` at once, then every `heartbeat`; purges finished jobs once a day.
fn spawn_heartbeat(
    store: Arc<Mutex<Store>>,
    queue: QueueOpts,
    stop: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // The startup purge already ran.
        let mut last_purge = Instant::now();
        loop {
            beat(&store);
            if last_purge.elapsed() >= PURGE_EVERY {
                purge(&store, &queue);
                last_purge = Instant::now();
            }
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(queue.heartbeat) => {}
            }
        }
    })
}
