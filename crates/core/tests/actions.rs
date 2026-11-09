use chrono::{Local, TimeZone};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use winflow_core::actions::*;
use winflow_core::convert::ConvertError;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::Action;

struct Fixture {
    dir: TempDir,
    notifier: RecordingNotifier,
    converter: FakeConverter,
}

impl Fixture {
    fn new() -> Fixture {
        let f = Fixture {
            dir: tempfile::tempdir().unwrap(),
            notifier: RecordingNotifier::default(),
            converter: FakeConverter::default(),
        };
        fs::write(f.path("scan.pdf"), "x").unwrap();
        f
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn ctx(&self) -> ActionContext<'_> {
        ActionContext {
            now: Local.with_ymd_and_hms(2026, 3, 5, 10, 0, 0).unwrap(),
            converter: Some(&self.converter),
            notifier: &self.notifier,
        }
    }

    fn apply(&self, action: Action, current: &Path) -> Result<StepOutcome, ActionError> {
        apply(&action, current, &self.ctx())
    }
}

fn rename(t: &str) -> Action {
    Action::Rename { template: t.into() }
}

#[test]
fn rename_keeps_extension() {
    let f = Fixture::new();
    let out = f
        .apply(rename("{date}_{name}"), &f.path("scan.pdf"))
        .unwrap();
    assert_eq!(out.output, f.path("2026-03-05_scan.pdf"));
    assert!(out.output.exists());
    assert!(!f.path("scan.pdf").exists());
    assert_eq!(out.produced, vec![out.output.clone()]);
}

#[test]
fn rename_sanitizes_rendered_name() {
    let f = Fixture::new();
    let out = f
        .apply(rename("{date:%d/%m/%Y}_{name}"), &f.path("scan.pdf"))
        .unwrap();
    assert_eq!(out.output, f.path("05_03_2026_scan.pdf"));
    assert!(out.output.exists());
}

#[test]
fn rename_never_overwrites() {
    let f = Fixture::new();
    fs::write(f.path("x.pdf"), "existing").unwrap();
    let out = f.apply(rename("x"), &f.path("scan.pdf")).unwrap();
    assert_eq!(out.output, f.path("x (1).pdf"));
    assert_eq!(fs::read_to_string(f.path("x.pdf")).unwrap(), "existing");
}

#[test]
fn rename_to_same_name_is_noop() {
    let f = Fixture::new();
    let out = f.apply(rename("{name}"), &f.path("scan.pdf")).unwrap();
    assert_eq!(out.output, f.path("scan.pdf"));
    assert!(out.produced.is_empty());
    assert!(!f.path("scan (1).pdf").exists());
    assert!(f.path("scan.pdf").exists());
}

#[test]
fn move_creates_destination_and_never_overwrites() {
    let f = Fixture::new();
    let dest = f.path("a").join("b");
    let mv = Action::Move {
        destination: dest.clone(),
    };
    let out = f.apply(mv.clone(), &f.path("scan.pdf")).unwrap();
    assert_eq!(out.output, dest.join("scan.pdf"));
    assert!(!f.path("scan.pdf").exists());

    fs::write(f.path("scan.pdf"), "y").unwrap();
    let out = f.apply(mv, &f.path("scan.pdf")).unwrap();
    assert_eq!(out.output, dest.join("scan (1).pdf"));
    assert_eq!(fs::read_to_string(dest.join("scan.pdf")).unwrap(), "x");
}

#[test]
fn copy_then_remove_moves_content() {
    let f = Fixture::new();
    let dst = f.path("moved.pdf");
    copy_then_remove(&f.path("scan.pdf"), &dst).unwrap();
    assert_eq!(fs::read_to_string(&dst).unwrap(), "x");
    assert!(!f.path("scan.pdf").exists());
}

#[test]
fn copy_returns_original_path() {
    let f = Fixture::new();
    let out = f
        .apply(
            Action::Copy {
                destination: f.path("drive"),
            },
            &f.path("scan.pdf"),
        )
        .unwrap();
    assert_eq!(out.output, f.path("scan.pdf"));
    assert_eq!(out.produced, vec![f.path("drive").join("scan.pdf")]);
    assert!(f.path("scan.pdf").exists());
    assert!(f.path("drive").join("scan.pdf").exists());
}

#[test]
fn convert_places_pdf_next_to_source() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    let out = f
        .apply(
            Action::ConvertToPdf { keep_source: true },
            &f.path("rapport.docx"),
        )
        .unwrap();
    assert_eq!(out.output, f.path("rapport.pdf"));
    assert!(out.output.exists());
    assert!(f.path("rapport.docx").exists());
    assert_eq!(f.converter.calls(), 1);
}

#[test]
fn convert_removes_source_when_not_kept() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    let out = f
        .apply(
            Action::ConvertToPdf { keep_source: false },
            &f.path("rapport.docx"),
        )
        .unwrap();
    assert!(out.output.exists());
    assert!(!f.path("rapport.docx").exists());
}

#[test]
fn convert_never_overwrites_existing_pdf() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    fs::write(f.path("rapport.pdf"), "old").unwrap();
    let out = f
        .apply(
            Action::ConvertToPdf { keep_source: true },
            &f.path("rapport.docx"),
        )
        .unwrap();
    assert_eq!(out.output, f.path("rapport (1).pdf"));
    assert_eq!(fs::read_to_string(f.path("rapport.pdf")).unwrap(), "old");
}

#[test]
fn convert_rejects_unsupported_extension() {
    let f = Fixture::new();
    fs::write(f.path("image.png"), "png").unwrap();
    let err = f
        .apply(
            Action::ConvertToPdf { keep_source: true },
            &f.path("image.png"),
        )
        .unwrap_err();
    assert_eq!(
        err,
        ActionError::Convert(ConvertError::Unsupported("png".into()))
    );
    assert_eq!(f.converter.calls(), 0);
}

#[test]
fn convert_without_converter_fails() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    let ctx = ActionContext {
        converter: None,
        ..f.ctx()
    };
    let err = apply(
        &Action::ConvertToPdf { keep_source: true },
        &f.path("rapport.docx"),
        &ctx,
    )
    .unwrap_err();
    assert_eq!(err, ActionError::Convert(ConvertError::NoConverter));
}

#[test]
fn notify_renders_templates() {
    let f = Fixture::new();
    let out = f
        .apply(
            Action::Notify {
                title: "Classé".into(),
                body: "{name}.{ext}".into(),
            },
            &f.path("scan.pdf"),
        )
        .unwrap();
    assert_eq!(
        f.notifier.calls(),
        vec![("Classé".to_string(), "scan.pdf".to_string())]
    );
    assert_eq!(out.output, f.path("scan.pdf"));
}

#[test]
fn missing_source_errors() {
    let f = Fixture::new();
    let missing = f.path("absent.docx");
    let actions = [
        rename("x"),
        Action::Move {
            destination: f.path("m"),
        },
        Action::Copy {
            destination: f.path("c"),
        },
        Action::ConvertToPdf { keep_source: true },
        Action::Notify {
            title: "t".into(),
            body: "b".into(),
        },
    ];
    for action in actions {
        let err = f.apply(action.clone(), &missing).unwrap_err();
        assert!(
            matches!(err, ActionError::SourceMissing(_)),
            "{action:?} → {err:?}"
        );
    }
}
