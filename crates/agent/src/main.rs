// No console window when launched by the UI or at logon (spec §8).
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use winflow_agent::app::{run, AgentConfig};
use winflow_agent::{QueueOpts, StabilityOpts};
use winflow_core::convert::PdfConverter;
use winflow_platform::{detect_converter, ToastNotifier};

/// Once `run` returned, the time left to the tasks still running before the process ends.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);

fn main() -> anyhow::Result<()> {
    let data_dir = winflow_store::data_dir();
    let logs = data_dir.join("logs");
    std::fs::create_dir_all(&logs)?;
    let (writer, _guard) =
        tracing_appender::non_blocking(tracing_appender::rolling::daily(&logs, "agent.log"));
    tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let shutdown = CancellationToken::new();
    let result = runtime.block_on(async move {
        // A second agent quits at once: it must not show a second tray icon, even briefly.
        // `WINFLOW_SOCKET` lets tests run beside the real agent of the machine.
        let socket_name = std::env::var("WINFLOW_SOCKET")
            .unwrap_or_else(|_| winflow_ipc::SOCKET_NAME.to_string());
        let ping = winflow_ipc::request_on(&socket_name, &winflow_ipc::Request::Ping).await;
        if let Ok(winflow_ipc::Response::Pong) = ping {
            tracing::info!("un agent tourne déjà : arrêt");
            return Ok(());
        }
        #[cfg(windows)]
        winflow_agent::tray::spawn(shutdown.clone());
        let on_ctrl_c = shutdown.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                on_ctrl_c.cancel();
            }
        });

        let converter: Option<Arc<dyn PdfConverter>> = detect_converter().map(Arc::from);
        match &converter {
            Some(c) => tracing::info!(converter = c.name(), "convertisseur PDF détecté"),
            None => tracing::warn!("aucun convertisseur PDF : installez Word ou LibreOffice"),
        }
        // A dev build is not registered with Windows under the app id: borrow PowerShell's.
        let notifier = if cfg!(debug_assertions) {
            ToastNotifier::development()
        } else {
            ToastNotifier {
                app_id: ToastNotifier::INSTALLED_APP_ID.to_string(),
            }
        };

        let config = AgentConfig {
            data_dir,
            socket_name,
            stability: StabilityOpts::default(),
            queue: QueueOpts::default(),
        };
        let result = run(config, converter, Arc::new(notifier), shutdown).await;
        if let Err(e) = &result {
            tracing::error!("arrêt sur erreur : {e:#}");
        }
        result
    });
    // Last-resort safety net: `run` already waited for the running chains (150 s at most) and answers no more
    // `Ping`. A chain still in `spawn_blocking` after that is killed mid-step; the step is reconciled and resumed
    // at the next start (spec §6.6.4, §6.6.5).
    runtime.shutdown_timeout(SHUTDOWN_GRACE);
    result
}
