//! Reconciliation of an interrupted step (spec §6.6.5): decide from the disk state alone whether the step
//! is finished or must be redone, without ever losing a file. In doubt, redo (a duplicate is acceptable).

use crate::actions::{ActionError, StepOutcome};
use crate::journal::{IntentPhase, StepIntent};
use crate::model::Action;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reconciled {
    /// Run the step again (a new candidate name is chosen).
    Redo,
    /// The step had completed; the cleanups are done.
    Done(StepOutcome),
    /// The input is gone and nothing else explains it: "Le fichier n'existe plus".
    SourceMissing(PathBuf),
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn remove_if_exists(p: &Path) -> io::Result<()> {
    match fs::remove_file(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn remove_partial(i: &StepIntent) -> io::Result<()> {
    match &i.partial {
        Some(p) => remove_if_exists(p),
        None => Ok(()),
    }
}

fn done(output: &Path, target: &Path) -> Reconciled {
    Reconciled::Done(StepOutcome {
        output: output.to_path_buf(),
        produced: vec![target.to_path_buf()],
    })
}

/// Same size, then same bytes, compared in 64 KiB blocks.
pub fn identical(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut fa, mut fb) = (File::open(a)?, File::open(b)?);
    if fa.metadata()?.len() != fb.metadata()?.len() {
        return Ok(false);
    }
    let mut ba = vec![0u8; 64 * 1024];
    let mut bb = vec![0u8; 64 * 1024];
    loop {
        let na = fill(&mut fa, &mut ba)?;
        let nb = fill(&mut fb, &mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

fn fill(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Applies the §6.6.5 table to the interrupted step, including its cleanups.
pub fn reconcile(intent: &StepIntent) -> Result<Reconciled, ActionError> {
    let (i, t) = (intent.input.as_path(), intent.target.as_path());
    let (i_there, t_there) = (exists(i), exists(t));
    match &intent.action {
        Action::Rename { .. } | Action::Move { .. } => match (i_there, t_there) {
            (true, false) => {
                remove_partial(intent)?;
                Ok(Reconciled::Redo)
            }
            (false, true) => {
                remove_partial(intent)?;
                Ok(done(t, t))
            }
            (true, true) => {
                let same = identical(i, t)?;
                remove_partial(intent)?;
                if same {
                    remove_if_exists(i)?;
                    Ok(done(t, t))
                } else {
                    Ok(Reconciled::Redo)
                }
            }
            // P is kept: it may be the only copy.
            (false, false) => Ok(Reconciled::SourceMissing(i.to_path_buf())),
        },
        Action::Copy { .. } => {
            if !i_there {
                return Ok(Reconciled::SourceMissing(i.to_path_buf()));
            }
            let finished = t_there && identical(i, t)?;
            remove_partial(intent)?;
            Ok(if finished {
                done(i, t)
            } else {
                Reconciled::Redo
            })
        }
        Action::ConvertToPdf { keep_source } => {
            // Without a target there is no PDF in place: never delete the original on that supposition.
            let placed = t_there
                && match intent.phase {
                    IntentPhase::Placed => true,
                    IntentPhase::Planned => match &intent.partial {
                        Some(p) if exists(p) => identical(p, t)?,
                        _ => false,
                    },
                };
            if placed {
                remove_partial(intent)?;
                if !keep_source {
                    remove_if_exists(i)?;
                }
                return Ok(done(t, t));
            }
            if !i_there {
                return Ok(Reconciled::SourceMissing(i.to_path_buf()));
            }
            remove_partial(intent)?;
            Ok(Reconciled::Redo)
        }
        // No intent is ever journaled for Notify; if one shows up, replaying is the safe answer.
        Action::Notify { .. } => Ok(Reconciled::Redo),
    }
}
