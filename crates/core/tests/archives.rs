//! Archives: reading what they hold, unpacking, packing, and doing it again after a crash.

mod common;

use chrono::Local;
use common::*;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use winflow_core::actions::{ActionContext, ActionError};
use winflow_core::archive::*;
use winflow_core::engine::{run_flow_durable, ChainOutcome, ChainState};
use winflow_core::simulate::simulate_rule;
use winflow_core::testing::{CrashingJournal, RecordingJournal, RecordingNotifier};
use winflow_core::undo::{self, UndoData};
use winflow_core::*;
use zip::write::SimpleFileOptions;

fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, bytes) in files {
        if name.ends_with('/') {
            zip.add_directory(*name, SimpleFileOptions::default())
                .unwrap();
        } else {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
    }
    zip.finish().unwrap();
}

fn run_from(actions: &[Action], state: ChainState, journal: &dyn Journal) -> ChainOutcome {
    let ctx = ActionContext {
        now: Local::now(),
        converter: None,
        notifier: &RecordingNotifier::default(),
        script: None,
        rule_name: "",
    };
    run_flow_durable(
        &Flow::line(actions.to_vec()),
        state,
        &ctx,
        journal,
        "job1",
        None,
        &|_| {},
    )
}

fn fresh(start: &Path) -> ChainState {
    ChainState {
        next_index: 0,
        current: start.to_path_buf(),
        after: None,
        intent: None,
    }
}

fn run(actions: &[Action], start: &Path) -> ChainOutcome {
    run_from(actions, fresh(start), &NoJournal)
}

/// Every file under `dir`, relative, sorted, with `/`.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, all: &mut Vec<String>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(root, &p, all);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy();
                all.push(rel.replace('\\', "/"));
            }
        }
    }
    let mut all = vec![];
    walk(dir, dir, &mut all);
    all.sort();
    all
}

fn holds_only(exts: &[&str]) -> Condition {
    content(exts, true)
}

fn content(exts: &[&str], only: bool) -> Condition {
    Condition::ArchiveContent {
        any_of: exts.iter().map(|e| e.to_string()).collect(),
        only,
    }
}

fn takes(path: &Path, condition: Condition) -> bool {
    let facts = conditions::FileFacts::from_path(path).unwrap();
    conditions::evaluate(&condition, &facts.with_entries().unwrap())
}

#[test]
fn condition_looks_at_the_files_of_the_archive() {
    let d = tempfile::tempdir().unwrap();
    let p = |n: &str| d.path().join(n);
    zip_of(
        &p("bd.zip"),
        &[
            ("page/", b""),
            ("page/1.JPG", b"1"),
            ("page/2.png", b"2"),
            ("__MACOSX/._1.JPG", b""),
            ("Thumbs.db", b""),
        ],
    );
    assert!(takes(&p("bd.zip"), holds_only(&["jpg", "png"])));
    assert!(!takes(&p("bd.zip"), holds_only(&["jpg"])));
    assert!(takes(&p("bd.zip"), content(&["png"], false)));
    assert!(!takes(&p("bd.zip"), content(&["exe"], false)));

    // Nothing in it: neither.
    zip_of(&p("vide.zip"), &[("dossier/", b"")]);
    assert!(!takes(&p("vide.zip"), holds_only(&["jpg"])));
    // Not an archive for us, though a zip inside; and not a zip at all.
    zip_of(&p("lettre.docx"), &[("a.jpg", b"1")]);
    assert!(!takes(&p("lettre.docx"), holds_only(&["jpg"])));
    fs::write(p("faux.zip"), "pas un zip").unwrap();
    assert!(!takes(&p("faux.zip"), holds_only(&["jpg"])));
}

#[test]
fn a_locked_archive_is_an_error_not_a_no() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("a.zip");
    zip_of(&path, &[("a.jpg", b"1")]);
    let facts = conditions::FileFacts::from_path(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(facts.with_entries().is_err());
}

/// « Un .zip d'images devient .cbz, sinon il reste un .zip », in the simulation as in the real run.
#[test]
fn comic_rule_and_its_simulation_agree() {
    let d = tempfile::tempdir().unwrap();
    let rule = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![
            branch("b", vec![case("c1", "Images", vec![holds_only(&["jpg"])])]),
            act(
                "cbz",
                Action::ChangeExtension {
                    extension: "cbz".into(),
                },
            ),
            // The archive is still one under its new name.
            branch("b2", vec![case("c1", "Images", vec![holds_only(&["jpg"])])]),
            act("fin", rename("BD_{name}")),
        ],
        edges: vec![
            edge("trigger", "out", "b"),
            edge("b", "c1", "cbz"),
            edge("cbz", "out", "b2"),
            edge("b2", "c1", "fin"),
        ],
    });
    let (images, mixed) = (d.path().join("bd.zip"), d.path().join("tout.zip"));
    zip_of(&images, &[("1.jpg", b"1")]);
    zip_of(&mixed, &[("1.jpg", b"1"), ("lisez.txt", b"2")]);
    let sim = simulate_rule(&rule, &images, Local::now());
    assert_eq!(sim.final_path, Some(d.path().join("BD_bd.cbz")));
    assert!(!simulate_rule(&rule, &mixed, Local::now()).matched);

    let ctx = ActionContext {
        now: Local::now(),
        converter: None,
        notifier: &RecordingNotifier::default(),
        script: None,
        rule_name: "",
    };
    let report = engine::run_rule(&rule, &images, &ctx);
    assert_eq!(report.final_path, sim.final_path);
    assert_eq!(
        engine::run_rule(&rule, &mixed, &ctx).status,
        engine::RunStatus::Skipped
    );
}

#[test]
fn extract_fills_a_folder_of_the_same_name_and_goes_on_with_the_archive() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("Photos vacances.zip");
    zip_of(
        &zip,
        &[("été/1.jpg", b"un"), ("2.jpg", b"deux"), ("vide/", b"")],
    );
    // The name is taken by something else: never mixed with it.
    fs::create_dir(d.path().join("Photos vacances")).unwrap();
    let out = run(&[Action::Extract], &zip);
    assert_eq!(out.error, None);
    assert_eq!(out.final_path, zip);
    let folder = d.path().join("Photos vacances (1)");
    assert_eq!(out.produced, std::slice::from_ref(&folder));
    assert_eq!(tree(&folder), ["2.jpg", "été/1.jpg"]);
    assert!(folder.join("vide").is_dir());
    assert_eq!(fs::read(folder.join("été/1.jpg")).unwrap(), b"un");
    assert!(zip.exists());
    // No work folder left.
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 3);
}

#[test]
fn extracted_files_keep_their_date() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("a.zip");
    let options = SimpleFileOptions::default()
        .last_modified_time(zip::DateTime::from_date_and_time(2019, 7, 14, 12, 30, 0).unwrap());
    let mut w = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
    w.start_file("p.jpg", options).unwrap();
    w.finish().unwrap();
    run(&[Action::Extract], &zip);
    let modified = fs::metadata(d.path().join("a/p.jpg")).unwrap().modified();
    let modified: chrono::DateTime<Local> = modified.unwrap().into();
    assert_eq!(
        modified.format("%Y-%m-%d %H:%M").to_string(),
        "2019-07-14 12:30"
    );
}

/// Whatever the archive, a refusal is final and leaves nothing behind.
#[test]
fn hostile_or_unreadable_archives_are_refused() {
    let refused = |name: &str, make: &dyn Fn(&Path), message: &str| {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("in");
        fs::create_dir(&dir).unwrap();
        let path = dir.join(name);
        make(&path);
        let out = run(&[Action::Extract], &path);
        assert_eq!(out.error.as_deref(), Some(message), "{name}");
        assert!(!out.transient, "{name}");
        assert_eq!(tree(d.path()), [format!("in/{name}")], "{name}");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "{name}");
    };
    refused(
        "glisse.zip",
        &|p| zip_of(p, &[("ok.txt", b"1"), ("../../dehors.txt", b"2")]),
        ERR_ESCAPES,
    );
    refused("faux.zip", &|p| fs::write(p, "x").unwrap(), ERR_UNREADABLE);
    refused(
        "abime.zip",
        &|p| {
            zip_of(p, &[("a.txt", &[7; 5000])]);
            let mut bytes = fs::read(p).unwrap();
            bytes[40] ^= 0xff;
            fs::write(p, bytes).unwrap();
        },
        ERR_UNREADABLE,
    );
    refused("a.rar", &|p| fs::write(p, "x").unwrap(), ERR_NOT_AN_ARCHIVE);
}

/// 1.1 GiB of zeros in 1 MB: written to the disk up to the limit, then removed. Slow, so on request:
/// `cargo test -p winflow-core --test archives -- --ignored`.
#[test]
#[ignore = "writes 1 GiB"]
fn a_bomb_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("bombe.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    zip.start_file("zeros", SimpleFileOptions::default())
        .unwrap();
    let block = vec![0; 1 << 20];
    for _ in 0..1100 {
        zip.write_all(&block).unwrap();
    }
    zip.finish().unwrap();
    let out = run(&[Action::Extract], &path);
    assert_eq!(out.error.as_deref(), Some(ERR_TOO_BIG));
    assert_eq!(tree(d.path()), ["bombe.zip"]);
}

/// An absolute name loses its root: it lands in the folder like the others.
#[test]
fn an_absolute_name_stays_inside() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("a.zip");
    zip_of(
        &path,
        &[("/tmp/x.txt", b"1"), ("C:/winflow-essai/y.txt", b"2")],
    );
    let out = run(&[Action::Extract], &path);
    if out.error.is_none() {
        assert_eq!(tree(d.path()).len(), 3);
    } else {
        assert_eq!(tree(d.path()), ["a.zip"]);
    }
    assert!(!Path::new("C:/winflow-essai").exists());
}

#[test]
fn names_windows_refuses_are_made_valid_and_never_collide() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("a.zip");
    zip_of(
        &path,
        &[
            ("CON.txt", b"1"),
            ("ab:flux.txt", b"2"),
            ("fin. ", b"3"),
            ("A.txt", b"4"),
            ("a.txt", b"5"),
        ],
    );
    let out = run(&[Action::Extract], &path);
    assert_eq!(out.error, None);
    let names = tree(&d.path().join("a"));
    assert_eq!(names.len(), 5, "{names:?}");
    assert!(names.contains(&"CON_.txt".into()), "{names:?}");
    assert!(names.contains(&"ab_flux.txt".into()), "{names:?}");
    assert!(names.contains(&"fin".into()), "{names:?}");
}

#[test]
fn compress_makes_a_zip_beside_and_goes_on_with_it() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("rapport été.docx");
    let bytes: Vec<u8> = (0..200_000u32).map(|i| i.wrapping_mul(i) as u8).collect();
    fs::write(&file, &bytes).unwrap();
    fs::write(d.path().join("rapport été.zip"), "à quelqu'un").unwrap();
    let out = run(&[Action::Compress { keep_source: true }], &file);
    assert_eq!(out.error, None);
    let zip = d.path().join("rapport été (1).zip");
    assert_eq!((&out.final_path, &out.produced), (&zip, &vec![zip.clone()]));
    assert!(file.exists());
    assert_eq!(
        file_names(&zip).unwrap(),
        Some(vec!["rapport été.docx".into()])
    );
    assert!(holds(&zip, &file).unwrap());

    // The same bytes come back; the original goes only on request.
    let out = run(
        &[Action::Compress { keep_source: false }, Action::Extract],
        &file,
    );
    assert_eq!(out.error, None);
    assert!(!file.exists());
    let back = d.path().join("rapport été (2)/rapport été.docx");
    assert_eq!(fs::read(back).unwrap(), bytes);
    // Already a .zip: nothing to do.
    let out = run(&[Action::Compress { keep_source: false }], &zip);
    assert_eq!((out.final_path, out.produced), (zip.clone(), vec![]));
    assert!(zip.exists());
}

#[test]
fn holds_sees_any_difference() {
    let d = tempfile::tempdir().unwrap();
    let (file, zip) = (d.path().join("a.txt"), d.path().join("a.zip"));
    fs::write(&file, "bonjour").unwrap();
    compress(&file, &zip).unwrap();
    for other in ["bonjouR", "bonjour!", "bon", ""] {
        fs::write(&file, other).unwrap();
        assert!(!holds(&zip, &file).unwrap(), "{other}");
    }
}

/// Stopped at any journal write, committed or not, then resumed: the same files as without a crash.
#[test]
fn every_crash_point_ends_the_same() {
    type Setup = fn(&Path) -> PathBuf;
    let cases: [(Vec<Action>, Setup); 3] = [
        (vec![Action::Extract], |d| {
            zip_of(&d.join("a.zip"), &[("x/1.txt", b"1"), ("2.txt", b"2")]);
            d.join("a.zip")
        }),
        (vec![Action::Compress { keep_source: false }], |d| {
            fs::write(d.join("a.txt"), "contenu").unwrap();
            d.join("a.txt")
        }),
        (vec![Action::Compress { keep_source: true }], |d| {
            fs::write(d.join("a.txt"), "contenu").unwrap();
            d.join("a.txt")
        }),
    ];
    for (actions, setup) in &cases {
        let d = tempfile::tempdir().unwrap();
        let start = setup(d.path());
        let journal = RecordingJournal::default();
        let whole = run_from(actions, fresh(&start), &journal);
        assert_eq!(whole.error, None);
        let expected = tree(d.path());
        let calls = journal.calls().len();
        for crash_at in 1..=calls {
            for committed in [true, false] {
                let d = tempfile::tempdir().unwrap();
                let start = setup(d.path());
                let journal = if committed {
                    CrashingJournal::new(crash_at)
                } else {
                    CrashingJournal::before_commit(crash_at)
                };
                run_from(actions, fresh(&start), &journal);
                let state = journal.resume_state(&start);
                if state.next_index == 0 {
                    let out = run_from(actions, state, &NoJournal);
                    assert_eq!(out.error, None, "{actions:?} {crash_at} {committed}");
                }
                assert_eq!(
                    tree(d.path()),
                    expected,
                    "{actions:?} {crash_at} {committed}"
                );
            }
        }
    }
}

/// A kill leaves the work folder as it was: half full, full, or already renamed.
#[test]
fn an_interrupted_extraction_is_settled_from_the_disk() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("a.zip");
    zip_of(&zip, &[("1.txt", b"1")]);
    let (work, target) = (partial_path(d.path(), "job1", 0), d.path().join("a"));
    let resume = |phase| {
        let intent = StepIntent {
            index: 0,
            node_id: Some("n1".into()),
            action: Action::Extract,
            input: zip.clone(),
            target: target.clone(),
            partial: Some(work.clone()),
            phase,
            made_from: None,
        };
        let state = ChainState {
            intent: Some(intent),
            ..fresh(&zip)
        };
        run_from(&[Action::Extract], state, &NoJournal)
    };
    // Half full.
    fs::create_dir(&work).unwrap();
    fs::write(work.join("1.t"), "").unwrap();
    assert_eq!(
        resume(IntentPhase::Planned).produced,
        std::slice::from_ref(&target)
    );
    assert_eq!(tree(d.path()), ["a.zip", "a/1.txt"]);
    // Renamed, not recorded: done, no second folder.
    assert_eq!(
        resume(IntentPhase::Filled).produced,
        std::slice::from_ref(&target)
    );
    assert_eq!(tree(d.path()), ["a.zip", "a/1.txt"]);
    // Full, but the name was taken by someone else's folder: theirs stays, ours goes beside.
    fs::create_dir(&work).unwrap();
    fs::write(target.join("1.txt"), "à moi").unwrap();
    let out = resume(IntentPhase::Filled);
    assert_eq!(out.produced, [d.path().join("a (1)")]);
    assert_eq!(fs::read_to_string(target.join("1.txt")).unwrap(), "à moi");
    assert!(!work.exists());
}

#[test]
fn undo_of_an_extraction_removes_the_folder_unless_touched() {
    let d = tempfile::tempdir().unwrap();
    let zip = d.path().join("a.zip");
    zip_of(&zip, &[("x/1.txt", b"1"), ("2.txt", b"2")]);
    let out = run(&[Action::Extract], &zip);
    let data = UndoData::capture(Some(&out.final_path), &out.produced);
    let ops = undo::plan(&out.steps, &data);
    undo::check(&ops, &data).unwrap();

    // Work done inside is not thrown away: sorting and renaming included.
    let (inside, sorted) = (d.path().join("a/x/1.txt"), d.path().join("a/x/un.txt"));
    fs::rename(&inside, &sorted).unwrap();
    assert!(undo::check(&ops, &data).is_err());
    fs::rename(&sorted, &inside).unwrap();
    undo::check(&ops, &data).unwrap();
    fs::write(&inside, "corrigé").unwrap();
    assert!(undo::check(&ops, &data).is_err());
}

#[test]
fn undo_of_a_compression_needs_the_original() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("a.txt");
    for keep_source in [true, false] {
        fs::write(&file, "x").unwrap();
        let out = run(&[Action::Compress { keep_source }], &file);
        let data = UndoData::capture(Some(&out.final_path), &out.produced);
        let ops = undo::plan(&out.steps, &data);
        assert_eq!(undo::check(&ops, &data).is_ok(), keep_source);
    }
}

#[test]
fn archive_errors_are_never_retried() {
    assert!(!ActionError::Archive("x".into()).is_transient());
}

#[test]
fn archive_steps_need_a_file_and_the_condition_needs_extensions() {
    let system = Rule {
        trigger: Trigger::AtTime {
            time: "10:00".into(),
            days: vec![],
            date: None,
            folders: vec![],
            recursive: false,
        },
        ..flow_rule(Flow::line(vec![Action::Extract]))
    };
    assert_eq!(
        system.validate().unwrap_err(),
        ["Cette règle ne porte sur aucun fichier : l'action « Décompresser » n'est pas possible."]
    );
    let blank = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![
            branch("b", vec![case("c1", "Images", vec![holds_only(&[])])]),
            act("n", notify()),
        ],
        edges: vec![edge("trigger", "out", "b"), edge("b", "c1", "n")],
    });
    assert_eq!(
        blank.validate().unwrap_err(),
        ["Le cas « Images » a une condition vide."]
    );
}

#[test]
fn the_folder_being_filled_is_never_a_new_file() {
    let work = partial_path(Path::new("in"), "7", 0);
    assert!(paths::is_ignored(&work.join("été").join("1.jpg")));
    assert!(!paths::is_ignored(Path::new("in/été/1.jpg")));
}

/// The original could not be deleted at once (open in a viewer), and was edited before the next try.
#[test]
fn an_original_edited_since_is_never_deleted() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("rapport.txt");
    for (action, ext) in [
        (Action::Compress { keep_source: false }, "zip"),
        (Action::ConvertToPdf { keep_source: false }, "pdf"),
    ] {
        fs::write(&file, "première").unwrap();
        let target = d.path().join(format!("rapport.{ext}"));
        if ext == "zip" {
            compress(&file, &target).unwrap();
        } else {
            fs::write(&target, "%PDF").unwrap();
        }
        let intent = StepIntent {
            index: 0,
            node_id: None,
            action,
            input: file.clone(),
            target: target.clone(),
            partial: None,
            phase: IntentPhase::Placed,
            made_from: None,
        };
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(&file, "annotée").unwrap();
        assert_eq!(reconcile(&intent).unwrap(), Reconciled::Redo, "{ext}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "annotée");
        // Untouched: the step is over, the original goes.
        if ext == "zip" {
            fs::write(&file, "première").unwrap();
        } else {
            std::thread::sleep(std::time::Duration::from_millis(30));
            fs::write(&target, "%PDF").unwrap();
        }
        assert!(matches!(reconcile(&intent).unwrap(), Reconciled::Done(_)));
        assert!(!file.exists() && target.exists());
    }
}

#[test]
fn naming_a_folder_never_replaces_anything() {
    let d = tempfile::tempdir().unwrap();
    let (work, taken) = (d.path().join("travail"), d.path().join("Photos"));
    fs::create_dir(&work).unwrap();
    fs::write(&taken, "à moi").unwrap();
    assert!(actions::rename_new(&work, &taken).is_err());
    assert_eq!(fs::read_to_string(&taken).unwrap(), "à moi");
    actions::rename_new(&work, &d.path().join("libre")).unwrap();
}

#[test]
fn too_many_names_that_are_one_are_refused() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("a.zip");
    let names: Vec<String> = (0..1100)
        .map(|i| {
            format!(
                "x{}",
                (0..11)
                    .map(|b| if i >> b & 1 == 1 { '?' } else { '*' })
                    .collect::<String>()
            )
        })
        .collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    zip_of(&path, &files);
    let out = run(&[Action::Extract], &path);
    assert_eq!(out.error.as_deref(), Some(ERR_TOO_BIG));
    assert_eq!(tree(d.path()), ["a.zip"]);
}

/// After « Compresser », the branch looks at the new .zip; a locked archive is an error, as in the real run.
#[test]
fn simulation_follows_the_archive_of_the_moment() {
    let d = tempfile::tempdir().unwrap();
    let rule = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![
            act("zip", Action::Compress { keep_source: true }),
            branch("b", vec![case("c1", "Word", vec![holds_only(&["docx"])])]),
            act("fin", rename("W_{name}")),
        ],
        edges: vec![
            edge("trigger", "out", "zip"),
            edge("zip", "out", "b"),
            edge("b", "c1", "fin"),
        ],
    });
    let doc = d.path().join("a.docx");
    fs::write(&doc, "x").unwrap();
    let sim = simulate_rule(&rule, &doc, Local::now());
    assert_eq!(sim.final_path, Some(d.path().join("W_a.zip")));
}

#[cfg(windows)]
#[test]
fn simulation_says_when_the_archive_is_locked() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir().unwrap();
    let rule = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![
            branch("b", vec![case("c1", "Images", vec![holds_only(&["jpg"])])]),
            act("fin", rename("BD_{name}")),
        ],
        edges: vec![edge("trigger", "out", "b"), edge("b", "c1", "fin")],
    });
    let zip = d.path().join("a.zip");
    zip_of(&zip, &[("1.jpg", b"1")]);
    let _held = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&zip)
        .unwrap();
    let sim = simulate_rule(&rule, &zip, Local::now());
    assert!(sim.error.is_some() && !sim.matched);
}

/// Saves the document again while it is being converted.
struct SavedMeanwhile;
impl convert::PdfConverter for SavedMeanwhile {
    fn name(&self) -> &'static str {
        "Lent"
    }
    fn convert(&self, input: &Path, out: &Path) -> Result<PathBuf, convert::ConvertError> {
        let pdf = out.join("x.pdf");
        fs::write(&pdf, fs::read(input).unwrap()).unwrap();
        if fs::read_to_string(input).unwrap() == "v1" {
            fs::write(input, "version 2").unwrap();
        }
        Ok(pdf)
    }
}

#[test]
fn a_document_saved_during_its_conversion_is_converted_again_not_deleted() {
    let d = tempfile::tempdir().unwrap();
    let doc = d.path().join("a.docx");
    fs::write(&doc, "v1").unwrap();
    let ctx = ActionContext {
        now: Local::now(),
        converter: Some(&SavedMeanwhile),
        notifier: &RecordingNotifier::default(),
        script: None,
        rule_name: "",
    };
    let convert = || actions::apply(&Action::ConvertToPdf { keep_source: false }, &doc, &ctx);
    assert!(convert().unwrap_err().is_transient());
    assert_eq!(tree(d.path()), ["a.docx"]);
    convert().unwrap();
    assert_eq!(tree(d.path()), ["a.pdf"]);
    assert_eq!(
        fs::read_to_string(d.path().join("a.pdf")).unwrap(),
        "version 2"
    );
}

/// Replaced by another document with an older date, before the original could be deleted.
#[test]
fn the_original_is_told_by_its_fingerprint_not_by_its_date() {
    let d = tempfile::tempdir().unwrap();
    let (doc, pdf) = (d.path().join("a.docx"), d.path().join("a.pdf"));
    fs::write(&doc, "v1").unwrap();
    let intent = StepIntent {
        index: 0,
        node_id: None,
        action: Action::ConvertToPdf { keep_source: false },
        input: doc.clone(),
        target: pdf.clone(),
        partial: None,
        phase: IntentPhase::Placed,
        made_from: Some(paths::fingerprint_path(&doc).unwrap()),
    };
    fs::write(&pdf, "%PDF").unwrap();
    fs::write(&doc, "autre document").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
    fs::File::options()
        .write(true)
        .open(&doc)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(reconcile(&intent).unwrap(), Reconciled::Redo);
    assert!(doc.exists());
}

#[test]
fn extraction_works_in_a_deep_folder() {
    let d = tempfile::tempdir().unwrap();
    let mut deep = d.path().to_path_buf();
    while deep.as_os_str().len() < 235 {
        deep.push("sous-dossier-profond");
    }
    fs::create_dir_all(&deep).unwrap();
    let path = deep.join("a.zip");
    zip_of(&path, &[("1.txt", b"1")]);
    assert_eq!(run(&[Action::Extract], &path).error, None);
    assert!(deep.join("a").join("1.txt").exists());
}

/// A comic named .cbr that is a zip, as many are.
#[test]
fn simulation_reads_an_archive_named_as_one_on_the_way() {
    let d = tempfile::tempdir().unwrap();
    let rule = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![
            act(
                "cbz",
                Action::ChangeExtension {
                    extension: "cbz".into(),
                },
            ),
            branch("b", vec![case("c1", "Images", vec![holds_only(&["jpg"])])]),
            act("fin", rename("BD_{name}")),
        ],
        edges: vec![
            edge("trigger", "out", "cbz"),
            edge("cbz", "out", "b"),
            edge("b", "c1", "fin"),
        ],
    });
    let comic = d.path().join("a.cbr");
    zip_of(&comic, &[("1.jpg", b"1")]);
    let sim = simulate_rule(&rule, &comic, Local::now());
    assert_eq!(sim.final_path, Some(d.path().join("BD_a.cbz")));
}
