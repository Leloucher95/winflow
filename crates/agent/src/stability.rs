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
    /// Gives up after this long without progress (size unchanged while a writer still holds the file).
    pub timeout: Duration,
    /// Absolute cap, even if the file keeps growing.
    pub max_wait: Duration,
}

impl Default for StabilityOpts {
    fn default() -> Self {
        StabilityOpts {
            poll: Duration::from_millis(500),
            stable_polls: 2,
            timeout: Duration::from_secs(60),
            max_wait: Duration::from_secs(30 * 60),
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

/// Returns once the size is unchanged across `stable_polls` readings `poll` apart and no writer holds the file
/// (Windows), and no `<name>.part` sibling exists (Firefox writes the real download there next to an empty
/// placeholder). Growth counts as progress: `timeout` only runs while nothing changes, so a multi-GB copy from a
/// slow USB drive is processed once it ends, up to the `max_wait` cap.
pub async fn wait_until_stable(path: &Path, opts: &StabilityOpts) -> Result<(), StabilityError> {
    wait_until_readable(path, opts, false).await
}

/// [`wait_until_stable`]; with `in_office`, a document open in Word, Excel or PowerPoint does not wait to be closed.
/// They write a save beside, then rename it: what is there is always whole. Only for who leaves the file in place:
/// it cannot be moved while it is open.
pub async fn wait_until_readable(
    path: &Path,
    opts: &StabilityOpts,
    in_office: bool,
) -> Result<(), StabilityError> {
    let no_writer = |path: &Path| no_writer(path) || (in_office && is_open_in_office(path));
    let started = Instant::now();
    let mut last_progress = started;
    let mut last_size: Option<u64> = None;
    let mut same = 0u32;

    loop {
        let now = Instant::now();
        if now.duration_since(started) >= opts.max_wait {
            return Err(StabilityError::Timeout);
        }
        match std::fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(StabilityError::Gone),
            // Transient error (e.g. sharing violation): not stable yet, not progress either.
            Err(_) => {
                last_size = None;
                same = 0;
            }
            Ok(m) => {
                let size = m.len();
                if last_size != Some(size) {
                    if last_size.is_some() {
                        last_progress = now;
                    }
                    same = 1;
                } else if no_writer(path) && !has_part_sibling(path) {
                    same += 1;
                } else {
                    if has_part_sibling(path) {
                        // The real download is still being written next to us.
                        last_progress = now;
                    }
                    same = 1;
                }
                last_size = Some(size);
                if same >= opts.stable_polls.max(1) && no_writer(path) && !has_part_sibling(path) {
                    return Ok(());
                }
            }
        }
        if now.duration_since(last_progress) >= opts.timeout {
            return Err(StabilityError::Timeout);
        }
        tokio::time::sleep(opts.poll).await;
    }
}

/// Office keeps an owner file beside an open document: `~$budget.xlsx`, or without the first two letters of a longer
/// name for Word (`~$pport.docx`).
fn is_open_in_office(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let short: String = name.chars().skip(2).collect();
    [&*name, &*short]
        .iter()
        .any(|n| path.with_file_name(format!("~${n}")).exists())
        && std::fs::File::open(path).is_ok()
}

fn has_part_sibling(path: &Path) -> bool {
    let mut part = path.as_os_str().to_os_string();
    part.push(".part");
    Path::new(&part).exists()
}

/// Windows: the file can be opened while sharing reads only, i.e. no other handle has it open for writing.
/// Readers (a PDF viewer, Word after "Save As") do not block.
#[cfg(windows)]
fn no_writer(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .is_ok()
}

#[cfg(not(windows))]
fn no_writer(_path: &Path) -> bool {
    true
}
