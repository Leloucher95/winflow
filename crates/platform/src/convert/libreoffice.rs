//! `soffice --headless --convert-to pdf --outdir <out_dir> <input>`.

use super::{pdf_path, run_converter};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use winflow_core::convert::{ConvertError, PdfConverter};

const SOFFICE: &str = if cfg!(windows) {
    "soffice.exe"
} else {
    "soffice"
};

#[derive(Debug, Clone)]
pub struct LibreOfficeConverter {
    pub soffice: PathBuf,
    pub timeout: Duration,
}

pub fn libreoffice_args(input: &Path, out_dir: &Path) -> Vec<OsString> {
    vec![
        "--headless".into(),
        "--convert-to".into(),
        "pdf".into(),
        "--outdir".into(),
        out_dir.as_os_str().to_owned(),
        input.as_os_str().to_owned(),
    ]
}

/// Usual install locations, checked before `PATH`.
pub fn default_soffice_candidates() -> Vec<PathBuf> {
    if cfg!(windows) {
        vec![
            PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.exe"),
            PathBuf::from(r"C:\Program Files (x86)\LibreOffice\program\soffice.exe"),
        ]
    } else {
        vec![
            PathBuf::from("/usr/bin/soffice"),
            PathBuf::from("/usr/local/bin/soffice"),
        ]
    }
}

/// First existing candidate, else the first `soffice` found in `path_env`.
pub fn find_soffice(candidates: &[PathBuf], path_env: Option<OsString>) -> Option<PathBuf> {
    if let Some(found) = candidates.iter().find(|c| c.is_file()) {
        return Some(found.clone());
    }
    let path_env = path_env?;
    std::env::split_paths(&path_env)
        .map(|dir| dir.join(SOFFICE))
        .find(|candidate| candidate.is_file())
}

impl PdfConverter for LibreOfficeConverter {
    fn name(&self) -> &'static str {
        "LibreOffice"
    }

    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
        let mut command = Command::new(&self.soffice);
        command.args(libreoffice_args(input, out_dir));
        run_converter(command, self.timeout, out_dir, pdf_path(input, out_dir))
    }
}
