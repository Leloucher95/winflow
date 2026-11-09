//! Windows toast notifications.

use winflow_core::notifier::Notifier;

/// Shows a Windows toast. `app_id` is `dev.leloucher95.winflow` once installed; in development use
/// [`ToastNotifier::development`] (PowerShell's app id, always registered).
#[derive(Debug, Clone)]
pub struct ToastNotifier {
    pub app_id: String,
}

impl ToastNotifier {
    pub const INSTALLED_APP_ID: &'static str = "dev.leloucher95.winflow";

    pub fn development() -> ToastNotifier {
        #[cfg(windows)]
        let app_id = tauri_winrt_notification::Toast::POWERSHELL_APP_ID.to_string();
        #[cfg(not(windows))]
        let app_id = Self::INSTALLED_APP_ID.to_string();
        ToastNotifier { app_id }
    }
}

impl Notifier for ToastNotifier {
    #[cfg(windows)]
    fn notify(&self, title: &str, body: &str) {
        let result = tauri_winrt_notification::Toast::new(&self.app_id)
            .title(title)
            .text1(body)
            .show();
        if let Err(e) = result {
            tracing::warn!("notification impossible : {e}");
        }
    }

    #[cfg(not(windows))]
    fn notify(&self, title: &str, body: &str) {
        tracing::info!(title, body, "notification");
    }
}
