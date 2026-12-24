//! Rules on several folders.

mod common;

use common::*;
use std::fs;
use winflow_core::engine::{event_covers, trigger_covers};
use winflow_core::paths::{is_version_of, unique_destination};
use winflow_core::scan::{files_in_all, ScanError};
use winflow_core::*;

fn watching(folders: Vec<std::path::PathBuf>, changes: bool) -> Trigger {
    Trigger::FileAppeared {
        folders,
        recursive: false,
        changes,
        replace: false,
    }
}

#[test]
fn a_file_of_any_folder_is_covered() {
    let root = std::env::temp_dir();
    let t = watching(vec![root.join("a"), root.join("b")], false);
    assert!(trigger_covers(&t, &root.join("a/x.txt")));
    assert!(trigger_covers(&t, &root.join("b/x.txt")));
    assert!(!trigger_covers(&t, &root.join("c/x.txt")));
    // Saved again: only for a rule that asks for it.
    assert!(!event_covers(&t, &root.join("a/x.txt"), true));
    let t = watching(vec![root.join("a")], true);
    assert!(event_covers(&t, &root.join("a/x.txt"), true));
}

#[test]
fn what_v04_wrote_is_read() {
    let one: Trigger =
        serde_json::from_str(r#"{"type":"fileAppeared","folder":"C:\\in","recursive":true}"#)
            .unwrap();
    assert_eq!(one.folders(), (&["C:\\in".into()][..], true));
    assert!(!one.takes_changes() && !one.replaces());
    for (json, count) in [(r#""D:\\x""#, 1), ("null", 0)] {
        let json = format!(
            r#"{{"type":"atTime","time":"22:00","days":[],"date":null,"folder":{json},"recursive":false}}"#
        );
        let t: Trigger = serde_json::from_str(&json).unwrap();
        assert_eq!(t.folders().0.len(), count);
        assert_eq!(t.is_system(), count == 0);
    }
}

#[test]
fn every_folder_must_be_absolute_and_counts_once() {
    let rule = |folders| Rule {
        trigger: watching(folders, false),
        ..sample_rule()
    };
    for bad in [vec![], vec!["".into()], vec![folder(), "relatif".into()]] {
        assert_eq!(
            rule(bad).validate().unwrap_err(),
            ["Le dossier surveillé doit être un chemin absolu."]
        );
    }
    let twice = rule(vec![folder(), folder().join("b"), folder()]).normalized();
    assert_eq!(twice.trigger.folders().0, [folder(), folder().join("b")]);
}

#[test]
fn scan_takes_each_file_once_and_goes_past_an_unreadable_folder() {
    let d = tempfile::tempdir().unwrap();
    let (a, sub, gone) = (
        d.path().join("a"),
        d.path().join("a").join("b"),
        d.path().join("x"),
    );
    fs::create_dir_all(&sub).unwrap();
    fs::write(a.join("1.txt"), "").unwrap();
    fs::write(sub.join("2.txt"), "").unwrap();
    let scan = files_in_all(&[a.clone(), sub.clone(), gone.clone()], true, 10).unwrap();
    assert_eq!(scan.files, [a.join("1.txt"), sub.join("2.txt")]);
    assert_eq!(scan.unreadable, std::slice::from_ref(&gone));
    assert!(matches!(
        files_in_all(&[gone], true, 10),
        Err(ScanError::Unreadable(_))
    ));
    assert_eq!(files_in_all(&[a, sub], true, 1), Err(ScanError::TooMany));
}

#[test]
fn versions_of_a_name() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    for _ in 0..3 {
        let next = unique_destination(dir, "CV", Some("pdf"));
        assert!(is_version_of(&next, dir, "CV", Some("pdf")));
        fs::write(next, "").unwrap();
    }
    assert!(is_version_of(&dir.join("cv.PDF"), dir, "CV", Some("pdf")));
    for folder in ["projet-1.2", "Projet-1.2 (3)"] {
        assert!(is_version_of(&dir.join(folder), dir, "projet-1.2", None));
    }
    assert!(!is_version_of(&dir.join("CV.pdf"), dir, "CV", None));
    for other in ["CV2.pdf", "CV (a).pdf", "CV.docx", "CV", "b/CV.pdf"] {
        assert!(!is_version_of(&dir.join(other), dir, "CV", Some("pdf")));
    }
}
