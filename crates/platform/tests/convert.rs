use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;
use winflow_core::convert::PdfConverter;
use winflow_platform::convert::*;

const SOFFICE: &str = if cfg!(windows) {
    "soffice.exe"
} else {
    "soffice"
};

fn fixture() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/hello.docx"
    ))
}

#[test]
fn libreoffice_args_are_exact() {
    let input = Path::new("in.docx");
    let out = Path::new("out");
    let expected: Vec<OsString> = [
        "--headless",
        "--convert-to",
        "pdf",
        "--outdir",
        "out",
        "in.docx",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    assert_eq!(libreoffice_args(input, out), expected);
}

#[test]
fn find_soffice_prefers_candidates_then_path() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a");
    let b = d.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join(SOFFICE), "").unwrap();
    std::fs::write(b.join(SOFFICE), "").unwrap();
    let path_env = std::env::join_paths([&b]).unwrap();

    assert_eq!(
        find_soffice(&[a.join(SOFFICE)], Some(path_env.clone())),
        Some(a.join(SOFFICE))
    );
    assert_eq!(
        find_soffice(&[d.path().join("absent").join(SOFFICE)], Some(path_env)),
        Some(b.join(SOFFICE))
    );
    assert_eq!(
        find_soffice(&[d.path().join("absent").join(SOFFICE)], None),
        None
    );
}

#[test]
#[ignore = "nécessite LibreOffice"]
fn libreoffice_converts_real_docx() {
    let soffice = find_soffice(&default_soffice_candidates(), std::env::var_os("PATH"))
        .expect("LibreOffice introuvable");
    let converter = LibreOfficeConverter {
        soffice,
        timeout: Duration::from_secs(120),
    };
    let out = tempfile::tempdir().unwrap();
    let pdf = converter.convert(fixture(), out.path()).unwrap();
    assert_eq!(&std::fs::read(pdf).unwrap()[..4], b"%PDF");
}

#[cfg(windows)]
#[test]
#[ignore = "nécessite Microsoft Word"]
fn word_converts_real_docx() {
    let converter = WordConverter {
        timeout: Duration::from_secs(120),
    };
    let out = tempfile::tempdir().unwrap();
    let pdf = converter.convert(fixture(), out.path()).unwrap();
    assert_eq!(pdf, out.path().join("hello.pdf"));
    assert_eq!(&std::fs::read(pdf).unwrap()[..4], b"%PDF");
}

#[test]
fn converter_choice_reads_the_override() {
    assert_eq!(converter_choice(None), ConverterChoice::Auto);
    assert_eq!(converter_choice(Some("".into())), ConverterChoice::Auto);
    assert_eq!(
        converter_choice(Some("none".into())),
        ConverterChoice::Disabled
    );
    assert_eq!(
        converter_choice(Some(" NONE ".into())),
        ConverterChoice::Disabled
    );
    assert_eq!(converter_choice(Some("word".into())), ConverterChoice::Word);
    assert_eq!(
        converter_choice(Some("LibreOffice".into())),
        ConverterChoice::LibreOffice
    );
    assert_eq!(
        converter_choice(Some("autre".into())),
        ConverterChoice::Auto
    );
}
