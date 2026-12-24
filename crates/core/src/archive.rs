//! `.zip` archives: what they hold, unpacking, packing one file (spec §6.2). An archive comes from anywhere: its
//! names and its declared sizes are never trusted.

use crate::actions::ActionError;
use crate::paths::{sanitize_component, unique_destination};
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Read as archives. By extension, so that a `.docx` (a zip too) is not one.
pub const ARCHIVE_EXTENSIONS: [&str; 2] = ["zip", "cbz"];

const MAX_ENTRIES: usize = 100_000;
/// Names that are one and the same on Windows: finding a free one gets slower each time.
const MAX_DOUBLES: usize = 1_000;
/// An archive may always unpack to this much; beyond it, only up to [`MAX_RATIO`] times its own size.
const ALWAYS_ALLOWED: u64 = 1 << 30;
const MAX_RATIO: u64 = 200;

pub const ERR_NOT_AN_ARCHIVE: &str = "Seules les archives .zip et .cbz peuvent être décompressées.";
pub const ERR_UNREADABLE: &str = "Archive illisible ou abîmée.";
pub const ERR_PASSWORD: &str = "Archive protégée par un mot de passe.";
pub const ERR_METHOD: &str = "Archive compressée avec une méthode que Winflow ne lit pas.";
pub const ERR_ESCAPES: &str = "Archive refusée : un de ses fichiers viserait un autre dossier.";
pub const ERR_TOO_BIG: &str = "Archive refusée : son contenu est démesuré par rapport à sa taille.";
pub const ERR_NOT_THE_SAME: &str =
    "Le .zip relu ne correspond pas au fichier : l'original est conservé.";

pub fn is_archive(extension: Option<&str>) -> bool {
    extension.is_some_and(|e| ARCHIVE_EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

fn refused(message: &str) -> ActionError {
    ActionError::Archive(message.into())
}

/// The system's errors (locked file, full disk…) keep their code, to be retried; the others mean the archive is
/// at fault.
fn read_error(e: io::Error) -> ActionError {
    if e.raw_os_error().is_some() {
        e.into()
    } else {
        refused(ERR_UNREADABLE)
    }
}

fn zip_error(e: ZipError) -> ActionError {
    match e {
        ZipError::Io(e) => read_error(e),
        ZipError::InvalidPassword => refused(ERR_PASSWORD),
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => refused(ERR_PASSWORD),
        ZipError::UnsupportedArchive(_) => refused(ERR_METHOD),
        _ => refused(ERR_UNREADABLE),
    }
}

/// Names of the files `archive` holds, read from its table of contents; `None` when it is not a readable zip. An
/// `Err` is the system's: the file is locked, gone…
pub fn file_names(archive: &Path) -> io::Result<Option<Vec<String>>> {
    match ZipArchive::new(io::BufReader::new(File::open(archive)?)) {
        Ok(zip) => Ok(Some(
            zip.file_names()
                .filter(|n| !is_noise(n))
                .map(Into::into)
                .collect(),
        )),
        Err(ZipError::Io(e)) if e.raw_os_error().is_some() => Err(e),
        Err(_) => Ok(None),
    }
}

/// Folders, and what macOS and Windows add on their own.
fn is_noise(name: &str) -> bool {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    last.is_empty()
        || name.starts_with("__MACOSX/")
        || [".ds_store", "thumbs.db", "desktop.ini"].contains(&last.to_lowercase().as_str())
}

/// Unpacks `archive` into `into`, which must not exist yet. On error what was written stays: the caller removes it.
pub fn extract(archive: &Path, into: &Path) -> Result<(), ActionError> {
    let file = File::open(archive)?;
    let packed = file.metadata()?.len();
    let mut zip = ZipArchive::new(io::BufReader::new(file)).map_err(zip_error)?;
    if zip.len() > MAX_ENTRIES {
        return Err(refused(ERR_TOO_BIG));
    }
    let mut left = ALWAYS_ALLOWED.max(packed.saturating_mul(MAX_RATIO));
    let mut doubles = 0;
    fs::create_dir(into)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_error)?;
        let name = entry.enclosed_name().ok_or_else(|| refused(ERR_ESCAPES))?;
        let target = into.join(safe_relative(&name)?);
        if entry.is_symlink() {
            continue;
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        let dir = target.parent().unwrap_or(into);
        fs::create_dir_all(dir)?;
        let modified = entry.last_modified().and_then(local_time);
        let mut out = create_beside(&target, dir, &mut doubles)?;
        if doubles > MAX_DOUBLES {
            return Err(refused(ERR_TOO_BIG));
        }
        // Measured, not declared: the size written in the archive may lie.
        let written = io::copy(&mut (&mut entry).take(left + 1), &mut out).map_err(read_error)?;
        if written > left {
            return Err(refused(ERR_TOO_BIG));
        }
        left -= written;
        out.sync_all()?;
        if let Some(modified) = modified {
            let _ = out.set_modified(modified.into());
        }
    }
    Ok(())
}

/// Every part of the name made valid for Windows; `..` was already checked by `enclosed_name`.
fn safe_relative(name: &Path) -> Result<PathBuf, ActionError> {
    let mut safe = PathBuf::new();
    for part in name.components() {
        match part {
            Component::Normal(part) => safe.push(sanitize_component(&part.to_string_lossy())),
            Component::CurDir => {}
            Component::ParentDir => {
                safe.pop();
            }
            Component::Prefix(_) | Component::RootDir => return Err(refused(ERR_ESCAPES)),
        }
    }
    Ok(safe)
}

/// Creates `target`, or its next free name: two names of an archive may be one on Windows (`A.txt`, `a.txt`).
fn create_beside(target: &Path, dir: &Path, doubles: &mut usize) -> io::Result<File> {
    let mut path = target.to_path_buf();
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                *doubles += 1;
                let stem = target.file_stem().unwrap_or_default().to_string_lossy();
                let ext = target.extension().map(|e| e.to_string_lossy());
                path = unique_destination(dir, &stem, ext.as_deref());
            }
            opened => return opened,
        }
    }
}

/// Zip times have no zone: they are the local time of whoever made the archive.
fn local_time(t: zip::DateTime) -> Option<DateTime<Local>> {
    Local
        .with_ymd_and_hms(
            t.year().into(),
            t.month().into(),
            t.day().into(),
            t.hour().into(),
            t.minute().into(),
            t.second().into(),
        )
        .earliest()
}

/// Packs `file` alone into `archive`, which must not exist yet; flushed to the disk before returning.
pub fn compress(file: &Path, archive: &Path) -> Result<(), ActionError> {
    let mut from = File::open(file)?;
    let meta = from.metadata()?;
    let to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(archive)?;
    let modified = meta.modified().ok().map(DateTime::<Local>::from);
    // Zip times start in 1980.
    let modified = modified
        .and_then(|t| {
            let year = t.year().try_into().ok()?;
            let part = |n: u32| n.try_into().unwrap_or(0);
            zip::DateTime::from_date_and_time(
                year,
                part(t.month()),
                part(t.day()),
                part(t.hour()),
                part(t.minute()),
                part(t.second()),
            )
            .ok()
        })
        .unwrap_or_default();
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(modified)
        // Needed near 4 GiB; packed data can be a little larger than the file.
        .large_file(meta.len() >= 0xF000_0000);
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut zip = ZipWriter::new(to);
    zip.start_file(name, options).map_err(zip_error)?;
    io::copy(&mut from, &mut zip)?;
    zip.finish().map_err(zip_error)?.sync_all()?;
    Ok(())
}

/// Whether `archive` holds exactly the bytes of `file`: asked before `file` is deleted.
pub fn holds(archive: &Path, file: &Path) -> Result<bool, ActionError> {
    let mut zip = ZipArchive::new(io::BufReader::new(File::open(archive)?)).map_err(zip_error)?;
    let mut packed = zip.by_index(0).map_err(zip_error)?;
    let mut original = File::open(file)?;
    let (mut a, mut b) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let n = crate::reconcile::fill(&mut packed, &mut a).map_err(read_error)?;
        let m = crate::reconcile::fill(&mut original, &mut b)?;
        if a[..n] != b[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}
