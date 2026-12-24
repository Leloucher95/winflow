//! Actions (spec §6.2). Each action receives the current path and returns the path handed to the next one.
//! Invariant: an existing file is never overwritten; a source is only deleted after a successful
//! move or a successful conversion with `keep_source == false`.

use crate::archive;
use crate::convert::{ConvertError, PdfConverter, CONVERTIBLE_EXTENSIONS};
use crate::journal::{partial_path, unique_token, IntentPhase, Journal, NoJournal, StepIntent};
use crate::model::Action;
use crate::notifier::Notifier;
use crate::paths::{fingerprint_path, sanitize_file_stem, unique_destination};
use crate::reconcile::remove_tree;
use crate::script::{ScriptRunner, ERR_SCRIPT_UNAVAILABLE};
use crate::template::{render, TemplateContext, TemplateError};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use ts_rs::TS;

pub struct ActionContext<'a> {
    pub now: DateTime<Local>,
    pub converter: Option<&'a dyn PdfConverter>,
    pub notifier: &'a dyn Notifier,
    /// `None`: a script step fails with "Exécution de script indisponible."
    pub script: Option<&'a dyn ScriptRunner>,
    /// Name of the rule being run, handed to scripts as `WINFLOW_RULE`.
    pub rule_name: &'a str,
}

/// What a rule made from the version before of the same file (`Trigger::replaces`).
pub trait PreviousResult {
    /// Removes that earlier result if it is a version of `dir/stem.ext` nobody touched since. Leaving it there is
    /// always fine: the new one then takes the next free name.
    fn clear(&self, dir: &Path, stem: &str, ext: Option<&str>);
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
    /// The archive is at fault; the text is shown as is. Never retried.
    Archive(String),
    /// The durable step journal could not be written.
    Journal(String),
    /// A script step failed or was interrupted; the text is final and shown as is. Never retried.
    Script(String),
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
            | ActionError::Archive(_)
            | ActionError::Script(_)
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
            ActionError::Archive(message) | ActionError::Script(message) => write!(f, "{message}"),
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
    /// `Action::kind()`, or `branch` for a crossed branch (then the file stays where it is).
    pub action: String,
    pub input: PathBuf,
    /// Where the effect lands: new name, destination, PDF.
    pub target: PathBuf,
    /// Path handed to the next action (spec §6.2: `Copy` hands the original on).
    pub next: PathBuf,
    pub note: Option<String>,
    /// The flow node this step stands for; `None` outside a flow.
    pub node_id: Option<String>,
    /// A crossed branch only: the port taken, and its label.
    pub port: Option<String>,
    pub label: Option<String>,
}

pub const NOTE_UNCHANGED_NAME: &str = "Nom inchangé";
pub const NOTE_CONVERSION_NOT_RUN: &str = "Conversion non exécutée en simulation";
pub const NOTE_SOURCE_DELETED: &str = "L'original serait supprimé";
pub const NOTE_ALREADY_PDF: &str = "Déjà au format PDF";
pub const NOTE_POWER: &str = "Action système programmée";
pub const NOTE_SCRIPT_NOT_RUN: &str = "Script non exécuté en simulation";
pub const NOTE_UNCHANGED_EXTENSION: &str = "Extension inchangée";
pub const NOTE_EXTRACT_NOT_RUN: &str =
    "Extraction non exécutée en simulation · le chemin continue avec l'archive";
pub const NOTE_COMPRESS_NOT_RUN: &str = "Compression non exécutée en simulation";
pub const NOTE_ALREADY_ZIP: &str = "Déjà une archive .zip";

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
        node_id: None,
        port: None,
        label: None,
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
        Action::ChangeExtension { extension } => {
            let same = parts
                .ext
                .as_deref()
                .is_some_and(|e| e.to_lowercase() == extension.to_lowercase());
            if same {
                step(
                    current.to_path_buf(),
                    current.to_path_buf(),
                    Some(NOTE_UNCHANGED_EXTENSION.into()),
                )
            } else {
                let target = unique_destination(parts.dir, &parts.stem, Some(extension));
                step(target.clone(), target, None)
            }
        }
        Action::Extract => {
            if !archive::is_archive(parts.ext.as_deref()) {
                return Err(ActionError::Archive(archive::ERR_NOT_AN_ARCHIVE.into()));
            }
            let target = unique_destination(parts.dir, &sanitize_file_stem(&parts.stem), None);
            step(
                target,
                current.to_path_buf(),
                Some(NOTE_EXTRACT_NOT_RUN.into()),
            )
        }
        Action::Compress { keep_source } => {
            if parts
                .ext
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            {
                return Ok(step(
                    current.to_path_buf(),
                    current.to_path_buf(),
                    Some(NOTE_ALREADY_ZIP.into()),
                ));
            }
            let target = unique_destination(parts.dir, &parts.stem, Some("zip"));
            let note = if *keep_source {
                NOTE_COMPRESS_NOT_RUN.to_string()
            } else {
                format!("{NOTE_COMPRESS_NOT_RUN} · {NOTE_SOURCE_DELETED}")
            };
            step(target.clone(), target, Some(note))
        }
        Action::Notify { title, body } => {
            let note = format!("{} — {}", render(title, &tctx)?, render(body, &tctx)?);
            step(current.to_path_buf(), current.to_path_buf(), Some(note))
        }
        Action::Power { .. } => step(
            current.to_path_buf(),
            current.to_path_buf(),
            Some(NOTE_POWER.into()),
        ),
        Action::RunScript { .. } => step(
            current.to_path_buf(),
            current.to_path_buf(),
            Some(NOTE_SCRIPT_NOT_RUN.into()),
        ),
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
    let token = unique_token();
    apply_step(
        action,
        current,
        ctx,
        &StepEnv {
            index: 0,
            node_id: None,
            token: &token,
            journal: &NoJournal,
            previous: None,
            on_target,
        },
    )
}

/// Where a step runs: its index in the chain, the job token naming its work file, and the journal that
/// records its intents (spec §6.6.5).
pub struct StepEnv<'a> {
    pub index: usize,
    /// The flow node being run, copied into its intents.
    pub node_id: Option<&'a str>,
    pub token: &'a str,
    pub journal: &'a dyn Journal,
    /// Frees the names taken by what the rule made from the version before; `None`: nothing is ever replaced.
    pub previous: Option<&'a dyn PreviousResult>,
    /// Called with every candidate name, before it is journaled and created (see [`apply_with`]).
    pub on_target: &'a dyn Fn(&Path),
}

/// Runs one action as step `env.index` of a chain. Before any candidate name (or the work file) is created,
/// the intent is journaled; a journal error stops the step with no further disk change. Byte copies go
/// through a `.partial` work file, so no truncated file ever carries a real name (spec §6.2).
pub fn apply_step(
    action: &Action,
    current: &Path,
    ctx: &ActionContext,
    env: &StepEnv,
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
    // Every step that creates a file records its work file, even when a hard link makes it unneeded:
    // whether the link works (same volume, NTFS) is only known once it has been tried.
    let intent_in = |dir: &Path| StepIntent {
        index: env.index,
        node_id: env.node_id.map(Into::into),
        action: action.clone(),
        input: current.to_path_buf(),
        target: PathBuf::new(),
        partial: Some(partial_path(dir, env.token, env.index)),
        phase: IntentPhase::Planned,
        made_from: None,
    };

    match action {
        Action::Rename { template } => {
            if plan.target == current {
                return Ok(StepOutcome {
                    output: plan.next,
                    produced: vec![],
                });
            }
            // Without the number the plan may have added: `place` finds the free name, or frees it.
            let tctx = TemplateContext {
                stem: parts.stem.clone(),
                ext: parts.ext.clone(),
                now: ctx.now,
                modified,
            };
            let stem = sanitize_file_stem(&render(template, &tctx)?);
            let intent = intent_in(parts.dir);
            let dst = place_moving(
                current,
                parts.dir,
                &stem,
                parts.ext.as_deref(),
                env,
                &intent,
            )?;
            Ok(placed(dst, false))
        }
        Action::ChangeExtension { extension } => {
            if plan.target == current {
                return Ok(StepOutcome {
                    output: plan.next,
                    produced: vec![],
                });
            }
            let intent = intent_in(parts.dir);
            let dst = place_moving(
                current,
                parts.dir,
                &parts.stem,
                Some(extension),
                env,
                &intent,
            )?;
            Ok(placed(dst, false))
        }
        Action::Move { destination } => {
            let intent = intent_in(destination);
            let dst = place_moving(
                current,
                destination,
                &parts.stem,
                parts.ext.as_deref(),
                env,
                &intent,
            )?;
            Ok(placed(dst, false))
        }
        Action::Copy { destination } => {
            let intent = intent_in(destination);
            let mut work = WorkFile::new(destination, env);
            if env.previous.is_some() {
                // The new version is ready before the old one goes.
                work.prepare(env, &intent, &plan.target, |to| {
                    fs::create_dir_all(destination)?;
                    Ok(copy_no_clobber(current, to)?)
                })?;
            }
            let result = place(
                destination,
                &parts.stem,
                parts.ext.as_deref(),
                env,
                &intent,
                |d| {
                    fs::create_dir_all(destination)?;
                    work.fill(current)?;
                    work.place_at(d)
                },
            );
            let dst = work.settle(result)?;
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
            let made_from = fingerprint_path(current)?;
            // Never convert inside the watched folder: the converter's output would trigger rules.
            let temp = tempfile::tempdir()?;
            let pdf = converter.convert(current, temp.path())?;
            if !keep_source {
                unchanged(current, &made_from)?;
            }
            // The name is chosen only now: another run may have taken it during the conversion.
            let intent = StepIntent {
                made_from: Some(made_from.clone()),
                ..intent_in(parts.dir)
            };
            let work = WorkFile::new(parts.dir, env);
            let dst = place_result(&parts, "pdf", env, intent, work, Some(&pdf))?;
            if !keep_source {
                unchanged(current, &made_from)?;
                fs::remove_file(current)?;
            }
            Ok(placed(dst, false))
        }
        Action::Compress { keep_source } => {
            if plan.target == current {
                return Ok(StepOutcome {
                    output: plan.next,
                    produced: vec![],
                });
            }
            let intent = intent_in(parts.dir);
            let mut work = WorkFile::new(parts.dir, env);
            let made_from = fingerprint_path(current)?;
            work.prepare(env, &intent, &plan.target, |to| {
                archive::compress(current, to)?;
                // Read back before the only other copy goes.
                if !keep_source && !archive::holds(to, current)? {
                    return Err(ActionError::Archive(archive::ERR_NOT_THE_SAME.into()));
                }
                Ok(())
            })?;
            let dst = place_result(&parts, "zip", env, intent, work, None)?;
            if !keep_source {
                unchanged(current, &made_from)?;
                fs::remove_file(current)?;
            }
            Ok(placed(dst, false))
        }
        Action::Extract => {
            let intent = intent_in(parts.dir);
            let dst = extract_beside(current, &parts, &plan.target, env, &intent)?;
            Ok(placed(dst, true))
        }
        Action::Power { .. } => Ok(StepOutcome {
            output: plan.next,
            produced: vec![],
        }),
        Action::RunScript {
            script,
            timeout_secs,
        } => {
            let runner = ctx
                .script
                .ok_or_else(|| ActionError::Script(ERR_SCRIPT_UNAVAILABLE.into()))?;
            // A script has side effects we cannot reconcile: record the start, and never run it twice.
            env.journal
                .intent(&StepIntent {
                    index: env.index,
                    node_id: env.node_id.map(Into::into),
                    action: action.clone(),
                    input: current.to_path_buf(),
                    target: PathBuf::new(),
                    partial: None,
                    phase: IntentPhase::Planned,
                    made_from: None,
                })
                .map_err(ActionError::Journal)?;
            runner
                .run(
                    script,
                    Some(current),
                    ctx.rule_name,
                    Duration::from_secs(u64::from(*timeout_secs)),
                )
                .map_err(ActionError::Script)?;
            Ok(StepOutcome {
                output: plan.next,
                produced: vec![],
            })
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

/// An original about to be deleted must still be the one the result was made from. Otherwise the step is tried again,
/// on what it has become.
fn unchanged(original: &Path, made_from: &str) -> Result<(), ActionError> {
    if fingerprint_path(original)? == made_from {
        return Ok(());
    }
    Err(ConvertError::Failed("Le fichier a été modifié pendant son traitement.".into()).into())
}

/// Places a converted file, `stem.ext` beside the original, from its work file (made from `made` if it is not
/// ready yet). Once it returns, the original may be deleted.
fn place_result(
    parts: &NameParts,
    ext: &str,
    env: &StepEnv,
    intent: StepIntent,
    mut work: WorkFile,
    made: Option<&Path>,
) -> Result<PathBuf, ActionError> {
    if let (Some(made), Some(_)) = (made, env.previous) {
        let free = unique_destination(parts.dir, &parts.stem, Some(ext));
        work.prepare(env, &intent, &free, |to| Ok(copy_no_clobber(made, to)?))?;
    }
    let result = place(parts.dir, &parts.stem, Some(ext), env, &intent, |d| {
        if let Some(made) = made {
            work.fill(made)?;
        }
        work.place_at(d)
    });
    let dst = match result {
        Ok(dst) => dst,
        Err(e) => {
            work.discard();
            return Err(e);
        }
    };
    // On failure the placed result and the work file stay: reconciliation treats a planned intent
    // whose work file and target are identical as placed (spec §6.6.5).
    env.journal
        .placed(&StepIntent {
            target: dst.clone(),
            phase: IntentPhase::Placed,
            ..intent
        })
        .map_err(ActionError::Journal)?;
    work.remove()?;
    Ok(dst)
}

/// `Extract`: fills a work folder, then gives it the first free name in one go, so that a half-filled folder never
/// carries a real name.
fn extract_beside(
    current: &Path,
    parts: &NameParts,
    planned: &Path,
    env: &StepEnv,
    intent: &StepIntent,
) -> Result<PathBuf, ActionError> {
    let work = partial_path(parts.dir, env.token, env.index);
    let record = |target: &Path, phase| {
        env.journal
            .intent(&StepIntent {
                target: target.to_path_buf(),
                phase,
                ..intent.clone()
            })
            .map_err(ActionError::Journal)
    };
    record(planned, IntentPhase::Planned)?;
    remove_tree(&work)?;
    let placed = archive::extract(current, &work).and_then(|()| {
        let stem = sanitize_file_stem(&parts.stem);
        clear_previous(env, parts.dir, &stem, None);
        for _ in 0..ATTEMPTS {
            let dst = unique_destination(parts.dir, &stem, None);
            (env.on_target)(&dst);
            record(&dst, IntentPhase::Filled)?;
            match rename_folder(&work, &dst) {
                Ok(()) => return Ok(dst),
                // Taken since it was chosen.
                Err(_) if dst.exists() => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "aucun nom libre").into())
    });
    // Planned again first: a full folder that is gone would mean « renamed » to the next attempt.
    if placed.is_err() && record(planned, IntentPhase::Planned).is_ok() {
        let _ = remove_tree(&work);
    }
    placed
}

/// Renames a folder to a name nothing has yet. `fs::rename` replaces a *file* of that name on Windows.
#[cfg(windows)]
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    // As `fs::rename` does: without the prefix, a path stops at 260 characters.
    let wide = |p: &Path| -> io::Result<Vec<u16>> {
        let full = std::path::absolute(p)?.into_os_string();
        let text = full.to_string_lossy();
        let mut long = std::ffi::OsString::new();
        if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
            long.push(&full);
        } else if let Some(share) = text.strip_prefix(r"\\") {
            long.push(r"\\?\UNC\");
            long.push(share);
        } else {
            long.push(r"\\?\");
            long.push(&full);
        }
        Ok(long.encode_wide().chain([0]).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both are NUL-terminated and outlive the call.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(from.as_ptr(), to.as_ptr(), 0)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Elsewhere a folder never replaces a file.
#[cfg(not(windows))]
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// An antivirus often still reads the files just written: a few quick tries before giving up.
fn rename_folder(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match rename_new(from, to) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tries < 10 && !to.exists() => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

/// `Rename` and `Move`: hard link `current → dst` then unlink `current`. Where links are unavailable (other
/// volume, FAT/exFAT…), the bytes go through the work file; the source is deleted only once placed.
fn place_moving(
    current: &Path,
    dir: &Path,
    stem: &str,
    ext: Option<&str>,
    env: &StepEnv,
    intent: &StepIntent,
) -> Result<PathBuf, ActionError> {
    let mut work = WorkFile::new(dir, env);
    if env.previous.is_some() {
        // On this volume before the version before goes.
        let free = unique_destination(dir, stem, ext);
        work.prepare(env, intent, &free, |to| {
            fs::create_dir_all(dir)?;
            fs::hard_link(current, to).or_else(|_| copy_no_clobber(current, to))?;
            Ok(())
        })?;
    }
    let result = place(dir, stem, ext, env, intent, |d| {
        fs::create_dir_all(dir)?;
        match fs::hard_link(current, d) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(_) => {
                work.fill(current)?;
                work.place_at(d)
            }
        }
    });
    let dst = work.settle(result)?;
    fs::remove_file(current)?;
    Ok(dst)
}

fn clear_previous(env: &StepEnv, dir: &Path, stem: &str, ext: Option<&str>) {
    if let Some(previous) = env.previous {
        previous.clear(dir, stem, ext);
    }
}

/// Names tried before giving up.
const ATTEMPTS: usize = 1000;

/// Puts a file at the first free `dir/stem[ (n)].ext` using `op`, which returns `Ok(false)` when the name
/// is taken instead of replacing a file. Another process taking the name between the check and the write
/// only moves us to the next number: an existing file is never overwritten (spec §6.2). Every error of
/// `op` (an `AlreadyExists` from creating the folder or the work file included) stops at once. Each
/// candidate is reported to `on_target`, then journaled as `intent` with that target, before `op` runs.
fn place(
    dir: &Path,
    stem: &str,
    ext: Option<&str>,
    env: &StepEnv,
    intent: &StepIntent,
    mut op: impl FnMut(&Path) -> io::Result<bool>,
) -> Result<PathBuf, ActionError> {
    clear_previous(env, dir, stem, ext);
    for _ in 0..ATTEMPTS {
        let dst = unique_destination(dir, stem, ext);
        (env.on_target)(&dst);
        env.journal
            .intent(&StepIntent {
                target: dst.clone(),
                ..intent.clone()
            })
            .map_err(ActionError::Journal)?;
        if op(&dst)? {
            return Ok(dst);
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "aucun nom libre").into())
}

/// The result of the operation that creates the final name: `Ok(false)` when the name was taken.
fn taken_is_false(result: io::Result<()>) -> io::Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// The step's `.partial` work file (spec §6.2): bytes are copied there, then placed under the final name.
struct WorkFile {
    path: PathBuf,
    /// Whether this step created the file (and so must remove it).
    created: bool,
}

impl WorkFile {
    /// The work file of `env`'s step in `dir`, the target's folder (the path its intents record).
    fn new(dir: &Path, env: &StepEnv) -> WorkFile {
        WorkFile {
            path: partial_path(dir, env.token, env.index),
            created: false,
        }
    }

    /// Copies `src` into the work file, once; a leftover from an interrupted run is removed first.
    fn fill(&mut self, src: &Path) -> io::Result<()> {
        if self.created {
            return Ok(());
        }
        self.remove_leftover()?;
        // Flushed by `copy_no_clobber`: the work file is then linked to a final name and, for a move, the
        // source deleted; unflushed bytes could be lost by a power cut that keeps the link and the deletion.
        copy_no_clobber(src, &self.path)?;
        self.created = true;
        Ok(())
    }

    fn remove_leftover(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Journals the step as planned for `target` (a free name), then has `make` create the work file: its bytes are
    /// ready before any name is taken, or freed.
    fn prepare(
        &mut self,
        env: &StepEnv,
        intent: &StepIntent,
        target: &Path,
        make: impl FnOnce(&Path) -> Result<(), ActionError>,
    ) -> Result<(), ActionError> {
        env.journal
            .intent(&StepIntent {
                target: target.to_path_buf(),
                ..intent.clone()
            })
            .map_err(ActionError::Journal)?;
        self.remove_leftover()?;
        self.created = true;
        make(&self.path).inspect_err(|_| self.discard())
    }

    /// Places the work file at `dst` without replacing anything: hard link, or an exclusive copy where
    /// links are unavailable. `Ok(false)` when `dst` is taken.
    fn place_at(&self, dst: &Path) -> io::Result<bool> {
        match fs::hard_link(&self.path, dst) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            // No links: an exclusive copy, flushed by `copy_no_clobber` before the source may be deleted.
            Err(_) => taken_is_false(copy_no_clobber(&self.path, dst)),
        }
    }

    fn remove(&mut self) -> io::Result<()> {
        if self.created {
            fs::remove_file(&self.path)?;
            self.created = false;
        }
        Ok(())
    }

    /// Best-effort removal on an error path (the original error is the one worth reporting).
    fn discard(&mut self) {
        let _ = self.remove();
    }

    /// After placing: removes the work file, whatever the outcome.
    fn settle(&mut self, result: Result<PathBuf, ActionError>) -> Result<PathBuf, ActionError> {
        match result {
            Ok(dst) => {
                self.remove()?;
                Ok(dst)
            }
            Err(e) => {
                self.discard();
                Err(e)
            }
        }
    }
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
    // The copy is flushed before the source is deleted (see `copy_no_clobber`).
    copy_no_clobber(src, dst)?;
    fs::remove_file(src)
}

/// Copies `src` into a file that must not exist yet (`AlreadyExists` otherwise); keeps the modification time.
/// The copy is flushed to the disk (`sync_all`) before returning: every caller then links it to a final name
/// or deletes a source, and after a power cut the file system may keep that link or deletion yet lose bytes
/// that were never flushed (spec §6.2, §6.6.1). The data is flushed *before* the modification time is set:
/// a copy showing the source's size and time must hold its bytes, since a resumed undo trusts exactly that.
/// A failed copy or flush leaves no file behind.
pub fn copy_no_clobber(src: &Path, dst: &Path) -> io::Result<()> {
    let mut from = fs::File::open(src)?;
    let mut to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)?;
    let copied = io::copy(&mut from, &mut to).and_then(|_| to.sync_all());
    let result = copied.and_then(|()| {
        if let Ok(modified) = from.metadata().and_then(|m| m.modified()) {
            let _ = to.set_modified(modified);
        }
        to.sync_all()
    });
    if result.is_err() {
        drop(to);
        let _ = fs::remove_file(dst);
    }
    result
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
