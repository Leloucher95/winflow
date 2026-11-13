//! Microsoft Word through COM, driven by a fixed PowerShell script. Paths travel through environment
//! variables, never interpolated into the script.
//! Known limit: if the timeout expires, `WINWORD.EXE` may stay alive.

use super::{pdf_path, run_converter};
use base64::Engine;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use winflow_core::convert::{ConvertError, PdfConverter};

const SCRIPT: &str = include_str!("convert_word.ps1");

#[derive(Debug, Clone)]
pub struct WordConverter {
    pub timeout: Duration,
}

pub(super) fn is_installed() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT)
        .open_subkey("Word.Application")
        .is_ok()
}

/// `-EncodedCommand` expects base64 of the UTF-16LE script.
fn encoded_script() -> String {
    let utf16: Vec<u8> = SCRIPT.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

impl PdfConverter for WordConverter {
    fn name(&self) -> &'static str {
        "Word"
    }

    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
        let input = std::path::absolute(input).map_err(|e| ConvertError::Failed(e.to_string()))?;
        let output = pdf_path(&input, out_dir);
        let mut command = Command::new("powershell.exe");
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
            ])
            .arg(encoded_script())
            .env("WINFLOW_IN", &input)
            .env("WINFLOW_OUT", &output);
        run_converter(command, self.timeout, out_dir, output)
    }
}
