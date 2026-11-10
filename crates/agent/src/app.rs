//! Agent runtime (spec §8): single instance, startup recovery and catch-up (spec §6.6.4, §6.6.7), watcher +
//! queue scheduler, heartbeat, IPC control, clean shutdown.

use crate::catchup::catch_up;
use crate::dispatcher::Dispatcher;
use crate::queue::QueueOpts;
use crate::stability::StabilityOpts;
use crate::watcher::{start_watching, watched_folders, WatchHandle};
use anyhow::Context;
use chrono::{DateTime, TimeDelta, Utc};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use winflow_core::convert::PdfConverter;
use winflow_core::notifier::Notifier;
use winflow_ipc::{request_on, serve_on, AgentStatus, Request, Response};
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
    events: UnboundedSender<PathBuf>,
    watching: Mutex<(Vec<PathBuf>, Option<WatchHandle>)>,
    started_at: String,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Agent {
    /// Re-reads the rules from the database and rebuilds the folder watcher.
    fn reload(&self) -> anyhow::Result<()> {
        let rules = lock(&self.store).list_rules()?;
        let folders = watched_folders(&rules);
        self.dispatcher.set_rules(rules);
        let mut watching = lock(&self.watching);
        // Drop the old watcher before creating the new one.
        watching.1 = None;
        let handle = start_watching(&folders, self.events.clone())?;
        *watching = (folders.into_iter().map(|(f, _)| f).collect(), Some(handle));
        tracing::info!(
            rules = self.dispatcher.rules().len(),
            folders = ?watching.0,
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
            watched_folders: lock(&self.watching).0.clone(),
        }
    }

    fn handle(&self, request: Request) -> Response {
        match request {
            Request::Ping => Response::Pong,
            Request::Status => Response::Status(self.status()),
            Request::Reload => match self.reload() {
                Ok(()) => Response::Ok,
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
        }
    }
}

/// Runs until `shutdown` is cancelled. Returns immediately (Ok) if another agent already answers on the socket.
pub async fn run(
    config: AgentConfig,
    converter: Option<Arc<dyn PdfConverter>>,
    notifier: Arc<dyn Notifier>,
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

    // Startup order of spec §6.6.4. The previous heartbeat is read before anything writes a new one.
    let last_alive = lock(&store).last_alive().unwrap_or_else(|e| {
        tracing::error!("lecture du dernier battement : {e}");
        None
    });
    match lock(&store).requeue_orphans(Utc::now()) {
        Ok(0) => {}
        Ok(n) => tracing::info!(jobs = n, "travaux interrompus remis en file"),
        Err(e) => tracing::error!("reprise des travaux interrompus : {e}"),
    }
    purge(&store, &queue);

    let dispatcher = Dispatcher::new(
        store.clone(),
        converter,
        notifier,
        config.stability.clone(),
        queue.clone(),
    );
    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
    let agent = Arc::new(Agent {
        store: store.clone(),
        dispatcher: dispatcher.clone(),
        events,
        watching: Mutex::new((vec![], None)),
        started_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    });
    // The watcher starts before the catch-up, so that no file falls in between; duplicates are absorbed.
    agent.reload()?;
    let pump = {
        let dispatcher = dispatcher.clone();
        tokio::spawn(async move {
            while let Some(path) = rx.recv().await {
                dispatcher.enqueue_path(&path);
            }
        })
    };

    let caught_up = {
        let (dispatcher, queue) = (dispatcher.clone(), queue.clone());
        tokio::task::spawn_blocking(move || {
            let folders = watched_folders(&dispatcher.rules());
            catch_up(&dispatcher, &folders, last_alive, Utc::now(), &queue)
        })
        .await
    };
    if let Err(e) = caught_up {
        tracing::error!("rattrapage interrompu : {e}");
    }

    // Stops the workers and the heartbeat even if the IPC server ends on its own.
    let stop = shutdown.child_token();
    let scheduler = dispatcher.spawn_scheduler(stop.clone());
    let heartbeat = spawn_heartbeat(store.clone(), queue, stop.clone());

    let handler_agent = agent.clone();
    let handler = move |request: Request| {
        let agent = handler_agent.clone();
        async move { agent.handle(request) }
    };
    tracing::info!(socket = %config.socket_name, "agent démarré");
    let served = serve_on(&config.socket_name, handler, shutdown.clone()).await;

    // Clean shutdown (spec §6.6.4): no more events nor claims, waiting jobs given back, a last heartbeat.
    stop.cancel();
    pump.abort();
    lock(&agent.watching).1 = None;
    if let Err(e) = scheduler.await {
        tracing::error!("file d'attente : {e}");
    }
    if let Err(e) = heartbeat.await {
        tracing::error!("battement : {e}");
    }
    beat(&store);
    tracing::info!("agent arrêté");
    served.map_err(|e| anyhow::anyhow!(e.to_string()))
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
    if let Err(e) = lock(store).set_last_alive(Utc::now()) {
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
