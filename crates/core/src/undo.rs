//! Undoing one history run: a plan built from the run's steps, an all-or-nothing disk check, then the apply
//! pass (spec 2026-12-04-undo-run).

use crate::engine::StepRecord;
use crate::paths::{fingerprint, path_key};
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
            if let Ok(meta) = std::fs::metadata(path) {
                fingerprints.push((path.to_path_buf(), fingerprint(&meta)));
            }
        }
        UndoData {
            produced: produced.to_vec(),
            fingerprints,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOp {
    /// Move `from` back to `to`, never overwriting.
    Restore { from: PathBuf, to: PathBuf },
    /// Send `path` to the recycle bin; `requires` must still exist (the original of a PDF conversion).
    Trash {
        path: PathBuf,
        requires: Option<PathBuf>,
    },
}

/// The operations that reverse `steps`, last step first. Pure.
pub fn plan(steps: &[StepRecord], data: &UndoData) -> Vec<UndoOp> {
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
            "convertToPdf" => ops.push(UndoOp::Trash {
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

/// Simulates `ops` in order over the disk without touching it; the first problem refuses the whole undo.
pub fn check(ops: &[UndoOp], data: &UndoData) -> Result<(), String> {
    // Paths whose presence an earlier op changed, by `path_key`.
    let mut virt: HashMap<String, bool> = HashMap::new();
    let present = |virt: &HashMap<String, bool>, p: &Path| {
        virt.get(&path_key(p))
            .copied()
            .unwrap_or_else(|| p.exists())
    };
    let modified = |p: &Path| {
        format!(
            "Le fichier a été modifié ou déplacé depuis : {}",
            p.display()
        )
    };
    // A listed path must be unchanged on disk; an unlisted one must have been made present by an earlier op.
    let intact = |virt: &HashMap<String, bool>, p: &Path| -> Result<(), String> {
        if virt.get(&path_key(p)) == Some(&true) {
            return Ok(());
        }
        let key = path_key(p);
        let expected = data.fingerprints.iter().find(|(f, _)| path_key(f) == key);
        match (expected, std::fs::metadata(p)) {
            (Some((_, fp)), Ok(meta)) if *fp == fingerprint(&meta) => Ok(()),
            _ => Err(modified(p)),
        }
    };

    for op in ops {
        match op {
            UndoOp::Restore { from, to } => {
                intact(&virt, from)?;
                if present(&virt, to) {
                    return Err(format!(
                        "L'emplacement d'origine est occupé : {}",
                        to.display()
                    ));
                }
                virt.insert(path_key(from), false);
                virt.insert(path_key(to), true);
            }
            UndoOp::Trash { path, requires } => {
                intact(&virt, path)?;
                if requires.as_ref().is_some_and(|r| !present(&virt, r)) {
                    return Err(
                        "L'original a été supprimé par la conversion PDF : annulation impossible."
                            .into(),
                    );
                }
                virt.insert(path_key(path), false);
            }
        }
    }
    Ok(())
}

/// Runs `ops` in order. On failure returns how many ops were done and the message.
pub fn apply(
    ops: &[UndoOp],
    trash: &dyn Fn(&Path) -> io::Result<()>,
    on_target: &dyn Fn(&Path),
) -> Result<(), (usize, String)> {
    for (done, op) in ops.iter().enumerate() {
        let result = match op {
            UndoOp::Restore { from, to } => {
                on_target(to);
                restore(from, to)
            }
            UndoOp::Trash { path, .. } => trash(path),
        };
        result.map_err(|e| (done, e.to_string()))?;
    }
    Ok(())
}

/// Moves `from` to exactly `to` without ever overwriting: hard link then unlink, else (other volume) a copy
/// into a `create_new` file, `from` removed only once the copy is complete.
fn restore(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => return std::fs::remove_file(from),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    if let Err(e) = io::copy(&mut src, &mut dst) {
        drop(dst);
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    drop(src);
    std::fs::remove_file(from)
}
