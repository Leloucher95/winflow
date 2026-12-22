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
        ..Default::default()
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
    // Worst case on purpose: same size and same modification time as the file to restore, other bytes.
    let mtime = fs::metadata(&b).unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let ops = plan(&steps, &data);
    let err = check(&ops, &data).unwrap_err();
    assert!(
        err.starts_with("L'emplacement d'origine est occupé : "),
        "{err}"
    );
    // Even without the check, apply must not delete either file.
    assert!(apply(&ops, &real_trash, &|_| {}).is_err());
    assert_eq!(fs::read_to_string(&a).unwrap(), "new");
    assert_eq!(fs::read_to_string(&b).unwrap(), "one");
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
            ..Default::default()
        },
    ];
    assert!(plan(&steps, &UndoData::default()).is_empty());
}

#[test]
fn apply_restore_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("from.txt"), dir.path().join("to.txt"));
    write(&from, "from");
    write(&to, "to");
    let ops = vec![UndoOp::Restore {
        from: from.clone(),
        to: to.clone(),
    }];
    assert!(apply(&ops, &real_trash, &|_| {}).is_err());
    assert_eq!(fs::read_to_string(&from).unwrap(), "from");
    assert_eq!(fs::read_to_string(&to).unwrap(), "to");
}

#[test]
fn check_refuses_unlisted_from_not_made_present() {
    let dir = tempfile::tempdir().unwrap();
    let (zip, cbz, out) = (
        dir.path().join("in/a.zip"),
        dir.path().join("in/a.cbz"),
        dir.path().join("out/a.cbz"),
    );
    write(&out, "content");
    let data = UndoData::capture(Some(&out), &[cbz.clone(), out.clone()]);
    // Wrong order: in/a.cbz is not on disk yet when it is restored.
    let ops = vec![
        UndoOp::Restore {
            from: cbz.clone(),
            to: zip.clone(),
        },
        UndoOp::Restore {
            from: out.clone(),
            to: cbz.clone(),
        },
    ];
    let err = check(&ops, &data).unwrap_err();
    assert!(
        err.starts_with("Le fichier a été modifié ou déplacé depuis : "),
        "{err}"
    );
    assert!(out.exists() && !zip.exists() && !cbz.exists());
}

#[test]
fn undo_refuses_changed_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (x, bak) = (dir.path().join("in/x.txt"), dir.path().join("bak/x.txt"));
    write(&x, "x");
    write(&bak, "x");
    let steps = vec![step("copy", &x, &x)];
    let data = UndoData::capture(Some(&x), std::slice::from_ref(&bak));
    write(&bak, "edited by the user");
    let err = check(&plan(&steps, &data), &data).unwrap_err();
    assert!(
        err.starts_with("Le fichier a été modifié ou déplacé depuis : "),
        "{err}"
    );
    assert!(bak.exists());
}

#[test]
fn check_accepts_target_freed_by_earlier_op() {
    let dir = tempfile::tempdir().unwrap();
    let (x, y, z) = (
        dir.path().join("x.txt"),
        dir.path().join("y.txt"),
        dir.path().join("z.txt"),
    );
    write(&x, "x");
    write(&y, "y");
    let data = UndoData::capture(None, &[x.clone(), y.clone()]);
    let ops = vec![
        UndoOp::Restore {
            from: y.clone(),
            to: z.clone(),
        },
        UndoOp::Restore {
            from: x.clone(),
            to: y.clone(),
        },
    ];
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert_eq!(fs::read_to_string(&z).unwrap(), "y");
    assert_eq!(fs::read_to_string(&y).unwrap(), "x");
}

#[test]
fn apply_announces_each_restore_target_before_moving() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        dir.path().join("a.txt"),
        dir.path().join("b.txt"),
        dir.path().join("sub/c.txt"),
    );
    write(&a, "a");
    write(&b, "b");
    let ops = vec![
        UndoOp::Restore {
            from: a.clone(),
            to: c.clone(),
        },
        UndoOp::Restore {
            from: b.clone(),
            to: a.clone(),
        },
    ];
    let seen = RefCell::new(Vec::<(PathBuf, bool)>::new());
    let on_target = |p: &Path| seen.borrow_mut().push((p.into(), p.exists()));
    apply(&ops, &real_trash, &on_target).unwrap();
    // Reported before the move (not there yet) and again once in place (a slow copy outlasts the guard).
    assert_eq!(
        *seen.borrow(),
        vec![(c.clone(), false), (c, true), (a.clone(), false), (a, true)]
    );
}

/// Ops of the run `a.zip → a.cbz → out/a.cbz`, its undo data, and the three paths.
fn chain(dir: &Path) -> (Vec<UndoOp>, UndoData, PathBuf, PathBuf, PathBuf) {
    let (a, b, c) = (
        dir.join("in/a.zip"),
        dir.join("in/a.cbz"),
        dir.join("out/a.cbz"),
    );
    write(&c, "content");
    let steps = vec![step("rename", &a, &b), step("move", &b, &c)];
    let data = UndoData::capture(Some(&c), &[b.clone(), c.clone()]);
    (plan(&steps, &data), data, a, b, c)
}

#[test]
fn interrupted_undo_resumes_after_a_done_restore() {
    let dir = tempfile::tempdir().unwrap();
    let (ops, data, a, b, c) = chain(dir.path());
    // The first op (c → b) was done by an undo that stopped before the second.
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    fs::rename(&c, &b).unwrap();
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "content");
    assert!(!b.exists() && !c.exists());
}

#[test]
fn interrupted_undo_finishes_a_restore_whose_source_was_not_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("out/a.cbz"), dir.path().join("in/a.cbz"));
    write(&from, "content");
    let data = UndoData::capture(Some(&from), std::slice::from_ref(&from));
    let ops = vec![UndoOp::Restore {
        from: from.clone(),
        to: to.clone(),
    }];
    // Linked into place, then the unlink of `from` failed.
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::hard_link(&from, &to).unwrap();
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert!(!from.exists());
    assert_eq!(fs::read_to_string(&to).unwrap(), "content");
}

#[test]
fn trash_of_a_missing_file_is_already_done() {
    let dir = tempfile::tempdir().unwrap();
    let bak = dir.path().join("bak/x.txt");
    write(&bak, "x");
    let data = UndoData::capture(None, std::slice::from_ref(&bak));
    let ops = vec![UndoOp::Trash {
        path: bak.clone(),
        requires: None,
    }];
    fs::remove_file(&bak).unwrap();
    check(&ops, &data).unwrap();
    let trash = |_: &Path| -> io::Result<()> { panic!("nothing left to trash") };
    apply(&ops, &trash, &|_| {}).unwrap();
}

/// A restore that cannot hard link (here: the source has used up its NTFS links) copies, keeping the
/// modification time.
#[cfg(windows)]
#[test]
fn restore_by_copy_keeps_modification_time() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("from.txt"), dir.path().join("to.txt"));
    write(&from, "content");
    let mtime = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options()
        .write(true)
        .open(&from)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let links = dir.path().join("links");
    fs::create_dir(&links).unwrap();
    let exhausted = (0..2000).any(|i| fs::hard_link(&from, links.join(i.to_string())).is_err());
    assert!(exhausted, "hard links never ran out");
    let ops = vec![UndoOp::Restore {
        from: from.clone(),
        to: to.clone(),
    }];
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert!(!from.exists());
    assert_eq!(fs::read_to_string(&to).unwrap(), "content");
    assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), mtime);
}

#[test]
fn case_only_rename_plans_nothing() {
    let steps = vec![step(
        "rename",
        Path::new("C:/in/a.zip"),
        Path::new("C:/in/A.zip"),
    )];
    let ops = plan(&steps, &UndoData::default());
    assert_eq!(ops.is_empty(), cfg!(windows));
}

/// Ops of `a.zip → a.cbz → out/a.cbz` plus a copy into `bak/x.txt`: restore, restore, trash.
fn chain_with_copy(dir: &Path) -> (Vec<UndoOp>, UndoData, [PathBuf; 4]) {
    let (a, b, c, bak) = (
        dir.join("in/a.zip"),
        dir.join("in/a.cbz"),
        dir.join("out/a.cbz"),
        dir.join("bak/x.txt"),
    );
    write(&c, "content");
    write(&bak, "copy");
    let steps = vec![step("rename", &a, &b), step("move", &b, &c)];
    let data = UndoData::capture(Some(&c), &[b.clone(), c.clone(), bak.clone()]);
    let ops = plan(&steps, &data);
    assert_eq!(ops.len(), 3);
    (ops, data, [a, b, c, bak])
}

#[test]
fn interrupted_undo_resumes_after_a_done_chain() {
    let dir = tempfile::tempdir().unwrap();
    let (ops, data, [a, b, c, bak]) = chain_with_copy(dir.path());
    // Both restores were done; the trash failed.
    fs::create_dir_all(a.parent().unwrap()).unwrap();
    fs::rename(&c, &a).unwrap();
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "content");
    assert!(!b.exists() && !c.exists() && !bak.exists());
}

#[test]
fn interrupted_undo_resumes_mid_chain_before_a_trash() {
    let dir = tempfile::tempdir().unwrap();
    let (ops, data, [a, b, c, bak]) = chain_with_copy(dir.path());
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    fs::rename(&c, &b).unwrap();
    check(&ops, &data).unwrap();
    apply(&ops, &real_trash, &|_| {}).unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "content");
    assert!(!b.exists() && !c.exists() && !bak.exists());
}

#[test]
fn chain_with_a_lost_file_is_still_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (ops, data, [a, _, c, bak]) = chain_with_copy(dir.path());
    fs::remove_file(&c).unwrap();
    let err = check(&ops, &data).unwrap_err();
    assert!(
        err.starts_with("Le fichier a été modifié ou déplacé depuis : "),
        "{err}"
    );
    // At the end of the chain, but changed.
    write(&a, "other");
    let err = check(&ops, &data).unwrap_err();
    assert!(
        err.starts_with("Le fichier a été modifié ou déplacé depuis : "),
        "{err}"
    );
    assert!(bak.exists());
}

#[test]
fn source_and_target_naming_the_same_file_is_not_a_partial_restore() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("a.txt");
    let to = dir.path().join("sub/../a.txt");
    write(&from, "only copy");
    fs::create_dir(dir.path().join("sub")).unwrap();
    let data = UndoData::capture(Some(&from), std::slice::from_ref(&from));
    let ops = vec![UndoOp::Restore {
        from: from.clone(),
        to: to.clone(),
    }];
    assert!(check(&ops, &data).is_err());
    assert!(apply(&ops, &real_trash, &|_| {}).is_err());
    assert_eq!(fs::read_to_string(&from).unwrap(), "only copy");
}

#[test]
fn undo_plan_empty_when_script_ran() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.zip"), dir.path().join("a.cbz"));
    let steps = vec![step("rename", &a, &b), step("runScript", &b, &b)];
    let data = UndoData::capture(Some(&b), std::slice::from_ref(&b));
    assert!(plan(&steps, &data).is_empty());
    // A script that failed did not run to the end: the rest stays undoable.
    let mut failed = step("runScript", &b, &b);
    failed.error = Some("Le script a échoué (code 1) : x".into());
    failed.output = None;
    let steps = vec![step("rename", &a, &b), failed];
    assert_eq!(plan(&steps, &data).len(), 1);
}
