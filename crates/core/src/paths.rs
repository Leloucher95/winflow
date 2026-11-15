//! Windows-safe file names (spec §6.4) and collision-free destinations (spec §6.2).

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
    name.starts_with("~$")
        || (name.starts_with(".~lock.") && name.ends_with('#'))
        || IGNORED_SUFFIXES.iter().any(|s| name.ends_with(s))
        || IGNORED_NAMES.contains(&name.as_str())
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

/// Comparison key for a path: paths are case-insensitive on Windows.
pub fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase()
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
