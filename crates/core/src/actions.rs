//! Actions (spec §6.2). Each action receives the current path and returns the path handed to the next one.
//! Invariant: an existing file is never overwritten; a source is only deleted after a successful
//! move or a successful conversion with `keep_source == false`.

use crate::convert::{ConvertError, PdfConverter, CONVERTIBLE_EXTENSIONS};
use crate::model::Action;
use crate::notifier::Notifier;
use crate::paths::{sanitize_file_stem, unique_destination};
use crate::template::{render, TemplateContext, TemplateError};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use ts_rs::TS;

pub struct ActionContext<'a> {
    pub now: DateTime<Local>,
    pub converter: Option<&'a dyn PdfConverter>,
    pub notifier: &'a dyn Notifier,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepOutcome {
    /// Path handed to the next action.
    pub output: PathBuf,
    /// Files this step created (fed to the agent's loop guard).
    pub produced: Vec<PathBuf>,
}

/// An I/O error with what is needed to classify it (spec §6.6.6): kind and OS code, plus the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoFailure {
    pub kind: io::ErrorKind,
    pub os_code: Option<i32>,
    pub message: String,
}

/// Windows codes worth retrying: sharing violation (32), lock violation (33), drive not ready (21),
/// network path not found (53), network name deleted (64), disk full (112), handle disk full (39).
const TRANSIENT_OS_CODES: [i32; 7] = [32, 33, 21, 53, 64, 112, 39];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    SourceMissing(PathBuf),
    Io(IoFailure),
    Template(TemplateError),
    Convert(ConvertError),
    /// The durable step journal could not be written.
    Journal(String),
}

impl ActionError {
    /// Whether retrying later can succeed (spec §6.6.6 table).
    pub fn is_transient(&self) -> bool {
        match self {
            ActionError::Io(f) => {
                f.os_code.is_some_and(|c| TRANSIENT_OS_CODES.contains(&c))
                    || matches!(
                        f.kind,
                        io::ErrorKind::PermissionDenied
                            | io::ErrorKind::StorageFull
                            | io::ErrorKind::ResourceBusy
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    )
            }
            ActionError::Convert(ConvertError::Timeout | ConvertError::Failed(_)) => true,
            ActionError::Journal(_) => true,
            ActionError::Convert(ConvertError::Unsupported(_) | ConvertError::NoConverter)
            | ActionError::Template(_)
            | ActionError::SourceMissing(_) => false,
        }
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActionError::SourceMissing(p) => {
                write!(f, "Le fichier n'existe plus : {}", p.display())
            }
            ActionError::Io(failure) => write!(f, "Erreur de fichier : {}", failure.message),
            ActionError::Template(e) => write!(f, "Gabarit invalide : {e}"),
            ActionError::Convert(e) => write!(f, "{e}"),
            ActionError::Journal(detail) => {
                write!(f, "Écriture du journal impossible : {detail}")
            }
        }
    }
}

impl std::error::Error for ActionError {}

impl From<io::Error> for ActionError {
    fn from(e: io::Error) -> Self {
        ActionError::Io(IoFailure {
            kind: e.kind(),
            os_code: e.raw_os_error(),
            message: e.to_string(),
        })
    }
}

impl From<TemplateError> for ActionError {
    fn from(e: TemplateError) -> Self {
        ActionError::Template(e)
    }
}

impl From<ConvertError> for ActionError {
    fn from(e: ConvertError) -> Self {
        ActionError::Convert(e)
    }
}

/// What an action would do, computed without touching the disk except to check which names are taken.
/// Shared by [`apply`] and the simulation (spec §6.5), so the two can never disagree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlannedStep {
    /// `Action::kind()`.
    pub action: String,
    pub input: PathBuf,
    /// Where the effect lands: new name, destination, PDF.
    pub target: PathBuf,
    /// Path handed to the next action (spec §6.2: `Copy` hands the original on).
    pub next: PathBuf,
    pub note: Option<String>,
}

pub const NOTE_UNCHANGED_NAME: &str = "Nom inchangé";
pub const NOTE_CONVERSION_NOT_RUN: &str = "Conversion non exécutée en simulation";
pub const NOTE_SOURCE_DELETED: &str = "L'original serait supprimé";
pub const NOTE_ALREADY_PDF: &str = "Déjà au format PDF";

/// Pure planning: never writes, and does not require `current` to exist (a later step of a simulated chain
/// receives a path that does not exist yet). `modified` is the original file's modification time.
pub fn plan_action(
    action: &Action,
    current: &Path,
    modified: DateTime<Local>,
    now: DateTime<Local>,
) -> Result<PlannedStep, ActionError> {
    let parts = NameParts::of(current);
    let tctx = TemplateContext {
        stem: parts.stem.clone(),
        ext: parts.ext.clone(),
        now,
        modified,
    };
    let step = |target: PathBuf, next: PathBuf, note: Option<String>| PlannedStep {
        action: action.kind().into(),
        input: current.to_path_buf(),
        target,
        next,
        note,
    };

    Ok(match action {
        Action::Rename { template } => {
            let new_stem = sanitize_file_stem(&render(template, &tctx)?);
            if same_file_name(&parts.file_name_with_stem(&new_stem), &parts.file_name) {
                step(
                    current.to_path_buf(),
                    current.to_path_buf(),
                    Some(NOTE_UNCHANGED_NAME.into()),
                )
            } else {
                let target = unique_destination(parts.dir, &new_stem, parts.ext.as_deref());
                step(target.clone(), target, None)
            }
        }
        Action::Move { destination } => {
            let target = unique_destination(destination, &parts.stem, parts.ext.as_deref());
            step(target.clone(), target, None)
        }
        Action::Copy { destination } => {
            let target = unique_destination(destination, &parts.stem, parts.ext.as_deref());
            step(target, current.to_path_buf(), None)
        }
        Action::ConvertToPdf { keep_source } => {
            let ext = parts.ext.clone().unwrap_or_default().to_lowercase();
            if ext == "pdf" {
                // Already a PDF: nothing to convert, the chain goes on with the same file.
                return Ok(step(
                    current.to_path_buf(),
                    current.to_path_buf(),
                    Some(NOTE_ALREADY_PDF.into()),
                ));
            }
            if !CONVERTIBLE_EXTENSIONS.contains(&ext.as_str()) {
                return Err(ConvertError::Unsupported(ext).into());
            }
            let target = unique_destination(parts.dir, &parts.stem, Some("pdf"));
            let note = if *keep_source {
                NOTE_CONVERSION_NOT_RUN.to_string()
            } else {
                format!("{NOTE_CONVERSION_NOT_RUN} · {NOTE_SOURCE_DELETED}")
            };
            step(target.clone(), target, Some(note))
        }
        Action::Notify { title, body } => {
            let note = format!("{} — {}", render(title, &tctx)?, render(body, &tctx)?);
            step(current.to_path_buf(), current.to_path_buf(), Some(note))
        }
    })
}

pub fn apply(
    action: &Action,
    current: &Path,
    ctx: &ActionContext,
) -> Result<StepOutcome, ActionError> {
    apply_with(action, current, ctx, &|_| {})
}

/// Like [`apply`], and calls `on_target` with every path it is about to create, *before* creating it,
/// so the agent's loop guard knows the engine's own output before the watcher reports it.
pub fn apply_with(
    action: &Action,
    current: &Path,
    ctx: &ActionContext,
    on_target: &dyn Fn(&Path),
) -> Result<StepOutcome, ActionError> {
    if !current.is_file() {
        return Err(ActionError::SourceMissing(current.to_path_buf()));
    }
    let modified = modified_time(current, ctx.now);
    let plan = plan_action(action, current, modified, ctx.now)?;
    let parts = NameParts::of(current);
    let placed = |dst: PathBuf, keeps_current: bool| StepOutcome {
        output: if keeps_current {
            current.to_path_buf()
        } else {
            dst.clone()
        },
        produced: vec![dst],
    };

    match action {
        Action::Rename { .. } => {
            if plan.target == current {
                return Ok(StepOutcome {
                    output: plan.next,
                    produced: vec![],
                });
            }
            let stem = file_stem_of(&plan.target);
            let dst = place(parts.dir, &stem, parts.ext.as_deref(), on_target, |d| {
                move_file(current, d)
            })?;
            Ok(placed(dst, false))
        }
        Action::Move { destination } => {
            fs::create_dir_all(destination)?;
            let dst = place(
                destination,
                &parts.stem,
                parts.ext.as_deref(),
                on_target,
                |d| move_file(current, d),
            )?;
            Ok(placed(dst, false))
        }
        Action::Copy { destination } => {
            fs::create_dir_all(destination)?;
            let dst = place(
                destination,
                &parts.stem,
                parts.ext.as_deref(),
                on_target,
                |d| copy_no_clobber(current, d),
            )?;
            Ok(placed(dst, true))
        }
        Action::ConvertToPdf { keep_source } => {
            if plan.target == current {
                return Ok(StepOutcome {
                    output: plan.next,
                    produced: vec![],
                });
            }
            let converter = ctx.converter.ok_or(ConvertError::NoConverter)?;
            // Never convert inside the watched folder: the converter's output would trigger rules.
            let work = tempfile::tempdir()?;
            let pdf = converter.convert(current, work.path())?;
            // The name is chosen only now: another run may have taken it during the conversion.
            let dst = place(parts.dir, &parts.stem, Some("pdf"), on_target, |d| {
                move_file(&pdf, d)
            })?;
            if !keep_source {
                fs::remove_file(current)?;
            }
            Ok(placed(dst, false))
        }
        Action::Notify { title, body } => {
            let tctx = TemplateContext {
                stem: parts.stem,
                ext: parts.ext,
                now: ctx.now,
                modified,
            };
            ctx.notifier
                .notify(&render(title, &tctx)?, &render(body, &tctx)?);
            Ok(StepOutcome {
                output: plan.next,
                produced: vec![],
            })
        }
    }
}

/// Puts a file at the first free `dir/stem[ (n)].ext` using `op`, which must fail with `AlreadyExists`
/// instead of replacing a file. Another process taking the name between the check and the write only
/// moves us to the next number: an existing file is never overwritten (spec §6.2).
fn place(
    dir: &Path,
    stem: &str,
    ext: Option<&str>,
    on_target: &dyn Fn(&Path),
    op: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    const ATTEMPTS: usize = 1000;
    let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "aucun nom libre");
    for _ in 0..ATTEMPTS {
        let dst = unique_destination(dir, stem, ext);
        on_target(&dst);
        match op(&dst) {
            Ok(()) => return Ok(dst),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

fn file_stem_of(path: &Path) -> String {
    lossy(path.file_stem())
}

/// Moves `src` to `dst` without ever replacing `dst` (`AlreadyExists` if it exists).
/// Same volume: hard link then unlink. Otherwise (other volume, FAT/exFAT…): copy, then delete the source
/// only once the copy succeeded.
pub fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::hard_link(src, dst) {
        Ok(()) => fs::remove_file(src),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => copy_then_remove(src, dst),
    }
}

/// Copies without replacing `dst`, then deletes the source. A failed copy leaves no partial file.
pub fn copy_then_remove(src: &Path, dst: &Path) -> io::Result<()> {
    copy_no_clobber(src, dst)?;
    fs::remove_file(src)
}

/// Copies `src` into a file that must not exist yet (`AlreadyExists` otherwise); keeps the modification time.
pub fn copy_no_clobber(src: &Path, dst: &Path) -> io::Result<()> {
    let mut from = fs::File::open(src)?;
    let mut to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)?;
    if let Err(e) = io::copy(&mut from, &mut to) {
        drop(to);
        let _ = fs::remove_file(dst);
        return Err(e);
    }
    if let Ok(modified) = from.metadata().and_then(|m| m.modified()) {
        let _ = to.set_modified(modified);
    }
    Ok(())
}

struct NameParts<'p> {
    dir: &'p Path,
    file_name: String,
    stem: String,
    ext: Option<String>,
}

impl<'p> NameParts<'p> {
    fn of(path: &'p Path) -> NameParts<'p> {
        NameParts {
            dir: path.parent().unwrap_or(Path::new("")),
            file_name: lossy(path.file_name()),
            stem: lossy(path.file_stem()),
            ext: path.extension().map(|e| e.to_string_lossy().into_owned()),
        }
    }

    fn file_name_with_stem(&self, stem: &str) -> String {
        match &self.ext {
            Some(ext) => format!("{stem}.{ext}"),
            None => stem.to_string(),
        }
    }
}

fn lossy(s: Option<&std::ffi::OsStr>) -> String {
    s.map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Last modification time of `path`, or `now` if unavailable.
pub fn modified_time(path: &Path, now: DateTime<Local>) -> DateTime<Local> {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .map(DateTime::<Local>::from)
        .unwrap_or(now)
}

/// File names are case-insensitive on Windows.
fn same_file_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}
