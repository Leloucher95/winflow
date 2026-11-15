use std::path::PathBuf;
use winflow_core::scan::{files_in, ScanError};

fn touch(dir: &std::path::Path, rel: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b"x").unwrap();
}

fn names(files: &[PathBuf], root: &std::path::Path) -> Vec<String> {
    files
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn files_in_lists_regular_files_sorted() {
    let dir = tempfile::tempdir().unwrap();
    touch(dir.path(), "b.txt");
    touch(dir.path(), "A.txt");
    touch(dir.path(), "sub/c.txt");

    let flat = files_in(dir.path(), false, 100).unwrap();
    assert_eq!(names(&flat, dir.path()), ["A.txt", "b.txt"]);

    let deep = files_in(dir.path(), true, 100).unwrap();
    assert_eq!(names(&deep, dir.path()), ["A.txt", "b.txt", "sub/c.txt"]);
}

#[test]
fn files_in_skips_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    for n in ["~$a.docx", "x.crdownload", "desktop.ini", "ok.pdf"] {
        touch(dir.path(), n);
    }
    let found = files_in(dir.path(), false, 100).unwrap();
    assert_eq!(names(&found, dir.path()), ["ok.pdf"]);
}

#[test]
fn files_in_stops_past_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    for n in ["1.txt", "2.txt", "3.txt"] {
        touch(dir.path(), n);
    }
    assert_eq!(files_in(dir.path(), false, 2), Err(ScanError::TooMany));
    assert!(files_in(dir.path(), false, 3).is_ok());
}

#[test]
fn files_in_reports_missing_folder() {
    let dir = tempfile::tempdir().unwrap();
    let r = files_in(&dir.path().join("nope"), false, 10);
    assert!(matches!(r, Err(ScanError::Unreadable(_))));
}
