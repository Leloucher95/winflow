//! Rules that also take a file saved again: what counts as a change, no save lost, no pile of versions.

#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winflow_agent::dispatcher::{Dispatcher, JobResult};
use winflow_agent::watcher::{start_watching, FileEvent, Known};
use winflow_agent::{QueueOpts, StabilityOpts};
use winflow_core::convert::{ConvertError, PdfConverter};
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{Action, Flow, Rule, Trigger};
use winflow_store::Store;

struct Fx {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
}

impl Fx {
    fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        for d in ["in", "in/sous", "out"] {
            fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        Fx {
            dir,
            store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())),
        }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn rule(&self, changes: bool, replace: bool, flow: Flow) -> Rule {
        let rule = Rule {
            id: None,
            name: "Suivi".into(),
            enabled: true,
            trigger: Trigger::FileAppeared {
                folders: vec![self.p("in")],
                recursive: true,
                changes,
                replace,
            },
            flow,
        };
        self.store.lock().unwrap().save_rule(&rule).unwrap()
    }

    fn copy(&self) -> Flow {
        Flow::line(vec![Action::Copy {
            destination: self.p("out"),
        }])
    }

    fn dispatcher_with(
        &self,
        rules: Vec<Rule>,
        converter: Arc<dyn PdfConverter>,
    ) -> Arc<Dispatcher> {
        let d = Dispatcher::new(
            self.store.clone(),
            Some(converter),
            Arc::new(RecordingNotifier::default()),
            StabilityOpts {
                poll: Duration::from_millis(30),
                stable_polls: 2,
                timeout: Duration::from_millis(300),
                max_wait: Duration::from_secs(5),
            },
            QueueOpts {
                poll: Duration::from_millis(30),
                retry_base: Duration::from_millis(100),
                ..QueueOpts::default()
            },
        );
        d.set_rules(rules);
        d
    }

    fn dispatcher(&self, rules: Vec<Rule>) -> Arc<Dispatcher> {
        self.dispatcher_with(rules, Arc::new(FakeConverter::default()))
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.p(rel);
        fs::write(&p, text).unwrap();
        p
    }

    fn names(&self, rel: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.p(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap()
    }
}

async fn eventually(check: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_rule_that_asks_for_it_takes_a_change() {
    let fx = Fx::new();
    let plain = fx.rule(false, false, fx.copy());
    let file = fx.write("in/a.txt", "1");
    let d = fx.dispatcher(vec![plain.clone()]);
    assert_eq!(d.enqueue(&file, true), None);

    let mut follows = fx.rule(true, false, fx.copy());
    follows.name = "Suit".into();
    // The first rule would win for a new file, not for a change.
    let d = fx.dispatcher(vec![plain, follows.clone()]);
    d.enqueue(&file, true).unwrap();
    let results = d.drain().await;
    assert!(matches!(&results[..], [JobResult::Done(r)] if r.rule_id == follows.id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_no_rule_does_anything_with_makes_no_job() {
    let fx = Fx::new();
    let docs = Flow {
        trigger_position: None,
        nodes: vec![
            common::branch(
                "b",
                vec![common::case("c", "Docs", vec![common::ext("docx")])],
            ),
            common::act("n", common::notify()),
        ],
        edges: vec![
            common::edge("trigger", "out", "b"),
            common::edge("b", "c", "n"),
        ],
    };
    let d = fx.dispatcher(vec![fx.rule(true, true, docs)]);
    assert_eq!(d.enqueue(&fx.write("in/journal.log", "1"), true), None);
    assert!(d.enqueue(&fx.write("in/cv.docx", "1"), true).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn versions_replace_each_other_or_pile_up() {
    for replace in [true, false] {
        let fx = Fx::new();
        let d = fx.dispatcher(vec![fx.rule(true, replace, fx.copy())]);
        for text in ["un", "deux", "trois !"] {
            let file = fx.write("in/cv.txt", text);
            d.enqueue(&file, true).unwrap();
            assert!(matches!(&d.drain().await[..], [JobResult::Done(_)]));
        }
        if replace {
            assert_eq!(fx.names("out"), ["cv.txt"]);
            assert_eq!(fx.read("out/cv.txt"), "trois !");
        } else {
            assert_eq!(fx.names("out"), ["cv (1).txt", "cv (2).txt", "cv.txt"]);
        }
    }
}

/// « Convertir, renommer, déplacer »: whatever the steps, the names come back.
#[tokio::test(flavor = "multi_thread")]
async fn a_whole_chain_replaces_its_previous_result() {
    let fx = Fx::new();
    let flow = Flow::line(vec![
        Action::ConvertToPdf { keep_source: true },
        Action::Rename {
            template: "{name}_final".into(),
        },
        Action::Move {
            destination: fx.p("out"),
        },
    ]);
    let d = fx.dispatcher(vec![fx.rule(true, true, flow)]);
    for text in ["un", "deux !"] {
        d.enqueue(&fx.write("in/cv.docx", text), true).unwrap();
        assert!(matches!(&d.drain().await[..], [JobResult::Done(_)]));
    }
    assert_eq!(fx.names("out"), ["cv_final.pdf"]);
    assert_eq!(fx.names("in"), ["cv.docx", "sous"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_our_own_untouched_result_is_replaced() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule(true, true, fx.copy())]);
    let save = |text: &str| {
        d.enqueue(&fx.write("in/cv.txt", text), true).unwrap();
        d.drain()
    };
    fs::write(fx.p("out/cv.txt"), "à quelqu'un d'autre").unwrap();
    save("un").await;
    assert_eq!(fx.names("out"), ["cv (1).txt", "cv.txt"]);
    // Ours carries a number: that one is replaced, the other stays.
    save("deux !").await;
    assert_eq!(fx.names("out"), ["cv (1).txt", "cv.txt"]);
    assert_eq!(fx.read("out/cv (1).txt"), "deux !");
    assert_eq!(fx.read("out/cv.txt"), "à quelqu'un d'autre");
    // Edited by hand since: it stays too.
    fs::write(fx.p("out/cv (1).txt"), "annoté à la main").unwrap();
    save("trois !!").await;
    assert_eq!(fx.read("out/cv (1).txt"), "annoté à la main");
    assert_eq!(fx.read("out/cv (2).txt"), "trois !!");
}

/// Monday's `scan.txt` was copied then removed; Tuesday another document takes the same name.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn another_file_under_the_same_name_replaces_nothing() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule(true, true, fx.copy())]);
    let file = fx.write("in/scan.txt", "lundi");
    d.enqueue_path(&file).unwrap();
    d.drain().await;
    fs::remove_file(&file).unwrap();
    // Windows gives a name deleted less than 15 s ago its creation date back: come in by a rename from elsewhere,
    // with a creation date of its own, to a name that never had one.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let other = fx.write("mardi.txt", "mardi !");
    set_created(&other);
    fs::rename(&other, &file).unwrap();
    set_created(&file);
    d.enqueue_path(&file).unwrap();
    d.drain().await;
    assert_eq!(fx.read("out/scan.txt"), "lundi");
    assert_eq!(fx.read("out/scan (1).txt"), "mardi !");
}

#[cfg(windows)]
fn set_created(path: &Path) {
    use std::os::windows::fs::FileTimesExt;
    let day = std::time::SystemTime::now() + Duration::from_secs(3600);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_created(day))
        .unwrap();
}

/// Converts slowly, and saves the document again meanwhile, once.
struct SavedMeanwhile(Mutex<bool>);

impl PdfConverter for SavedMeanwhile {
    fn name(&self) -> &'static str {
        "Lent"
    }
    fn convert(&self, input: &Path, out: &Path) -> Result<PathBuf, ConvertError> {
        let text = fs::read_to_string(input).unwrap();
        if !std::mem::replace(&mut *self.0.lock().unwrap(), true) {
            fs::write(input, "seconde version").unwrap();
        }
        let pdf = out.join("x.pdf");
        fs::write(&pdf, text).unwrap();
        Ok(pdf)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_made_during_the_run_is_not_lost() {
    let fx = Fx::new();
    let flow = Flow::line(vec![Action::ConvertToPdf { keep_source: true }]);
    let slow = Arc::new(SavedMeanwhile(Mutex::new(false)));
    let d = fx.dispatcher_with(vec![fx.rule(true, true, flow)], slow);
    d.enqueue(&fx.write("in/cv.docx", "première"), true)
        .unwrap();
    // One run for each content, then it settles.
    assert_eq!(d.drain().await.len(), 2);
    assert_eq!(fx.names("in"), ["cv.docx", "cv.pdf", "sous"]);
    assert_eq!(fx.read("in/cv.pdf"), "seconde version");
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_left_open_waits_without_failing() {
    use std::os::windows::fs::OpenOptionsExt;
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule(true, true, fx.copy())]);
    let file = fx.write("in/budget.xlsx", "1");
    let open = fs::File::options()
        .read(true)
        .write(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    let id = d.enqueue(&file, true).unwrap();
    for _ in 0..7 {
        assert!(matches!(&d.drain().await[..], [JobResult::Released]));
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    let job = fx.store.lock().unwrap().get_job(id).unwrap().unwrap();
    assert_eq!((job.attempts, job.last_error), (0, None));
    drop(open);
    assert!(matches!(&d.drain().await[..], [JobResult::Done(_)]));
}

/// Word and Excel keep the document open between two saves, but each save is whole at once.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_document_open_in_office_is_copied_at_each_save_but_never_moved() {
    use std::os::windows::fs::OpenOptionsExt;
    let to_out = |fx: &Fx| {
        Flow::line(vec![Action::Move {
            destination: fx.p("out"),
        }])
    };
    for (document, owner) in [
        ("budget.xlsx", "~$budget.xlsx"),
        ("rapport.docx", "~$pport.docx"),
    ] {
        for moves in [false, true] {
            let fx = Fx::new();
            let flow = if moves { to_out(&fx) } else { fx.copy() };
            let d = fx.dispatcher(vec![fx.rule(true, true, flow)]);
            let file = fx.write(&format!("in/{document}"), "1");
            fx.write(&format!("in/{owner}"), "moi");
            let _open = fs::File::options()
                .read(true)
                .write(true)
                .share_mode(1)
                .open(&file)
                .unwrap();
            d.enqueue(&file, true).unwrap();
            let results = d.drain().await;
            if moves {
                assert!(matches!(&results[..], [JobResult::Released]), "{results:?}");
            } else {
                assert!(matches!(&results[..], [JobResult::Done(_)]), "{results:?}");
                assert_eq!(fx.names("out"), [document]);
            }
        }
    }
}

/// The real watcher: a save in place counts, a touched attribute does not, and what a rule wrote does not either.
#[tokio::test(flavor = "multi_thread")]
async fn the_watcher_tells_a_save_from_a_touched_attribute() {
    let fx = Fx::new();
    let old = fx.write("in/ancien.txt", "là avant");
    let deep = fx.write("in/sous/note.txt", "1");
    let rule = fx.rule(true, true, fx.copy());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _watch = start_watching(
        &[(fx.p("in"), true)],
        Known::of(std::slice::from_ref(&rule)),
        tx,
    )
    .unwrap();
    let mut seen = vec![];
    let mut collect = async |rx: &mut tokio::sync::mpsc::UnboundedReceiver<FileEvent>| {
        seen.clear();
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(1200), rx.recv()).await {
            seen.push((e.path.file_name().unwrap().to_owned(), e.changed));
        }
        seen.clone()
    };
    let mut perms = fs::metadata(&old).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&old, perms.clone()).unwrap();
    assert_eq!(collect(&mut rx).await, []);
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&old, perms).unwrap();
    fs::write(&deep, "deux").unwrap();
    assert_eq!(collect(&mut rx).await, [("note.txt".into(), true)]);
    // A new file is a new file, once it is there its saves are changes.
    let new = fx.write("in/neuf.txt", "1");
    let events = collect(&mut rx).await;
    assert!(events.contains(&("neuf.txt".into(), false)), "{events:?}");
    fs::write(&new, "deux").unwrap();
    assert_eq!(collect(&mut rx).await, [("neuf.txt".into(), true)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_reach_the_copy_through_the_whole_agent_side() {
    let fx = Fx::new();
    let file = fx.write("in/cv.txt", "un");
    let rule = fx.rule(true, true, fx.copy());
    let d = fx.dispatcher(vec![rule.clone()]);
    let stop = tokio_util::sync::CancellationToken::new();
    let queue = d.spawn_scheduler(stop.clone());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _watch = start_watching(&[(fx.p("in"), true)], Known::of(&[rule]), tx).unwrap();
    let pump = d.clone();
    tokio::spawn(async move {
        while let Some(e) = rx.recv().await {
            pump.enqueue(&e.path, e.changed);
        }
    });
    // Less than the 10 s of the loop guard apart: the user's own saves must get through.
    for text in ["deux", "trois !", "quatre !!"] {
        fs::write(&file, text).unwrap();
        let copy = fx.p("out/cv.txt");
        assert!(
            eventually(|| fs::read_to_string(&copy).is_ok_and(|t| t == text)).await,
            "{text}"
        );
    }
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(fx.names("out"), ["cv.txt"]);
    assert_eq!(fx.store.lock().unwrap().list_runs(10).unwrap().len(), 3);
    stop.cancel();
    queue.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_at_the_end_replaces_too() {
    let fx = Fx::new();
    let flow = Flow::line(vec![
        Action::ConvertToPdf { keep_source: true },
        Action::Rename {
            template: "{name}_final".into(),
        },
    ]);
    let d = fx.dispatcher(vec![fx.rule(true, true, flow)]);
    for text in ["un", "deux !", "trois !!"] {
        d.enqueue(&fx.write("in/cv.docx", text), true).unwrap();
        assert!(matches!(&d.drain().await[..], [JobResult::Done(_)]));
    }
    assert_eq!(fx.names("in"), ["cv.docx", "cv_final.pdf", "sous"]);
}

/// The file moved away is the only copy: whatever comes next under its name must not send it to the bin.
#[tokio::test(flavor = "multi_thread")]
async fn a_rule_that_moves_the_file_replaces_nothing() {
    let fx = Fx::new();
    let flow = Flow::line(vec![Action::Move {
        destination: fx.p("out"),
    }]);
    let d = fx.dispatcher(vec![fx.rule(true, true, flow)]);
    for text in ["lundi", "mardi !"] {
        d.enqueue_path(&fx.write("in/scan.txt", text)).unwrap();
        d.drain().await;
    }
    assert_eq!(fx.names("out"), ["scan (1).txt", "scan.txt"]);
}

/// Stamps the file it is given, as a script editing it in place would.
struct Stamp;
impl winflow_core::script::ScriptRunner for Stamp {
    fn run(&self, _: &str, file: Option<&Path>, _: &str, _: Duration) -> Result<(), String> {
        let file = file.unwrap();
        let text = fs::read_to_string(file).unwrap();
        fs::write(file, format!("{text}*")).unwrap();
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_editing_its_own_file_does_not_run_on_its_edit() {
    let fx = Fx::new();
    let script = Action::RunScript {
        script: "x".into(),
        timeout_secs: 5,
    };
    let d = fx.dispatcher(vec![fx.rule(true, true, Flow::line(vec![script]))]);
    d.set_script_runner(Arc::new(Stamp));
    let file = fx.write("in/a.txt", "un");
    d.enqueue(&file, true).unwrap();
    assert_eq!(d.drain().await.len(), 1);
    // Known as handled for good, not only for as long as the script is remembered.
    assert_eq!(d.enqueue(&file, true), None);
    assert_eq!(d.enqueue_path(&file), None);
    assert_eq!(fx.read("in/a.txt"), "un*");
}

/// A rule for something else comes first in the list: it must not decide for a workbook left open.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn an_open_file_is_the_business_of_the_rule_that_takes_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let fx = Fx::new();
    let comics = Flow {
        trigger_position: None,
        nodes: vec![
            common::branch(
                "b",
                vec![common::case("c", "PDF", vec![common::ext("pdf")])],
            ),
            common::act("n", common::notify()),
        ],
        edges: vec![
            common::edge("trigger", "out", "b"),
            common::edge("b", "c", "n"),
        ],
    };
    let rules = vec![
        fx.rule(false, false, comics),
        fx.rule(true, true, fx.copy()),
    ];
    let d = fx.dispatcher(rules);
    let file = fx.write("in/budget.xlsx", "1");
    let open = fs::File::options()
        .read(true)
        .write(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    d.enqueue_path(&file).unwrap();
    assert!(matches!(&d.drain().await[..], [JobResult::Released]));
    drop(open);
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(matches!(&d.drain().await[..], [JobResult::Done(_)]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_made_while_the_agent_was_off_is_caught_up() {
    let fx = Fx::new();
    let rule = fx.rule(true, true, fx.copy());
    let d = fx.dispatcher(vec![rule.clone()]);
    d.enqueue_path(&fx.write("in/cv.txt", "un")).unwrap();
    d.drain().await;
    fx.write("in/cv.txt", "deux !");
    let d = fx.dispatcher(vec![rule]);
    let caught = winflow_agent::catchup::catch_up(
        &d,
        &[(fx.p("in"), true)],
        Some(chrono::Utc::now()),
        chrono::Utc::now(),
        &QueueOpts::default(),
        &tokio_util::sync::CancellationToken::new(),
    );
    assert_eq!(caught, winflow_agent::catchup::CatchUp::Enqueued(1));
    let results = d.drain().await;
    assert!(
        matches!(&results[..], [JobResult::Done(_)]),
        "{results:?} {:?}",
        fx.names("out")
    );
    assert_eq!(fx.read("out/cv.txt"), "deux !");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_saved_between_two_tries_is_handled_once() {
    use winflow_core::testing::FlakyConverter;
    let fx = Fx::new();
    let flow = Flow::line(vec![Action::ConvertToPdf { keep_source: true }]);
    let flaky = Arc::new(FlakyConverter::new(1, ConvertError::Timeout));
    let d = fx.dispatcher_with(vec![fx.rule(true, false, flow)], flaky);
    let file = fx.write("in/cv.docx", "un");
    d.enqueue(&file, true).unwrap();
    assert!(matches!(&d.drain().await[..], [JobResult::Retry { .. }]));
    fx.write("in/cv.docx", "deux !");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(d.drain().await.len(), 1);
    assert_eq!(fx.names("in"), ["cv.docx", "cv.pdf", "sous"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_behind_a_change_goes_to_the_first_rule() {
    let fx = Fx::new();
    let moves = Flow::line(vec![Action::Move {
        destination: fx.p("out"),
    }]);
    let first = fx.rule(false, false, moves);
    let second = fx.rule(true, false, Flow::line(vec![common::notify()]));
    let d = fx.dispatcher(vec![first.clone(), second]);
    let file = fx.write("in/a.txt", "1");
    d.enqueue(&file, true).unwrap();
    assert_eq!(d.enqueue_path(&file), None);
    let results = d.drain().await;
    assert!(matches!(&results[..], [JobResult::Done(r)] if r.rule_id == first.id));
}

/// « Exécuter maintenant » or a scheduled folder only found the file there: it is still a change.
#[tokio::test(flavor = "multi_thread")]
async fn a_scan_does_not_make_a_change_a_new_file() {
    let fx = Fx::new();
    let moves = Flow::line(vec![Action::Move {
        destination: fx.p("out"),
    }]);
    let first = fx.rule(false, false, moves);
    let second = fx.rule(true, false, Flow::line(vec![common::notify()]));
    let d = fx.dispatcher(vec![first, second.clone()]);
    let file = fx.write("in/a.txt", "1");
    d.enqueue(&file, true).unwrap();
    let print = winflow_core::paths::fingerprint_path(&file).unwrap();
    let store = fx.store.clone();
    store
        .lock()
        .unwrap()
        .enqueue_pinned_job(&file, &print, second.id.unwrap(), chrono::Utc::now())
        .unwrap();
    d.drain().await;
    assert!(file.exists());
}
