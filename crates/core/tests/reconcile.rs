use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use winflow_core::actions::StepOutcome;
use winflow_core::{
    identical, partial_path, reconcile, Action, IntentPhase, Reconciled, StepIntent,
};

struct Fx {
    dir: TempDir,
}

impl Fx {
    fn new() -> Fx {
        Fx {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn p(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn write(&self, name: &str, body: &str) -> PathBuf {
        let p = self.p(name);
        fs::write(&p, body).unwrap();
        p
    }
    fn intent(&self, action: Action, phase: IntentPhase) -> StepIntent {
        StepIntent {
            index: 0,
            node_id: None,
            action,
            input: self.p("in.txt"),
            target: self.p("out.txt"),
            partial: Some(self.partial()),
            phase,
            made_from: None,
        }
    }
    fn mv(&self) -> StepIntent {
        self.intent(
            Action::Move {
                destination: self.dir.path().to_path_buf(),
            },
            IntentPhase::Planned,
        )
    }
    fn copy(&self) -> StepIntent {
        self.intent(
            Action::Copy {
                destination: self.dir.path().to_path_buf(),
            },
            IntentPhase::Planned,
        )
    }
    fn convert(&self, keep: bool, phase: IntentPhase) -> StepIntent {
        self.intent(Action::ConvertToPdf { keep_source: keep }, phase)
    }
    fn partial(&self) -> PathBuf {
        partial_path(self.dir.path(), "tok", 0)
    }
}

fn done(output: &Path, target: &Path) -> Reconciled {
    Reconciled::Done(StepOutcome {
        output: output.to_path_buf(),
        produced: vec![target.to_path_buf()],
    })
}

#[test]
fn move_not_started_redo() {
    let f = Fx::new();
    let i = f.write("in.txt", "a");
    assert_eq!(reconcile(&f.mv()).unwrap(), Reconciled::Redo);
    assert!(i.exists());
}

#[test]
fn move_not_started_removes_stale_partial() {
    let f = Fx::new();
    f.write("in.txt", "a");
    f.write(".winflow-tok-0.partial", "a");
    assert_eq!(reconcile(&f.mv()).unwrap(), Reconciled::Redo);
    assert!(!f.partial().exists());
}

#[test]
fn move_done_but_not_journaled() {
    let f = Fx::new();
    let t = f.write("out.txt", "a");
    f.write(".winflow-tok-0.partial", "a");
    assert_eq!(reconcile(&f.mv()).unwrap(), done(&t, &t));
    assert!(t.exists());
    assert!(!f.partial().exists());
}

#[test]
fn move_interrupted_after_link_removes_source() {
    let f = Fx::new();
    let i = f.write("in.txt", "same");
    let t = f.write("out.txt", "same");
    f.write(".winflow-tok-0.partial", "same");
    assert_eq!(reconcile(&f.mv()).unwrap(), done(&t, &t));
    assert!(!i.exists());
    assert!(t.exists());
    assert!(!f.partial().exists());
}

#[test]
fn move_target_taken_by_someone_else_redo() {
    let f = Fx::new();
    let i = f.write("in.txt", "mine");
    let t = f.write("out.txt", "theirs");
    f.write(".winflow-tok-0.partial", "mine");
    assert_eq!(reconcile(&f.mv()).unwrap(), Reconciled::Redo);
    assert_eq!(fs::read_to_string(&i).unwrap(), "mine");
    assert_eq!(fs::read_to_string(&t).unwrap(), "theirs");
    assert!(!f.partial().exists());
}

#[test]
fn move_same_size_different_content_is_not_identical() {
    let f = Fx::new();
    let i = f.write("in.txt", "aaaa");
    f.write("out.txt", "aaab");
    assert_eq!(reconcile(&f.mv()).unwrap(), Reconciled::Redo);
    assert!(i.exists());
}

#[test]
fn move_both_missing_keeps_partial() {
    let f = Fx::new();
    f.write(".winflow-tok-0.partial", "only copy");
    assert_eq!(
        reconcile(&f.mv()).unwrap(),
        Reconciled::SourceMissing(f.p("in.txt"))
    );
    assert!(f.partial().exists());
}

#[test]
fn copy_done_keeps_source() {
    let f = Fx::new();
    let i = f.write("in.txt", "data");
    let t = f.write("out.txt", "data");
    f.write(".winflow-tok-0.partial", "data");
    assert_eq!(reconcile(&f.copy()).unwrap(), done(&i, &t));
    assert!(i.exists() && t.exists());
    assert!(!f.partial().exists());
}

#[test]
fn copy_truncated_partial_redo() {
    let f = Fx::new();
    let i = f.write("in.txt", "data");
    f.write(".winflow-tok-0.partial", "da");
    assert_eq!(reconcile(&f.copy()).unwrap(), Reconciled::Redo);
    assert!(!f.partial().exists());
    assert!(i.exists());
}

#[test]
fn copy_target_differs_redo_and_keeps_target() {
    let f = Fx::new();
    f.write("in.txt", "data");
    let t = f.write("out.txt", "other");
    assert_eq!(reconcile(&f.copy()).unwrap(), Reconciled::Redo);
    assert!(t.exists());
}

#[test]
fn convert_placed_finishes_and_deletes_source() {
    let f = Fx::new();
    let i = f.write("in.txt", "doc");
    let t = f.write("out.txt", "pdf");
    f.write(".winflow-tok-0.partial", "pdf");
    let r = reconcile(&f.convert(false, IntentPhase::Placed)).unwrap();
    assert_eq!(r, done(&t, &t));
    assert!(!i.exists());
    assert!(!f.partial().exists());
    assert!(t.exists());
}

#[test]
fn convert_placed_source_already_deleted() {
    let f = Fx::new();
    let t = f.write("out.txt", "pdf");
    let r = reconcile(&f.convert(false, IntentPhase::Placed)).unwrap();
    assert_eq!(r, done(&t, &t));
}

#[test]
fn convert_placed_keep_source() {
    let f = Fx::new();
    let i = f.write("in.txt", "doc");
    let t = f.write("out.txt", "pdf");
    f.write(".winflow-tok-0.partial", "pdf");
    let r = reconcile(&f.convert(true, IntentPhase::Placed)).unwrap();
    assert_eq!(r, done(&t, &t));
    assert!(i.exists());
    assert!(!f.partial().exists());
}

#[test]
fn convert_planned_partial_identical_to_target_counts_as_placed() {
    let f = Fx::new();
    let i = f.write("in.txt", "doc");
    let t = f.write("out.txt", "pdf");
    f.write(".winflow-tok-0.partial", "pdf");
    let r = reconcile(&f.convert(false, IntentPhase::Planned)).unwrap();
    assert_eq!(r, done(&t, &t));
    assert!(!i.exists());
    assert!(!f.partial().exists());

    let g = Fx::new();
    let i = g.write("in.txt", "doc");
    g.write("out.txt", "pdf");
    g.write(".winflow-tok-0.partial", "pdf");
    reconcile(&g.convert(true, IntentPhase::Planned)).unwrap();
    assert!(i.exists());
}

#[test]
fn convert_planned_otherwise_redo() {
    let f = Fx::new();
    let i = f.write("in.txt", "doc");
    assert_eq!(
        reconcile(&f.convert(false, IntentPhase::Planned)).unwrap(),
        Reconciled::Redo
    );
    assert!(i.exists());

    let g = Fx::new();
    let i = g.write("in.txt", "doc");
    let t = g.write("out.txt", "foreign");
    g.write(".winflow-tok-0.partial", "pdf");
    assert_eq!(
        reconcile(&g.convert(false, IntentPhase::Planned)).unwrap(),
        Reconciled::Redo
    );
    assert!(i.exists());
    assert_eq!(fs::read_to_string(&t).unwrap(), "foreign");
    assert!(!g.partial().exists());
}

#[test]
fn convert_placed_without_target_never_deletes_source() {
    let f = Fx::new();
    let i = f.write("in.txt", "doc");
    assert_eq!(
        reconcile(&f.convert(false, IntentPhase::Placed)).unwrap(),
        Reconciled::Redo
    );
    assert!(i.exists());
}

#[test]
fn missing_input_otherwise_is_source_missing() {
    let f = Fx::new();
    let p = f.write(".winflow-tok-0.partial", "x");
    let mi = f.p("in.txt");
    assert_eq!(
        reconcile(&f.copy()).unwrap(),
        Reconciled::SourceMissing(mi.clone())
    );
    assert_eq!(
        reconcile(&f.convert(false, IntentPhase::Planned)).unwrap(),
        Reconciled::SourceMissing(mi)
    );
    assert!(p.exists());
}

#[test]
fn partial_none_is_fine() {
    let f = Fx::new();
    f.write("in.txt", "a");
    let mut i = f.mv();
    i.partial = None;
    assert_eq!(reconcile(&i).unwrap(), Reconciled::Redo);
}

#[test]
fn identical_compares_blocks() {
    let f = Fx::new();
    let big = "x".repeat(200_000);
    let a = f.write("a", &big);
    f.write("b", &big);
    assert!(identical(&a, &f.p("b")).unwrap());
    let mut other = big.clone().into_bytes();
    other[150_000] = b'y';
    fs::write(f.p("c"), other).unwrap();
    assert!(!identical(&a, &f.p("c")).unwrap());
    fs::write(f.p("d"), "short").unwrap();
    assert!(!identical(&a, &f.p("d")).unwrap());
    assert!(identical(&a, &f.p("missing")).is_err());
}

#[test]
fn reconcile_change_extension_like_rename() {
    let fx = Fx::new();
    fx.write("out.txt", "body");
    let intent = fx.intent(
        Action::ChangeExtension {
            extension: "cbz".into(),
        },
        IntentPhase::Planned,
    );
    assert_eq!(
        reconcile(&intent).unwrap(),
        done(&fx.p("out.txt"), &fx.p("out.txt"))
    );
}

#[test]
fn reconcile_does_not_rerun_script() {
    let f = Fx::new();
    f.write("in.txt", "x");
    let intent = f.intent(
        Action::RunScript {
            script: "exit 0".into(),
            timeout_secs: 60,
        },
        IntentPhase::Planned,
    );
    match reconcile(&intent) {
        Err(e) => {
            assert!(!e.is_transient());
            assert_eq!(e.to_string(), "Le script a été interrompu par l'arrêt de l'agent : vérifiez son effet avant de réessayer.");
        }
        other => panic!("expected an error, got {other:?}"),
    }
}
