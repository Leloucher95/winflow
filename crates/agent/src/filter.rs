//! Temporary-file filter (spec §6.1-2) and loop guard (spec §6.1-3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

/// Paths are case-insensitive on Windows.
fn key(path: &Path) -> PathBuf {
    PathBuf::from(winflow_core::paths::path_key(path))
}
