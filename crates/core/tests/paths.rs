use winflow_core::paths::*;

#[test]
fn sanitize_replaces_forbidden_and_reserved() {
    assert_eq!(sanitize_file_stem("05/03/2026_scan"), "05_03_2026_scan");
    assert_eq!(sanitize_file_stem("a:b*c?\"<>|\\"), "a_b_c______");
    assert_eq!(sanitize_file_stem("rapport. . "), "rapport");
    assert_eq!(sanitize_file_stem("con"), "con_");
    assert_eq!(sanitize_file_stem("COM1"), "COM1_");
    assert_eq!(sanitize_file_stem("LPT9"), "LPT9_");
    assert_eq!(sanitize_file_stem("console"), "console");
    assert_eq!(sanitize_file_stem(""), "_");
    assert_eq!(sanitize_file_stem("tab\there"), "tab_here");
    assert_eq!(sanitize_file_stem(&"é".repeat(300)).chars().count(), 200);
}

#[test]
fn fingerprint_changes_with_size_and_mtime() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a.txt");
    std::fs::write(&f, b"abc").unwrap();
    let before = fingerprint(&std::fs::metadata(&f).unwrap());
    assert!(before.starts_with("3:"), "{before}");
    assert_eq!(before.split(':').count(), 3);
    std::fs::write(&f, b"abcd").unwrap();
    let after = fingerprint(&std::fs::metadata(&f).unwrap());
    assert!(after.starts_with("4:"), "{after}");
    assert_ne!(before, after);
}

#[cfg(windows)]
#[test]
fn path_key_is_case_insensitive_on_windows() {
    assert_eq!(
        path_key(std::path::Path::new(r"C:\A\B.TXT")),
        path_key(std::path::Path::new(r"c:\a\b.txt"))
    );
}

#[test]
fn unique_destination_appends_counter() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(
        unique_destination(d.path(), "a", Some("pdf")),
        d.path().join("a.pdf")
    );
    std::fs::write(d.path().join("a.pdf"), "").unwrap();
    std::fs::write(d.path().join("a (1).pdf"), "").unwrap();
    assert_eq!(
        unique_destination(d.path(), "a", Some("pdf")),
        d.path().join("a (2).pdf")
    );
    std::fs::write(d.path().join("b"), "").unwrap();
    assert_eq!(
        unique_destination(d.path(), "b", None),
        d.path().join("b (1)")
    );
}
