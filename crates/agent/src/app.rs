//! Agent runtime (spec §8): single instance, watcher + dispatcher, IPC control, clean shutdown.

use crate::dispatcher::Dispatcher;
use crate::queue::QueueOpts;
use crate::stability::StabilityOpts;
use crate::watcher::{start_watching, watched_folders, WatchHandle};
use anyhow::Context;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use winflow_core::convert::PdfConverter;
use winflow_core::notifier::Notifier;
use winflow_ipc::{request_on, serve_on, AgentStatus, Request, Response};
use winflow_store::Store;

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub data_dir: PathBuf,
    pub socket_name: String,
    pub stability: StabilityOpts,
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
    // The queue settings join `AgentConfig` with the scheduler loop; until then events run inline
    // (`handle_path`: enqueue, claim, run).
    let dispatcher = Dispatcher::new(
        store.clone(),
        converter,
        notifier,
        config.stability.clone(),
        QueueOpts::default(),
    );
    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();

    let agent = Arc::new(Agent {
        store,
        dispatcher: dispatcher.clone(),
        events,
        watching: Mutex::new((vec![], None)),
        started_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    });
    agent.reload()?;

    let pump = tokio::spawn(async move {
        while let Some(path) = rx.recv().await {
            let dispatcher = dispatcher.clone();
            tokio::spawn(async move { dispatcher.handle_path(path).await });
        }
    });

    let handler_agent = agent.clone();
    let handler = move |request: Request| {
        let agent = handler_agent.clone();
        async move { agent.handle(request) }
    };
    tracing::info!(socket = %config.socket_name, "agent démarré");
    let served = serve_on(&config.socket_name, handler, shutdown.clone()).await;

    pump.abort();
    lock(&agent.watching).1 = None;
    tracing::info!("agent arrêté");
    served.map_err(|e| anyhow::anyhow!(e.to_string()))
}
