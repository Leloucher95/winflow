//! Condition evaluation (spec §2, §5.1).

use crate::archive::{file_names, is_archive};
use crate::flow::Check;
use crate::model::{Condition, MatchMode};
use globset::{GlobBuilder, GlobMatcher};
use std::path::{Path, PathBuf};

/// What the conditions look at: the file name split in parts, its size, and what it holds if it is an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    pub path: PathBuf,
    pub file_name: String,
    pub stem: String,
    /// Lowercase, without the dot. `None` when the name has no extension.
    pub extension: Option<String>,
    pub size: u64,
    /// The files of the archive; `None`: not one, or not read (see [`FileFacts::with_entries`]).
    pub entries: Option<Vec<String>>,
}

impl FileFacts {
    pub fn new(path: PathBuf, size: u64) -> FileFacts {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase());
        FileFacts {
            path,
            file_name,
            stem,
            extension,
            size,
            entries: None,
        }
    }

    /// Reads the size from the file system.
    pub fn from_path(path: &Path) -> std::io::Result<FileFacts> {
        let size = std::fs::metadata(path)?.len();
        Ok(FileFacts::new(path.to_path_buf(), size))
    }

    /// Reads the table of contents of an archive. An archive that cannot be opened now is an error, not a « no ».
    pub fn with_entries(mut self) -> std::io::Result<FileFacts> {
        if is_archive(self.extension.as_deref()) {
            self.entries = file_names(&self.path)?;
        }
        Ok(self)
    }
}

/// Compiles a `NameGlob` pattern: whole file name, case-insensitive. `None` if the pattern is invalid.
pub fn compile_glob(pattern: &str) -> Option<GlobMatcher> {
    GlobBuilder::new(pattern)
        .case_insensitive(true)
        .literal_separator(false)
        .build()
        .ok()
        .map(|g| g.compile_matcher())
}

/// Evaluates a single condition.
pub fn evaluate(condition: &Condition, facts: &FileFacts) -> bool {
    match condition {
        Condition::Extension { any_of } => facts
            .extension
            .as_deref()
            .is_some_and(|ext| any_of.iter().any(|e| e.eq_ignore_ascii_case(ext))),
        Condition::NameContains {
            text,
            case_sensitive,
        } => {
            if *case_sensitive {
                facts.file_name.contains(text.as_str())
            } else {
                facts
                    .file_name
                    .to_lowercase()
                    .contains(&text.to_lowercase())
            }
        }
        // An invalid pattern never matches (validation reports it before saving).
        Condition::NameGlob { pattern } => {
            compile_glob(pattern).is_some_and(|m| m.is_match(&facts.file_name))
        }
        Condition::SizeAtLeast { bytes } => facts.size >= *bytes,
        Condition::SizeAtMost { bytes } => facts.size <= *bytes,
        Condition::ArchiveContent { any_of, only } => {
            let entries = facts.entries.as_deref().unwrap_or_default();
            let listed = |name: &String| {
                Path::new(name)
                    .extension()
                    .is_some_and(|ext| any_of.iter().any(|e| ext.eq_ignore_ascii_case(e.as_str())))
            };
            // After a conversion the facts may still hold what the original contained.
            is_archive(facts.extension.as_deref())
                && if *only {
                    !entries.is_empty() && entries.iter().all(listed)
                } else {
                    entries.iter().any(listed)
                }
        }
    }
}

/// Combines conditions with `All` (AND) or `Any` (OR). No condition means "always true".
pub fn matches(mode: MatchMode, checks: &[Check], facts: &FileFacts) -> bool {
    let holds = |c: &Check| evaluate(&c.condition, facts) != c.negate;
    if checks.is_empty() {
        return true;
    }
    match mode {
        MatchMode::All => checks.iter().all(holds),
        MatchMode::Any => checks.iter().any(holds),
    }
}
