use chrono::{Local, TimeZone};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tempfile::TempDir;
use winflow_core::actions::*;
use winflow_core::convert::ConvertError;
use winflow_core::script::ScriptRunner;
use winflow_core::testing::{FakeConverter, JournalCall, RecordingJournal, RecordingNotifier};
use winflow_core::{
    partial_path, unique_token, Action, IntentPhase, Journal, NoJournal, StepIntent,
};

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
            script: None,
            rule_name: "",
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

#[test]
fn move_file_never_replaces_an_existing_file() {
    let f = Fixture::new();
    fs::write(f.path("b.pdf"), "b").unwrap();
    let err = move_file(&f.path("scan.pdf"), &f.path("b.pdf")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(f.path("b.pdf")).unwrap(), "b");
    assert!(f.path("scan.pdf").exists());
}

/// Simulates another run creating the PDF name while this conversion is in progress.
struct RacingConverter;
impl winflow_core::convert::PdfConverter for RacingConverter {
    fn name(&self) -> &'static str {
        "Racing"
    }
    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
        fs::write(input.with_file_name("rapport.pdf"), "other run").unwrap();
        let out = out_dir.join("rapport.pdf");
        fs::write(&out, "%PDF-new").unwrap();
        Ok(out)
    }
}

#[test]
fn convert_never_overwrites_a_pdf_created_during_conversion() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    let ctx = ActionContext {
        converter: Some(&RacingConverter),
        ..f.ctx()
    };
    let out = apply(
        &Action::ConvertToPdf { keep_source: true },
        &f.path("rapport.docx"),
        &ctx,
    )
    .unwrap();
    assert_eq!(out.output, f.path("rapport (1).pdf"));
    assert_eq!(
        fs::read_to_string(f.path("rapport.pdf")).unwrap(),
        "other run"
    );
    assert_eq!(
        fs::read_to_string(f.path("rapport (1).pdf")).unwrap(),
        "%PDF-new"
    );
}

#[test]
fn convert_keeps_dots_in_the_name() {
    let f = Fixture::new();
    fs::write(f.path("Facture 2026.03.docx"), "doc").unwrap();
    let out = f
        .apply(
            Action::ConvertToPdf { keep_source: true },
            &f.path("Facture 2026.03.docx"),
        )
        .unwrap();
    assert_eq!(out.output, f.path("Facture 2026.03.pdf"));
}

#[test]
fn apply_reports_targets_before_writing_them() {
    let f = Fixture::new();
    let seen = std::sync::Mutex::new(Vec::new());
    let out = apply_with(
        &Action::Rename {
            template: "renamed".into(),
        },
        &f.path("scan.pdf"),
        &f.ctx(),
        &|p: &Path| seen.lock().unwrap().push((p.to_path_buf(), p.exists())),
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec![(out.output.clone(), false)]);
}

#[test]
fn convert_leaves_a_pdf_as_is() {
    let f = Fixture::new();
    let out = f
        .apply(
            Action::ConvertToPdf { keep_source: false },
            &f.path("scan.pdf"),
        )
        .unwrap();
    assert_eq!(out.output, f.path("scan.pdf"));
    assert!(out.produced.is_empty());
    assert!(f.path("scan.pdf").exists());
    assert_eq!(f.converter.calls(), 0);
}

// --- Step journal and `.partial` placement (spec §6.2, §6.6.5) ---

const TOKEN: &str = "job7";
const INDEX: usize = 2;

impl Fixture {
    fn step(
        &self,
        action: &Action,
        current: &Path,
        journal: &dyn Journal,
    ) -> Result<StepOutcome, ActionError> {
        self.step_with(action, current, journal, &|_| {})
    }

    fn step_with(
        &self,
        action: &Action,
        current: &Path,
        journal: &dyn Journal,
        on_target: &dyn Fn(&Path),
    ) -> Result<StepOutcome, ActionError> {
        apply_step(
            action,
            current,
            &self.ctx(),
            &StepEnv {
                index: INDEX,
                node_id: None,
                token: TOKEN,
                journal,
                previous: None,
                on_target,
            },
        )
    }
}

/// Every `*.partial` under `dir`, at any depth.
fn partials(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(partials(&path));
        } else if path.extension().is_some_and(|e| e == "partial") {
            found.push(path);
        }
    }
    found
}

/// The four actions that create a file, each with the input it needs and the target it would create.
fn file_creating_steps(f: &Fixture) -> Vec<(Action, PathBuf, PathBuf)> {
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    vec![
        (rename("renamed"), f.path("scan.pdf"), f.path("renamed.pdf")),
        (
            Action::Move {
                destination: f.path("m"),
            },
            f.path("scan.pdf"),
            f.path("m").join("scan.pdf"),
        ),
        (
            Action::Copy {
                destination: f.path("c"),
            },
            f.path("scan.pdf"),
            f.path("c").join("scan.pdf"),
        ),
        (
            Action::ConvertToPdf { keep_source: false },
            f.path("rapport.docx"),
            f.path("rapport.pdf"),
        ),
    ]
}

#[test]
fn partial_path_is_hidden_and_deterministic() {
    assert_eq!(
        partial_path(Path::new("dir"), "job7", 2),
        Path::new("dir").join(".winflow-job7-2.partial")
    );
    let (a, b) = (unique_token(), unique_token());
    assert_ne!(a, b);
    assert!(a.starts_with(&format!("p{}-", std::process::id())), "{a}");
}

#[test]
fn copy_goes_through_partial_and_leaves_none() {
    let f = Fixture::new();
    let journal = RecordingJournal::default();
    let copy = Action::Copy {
        destination: f.path("drive"),
    };
    let out = f.step(&copy, &f.path("scan.pdf"), &journal).unwrap();

    let target = f.path("drive").join("scan.pdf");
    assert_eq!(out.produced, vec![target.clone()]);
    assert_eq!(fs::read_to_string(&target).unwrap(), "x");
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
    assert_eq!(
        journal.calls(),
        vec![JournalCall::Intent(StepIntent {
            index: INDEX,
            node_id: None,
            action: copy,
            input: f.path("scan.pdf"),
            target,
            partial: Some(partial_path(&f.path("drive"), TOKEN, INDEX)),
            phase: IntentPhase::Planned,
            made_from: None,
        })]
    );
}

/// Checks, at the moment of each journal call, what is already on disk.
#[derive(Default)]
struct DiskCheckingJournal {
    intents: std::sync::Mutex<Vec<StepIntent>>,
    placed: std::sync::Mutex<Vec<StepIntent>>,
}

impl Journal for DiskCheckingJournal {
    fn intent(&self, i: &StepIntent) -> Result<(), String> {
        assert!(!i.target.exists(), "intent after {:?} exists", i.target);
        assert!(i.input.exists(), "input gone before the intent");
        assert_eq!(i.phase, IntentPhase::Planned);
        self.intents.lock().unwrap().push(i.clone());
        Ok(())
    }
    fn placed(&self, i: &StepIntent) -> Result<(), String> {
        assert!(i.target.exists(), "placed before {:?} exists", i.target);
        assert!(i.input.exists(), "source deleted before `placed`");
        assert_eq!(i.phase, IntentPhase::Placed);
        self.placed.lock().unwrap().push(i.clone());
        Ok(())
    }
    fn step_done(
        &self,
        _: usize,
        _: &winflow_core::engine::StepRecord,
        _: &[PathBuf],
        _: &Path,
    ) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn intent_is_journaled_before_target_exists() {
    for i in 0..4 {
        let f = Fixture::new();
        let (action, input, target) = file_creating_steps(&f).swap_remove(i);
        let journal = DiskCheckingJournal::default();
        let out = f.step(&action, &input, &journal).unwrap();
        assert_eq!(out.produced, vec![target.clone()], "{action:?}");
        let intents = journal.intents.lock().unwrap();
        assert_eq!(intents.len(), 1, "{action:?}");
        assert_eq!(intents[0].target, target);
        assert_eq!(intents[0].input, input);
        assert_eq!(intents[0].action, action);
        assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new(), "{action:?}");
    }
}

#[test]
fn intent_is_journaled_for_every_candidate_name() {
    let f = Fixture::new();
    fs::create_dir(f.path("drive")).unwrap();
    let journal = RecordingJournal::default();
    // Another process takes the first name between the check and the write.
    let taken = std::sync::Mutex::new(false);
    let race = |dst: &Path| {
        let mut taken = taken.lock().unwrap();
        if !*taken {
            *taken = true;
            fs::write(dst, "other").unwrap();
        }
    };
    let copy = Action::Copy {
        destination: f.path("drive"),
    };
    let out = f
        .step_with(&copy, &f.path("scan.pdf"), &journal, &race)
        .unwrap();

    assert_eq!(out.produced, vec![f.path("drive").join("scan (1).pdf")]);
    assert_eq!(
        fs::read_to_string(f.path("drive").join("scan.pdf")).unwrap(),
        "other"
    );
    let targets: Vec<PathBuf> = journal
        .calls()
        .into_iter()
        .map(|c| match c {
            JournalCall::Intent(i) => i.target,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        targets,
        vec![
            f.path("drive").join("scan.pdf"),
            f.path("drive").join("scan (1).pdf")
        ]
    );
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn convert_journals_placed_before_deleting_source() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    let made_from = winflow_core::paths::fingerprint_path(&f.path("rapport.docx")).ok();
    let journal = DiskCheckingJournal::default();
    let convert = Action::ConvertToPdf { keep_source: false };
    let out = f.step(&convert, &f.path("rapport.docx"), &journal).unwrap();

    assert_eq!(out.output, f.path("rapport.pdf"));
    assert_eq!(fs::read_to_string(&out.output).unwrap(), "%PDF-fake");
    assert!(!f.path("rapport.docx").exists());
    let placed = journal.placed.lock().unwrap();
    assert_eq!(
        *placed,
        vec![StepIntent {
            index: INDEX,
            node_id: None,
            action: convert,
            input: f.path("rapport.docx"),
            target: f.path("rapport.pdf"),
            partial: Some(partial_path(f.dir.path(), TOKEN, INDEX)),
            phase: IntentPhase::Placed,
            made_from,
        }]
    );
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn pdf_passthrough_and_notify_write_no_intent() {
    let f = Fixture::new();
    let journal = RecordingJournal::default();
    f.step(
        &Action::ConvertToPdf { keep_source: false },
        &f.path("scan.pdf"),
        &journal,
    )
    .unwrap();
    f.step(
        &Action::Notify {
            title: "t".into(),
            body: "b".into(),
        },
        &f.path("scan.pdf"),
        &journal,
    )
    .unwrap();
    assert_eq!(journal.calls(), vec![]);
}

/// A journal whose writes are refused: the first `intent` after `accept` successful ones, and `placed`.
struct FailingJournal {
    accept: usize,
    seen: std::sync::Mutex<usize>,
}

impl FailingJournal {
    fn refusing_from(accept: usize) -> FailingJournal {
        FailingJournal {
            accept,
            seen: std::sync::Mutex::new(0),
        }
    }
}

impl Journal for FailingJournal {
    fn intent(&self, _: &StepIntent) -> Result<(), String> {
        let mut seen = self.seen.lock().unwrap();
        *seen += 1;
        if *seen > self.accept {
            Err("disque".into())
        } else {
            Ok(())
        }
    }
    fn placed(&self, _: &StepIntent) -> Result<(), String> {
        Err("disque".into())
    }
    fn step_done(
        &self,
        _: usize,
        _: &winflow_core::engine::StepRecord,
        _: &[PathBuf],
        _: &Path,
    ) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn journal_failure_stops_before_touching_disk() {
    for i in 0..4 {
        let f = Fixture::new();
        let (action, input, target) = file_creating_steps(&f).swap_remove(i);
        let before = fs::read(&input).unwrap();
        let err = f
            .step(&action, &input, &FailingJournal::refusing_from(0))
            .unwrap_err();
        assert_eq!(err, ActionError::Journal("disque".into()), "{action:?}");
        assert_eq!(fs::read(&input).unwrap(), before, "{action:?}");
        assert!(!target.exists(), "{action:?}");
        assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new(), "{action:?}");
    }
}

#[test]
fn journal_failure_after_partial_was_written_removes_it() {
    let f = Fixture::new();
    fs::create_dir(f.path("drive")).unwrap();
    // The first name is taken while the step runs, and the journal refuses the second candidate.
    let race = |dst: &Path| {
        if dst.file_name().is_some_and(|n| n == "scan.pdf") {
            fs::write(dst, "other").unwrap();
        }
    };
    let err = f
        .step_with(
            &Action::Copy {
                destination: f.path("drive"),
            },
            &f.path("scan.pdf"),
            &FailingJournal::refusing_from(1),
            &race,
        )
        .unwrap_err();
    assert_eq!(err, ActionError::Journal("disque".into()));
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
    assert!(!f.path("drive").join("scan (1).pdf").exists());
    assert_eq!(fs::read_to_string(f.path("scan.pdf")).unwrap(), "x");
}

#[test]
fn convert_placed_failure_keeps_source_and_placed_pdf() {
    let f = Fixture::new();
    fs::write(f.path("rapport.docx"), "doc").unwrap();
    let err = f
        .step(
            &Action::ConvertToPdf { keep_source: false },
            &f.path("rapport.docx"),
            &FailingJournal::refusing_from(usize::MAX),
        )
        .unwrap_err();
    assert_eq!(err, ActionError::Journal("disque".into()));
    assert!(f.path("rapport.docx").exists());
    // Left for reconciliation (spec §6.6.5): phase `planned` with P and T identical counts as placed.
    assert_eq!(
        fs::read_to_string(f.path("rapport.pdf")).unwrap(),
        "%PDF-fake"
    );
    assert_eq!(
        fs::read_to_string(partial_path(f.dir.path(), TOKEN, INDEX)).unwrap(),
        "%PDF-fake"
    );
}

#[test]
fn folder_at_candidate_name_is_skipped() {
    let f = Fixture::new();
    fs::create_dir(f.path("drive")).unwrap();
    // The candidate name becomes a folder once chosen: Windows and Linux both report `AlreadyExists`.
    let race = |dst: &Path| {
        if dst.file_name().is_some_and(|n| n == "scan.pdf") {
            fs::create_dir(dst).unwrap();
        }
    };
    let out = f
        .step_with(
            &Action::Copy {
                destination: f.path("drive"),
            },
            &f.path("scan.pdf"),
            &RecordingJournal::default(),
            &race,
        )
        .unwrap();
    assert_eq!(out.produced, vec![f.path("drive").join("scan (1).pdf")]);
    assert_eq!(fs::read_to_string(&out.produced[0]).unwrap(), "x");
    assert!(f.path("drive").join("scan.pdf").is_dir());
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn failed_copy_removes_partial() {
    let f = Fixture::new();
    fs::create_dir(f.path("drive")).unwrap();
    // A 253-character name: once the first candidate is taken, `name (1).pdf` exceeds the 255-character
    // limit (NTFS and Linux alike), so placing the work file fails after it was written.
    let name = format!("{}.pdf", "a".repeat(249));
    fs::write(f.path(&name), "x").unwrap();
    let race = |dst: &Path| {
        if dst.file_name().is_some_and(|n| n == name.as_str()) {
            fs::write(dst, "other").unwrap();
        }
    };
    let err = f
        .step_with(
            &Action::Copy {
                destination: f.path("drive"),
            },
            &f.path(&name),
            &RecordingJournal::default(),
            &race,
        )
        .unwrap_err();
    assert!(matches!(err, ActionError::Io(_)), "{err:?}");
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
    assert_eq!(
        fs::read_to_string(f.path("drive").join(&name)).unwrap(),
        "other"
    );
    assert_eq!(fs::read_to_string(f.path(&name)).unwrap(), "x");
}

#[test]
fn move_to_destination_that_is_a_file_fails_fast() {
    let moving = |destination| Action::Move { destination };
    let copying = |destination| Action::Copy { destination };
    for make in [moving, copying] {
        let f = Fixture::new();
        fs::write(f.path("dest"), "not a folder").unwrap();
        let action = make(f.path("dest"));
        let journal = RecordingJournal::default();
        let err = f.step(&action, &f.path("scan.pdf"), &journal).unwrap_err();

        // Only the final link or exclusive create may mean "name taken": anything else fails at once.
        assert!(matches!(err, ActionError::Io(_)), "{action:?} → {err:?}");
        assert_eq!(journal.calls().len(), 1, "{action:?}");
        assert_eq!(fs::read_to_string(f.path("scan.pdf")).unwrap(), "x");
        assert_eq!(fs::read_to_string(f.path("dest")).unwrap(), "not a folder");
        assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new(), "{action:?}");
    }
}

#[test]
fn leftover_partial_is_replaced() {
    let f = Fixture::new();
    fs::create_dir(f.path("drive")).unwrap();
    fs::write(partial_path(&f.path("drive"), TOKEN, INDEX), "stale").unwrap();
    let out = f
        .step(
            &Action::Copy {
                destination: f.path("drive"),
            },
            &f.path("scan.pdf"),
            &NoJournal,
        )
        .unwrap();
    assert_eq!(fs::read_to_string(&out.produced[0]).unwrap(), "x");
    assert_eq!(partials(f.dir.path()), Vec::<PathBuf>::new());
}

fn io_failure(kind: std::io::ErrorKind, os_code: Option<i32>) -> ActionError {
    ActionError::Io(IoFailure {
        kind,
        os_code,
        message: "test".into(),
    })
}

#[test]
fn transient_errors_follow_spec_table() {
    use std::io::ErrorKind as K;
    for code in [32, 33, 21, 53, 64, 112, 39] {
        assert!(
            io_failure(K::Other, Some(code)).is_transient(),
            "os code {code}"
        );
    }
    for kind in [
        K::PermissionDenied,
        K::StorageFull,
        K::ResourceBusy,
        K::TimedOut,
        K::Interrupted,
    ] {
        assert!(io_failure(kind, None).is_transient(), "{kind:?}");
    }
    assert!(ActionError::Convert(ConvertError::Timeout).is_transient());
    assert!(ActionError::Convert(ConvertError::Failed("x".into())).is_transient());
    assert!(ActionError::Journal("x".into()).is_transient());

    assert!(!ActionError::Template(winflow_core::template::TemplateError::Unclosed).is_transient());
    assert!(!ActionError::Convert(ConvertError::Unsupported("png".into())).is_transient());
    assert!(!ActionError::Convert(ConvertError::NoConverter).is_transient());
    assert!(!ActionError::SourceMissing(PathBuf::from("a")).is_transient());
    assert!(!io_failure(K::AlreadyExists, None).is_transient());
    assert!(!io_failure(K::NotFound, None).is_transient());
}

#[test]
fn io_failure_keeps_kind_and_os_code() {
    let err = ActionError::from(std::io::Error::from_raw_os_error(32));
    match &err {
        ActionError::Io(f) => assert_eq!(f.os_code, Some(32)),
        other => panic!("unexpected {other:?}"),
    }
    assert!(err.to_string().starts_with("Erreur de fichier : "));
}

fn change_ext(e: &str) -> Action {
    Action::ChangeExtension {
        extension: e.into(),
    }
}

#[test]
fn change_extension_renames_in_place() {
    let f = Fixture::new();
    let out = f.apply(change_ext("cbz"), &f.path("scan.pdf")).unwrap();
    assert_eq!(out.output, f.path("scan.cbz"));
    assert!(!f.path("scan.pdf").exists());
    assert_eq!(fs::read_to_string(f.path("scan.cbz")).unwrap(), "x");
    assert_eq!(out.produced, vec![out.output.clone()]);
}

#[test]
fn change_extension_never_overwrites() {
    let f = Fixture::new();
    fs::write(f.path("scan.cbz"), "old").unwrap();
    let out = f.apply(change_ext("cbz"), &f.path("scan.pdf")).unwrap();
    assert_eq!(out.output, f.path("scan (1).cbz"));
    assert_eq!(fs::read_to_string(f.path("scan.cbz")).unwrap(), "old");
}

#[test]
fn change_extension_same_ext_is_noop() {
    let f = Fixture::new();
    fs::write(f.path("a.CBZ"), "z").unwrap();
    let out = f.apply(change_ext("cbz"), &f.path("a.CBZ")).unwrap();
    assert_eq!(out.output, f.path("a.CBZ"));
    assert!(out.produced.is_empty());
}

#[test]
fn change_extension_adds_missing_ext() {
    let f = Fixture::new();
    fs::write(f.path("Makefile"), "m").unwrap();
    let out = f.apply(change_ext("cbz"), &f.path("Makefile")).unwrap();
    assert_eq!(out.output, f.path("Makefile.cbz"));
    assert!(!f.path("Makefile").exists());
}

#[test]
fn change_extension_same_non_ascii_ext_is_noop() {
    let f = Fixture::new();
    fs::write(f.path("livre.ÉPUB"), "e").unwrap();
    let out = f.apply(change_ext("épub"), &f.path("livre.ÉPUB")).unwrap();
    assert_eq!(out.output, f.path("livre.ÉPUB"));
    assert!(out.produced.is_empty());
}

type ScriptCall = (String, Option<PathBuf>, String, Duration);

struct FakeScript {
    calls: Mutex<Vec<ScriptCall>>,
    result: Result<(), String>,
}

impl ScriptRunner for FakeScript {
    fn run(
        &self,
        script: &str,
        file: Option<&Path>,
        rule_name: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        self.calls.lock().unwrap().push((
            script.into(),
            file.map(Path::to_path_buf),
            rule_name.into(),
            timeout,
        ));
        self.result.clone()
    }
}

fn run_script_action() -> Action {
    Action::RunScript {
        script: "exit 0".into(),
        timeout_secs: 42,
    }
}

#[test]
fn script_step_passes_file_and_keeps_path() {
    let f = Fixture::new();
    let runner = FakeScript {
        calls: Mutex::default(),
        result: Ok(()),
    };
    let ctx = ActionContext {
        script: Some(&runner),
        rule_name: "Ma règle",
        ..f.ctx()
    };
    let out = apply(&run_script_action(), &f.path("scan.pdf"), &ctx).unwrap();
    assert_eq!(out.output, f.path("scan.pdf"));
    assert!(out.produced.is_empty());
    assert_eq!(
        *runner.calls.lock().unwrap(),
        vec![(
            "exit 0".to_string(),
            Some(f.path("scan.pdf")),
            "Ma règle".to_string(),
            Duration::from_secs(42)
        )]
    );
}

#[test]
fn script_failure_is_permanent() {
    let f = Fixture::new();
    let runner = FakeScript {
        calls: Mutex::default(),
        result: Err("Le script a échoué (code 3) : boum".into()),
    };
    let ctx = ActionContext {
        script: Some(&runner),
        ..f.ctx()
    };
    let err = apply(&run_script_action(), &f.path("scan.pdf"), &ctx).unwrap_err();
    assert!(!err.is_transient());
    assert_eq!(err.to_string(), "Le script a échoué (code 3) : boum");
}

#[test]
fn script_without_runner_is_unavailable() {
    let f = Fixture::new();
    let err = f
        .apply(run_script_action(), &f.path("scan.pdf"))
        .unwrap_err();
    assert!(!err.is_transient());
    assert_eq!(err.to_string(), "Exécution de script indisponible.");
}
