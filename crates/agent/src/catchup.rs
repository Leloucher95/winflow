//! Catch-up at startup (spec §6.6.7): files that arrived in the watched folders while the agent was down.

use crate::dispatcher::Dispatcher;
use crate::filter::is_ignored;
use crate::queue::QueueOpts;
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tokio_util::sync::CancellationToken;
use winflow_core::engine::trigger_covers;
use winflow_core::paths::path_key;

pub const CATCHUP_TITLE: &str = "Winflow — rattrapage";

/// What the catch-up did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUp {
    /// No previous `last_alive_at`, or one in the future: nothing scanned.
    Skipped,
    /// The number of files that became new jobs.
    Enqueued(usize),
    /// Downtime beyond the cap: nothing enqueued; the number of files left untouched.
    TooOld(usize),
    /// Cut short by shutdown: the number of files enqueued before it. `last_alive_at` must be kept.
    Stopped(usize),
}

/// Files of `folders` (recursively when flagged, like the watcher) that pass the filter (spec §6.1-2) and
/// arrived after `since`: `max(creation, modification) > since`. Creation counts because an Explorer copy
/// keeps the modification time. Each file once, oldest first.
pub fn scan_since(folders: &[(PathBuf, bool)], since: SystemTime) -> Vec<PathBuf> {
    scan(folders, since, &|| false)
}

/// [`scan_since`], cut short (with what was found so far) as soon as `stopped` holds.
fn scan(
    folders: &[(PathBuf, bool)],
    since: SystemTime,
    stopped: &dyn Fn() -> bool,
) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut found = vec![];
    for (folder, recursive) in folders {
        scan_dir(folder, *recursive, since, stopped, &mut seen, &mut found);
    }
    found.sort();
    found.into_iter().map(|(_, path)| path).collect()
}

fn scan_dir(
    dir: &Path,
    recursive: bool,
    since: SystemTime,
    stopped: &dyn Fn() -> bool,
    seen: &mut HashSet<String>,
    found: &mut Vec<(SystemTime, PathBuf)>,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(folder = %dir.display(), "rattrapage : lecture du dossier impossible ({e})");
            return;
        }
    };
    for entry in entries.flatten() {
        if stopped() {
            return;
        }
        let path = entry.path();
        // `file_type` does not follow links: a linked folder cannot send the walk round in circles.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if recursive {
                scan_dir(&path, recursive, since, stopped, seen, found);
            }
            continue;
        }
        if is_ignored(&path) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(arrived) = arrival(&meta) else {
            continue;
        };
        if arrived > since && seen.insert(path_key(&path)) {
            found.push((arrived, path));
        }
    }
}

/// `max(created, modified)`; the modification time alone where the system has no creation time.
fn arrival(meta: &std::fs::Metadata) -> Option<SystemTime> {
    let modified = meta.modified().ok();
    match (meta.created().ok(), modified) {
        (Some(created), Some(modified)) => Some(created.max(modified)),
        (created, modified) => created.or(modified),
    }
}

/// Spec §6.6.7: enqueues the files that arrived since `last_alive − margin` if the downtime is at most
/// `catchup_max_gap`, and notifies the count; beyond it, enqueues nothing and only notifies. Once `shutdown` is
/// cancelled the scan stops early and nothing more is enqueued.
pub fn catch_up(
    d: &Dispatcher,
    folders: &[(PathBuf, bool)],
    last_alive: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    opts: &QueueOpts,
    shutdown: &CancellationToken,
) -> CatchUp {
    let Some(last_alive) = last_alive else {
        tracing::info!("rattrapage : aucun battement précédent, rien à rattraper");
        return CatchUp::Skipped;
    };
    if last_alive > now {
        tracing::warn!(%last_alive, "rattrapage : dernier battement dans le futur (horloge reculée), ignoré");
        return CatchUp::Skipped;
    }
    let outputs = match d.engine_outputs() {
        Ok(outputs) => outputs,
        Err(e) => {
            // Without them, the engine's own files would run again: better no catch-up.
            tracing::error!("rattrapage impossible : {e}");
            return CatchUp::Skipped;
        }
    };
    let margin = TimeDelta::from_std(opts.catchup_margin).unwrap_or(TimeDelta::MAX);
    // Kept after 1970: every `SystemTime` can hold it.
    let since = last_alive
        .checked_sub_signed(margin)
        .unwrap_or(DateTime::UNIX_EPOCH)
        .max(DateTime::UNIX_EPOCH);
    let stopped = || shutdown.is_cancelled();
    let candidates: Vec<PathBuf> = scan(folders, since.into(), &stopped)
        .into_iter()
        // An extracted folder is an output as a whole.
        .filter(|path| !path.ancestors().any(|p| outputs.contains(&path_key(p))))
        .collect();

    if stopped() {
        tracing::info!(%last_alive, "rattrapage interrompu par l'arrêt");
        return CatchUp::Stopped(0);
    }

    let gap = now - last_alive;
    let max_gap = TimeDelta::from_std(opts.catchup_max_gap).unwrap_or(TimeDelta::MAX);
    if gap > max_gap {
        let rules = d.rules();
        let count = candidates
            .iter()
            .filter(|path| rules.iter().any(|r| trigger_covers(&r.trigger, path)))
            .count();
        tracing::warn!(%last_alive, files = count, "rattrapage : arrêt trop long, rien n'est mis en file");
        if count > 0 {
            d.notify(
                CATCHUP_TITLE,
                &format!(
                    "{count} fichier(s) arrivé(s) pendant un arrêt de plus de 7 jours : non traité(s)."
                ),
            );
        }
        return CatchUp::TooOld(count);
    }

    let mut count = 0;
    for path in &candidates {
        if stopped() {
            tracing::info!(%last_alive, files = count, "rattrapage interrompu par l'arrêt");
            return CatchUp::Stopped(count);
        }
        if d.enqueue_path(path).is_some() {
            count += 1;
        }
    }
    tracing::info!(%last_alive, files = count, "rattrapage terminé");
    if count > 0 {
        d.notify(
            CATCHUP_TITLE,
            &if d.is_paused() {
                format!("{count} fichier(s) arrivé(s) pendant l'arrêt de l'agent. Winflow est en pause.")
            } else {
                format!(
                    "{count} fichier(s) arrivé(s) pendant l'arrêt de l'agent en cours de traitement."
                )
            },
        );
    }
    CatchUp::Enqueued(count)
}
