//! Windows-safe file names (spec §6.4) and collision-free destinations (spec §6.2).

use std::path::{Path, PathBuf};

const MAX_STEM_CHARS: usize = 200;
const FORBIDDEN: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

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
