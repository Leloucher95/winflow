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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    SourceMissing(PathBuf),
    Io(String),
    Template(TemplateError),
    Convert(ConvertError),
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActionError::SourceMissing(p) => {
                write!(f, "Le fichier n'existe plus : {}", p.display())
            }
            ActionError::Io(detail) => write!(f, "Erreur de fichier : {detail}"),
            ActionError::Template(e) => write!(f, "Gabarit invalide : {e}"),
            ActionError::Convert(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ActionError {}

impl From<io::Error> for ActionError {
    fn from(e: io::Error) -> Self {
        ActionError::Io(e.to_string())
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
    if !current.is_file() {
        return Err(ActionError::SourceMissing(current.to_path_buf()));
    }
    let modified = modified_time(current, ctx.now);
    let plan = plan_action(action, current, modified, ctx.now)?;
    let done = |produced: Vec<PathBuf>| StepOutcome {
        output: plan.next.clone(),
        produced,
    };

    match action {
        Action::Rename { .. } => {
            if plan.target == current {
                return Ok(done(vec![]));
            }
            fs::rename(current, &plan.target)?;
            Ok(done(vec![plan.target.clone()]))
        }
        Action::Move { destination } => {
            fs::create_dir_all(destination)?;
            move_file(current, &plan.target)?;
            Ok(done(vec![plan.target.clone()]))
        }
        Action::Copy { destination } => {
            fs::create_dir_all(destination)?;
            fs::copy(current, &plan.target)?;
            Ok(done(vec![plan.target.clone()]))
        }
        Action::ConvertToPdf { keep_source } => {
            let converter = ctx.converter.ok_or(ConvertError::NoConverter)?;
            // Never convert inside the watched folder: the converter's output would trigger rules.
            let work = tempfile::tempdir()?;
            let pdf = converter.convert(current, work.path())?;
            move_file(&pdf, &plan.target)?;
            if !keep_source {
                fs::remove_file(current)?;
            }
            Ok(done(vec![plan.target.clone()]))
        }
        Action::Notify { title, body } => {
            let parts = NameParts::of(current);
            let tctx = TemplateContext {
                stem: parts.stem,
                ext: parts.ext,
                now: ctx.now,
                modified,
            };
            ctx.notifier
                .notify(&render(title, &tctx)?, &render(body, &tctx)?);
            Ok(done(vec![]))
        }
    }
}

/// `fs::rename`, falling back to copy + delete when the destination is on another volume.
pub fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_then_remove(src, dst),
        other => other,
    }
}

/// Copies, then deletes the source only once the copy succeeded. A failed copy leaves no partial file.
pub fn copy_then_remove(src: &Path, dst: &Path) -> io::Result<()> {
    if let Err(e) = fs::copy(src, dst) {
        let _ = fs::remove_file(dst);
        return Err(e);
    }
    fs::remove_file(src)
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
