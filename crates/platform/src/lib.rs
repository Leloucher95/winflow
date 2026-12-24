//! Everything OS-specific (spec §4): Windows toasts, autostart, PDF converters.
//! Off Windows, toasts are logged and autostart is a no-op, so the rest of the workspace builds and tests anywhere.

pub mod autostart;
pub mod convert;
pub mod process;
pub mod script;
pub mod system;
pub mod toast;
pub mod trash;

pub use autostart::{is_autostart_enabled, set_autostart};
pub use convert::detect_converter;
pub use process::stop_process;
pub use script::PowerShellRunner;
pub use system::{input_idle_secs, power, sample, KeepAwake};
pub use toast::ToastNotifier;
pub use trash::{has_recycle_bin, move_to_recycle_bin};
