//! PDF conversion contract (spec §7). Implementations live in `winflow-platform`.

use std::fmt;
use std::path::{Path, PathBuf};

/// Extensions a converter accepts.
pub const CONVERTIBLE_EXTENSIONS: [&str; 4] = ["doc", "docx", "odt", "rtf"];

pub trait PdfConverter: Send + Sync {
    /// Human-readable converter name, e.g. "Word" or "LibreOffice".
    fn name(&self) -> &'static str;
    /// Converts `input` and writes the PDF inside `out_dir`; returns the PDF path.
    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertError {
    Unsupported(String),
    NoConverter,
    Timeout,
    Failed(String),
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConvertError::Unsupported(ext) => {
                write!(f, "Conversion en PDF impossible pour l'extension « {ext} »")
            }
            ConvertError::NoConverter => {
                write!(
                    f,
                    "Aucun convertisseur trouvé : installez Word ou LibreOffice"
                )
            }
            ConvertError::Timeout => write!(f, "La conversion en PDF a dépassé le délai autorisé"),
            ConvertError::Failed(detail) => write!(f, "La conversion en PDF a échoué : {detail}"),
        }
    }
}

impl std::error::Error for ConvertError {}
