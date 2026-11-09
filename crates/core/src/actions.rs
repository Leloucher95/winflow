//! Actions (spec §6.2). Each action receives the current path and returns the path handed to the next one.
//! Invariant: an existing file is never overwritten; a source is only deleted after a successful
//! move or a successful conversion with `keep_source == false`.

use crate::convert::{ConvertError, PdfConverter, CONVERTIBLE_EXTENSIONS};
use crate::model::Action;
use crate::notifier::Notifier;
use crate::paths::{sanitize_file_stem, unique_destination};
use crate::template::{render, TemplateContext, TemplateError};
use chrono::{DateTime, Local};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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

pub fn apply(
    action: &Action,
    current: &Path,
    ctx: &ActionContext,
) -> Result<StepOutcome, ActionError> {
    if !current.is_file() {
        return Err(ActionError::SourceMissing(current.to_path_buf()));
    }
    let parts = NameParts::of(current);

    match action {
        Action::Rename { template } => {
            let rendered = render(template, &template_context(current, &parts, ctx.now))?;
            let new_stem = sanitize_file_stem(&rendered);
            let new_name = parts.file_name_with_stem(&new_stem);
            if same_file_name(&new_name, &parts.file_name) {
                return Ok(StepOutcome {
                    output: current.to_path_buf(),
                    produced: vec![],
                });
            }
            let dst = unique_destination(parts.dir, &new_stem, parts.ext.as_deref());
            fs::rename(current, &dst)?;
            Ok(StepOutcome {
                output: dst.clone(),
                produced: vec![dst],
            })
        }
        Action::Move { destination } => {
            fs::create_dir_all(destination)?;
            let dst = unique_destination(destination, &parts.stem, parts.ext.as_deref());
            move_file(current, &dst)?;
            Ok(StepOutcome {
                output: dst.clone(),
                produced: vec![dst],
            })
        }
        Action::Copy { destination } => {
            fs::create_dir_all(destination)?;
            let dst = unique_destination(destination, &parts.stem, parts.ext.as_deref());
            fs::copy(current, &dst)?;
            Ok(StepOutcome {
                output: current.to_path_buf(),
                produced: vec![dst],
            })
        }
        Action::ConvertToPdf { keep_source } => {
            let ext = parts.ext.clone().unwrap_or_default().to_lowercase();
            if !CONVERTIBLE_EXTENSIONS.contains(&ext.as_str()) {
                return Err(ConvertError::Unsupported(ext).into());
            }
            let converter = ctx.converter.ok_or(ConvertError::NoConverter)?;
            // Never convert inside the watched folder: the converter's output would trigger rules.
            let work = tempfile::tempdir()?;
            let pdf = converter.convert(current, work.path())?;
            let dst = unique_destination(parts.dir, &parts.stem, Some("pdf"));
            move_file(&pdf, &dst)?;
            if !keep_source {
                fs::remove_file(current)?;
            }
            Ok(StepOutcome {
                output: dst.clone(),
                produced: vec![dst],
            })
        }
        Action::Notify { title, body } => {
            let tctx = template_context(current, &parts, ctx.now);
            ctx.notifier
                .notify(&render(title, &tctx)?, &render(body, &tctx)?);
            Ok(StepOutcome {
                output: current.to_path_buf(),
                produced: vec![],
            })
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

fn template_context(path: &Path, parts: &NameParts, now: DateTime<Local>) -> TemplateContext {
    let modified = fs::metadata(path)
        .and_then(|m| m.modified())
        .map(DateTime::<Local>::from)
        .unwrap_or(now);
    TemplateContext {
        stem: parts.stem.clone(),
        ext: parts.ext.clone(),
        now,
        modified,
    }
}

/// File names are case-insensitive on Windows.
fn same_file_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}
