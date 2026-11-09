// No console window when launched by the UI or at logon (spec §8).
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use winflow_agent::app::{run, AgentConfig};
use winflow_agent::StabilityOpts;
use winflow_core::convert::PdfConverter;
use winflow_platform::{detect_converter, ToastNotifier};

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
    runtime.block_on(async move {
        let shutdown = CancellationToken::new();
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
            socket_name: winflow_ipc::SOCKET_NAME.to_string(),
            stability: StabilityOpts::default(),
        };
        let result = run(config, converter, Arc::new(notifier), shutdown).await;
        if let Err(e) = &result {
            tracing::error!("arrêt sur erreur : {e:#}");
        }
        result
    })
}
