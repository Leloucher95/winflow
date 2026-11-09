//! Waits until a file is no longer being written (spec §6.1-4).

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StabilityOpts {
    /// Delay between two size readings.
    pub poll: Duration,
    /// Consecutive readings with the same size required.
    pub stable_polls: u32,
    pub timeout: Duration,
}

impl Default for StabilityOpts {
    fn default() -> Self {
        StabilityOpts {
            poll: Duration::from_millis(500),
            stable_polls: 2,
            timeout: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StabilityError {
    /// The file disappeared while waiting: drop it silently.
    Gone,
    /// Still being written after the timeout.
    Timeout,
}

/// Returns once the size is unchanged across `stable_polls` readings `poll` apart and, on Windows,
/// the file can be opened exclusively (no writer still holds it).
pub async fn wait_until_stable(path: &Path, opts: &StabilityOpts) -> Result<(), StabilityError> {
    let deadline = Instant::now() + opts.timeout;
    let mut last_size: Option<u64> = None;
    let mut same = 0u32;

    loop {
        let size = match std::fs::metadata(path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(StabilityError::Gone),
            // Transient error (e.g. sharing violation): counts as "not stable yet".
            Err(_) => {
                last_size = None;
                same = 0;
                if Instant::now() >= deadline {
                    return Err(StabilityError::Timeout);
                }
                tokio::time::sleep(opts.poll).await;
                continue;
            }
        };

        if last_size == Some(size) && no_writer(path) {
            same += 1;
        } else {
            same = 1;
        }
        last_size = Some(size);

        if same >= opts.stable_polls.max(1) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(StabilityError::Timeout);
        }
        tokio::time::sleep(opts.poll).await;
    }
}

#[cfg(windows)]
fn no_writer(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .is_ok()
}

#[cfg(not(windows))]
fn no_writer(_path: &Path) -> bool {
    true
}
