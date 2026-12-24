//! Folder watching (spec §6.1-1): `notify` with a 500 ms debouncer. Emits every file created in, or renamed into,
//! a watched folder; and, for the rules that ask for it, every file saved again.

use notify_debouncer_full::notify::event::{ModifyKind, RenameMode};
use notify_debouncer_full::notify::{self, EventKind, RecursiveMode};
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, RecommendedCache};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use winflow_core::engine::event_covers;
use winflow_core::paths::{fingerprint, path_key};
use winflow_core::{Rule, Trigger};

const DEBOUNCE: Duration = Duration::from_millis(500);

/// A file the watcher saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEvent {
    pub path: PathBuf,
    /// It was already there, and was saved again.
    pub changed: bool,
}

/// Fingerprints of the files whose changes matter to a rule. Windows also reports an attribute touched by a cloud
/// client or an antivirus as a modification: only a different fingerprint is one.
#[derive(Default)]
pub struct Known {
    triggers: Vec<Trigger>,
    prints: HashMap<String, String>,
}

impl Known {
    /// The files as they are now in the folders of the enabled rules that take changes.
    pub fn of(rules: &[Rule]) -> Known {
        let mut known = Known {
            triggers: rules
                .iter()
                .filter(|r| r.enabled && r.trigger.takes_changes())
                .map(|r| r.trigger.clone())
                .collect(),
            prints: HashMap::new(),
        };
        for trigger in known.triggers.clone() {
            for folder in trigger.folders().0 {
                known.scan(folder);
            }
        }
        known
    }

    fn watches(&self, path: &Path) -> bool {
        self.triggers.iter().any(|t| event_covers(t, path, true))
    }

    /// Notes every file of `dir` some rule covers, at any depth.
    fn scan(&mut self, dir: &Path) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            // `file_type` does not follow links: a linked folder cannot send the walk round in circles.
            match entry.file_type() {
                // A folder is worth entering if a file in it would be covered.
                Ok(kind) if kind.is_dir() => {
                    if self.watches(&path.join("x")) {
                        self.scan(&path);
                    }
                }
                Ok(_) => {
                    self.note(&path);
                }
                Err(_) => {}
            }
        }
    }

    /// Takes the file as it is now; `true` if that is not what was known.
    fn note(&mut self, path: &Path) -> bool {
        if !self.watches(path) {
            return false;
        }
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => {
                let print = fingerprint(&meta);
                self.prints.insert(path_key(path), print.clone()) != Some(print)
            }
            _ => false,
        }
    }
}

/// Folders of the enabled rules, deduplicated; recursive if at least one rule is. Missing folders are skipped.
pub fn watched_folders(rules: &[Rule]) -> Vec<(PathBuf, bool)> {
    let mut folders: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for rule in rules.iter().filter(|r| r.enabled) {
        let Trigger::FileAppeared {
            folders: watched,
            recursive,
            ..
        } = &rule.trigger
        else {
            continue;
        };
        for folder in watched {
            if !folder.is_dir() {
                tracing::warn!(folder = %folder.display(), rule = %rule.name, "dossier surveillé introuvable");
                continue;
            }
            *folders.entry(folder.clone()).or_insert(false) |= *recursive;
        }
    }
    folders.into_iter().collect()
}

/// Watching stops when this is dropped.
pub struct WatchHandle {
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
}

pub fn start_watching(
    folders: &[(PathBuf, bool)],
    mut known: Known,
    tx: UnboundedSender<FileEvent>,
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
                                known.note(&path);
                                let _ = tx.send(FileEvent {
                                    path,
                                    changed: false,
                                });
                            } else if path.is_dir() {
                                known.scan(&path);
                            }
                        }
                        if matches!(
                            event.kind,
                            EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_))
                        ) {
                            for path in event.paths.iter().filter(|p| known.note(p)) {
                                let _ = tx.send(FileEvent {
                                    path: path.clone(),
                                    changed: true,
                                });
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
