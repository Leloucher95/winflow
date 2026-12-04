use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use winflow_core::engine::StepRecord;
use winflow_core::undo::{apply, check, plan, UndoData, UndoOp};

fn step(action: &str, input: &Path, output: &Path) -> StepRecord {
    StepRecord {
        action: action.into(),
        input: input.into(),
        output: Some(output.into()),
        error: None,
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn real_trash(p: &Path) -> io::Result<()> {
    fs::remove_file(p)
}

#[test]
fn undo_reverses_a_chain() {
    let dir = tempfile::tempdir().unwrap();
    let (zip, cbz, out) = (
        dir.path().join("in/a.zip"),
        dir.path().join("in/a.cbz"),
        dir.path().join("out/a.cbz"),
    );
    write(&out, "content");
    let steps = vec![step("rename", &zip, &cbz), step("move", &cbz, &out)];
    let data = UndoData::capture(Some(&out), &[cbz.clone(), out.clone()]);
    let ops = plan(&steps, &data);
    assert_eq!(
        ops,
        vec![
            UndoOp::Restore {
                from: out.clone(),
                to: cbz.clone()
            },
            UndoOp::Restore {
                from: cbz.clone(),
                to: zip.clone()
            },
        ]
    );
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert_eq!(fs::read_to_string(&zip).unwrap(), "content");
    assert!(!cbz.exists() && !out.exists());
}

#[test]
fn undo_trashes_copies() {
    let dir = tempfile::tempdir().unwrap();
    let (x, bak) = (dir.path().join("in/x.txt"), dir.path().join("bak/x.txt"));
    write(&x, "x");
    write(&bak, "x");
    let steps = vec![step("copy", &x, &x)];
    let data = UndoData::capture(Some(&x), std::slice::from_ref(&bak));
    let ops = plan(&steps, &data);
    assert_eq!(
        ops,
        vec![UndoOp::Trash {
            path: bak.clone(),
            requires: None
        }]
    );
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert!(!bak.exists());
    assert_eq!(fs::read_to_string(&x).unwrap(), "x");
}

#[test]
fn undo_refuses_changed_file() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
    write(&b, "one");
    let steps = vec![step("rename", &a, &b)];
    let data = UndoData::capture(Some(&b), std::slice::from_ref(&b));
    write(&b, "changed content");
    let ops = plan(&steps, &data);
    let err = check(&ops, &data).unwrap_err();
    assert!(
        err.starts_with("Le fichier a été modifié ou déplacé depuis : "),
        "{err}"
    );
    assert!(b.exists() && !a.exists());
}

#[test]
fn undo_refuses_occupied_origin() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.zip"), dir.path().join("b.zip"));
    write(&b, "one");
    let steps = vec![step("rename", &a, &b)];
    let data = UndoData::capture(Some(&b), std::slice::from_ref(&b));
    write(&a, "new");
    let err = check(&plan(&steps, &data), &data).unwrap_err();
    assert!(
        err.starts_with("L'emplacement d'origine est occupé : "),
        "{err}"
    );
}

#[test]
fn undo_refuses_when_pdf_source_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (docx, pdf) = (dir.path().join("in/d.docx"), dir.path().join("in/d.pdf"));
    write(&pdf, "pdf");
    let steps = vec![step("convertToPdf", &docx, &pdf)];
    let data = UndoData::capture(Some(&pdf), std::slice::from_ref(&pdf));
    let err = check(&plan(&steps, &data), &data).unwrap_err();
    assert_eq!(
        err,
        "L'original a été supprimé par la conversion PDF : annulation impossible."
    );
    assert!(pdf.exists());
}

#[test]
fn undo_apply_reports_progress_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    write(&a, "a");
    write(&b, "b");
    let ops = vec![
        UndoOp::Trash {
            path: a.clone(),
            requires: None,
        },
        UndoOp::Trash {
            path: b.clone(),
            requires: None,
        },
    ];
    let seen = RefCell::new(Vec::<PathBuf>::new());
    let trash = |p: &Path| {
        seen.borrow_mut().push(p.into());
        if seen.borrow().len() == 2 {
            Err(io::Error::other("boom"))
        } else {
            fs::remove_file(p)
        }
    };
    let (done, msg) = apply(&ops, &trash, &|_| {}).unwrap_err();
    assert_eq!(done, 1);
    assert!(msg.contains("boom"));
    assert!(!a.exists() && b.exists());
}

#[test]
fn notify_and_noop_steps_plan_nothing() {
    let p = Path::new("a.txt");
    let mut failed = step("move", p, Path::new("b.txt"));
    failed.error = Some("x".into());
    let steps = vec![
        step("notify", p, p),
        step("rename", p, p),
        failed,
        StepRecord {
            action: "move".into(),
            input: p.into(),
            output: None,
            error: None,
        },
    ];
    assert!(plan(&steps, &UndoData::default()).is_empty());
}
