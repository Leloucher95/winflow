//! Lists the files present in a folder, for previewing and running a rule on existing files.

use crate::paths::{is_ignored, path_key};
use crate::simulate::Simulation;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// Files of a folder that a rule would handle, shown before « Exécuter maintenant ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunNowPreview {
    pub matched: Vec<Simulation>,
    /// Files present in the folder that the rule does not match.
    pub unmatched: u32,
    /// Folders of the rule that could not be read: their files are missing above.
    pub unreadable: Vec<PathBuf>,
}

/// Outcome of « Exécuter maintenant ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunNowResult {
    pub enqueued: u32,
    pub skipped: u32,
}

/// Why a folder could not be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// More than the allowed number of files were found.
    TooMany,
    /// The folder itself could not be read.
    Unreadable(String),
}

/// The files of several folders, each file once, and the folders that could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    pub files: Vec<PathBuf>,
    pub unreadable: Vec<PathBuf>,
}

/// [`files_in`] over `folders`, `max` files in all. Unreadable only when none of them can be read.
pub fn files_in_all(folders: &[PathBuf], recursive: bool, max: usize) -> Result<Scan, ScanError> {
    let mut scan = Scan::default();
    let mut seen = HashSet::new();
    let mut last_error = None;
    for folder in folders {
        match files_in(folder, recursive, max) {
            Ok(files) => scan
                .files
                .extend(files.into_iter().filter(|f| seen.insert(path_key(f)))),
            Err(ScanError::TooMany) => return Err(ScanError::TooMany),
            Err(e) => {
                scan.unreadable.push(folder.clone());
                last_error = Some(e);
            }
        }
    }
    if scan.files.len() > max {
        return Err(ScanError::TooMany);
    }
    match last_error {
        Some(e) if scan.unreadable.len() == folders.len() => Err(e),
        _ => Ok(scan),
    }
}

/// Regular files in `folder` (and its subfolders if `recursive`), ignoring temporary files, sorted by file
/// name (case-insensitive) then path. Fails with `TooMany` as soon as more than `max` files are seen.
pub fn files_in(folder: &Path, recursive: bool, max: usize) -> Result<Vec<PathBuf>, ScanError> {
    let mut found = vec![];
    walk(folder, recursive, max, true, &mut found)?;
    found.sort_by_cached_key(|p| {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        (name, p.clone())
    });
    Ok(found)
}

fn walk(
    dir: &Path,
    recursive: bool,
    max: usize,
    is_root: bool,
    found: &mut Vec<PathBuf>,
) -> Result<(), ScanError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if is_root => return Err(ScanError::Unreadable(e.to_string())),
        Err(e) => {
            tracing::warn!(folder = %dir.display(), "scan : lecture du sous-dossier impossible ({e})");
            return Ok(());
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // `file_type` does not follow links: a linked folder cannot send the walk round in circles.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if recursive {
                walk(&path, recursive, max, false, found)?;
            }
            continue;
        }
        if !kind.is_file() || is_ignored(&path) {
            continue;
        }
        found.push(path);
        if found.len() > max {
            return Err(ScanError::TooMany);
        }
    }
    Ok(())
}
