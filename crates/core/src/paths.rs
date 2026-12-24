//! Windows-safe file names (spec §6.4) and collision-free destinations (spec §6.2).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

const MAX_STEM_CHARS: usize = 200;
const FORBIDDEN: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

const IGNORED_SUFFIXES: &[&str] = &[".tmp", ".crdownload", ".part", ".partial"];
const IGNORED_NAMES: &[&str] = &["desktop.ini", "thumbs.db"];

/// Office lock files, partial downloads and Explorer metadata are never processed.
pub fn is_ignored(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return true;
    };
    let name = name.to_string_lossy().to_lowercase();
    in_work_folder(path)
        || name.starts_with("~$")
        || (name.starts_with(".~lock.") && name.ends_with('#'))
        || IGNORED_SUFFIXES.iter().any(|s| name.ends_with(s))
        || IGNORED_NAMES.contains(&name.as_str())
}

/// Inside the folder an `Extract` step is filling (see `journal::partial_path`).
fn in_work_folder(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        name.starts_with(".winflow-") && name.ends_with(".partial")
    })
}

/// Turns any rendered text into a valid Windows file stem.
pub fn sanitize_file_stem(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if FORBIDDEN.contains(&c) || (c as u32) < 0x20 {
                '_'
            } else {
                c
            }
        })
        .take(MAX_STEM_CHARS)
        .collect();

    let mut stem = replaced.trim_end_matches(['.', ' ']).to_string();
    if stem.is_empty() {
        stem.push('_');
    }
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&stem)) {
        stem.push('_');
    }
    stem
}

/// One part of a path found in an archive, made valid for Windows. The extension is kept.
pub fn sanitize_component(raw: &str) -> String {
    let raw = raw.trim_end_matches(['.', ' ']);
    match raw.rsplit_once('.') {
        // `CON.txt` is as reserved as `CON`.
        Some((stem, ext)) if !stem.is_empty() => {
            format!("{}.{}", sanitize_file_stem(stem), sanitize_file_stem(ext))
        }
        _ => sanitize_file_stem(raw),
    }
}

/// Comparison key for a path: on Windows, case does not count and `/` is `\\`.
pub fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase().replace('/', "\\")
    } else {
        s.into_owned()
    }
}

/// Identity of a file's content for idempotence (spec §6.6.3): `len:mtime_ms:created_ms`, with `-` when the
/// creation time is unavailable. Creation time matters: an Explorer copy keeps the modification time.
pub fn fingerprint(meta: &std::fs::Metadata) -> String {
    fn millis(t: std::io::Result<std::time::SystemTime>) -> Option<i128> {
        let t = t.ok()?;
        Some(match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i128,
            Err(e) => -(e.duration().as_millis() as i128),
        })
    }
    let mtime = millis(meta.modified()).unwrap_or(0);
    let created = millis(meta.created()).map_or_else(|| "-".to_string(), |c| c.to_string());
    format!("{}:{mtime}:{created}", meta.len())
}

/// [`fingerprint`] of a file, or of a whole folder: every name in it and the fingerprint of every file.
pub fn fingerprint_path(path: &Path) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_dir() {
        return Ok(fingerprint(&meta));
    }
    fn walk(root: &Path, dir: &Path, all: &mut Vec<(PathBuf, String)>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            let meta = std::fs::symlink_metadata(&path)?;
            let print = if meta.is_dir() {
                walk(root, &path, all)?;
                String::new()
            } else {
                fingerprint(&meta)
            };
            all.push((
                path.strip_prefix(root).unwrap_or(&path).to_path_buf(),
                print,
            ));
        }
        Ok(())
    }
    let mut all = vec![];
    walk(path, path, &mut all)?;
    all.sort();
    // Not the same from one version of Rust to another, maybe: the folder then counts as touched, and stays.
    let mut hasher = std::hash::DefaultHasher::new();
    all.hash(&mut hasher);
    let own = fingerprint(&meta);
    let created = own.rsplit(':').next().unwrap_or("-");
    Ok(format!("{}:{:x}:{created}", all.len(), hasher.finish()))
}

/// Whether `path` is a name [`unique_destination`] gives for these arguments, numbered or not.
pub fn is_version_of(path: &Path, dir: &Path, stem: &str, ext: Option<&str>) -> bool {
    let name = |p: Option<&std::ffi::OsStr>| p.map(|s| s.to_string_lossy().to_lowercase());
    if path.parent().map(path_key) != Some(path_key(dir)) {
        return false;
    }
    let found = match ext {
        Some(ext) if name(path.extension()) == Some(ext.to_lowercase()) => name(path.file_stem()),
        Some(_) => return false,
        // `projet-1.2` has no extension: it is a folder.
        None => name(path.file_name()),
    };
    let found = found.unwrap_or_default();
    let Some(rest) = found.strip_prefix(&stem.to_lowercase()) else {
        return false;
    };
    rest.is_empty()
        || rest
            .strip_prefix(" (")
            .and_then(|r| r.strip_suffix(')'))
            .is_some_and(|n| n.parse::<u64>().is_ok())
}

/// `dir/stem.ext`, or `dir/stem (1).ext`, `dir/stem (2).ext`… for the first name not taken.
/// Winflow never overwrites an existing file.
pub fn unique_destination(dir: &Path, stem: &str, ext: Option<&str>) -> PathBuf {
    let name = |suffix: &str| match ext {
        Some(ext) => format!("{stem}{suffix}.{ext}"),
        None => format!("{stem}{suffix}"),
    };
    let first = dir.join(name(""));
    if !first.exists() {
        return first;
    }
    (1u64..)
        .map(|n| dir.join(name(&format!(" ({n})"))))
        .find(|candidate| !candidate.exists())
        // Invariant: the range is unbounded and a directory cannot hold u64::MAX entries.
        .unwrap_or(first)
}
