//! Undoing one history run: a plan built from the run's steps, an all-or-nothing disk check, then the apply
//! pass (spec 2026-12-04-undo-run).

use crate::engine::StepRecord;
use crate::paths::{fingerprint, fingerprint_path, path_key};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// What a run leaves behind that undo needs: the files it created and their fingerprints at run end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UndoData {
    pub produced: Vec<PathBuf>,
    pub fingerprints: Vec<(PathBuf, String)>,
    /// Fingerprint of the file the run started from, as it was then; `None` in runs older than v0.5.
    #[serde(default)]
    pub source: Option<String>,
}

impl UndoData {
    /// Fingerprints `final_path` and `produced` as they are now (those that exist), once per path.
    pub fn capture(final_path: Option<&Path>, produced: &[PathBuf]) -> UndoData {
        let mut fingerprints: Vec<(PathBuf, String)> = Vec::new();
        for path in final_path
            .into_iter()
            .chain(produced.iter().map(|p| p.as_path()))
        {
            if fingerprints
                .iter()
                .any(|(p, _)| path_key(p) == path_key(path))
            {
                continue;
            }
            if let Ok(fp) = fingerprint_path(path) {
                fingerprints.push((path.to_path_buf(), fp));
            }
        }
        UndoData {
            produced: produced.to_vec(),
            fingerprints,
            source: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOp {
    /// Move `from` back to `to`, never overwriting.
    Restore { from: PathBuf, to: PathBuf },
    /// Send `path` to the recycle bin; `requires` must still exist (the original of a conversion).
    Trash {
        path: PathBuf,
        requires: Option<PathBuf>,
    },
}

/// The operations that reverse `steps`, last step first. Pure.
pub fn plan(steps: &[StepRecord], data: &UndoData) -> Vec<UndoOp> {
    // A script's effects are unknown: nothing in the run can be safely undone.
    if steps
        .iter()
        .any(|s| s.error.is_none() && s.action == "runScript")
    {
        return Vec::new();
    }
    let mut ops = Vec::new();
    for step in steps.iter().rev().filter(|s| s.error.is_none()) {
        let Some(output) = step
            .output
            .as_ref()
            .filter(|o| path_key(o) != path_key(&step.input))
        else {
            continue;
        };
        match step.action.as_str() {
            "rename" | "move" | "changeExtension" => ops.push(UndoOp::Restore {
                from: output.clone(),
                to: step.input.clone(),
            }),
            "convertToPdf" | "compress" => ops.push(UndoOp::Trash {
                path: output.clone(),
                requires: Some(step.input.clone()),
            }),
            _ => {}
        }
    }
    for path in &data.produced {
        let is_output = steps.iter().any(|s| {
            s.output
                .as_ref()
                .is_some_and(|o| path_key(o) == path_key(path))
        });
        if !is_output {
            ops.push(UndoOp::Trash {
                path: path.clone(),
                requires: None,
            });
        }
    }
    ops
}

/// Same length and modification time: what a link or a copy keeps (a copy gets a new creation time).
fn same_content(a: &str, b: &str) -> bool {
    a.rsplit_once(':').map(|(c, _)| c) == b.rsplit_once(':').map(|(c, _)| c)
}

/// Byte-for-byte equal. Guards the only branch that deletes a file: size and time can match by chance
/// (two small files written in the same millisecond).
fn identical(a: &Path, b: &Path) -> bool {
    use std::io::BufRead;
    let (Ok(a), Ok(b)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (mut a, mut b) = (io::BufReader::new(a), io::BufReader::new(b));
    loop {
        let n = match (a.fill_buf(), b.fill_buf()) {
            (Ok(x), Ok(y)) if x.is_empty() || y.is_empty() => return x.is_empty() && y.is_empty(),
            (Ok(x), Ok(y)) => {
                let n = x.len().min(y.len());
                if x[..n] != y[..n] {
                    return false;
                }
                n
            }
            _ => return false,
        };
        a.consume(n);
        b.consume(n);
    }
}

/// Two names of one file (`..`, a short name, a junction): removing one would remove the only copy.
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The first of `later` ops to name `path` is a Restore moving it on.
fn moved_on_later(later: &[UndoOp], path: &Path) -> bool {
    let key = path_key(path);
    let names = |p: &Path| path_key(p) == key;
    later.iter().find_map(|op| match op {
        UndoOp::Restore { from, .. } if names(from) => Some(true),
        UndoOp::Restore { to, .. } if names(to) => Some(false),
        UndoOp::Trash { path, requires }
            if names(path) || requires.as_deref().is_some_and(names) =>
        {
            Some(false)
        }
        _ => None,
    }) == Some(true)
}

/// Fingerprint on disk of a path no earlier op still to do changes.
fn disk_fingerprint(virt: &HashMap<String, bool>, p: &Path) -> Option<String> {
    if virt.contains_key(&path_key(p)) {
        return None;
    }
    fingerprint_path(p).ok()
}

/// Simulates `ops` in order over the disk without touching it; the first problem refuses the whole undo.
/// Ops an interrupted undo already did (fully or but for removing the source) are accepted, so it can resume.
pub fn check(ops: &[UndoOp], data: &UndoData) -> Result<(), String> {
    // Paths whose presence an earlier op still to do changes, by `path_key`.
    let mut virt: HashMap<String, bool> = HashMap::new();
    // Fingerprints of paths an op already done put in place, by `path_key`.
    let mut found: HashMap<String, String> = HashMap::new();
    let present = |virt: &HashMap<String, bool>, p: &Path| {
        virt.get(&path_key(p))
            .copied()
            .unwrap_or_else(|| p.exists())
    };
    let expected = |found: &HashMap<String, String>, p: &Path| {
        let key = path_key(p);
        found.get(&key).cloned().or_else(|| {
            data.fingerprints
                .iter()
                .find(|(f, _)| path_key(f) == key)
                .map(|(_, fp)| fp.clone())
        })
    };
    let modified = |p: &Path| {
        format!(
            "Le fichier a été modifié ou déplacé depuis : {}",
            p.display()
        )
    };
    // A listed path must be unchanged on disk; an unlisted one must have been made present by an earlier op.
    let intact = |virt: &HashMap<String, bool>,
                  found: &HashMap<String, String>,
                  p: &Path|
     -> Result<(), String> {
        if virt.get(&path_key(p)) == Some(&true) {
            return Ok(());
        }
        match (expected(found, p), fingerprint_path(p)) {
            (Some(want), Ok(fp)) if want == fp => Ok(()),
            _ => Err(modified(p)),
        }
    };

    for (i, op) in ops.iter().enumerate() {
        match op {
            UndoOp::Restore { from, to } => {
                let (from_fp, to_fp) = (disk_fingerprint(&virt, from), disk_fingerprint(&virt, to));
                if !present(&virt, from) {
                    // Already done: `to` holds what `from` held.
                    match (expected(&found, from), to_fp) {
                        (Some(want), Some(t))
                            if !virt.contains_key(&path_key(from)) && same_content(&want, &t) =>
                        {
                            found.insert(path_key(to), t);
                            continue;
                        }
                        // Moved on by the next op of the chain too: that op checks the file where it is now
                        // (size and modification time survive renames and moves).
                        (Some(want), None)
                            if !virt.contains_key(&path_key(from))
                                && !virt.contains_key(&path_key(to))
                                && !to.exists()
                                && moved_on_later(&ops[i + 1..], to) =>
                        {
                            found.insert(path_key(to), want);
                            continue;
                        }
                        _ => return Err(modified(from)),
                    }
                }
                intact(&virt, &found, from)?;
                if present(&virt, to) {
                    // Linked or copied, but `from` was not removed: that removal is all that is left.
                    match (from_fp, to_fp) {
                        (Some(f), Some(t))
                            if same_content(&f, &t)
                                && !same_file(from, to)
                                && identical(from, to) =>
                        {
                            virt.insert(path_key(from), false);
                            found.insert(path_key(to), t);
                            continue;
                        }
                        _ => {
                            return Err(format!(
                                "L'emplacement d'origine est occupé : {}",
                                to.display()
                            ))
                        }
                    }
                }
                virt.insert(path_key(from), false);
                virt.insert(path_key(to), true);
            }
            UndoOp::Trash { path, requires } => {
                if !present(&virt, path) {
                    continue; // already in the recycle bin
                }
                intact(&virt, &found, path)?;
                if requires.as_ref().is_some_and(|r| !present(&virt, r)) {
                    return Err("L'original a été supprimé : annulation impossible.".into());
                }
                virt.insert(path_key(path), false);
            }
        }
    }
    Ok(())
}

/// Runs `ops` in order, skipping what an interrupted undo already did. On failure returns how many ops were
/// done and the message.
pub fn apply(
    ops: &[UndoOp],
    trash: &dyn Fn(&Path) -> io::Result<()>,
    on_target: &dyn Fn(&Path),
) -> Result<(), (usize, String)> {
    for (done, op) in ops.iter().enumerate() {
        let result = match op {
            UndoOp::Restore { from, to } => restore(from, to, &ops[done + 1..], on_target),
            UndoOp::Trash { path, .. } if path.exists() => trash(path),
            UndoOp::Trash { .. } => Ok(()),
        };
        result.map_err(|e| (done, e.to_string()))?;
    }
    Ok(())
}

/// Moves `from` back to exactly `to` without ever overwriting (`actions::move_file`: the copy across volumes
/// is flushed before `from` goes, and keeps the modification time).
fn restore(from: &Path, to: &Path, later: &[UndoOp], on_target: &dyn Fn(&Path)) -> io::Result<()> {
    let gone = |r: &io::Result<std::fs::Metadata>| matches!(r, Err(e) if e.kind() == io::ErrorKind::NotFound);
    let (f, t) = (std::fs::metadata(from), std::fs::metadata(to));
    // Done by an interrupted undo, which also moved the file on (`check` vouched for it).
    if gone(&f) && gone(&t) && moved_on_later(later, to) {
        return Ok(());
    }
    match (f, t) {
        // Done by an interrupted undo (`check` vouched for `to`).
        (Err(e), Ok(_)) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        // Linked or copied, `from` not removed yet.
        (Ok(f), Ok(t))
            if same_content(&fingerprint(&f), &fingerprint(&t))
                && !same_file(from, to)
                && identical(from, to) =>
        {
            return std::fs::remove_file(from)
        }
        _ => {}
    }
    on_target(to);
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::actions::move_file(from, to)?;
    // Again once in place: a slow copy can outlast the loop guard's memory of the first call.
    on_target(to);
    Ok(())
}
