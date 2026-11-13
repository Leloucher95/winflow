//! Durable queue settings (spec §6.6.9) and retry delays (spec §6.6.6).

use std::sync::Mutex;
use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Tests shorten these; [`QueueOpts::default`] holds the values of spec §6.6.9.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueOpts {
    /// The scheduler re-reads the queue this often (and right after each enqueue).
    pub poll: Duration,
    /// Jobs claimed at once, stability wait included.
    pub max_in_flight: usize,
    /// Chains running at once.
    pub max_runs: usize,
    /// Claims allowed before a job is `dead`.
    pub max_attempts: u32,
    /// Delay before the first retry; each later one is `retry_factor` times longer.
    pub retry_base: Duration,
    pub retry_factor: u32,
    /// `last_alive_at` is written this often.
    pub heartbeat: Duration,
    /// Catch-up looks back this far before `last_alive_at`.
    pub catchup_margin: Duration,
    /// Beyond this downtime, catch-up enqueues nothing.
    pub catchup_max_gap: Duration,
    /// Finished jobs are purged after this long.
    pub retention: Duration,
    /// Graceful shutdown waits this long at most for the running chains (the converter's 120 s plus a margin).
    pub shutdown_wait: Duration,
    /// Test hook: the startup catch-up first waits this long (zero outside tests), so that a test can meet an
    /// agent in the middle of its catch-up. Shutdown ends the wait.
    #[doc(hidden)]
    pub catchup_pause: Duration,
}

impl Default for QueueOpts {
    fn default() -> Self {
        QueueOpts {
            poll: Duration::from_secs(2),
            max_in_flight: 16,
            max_runs: 4,
            max_attempts: winflow_store::MAX_ATTEMPTS,
            retry_base: Duration::from_secs(30),
            retry_factor: 4,
            heartbeat: Duration::from_secs(30),
            catchup_margin: Duration::from_secs(60),
            catchup_max_gap: 7 * DAY,
            retention: 30 * DAY,
            shutdown_wait: Duration::from_secs(150),
            catchup_pause: Duration::ZERO,
        }
    }
}

/// Delay before the next attempt after a transient failure at attempt `attempts` (counted from 1):
/// `retry_base × retry_factor^(attempts − 1)`, saturating.
pub fn retry_delay(opts: &QueueOpts, attempts: u32) -> Duration {
    let factor = opts.retry_factor.saturating_pow(attempts.saturating_sub(1));
    opts.retry_base.saturating_mul(factor)
}

/// Identifies this agent instance as the `owner` of the jobs it claims: `{pid}-{start time in ms}`. Two calls in
/// the same process never return the same id (the millisecond is bumped when needed).
pub fn instance_id() -> String {
    static LAST: Mutex<i64> = Mutex::new(i64::MIN);
    let now = chrono::Utc::now().timestamp_millis();
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *last = now.max(last.saturating_add(1));
    format!("{}-{}", std::process::id(), *last)
}
