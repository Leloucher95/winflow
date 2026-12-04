//! Folder watching (spec §6.1-1): `notify` with a 500 ms debouncer. Emits the path of every file
//! created in, or renamed into, a watched folder.

use notify_debouncer_full::notify::event::{ModifyKind, RenameMode};
use notify_debouncer_full::notify::{self, EventKind, RecursiveMode};
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, RecommendedCache};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use winflow_core::{Rule, Trigger};

const DEBOUNCE: Duration = Duration::from_millis(500);

/// Folders of the enabled rules, deduplicated; recursive if at least one rule is. Missing folders are skipped.
pub fn watched_folders(rules: &[Rule]) -> Vec<(PathBuf, bool)> {
    let mut folders: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for rule in rules.iter().filter(|r| r.enabled) {
        let Trigger::FileAppeared { folder, recursive } = &rule.trigger else {
            continue;
        };
        if !folder.is_dir() {
            tracing::warn!(folder = %folder.display(), rule = %rule.name, "dossier surveillé introuvable");
            continue;
        }
        *folders.entry(folder.clone()).or_insert(false) |= *recursive;
    }
    folders.into_iter().collect()
}

/// Watching stops when this is dropped.
pub struct WatchHandle {
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
}

pub fn start_watching(
    folders: &[(PathBuf, bool)],
    tx: UnboundedSender<PathBuf>,
) -> notify::Result<WatchHandle> {
    let mut debouncer =
        new_debouncer(
            DEBOUNCE,
            None,
            move |result: DebounceEventResult| match result {
                Ok(events) => {
                    for event in events {
                        for path in appeared_paths(&event.kind, &event.paths) {
                            if path.is_file() {
                                let _ = tx.send(path);
                            }
                        }
                    }
                }
                Err(errors) => {
                    for e in errors {
                        tracing::warn!("surveillance : {e}");
                    }
                }
            },
        )?;
    for (folder, recursive) in folders {
        let mode = if *recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        // One folder that cannot be watched (deleted, access denied, flaky share) must not stop the others.
        if let Err(e) = debouncer.watch(folder, mode) {
            tracing::warn!(folder = %folder.display(), "surveillance impossible : {e}");
        }
    }
    Ok(WatchHandle {
        _debouncer: debouncer,
    })
}

/// Creations and renames *to* a name; for a rename pair, the new name.
fn appeared_paths(kind: &EventKind, paths: &[PathBuf]) -> Vec<PathBuf> {
    match kind {
        EventKind::Create(_) => paths.to_vec(),
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            paths.first().cloned().into_iter().collect()
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            paths.get(1).cloned().into_iter().collect()
        }
        _ => vec![],
    }
}
