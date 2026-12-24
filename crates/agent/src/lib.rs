//! Winflow background agent: watches folders, filters events, waits for writes to finish and runs rules.

pub mod app;
pub mod catchup;
pub mod dispatcher;
pub mod filter;
pub mod pause;
pub mod power;
pub mod queue;
pub mod scheduler;
pub mod stability;
#[cfg(windows)]
pub mod tray;
pub mod undo;
pub mod watcher;

pub use filter::{is_ignored, RecentWrites, ScriptWindows, RECENT_WRITES_TTL};
pub use queue::{instance_id, retry_delay, QueueOpts};
pub use stability::{wait_until_stable, StabilityError, StabilityOpts};
