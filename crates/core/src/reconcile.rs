//! Reconciliation of an interrupted step (spec §6.6.5): decide from the disk state alone whether the step
//! is finished or must be redone, without ever losing a file. In doubt, redo (a duplicate is acceptable).

use crate::actions::{ActionError, StepOutcome};
use crate::journal::{IntentPhase, StepIntent};
use crate::model::Action;
use crate::script::ERR_SCRIPT_INTERRUPTED;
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

/// Only `NotFound` means absent; any other error (access denied...) goes up as an `ActionError::Io`
/// instead of being mistaken for a missing file. Some unreachable-share codes (Windows 53, 64) are
/// reported by std as `NotFound`: those are transient (§6.6.6), so they go up too.
fn presence<T>(r: io::Result<T>) -> Result<bool, ActionError> {
    match r {
        Ok(_) => Ok(true),
        Err(e) => {
            let not_found = e.kind() == io::ErrorKind::NotFound;
            let err = ActionError::from(e);
            if not_found && !err.is_transient() {
                Ok(false)
            } else {
                Err(err)
            }
        }
    }
}

fn exists(p: &Path) -> Result<bool, ActionError> {
    presence(fs::symlink_metadata(p))
}

fn remove_if_exists(p: &Path) -> io::Result<()> {
    match fs::remove_file(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn remove_partial(i: &StepIntent) -> io::Result<()> {
    match &i.partial {
        Some(p) if i.action == Action::Extract => remove_tree(p),
        Some(p) => remove_if_exists(p),
        None => Ok(()),
    }
}

/// Removes a work folder, if it is there.
pub(crate) fn remove_tree(p: &Path) -> io::Result<()> {
    match fs::remove_dir_all(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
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

/// Fills `buf`, short only at the end.
pub(crate) fn fill(f: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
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

/// Whether the original is still what the result in place was made from.
fn still_the_same(intent: &StepIntent) -> Result<bool, ActionError> {
    let (original, result) = (&intent.input, &intent.target);
    if matches!(intent.action, Action::Compress { .. }) {
        return match crate::archive::holds(result, original) {
            Err(ActionError::Archive(_)) => Ok(false),
            held => held,
        };
    }
    if let Some(print) = &intent.made_from {
        return Ok(crate::paths::fingerprint_path(original)? == *print);
    }
    // Begun by an older version: at least, not saved since.
    let saved = |p: &Path| fs::metadata(p).and_then(|m| m.modified());
    Ok(saved(original)? <= saved(result)?)
}

/// Applies the §6.6.5 table to the interrupted step, including its cleanups.
pub fn reconcile(intent: &StepIntent) -> Result<Reconciled, ActionError> {
    // A script may have run, wholly or in part: never replay it, whatever the disk looks like.
    if matches!(intent.action, Action::RunScript { .. }) {
        return Err(ActionError::Script(ERR_SCRIPT_INTERRUPTED.into()));
    }
    let (i, t) = (intent.input.as_path(), intent.target.as_path());
    let (i_there, t_there) = (exists(i)?, exists(t)?);
    match &intent.action {
        Action::Rename { .. } | Action::Move { .. } | Action::ChangeExtension { .. } => {
            match (i_there, t_there) {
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
            }
        }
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
        Action::Extract => {
            // Named in one go, once full: the work folder is gone only if that was done.
            let unpacked = intent.phase == IntentPhase::Filled
                && t_there
                && match &intent.partial {
                    Some(p) => !exists(p)?,
                    None => false,
                };
            if unpacked {
                return Ok(done(i, t));
            }
            remove_partial(intent)?;
            Ok(if i_there {
                Reconciled::Redo
            } else {
                Reconciled::SourceMissing(i.to_path_buf())
            })
        }
        Action::ConvertToPdf { keep_source } | Action::Compress { keep_source } => {
            // Without a target there is no PDF in place: never delete the original on that supposition.
            let placed = t_there
                && match intent.phase {
                    IntentPhase::Placed => true,
                    _ => match &intent.partial {
                        Some(p) if exists(p)? => identical(p, t)?,
                        _ => false,
                    },
                };
            // Changed since (it could not be deleted at once): its new content is nowhere else.
            if placed && !keep_source && i_there && !still_the_same(intent)? {
                remove_partial(intent)?;
                return Ok(Reconciled::Redo);
            }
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
        // No intent is ever journaled for Notify or Power; if one shows up, replaying is the safe answer.
        Action::Notify { .. } | Action::Power { .. } => Ok(Reconciled::Redo),
        Action::RunScript { .. } => unreachable!("handled before the disk is looked at"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_not_found_means_absent() {
        assert!(presence(Ok(())).unwrap());
        assert!(!presence::<()>(Err(io::ErrorKind::NotFound.into())).unwrap());
        for e in [
            io::Error::from_raw_os_error(53),
            io::Error::from_raw_os_error(21),
            io::Error::from_raw_os_error(64),
            io::ErrorKind::PermissionDenied.into(),
        ] {
            let code = e.raw_os_error();
            match presence::<()>(Err(e)) {
                Err(ActionError::Io(f)) => assert_eq!(f.os_code, code),
                other => panic!("expected Io, got {other:?}"),
            }
        }
    }

    #[test]
    fn missing_parent_directory_is_absent() {
        let d = tempfile::tempdir().unwrap();
        assert!(!exists(&d.path().join("no-such-dir").join("f")).unwrap());
    }

    #[test]
    fn metadata_error_propagates_and_deletes_nothing() {
        // A path through a regular file is not NotFound on most platforms (NotADirectory / os error 267).
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("plain");
        fs::write(&file, "x").unwrap();
        let input = file.join("child");
        let partial = d.path().join("p.partial");
        fs::write(&partial, "x").unwrap();
        let intent = StepIntent {
            index: 0,
            node_id: None,
            action: Action::Move {
                destination: d.path().to_path_buf(),
            },
            input: input.clone(),
            target: d.path().join("out"),
            partial: Some(partial.clone()),
            phase: IntentPhase::Planned,
            made_from: None,
        };
        if exists(&input).is_err() {
            assert!(matches!(reconcile(&intent), Err(ActionError::Io(_))));
            assert!(partial.exists() && file.exists());
        }
    }
}
