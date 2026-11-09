//! PDF converters (spec §7): Microsoft Word through COM, then LibreOffice.

mod libreoffice;
#[cfg(windows)]
mod word;

pub use libreoffice::{
    default_soffice_candidates, find_soffice, libreoffice_args, LibreOfficeConverter,
};
#[cfg(windows)]
pub use word::WordConverter;

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;
use winflow_core::convert::{ConvertError, PdfConverter};

pub const CONVERSION_TIMEOUT: Duration = Duration::from_secs(120);

/// Converter selection, overridable with the `WINFLOW_CONVERTER` environment variable
/// (`none`, `word`, `libreoffice`), e.g. to test "no converter" on a machine that has Word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConverterChoice {
    Auto,
    Disabled,
    Word,
    LibreOffice,
}

pub fn converter_choice(env: Option<OsString>) -> ConverterChoice {
    let value = env
        .map(|v| v.to_string_lossy().trim().to_lowercase())
        .unwrap_or_default();
    match value.as_str() {
        "none" => ConverterChoice::Disabled,
        "word" => ConverterChoice::Word,
        "libreoffice" => ConverterChoice::LibreOffice,
        _ => ConverterChoice::Auto,
    }
}

/// Word when `HKEY_CLASSES_ROOT\Word.Application` exists, else LibreOffice when found, else `None`.
pub fn detect_converter() -> Option<Box<dyn PdfConverter>> {
    let choice = converter_choice(std::env::var_os("WINFLOW_CONVERTER"));
    if choice == ConverterChoice::Disabled {
        return None;
    }
    #[cfg(windows)]
    if choice != ConverterChoice::LibreOffice && word::is_installed() {
        return Some(Box::new(WordConverter {
            timeout: CONVERSION_TIMEOUT,
        }));
    }
    if choice == ConverterChoice::Word {
        return None;
    }
    find_soffice(&default_soffice_candidates(), std::env::var_os("PATH")).map(|soffice| {
        Box::new(LibreOfficeConverter {
            soffice,
            timeout: CONVERSION_TIMEOUT,
        }) as Box<dyn PdfConverter>
    })
}

/// Runs `command`, kills it after `timeout`, and checks that `expected` was written.
/// stderr goes to a file in `out_dir` so that a chatty converter can never block on a full pipe.
fn run_converter(
    mut command: Command,
    timeout: Duration,
    out_dir: &Path,
    expected: PathBuf,
) -> Result<PathBuf, ConvertError> {
    let failed = |e: std::io::Error| ConvertError::Failed(e.to_string());
    let stderr_path = out_dir.join("converter-stderr.log");
    let stderr = File::create(&stderr_path).map_err(failed)?;
    // The agent has no console: without this flag, powershell.exe would open a visible window the user
    // could close mid-conversion.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map_err(failed)?;

    let status = match child.wait_timeout(timeout).map_err(failed)? {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ConvertError::Timeout);
        }
    };

    if status.success() && expected.is_file() {
        let _ = std::fs::remove_file(&stderr_path);
        return Ok(expected);
    }
    let detail = std::fs::read_to_string(&stderr_path).unwrap_or_default();
    let detail = detail.trim();
    Err(ConvertError::Failed(if detail.is_empty() {
        format!("le convertisseur s'est terminé ({status}) sans produire de PDF")
    } else {
        detail.to_string()
    }))
}

fn pdf_path(input: &Path, out_dir: &Path) -> PathBuf {
    // Not `with_extension`: "Facture 2026.03" must give "Facture 2026.03.pdf", like the converters do.
    let mut name = input.file_stem().unwrap_or_default().to_os_string();
    name.push(".pdf");
    out_dir.join(name)
}

#[cfg(test)]
mod tests {
    use super::pdf_path;
    use std::path::Path;

    #[test]
    fn pdf_path_keeps_dots_in_the_stem() {
        let out = Path::new("out");
        assert_eq!(
            pdf_path(Path::new("Facture 2026.03.docx"), out),
            out.join("Facture 2026.03.pdf")
        );
    }
}
