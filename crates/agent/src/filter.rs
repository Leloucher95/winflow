//! Temporary-file filter (spec §6.1-2) and loop guard (spec §6.1-3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub use winflow_core::paths::is_ignored;

/// Files the engine produced are ignored for this long.
pub const RECENT_WRITES_TTL: Duration = Duration::from_secs(10);

/// Paths written by the engine itself, so that a rule renaming inside its own folder does not retrigger.
#[derive(Debug)]
pub struct RecentWrites {
    ttl: Duration,
    entries: HashMap<PathBuf, Instant>,
}

impl RecentWrites {
    pub fn new(ttl: Duration) -> Self {
        RecentWrites {
            ttl,
            entries: HashMap::new(),
        }
    }

    pub fn record_at(&mut self, path: &Path, at: Instant) {
        self.purge(at);
        self.entries.insert(key(path), at);
    }

    pub fn contains_at(&mut self, path: &Path, now: Instant) -> bool {
        self.purge(now);
        self.entries.contains_key(&key(path))
    }

    pub fn record(&mut self, path: &Path) {
        self.record_at(path, Instant::now());
    }

    pub fn contains(&mut self, path: &Path) -> bool {
        self.contains_at(path, Instant::now())
    }

    fn purge(&mut self, now: Instant) {
        let ttl = self.ttl;
        self.entries
            .retain(|_, at| now.saturating_duration_since(*at) <= ttl);
    }
}

/// How long a finished script's folder stays guarded: its files' events may arrive after it ends (stability wait).
pub const SCRIPT_WINDOW_GRACE: Duration = Duration::from_secs(60);
const SCRIPT_TIME_SLACK: Duration = Duration::from_secs(1);

/// Folders where a file rule's script is running or just ran. A file there last written during the run is the
/// script's own output: unlike the engine's steps, a script does not say what it writes, so time tells.
/// A file copied or moved in keeps its older modification time and is still processed.
#[derive(Debug, Default)]
pub struct ScriptWindows {
    next: u64,
    /// (id, folder key, start, end).
    windows: Vec<(u64, PathBuf, SystemTime, Option<SystemTime>)>,
}

impl ScriptWindows {
    /// A script starts working in `dir` at `at`; returns the id to pass to [`ScriptWindows::end`].
    pub fn begin(&mut self, dir: &Path, at: SystemTime) -> u64 {
        self.next += 1;
        self.windows.push((self.next, key(dir), at, None));
        self.next
    }

    pub fn end(&mut self, id: u64, at: SystemTime) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.0 == id) {
            w.3 = Some(at);
        }
    }

    /// Whether `path`, last written at `modified`, was written in its folder while a script ran there.
    pub fn covers(&mut self, path: &Path, modified: SystemTime, now: SystemTime) -> bool {
        self.windows.retain(|w| {
            w.3.is_none_or(|end| now.duration_since(end).unwrap_or_default() <= SCRIPT_WINDOW_GRACE)
        });
        let Some(dir) = path.parent().map(key) else {
            return false;
        };
        self.windows.iter().any(|(_, d, start, end)| {
            // File times come from Windows' coarse clock (~15 ms) and may be stamped a little after the exit.
            *d == dir
                && modified + SCRIPT_TIME_SLACK >= *start
                && end.is_none_or(|end| modified <= end + SCRIPT_TIME_SLACK)
        })
    }
}

/// Paths are case-insensitive on Windows.
fn key(path: &Path) -> PathBuf {
    PathBuf::from(winflow_core::paths::path_key(path))
}
