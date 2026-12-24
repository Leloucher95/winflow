use chrono::{TimeDelta, Utc};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio_util::sync::CancellationToken;
use winflow_agent::catchup::{scan_since, CatchUp, CATCHUP_TITLE};
use winflow_agent::dispatcher::{Dispatcher, JobResult};
use winflow_agent::queue::QueueOpts;
use winflow_agent::StabilityOpts;
use winflow_core::paths::fingerprint;
use winflow_core::testing::{FakeConverter, RecordingNotifier};
use winflow_core::{
    partial_path, Action, Condition, IntentPhase, MatchMode, Rule, RuleV1, StepIntent, Trigger,
};
use winflow_store::{Enqueued, JobState, Store};

struct Fx {
    dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    notifier: Arc<RecordingNotifier>,
}

impl Fx {
    fn new() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("in")).unwrap();
        std::fs::create_dir_all(dir.path().join("out")).unwrap();
        Fx {
            dir,
            store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())),
            notifier: Arc::new(RecordingNotifier::default()),
        }
    }

    /// Native separators, like the paths a folder scan returns (`path_key` compares strings).
    fn p(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.dir.path().to_path_buf(), |p, part| p.join(part))
    }

    fn rule(&self, name: &str, conditions: Vec<Condition>, actions: Vec<Action>) -> Rule {
        let r: Rule = RuleV1 {
            id: None,
            name: name.into(),
            enabled: true,
            trigger: Trigger::FileAppeared {
                folders: vec![self.p("in")],
                recursive: false,
                changes: false,
                replace: false,
            },
            match_mode: MatchMode::All,
            conditions,
            actions,
        }
        .into();
        self.store.lock().unwrap().save_rule(&r).unwrap()
    }

    /// A fresh dispatcher on the shared store: an agent that just started.
    fn dispatcher(&self, rules: Vec<Rule>) -> Arc<Dispatcher> {
        let d = Dispatcher::new(
            self.store.clone(),
            Some(Arc::new(FakeConverter::default())),
            self.notifier.clone(),
            StabilityOpts {
                poll: Duration::from_millis(50),
                stable_polls: 2,
                timeout: Duration::from_secs(2),
                max_wait: Duration::from_secs(30),
            },
            QueueOpts::default(),
        );
        d.set_rules(rules);
        d
    }

    fn folders(&self) -> Vec<(PathBuf, bool)> {
        vec![(self.p("in"), false)]
    }

    fn write(&self, rel: &str) -> PathBuf {
        let p = self.p(rel);
        std::fs::write(&p, "x").unwrap();
        p
    }

    /// Source paths of the `queued` and `running` jobs.
    fn active(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self
            .store
            .lock()
            .unwrap()
            .list_active_jobs()
            .unwrap()
            .into_iter()
            .map(|j| PathBuf::from(j.source_path))
            .collect();
        paths.sort();
        paths
    }
}

fn mv(to: &Path) -> Action {
    Action::Move {
        destination: to.to_path_buf(),
    }
}

fn backdate(path: &Path, to: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(to)
        .unwrap();
}

/// The catch-up of an agent that is not shutting down.
fn catch_up(
    d: &Dispatcher,
    folders: &[(PathBuf, bool)],
    last_alive: Option<chrono::DateTime<Utc>>,
    now: chrono::DateTime<Utc>,
    opts: &QueueOpts,
) -> CatchUp {
    winflow_agent::catchup::catch_up(d, folders, last_alive, now, opts, &CancellationToken::new())
}

/// File times come from a coarser clock than `Utc::now()`: keep events well apart.
fn pause() {
    std::thread::sleep(Duration::from_millis(100));
}

#[test]
fn catchup_ignores_files_older_than_checkpoint() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    for i in 0..500 {
        let old = fx.write(&format!("in/old-{i}.txt"));
        backdate(&old, hour_ago);
    }
    pause();
    let last_alive = Utc::now();
    pause();
    let recent = [fx.write("in/new-1.txt"), fx.write("in/new-2.txt")];
    // No margin: the old files were created just before the checkpoint (a creation time cannot be set
    // everywhere), and the margin is covered by its own test.
    let opts = QueueOpts {
        catchup_margin: Duration::ZERO,
        ..QueueOpts::default()
    };

    let result = catch_up(&d, &fx.folders(), Some(last_alive), Utc::now(), &opts);

    assert_eq!(result, CatchUp::Enqueued(2));
    assert_eq!(fx.active(), recent.to_vec());
}

#[test]
fn catchup_margin_reaches_back_before_checkpoint() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    let file = fx.write("in/a.txt");
    pause();
    // The file arrived 30 s before the checkpoint: inside the 60 s margin only.
    let last_alive = Utc::now() + TimeDelta::seconds(30);
    let now = last_alive + TimeDelta::seconds(60);
    let no_margin = QueueOpts {
        catchup_margin: Duration::ZERO,
        ..QueueOpts::default()
    };

    assert_eq!(
        catch_up(&d, &fx.folders(), Some(last_alive), now, &no_margin),
        CatchUp::Enqueued(0)
    );
    assert_eq!(
        catch_up(
            &d,
            &fx.folders(),
            Some(last_alive),
            now,
            &QueueOpts::default()
        ),
        CatchUp::Enqueued(1)
    );
    assert_eq!(fx.active(), vec![file]);
}

#[tokio::test(flavor = "multi_thread")]
async fn catchup_skips_engine_outputs_and_known_fingerprints() {
    let fx = Fx::new();
    let rename = fx.rule(
        "Renomme",
        vec![Condition::NameGlob {
            pattern: "produce.txt".into(),
        }],
        vec![Action::Rename {
            template: "{name}-output".into(),
        }],
    );
    let copy = fx.rule(
        "Copie",
        vec![Condition::NameGlob {
            pattern: "kept.txt".into(),
        }],
        vec![Action::Copy {
            destination: fx.p("out"),
        }],
    );
    let sort = fx.rule("Tri", vec![], vec![mv(&fx.p("out"))]);
    let rules = vec![rename, copy, sort];
    let before = Utc::now() - TimeDelta::hours(1);

    // Before the stop: one file renamed in place by the engine, one copied (left where it was), one moved out
    // then put back by the user.
    let first = fx.dispatcher(rules.clone());
    let produce = fx.write("in/produce.txt");
    assert!(first.handle_path(produce).await.is_some());
    let output = fx.p("in/produce-output.txt");
    assert!(output.exists());
    let kept = fx.write("in/kept.txt");
    assert!(first.handle_path(kept.clone()).await.is_some());
    assert!(kept.exists());
    let moved_back = fx.write("in/known.txt");
    assert!(first.handle_path(moved_back.clone()).await.is_some());
    // A rename keeps the size and both dates: the fingerprint of the processed file.
    std::fs::rename(fx.p("out/known.txt"), &moved_back).unwrap();
    let fresh = fx.write("in/fresh.txt");

    let restarted = fx.dispatcher(rules);
    let result = catch_up(
        &restarted,
        &fx.folders(),
        Some(before),
        Utc::now(),
        &QueueOpts::default(),
    );

    // The copied file keeps its fingerprint where its job left it: already processed. The file put back is
    // not where its job left it: new again (spec §6.6.3).
    assert_eq!(result, CatchUp::Enqueued(2));
    assert_eq!(fx.active(), vec![fresh, moved_back]);
}

/// « Convertir en PDF » keeping the source (the UI default) leaves the source in place with its fingerprint: the
/// catch-up absorbs it instead of converting it again into `a (1).pdf` (spec §6.6.3, §6.6.7).
#[tokio::test(flavor = "multi_thread")]
async fn catchup_absorbs_source_kept_by_convert() {
    let fx = Fx::new();
    let rule = fx.rule(
        "PDF",
        vec![],
        vec![Action::ConvertToPdf { keep_source: true }],
    );
    let fake = Arc::new(FakeConverter::default());
    let dispatcher = |fake: &Arc<FakeConverter>| {
        let d = Dispatcher::new(
            fx.store.clone(),
            Some(fake.clone()),
            fx.notifier.clone(),
            StabilityOpts {
                poll: Duration::from_millis(50),
                stable_polls: 2,
                timeout: Duration::from_secs(2),
                max_wait: Duration::from_secs(30),
            },
            QueueOpts::default(),
        );
        d.set_rules(vec![rule.clone()]);
        d
    };
    let before = Utc::now() - TimeDelta::hours(1);

    let first = dispatcher(&fake);
    let source = fx.write("in/a.docx");
    assert!(first.handle_path(source.clone()).await.is_some());
    assert_eq!(fake.calls(), 1);
    assert!(source.exists());
    assert!(fx.p("in/a.pdf").exists());

    let restarted = dispatcher(&fake);
    let result = catch_up(
        &restarted,
        &fx.folders(),
        Some(before),
        Utc::now(),
        &QueueOpts::default(),
    );
    assert_eq!(result, CatchUp::Enqueued(0));
    assert!(fx.active().is_empty());
    assert!(restarted.drain().await.is_empty());
    assert_eq!(fake.calls(), 1);
    let mut names: Vec<String> = std::fs::read_dir(fx.p("in"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["a.docx".to_string(), "a.pdf".to_string()]);
}

/// A crash after the link `I → T` but before `step_done` (spec §6.6.5): `T` has the dates of `I`, so it falls in
/// the catch-up window. It is the engine's own output, not a new file; the resumed job finishes it once.
#[tokio::test(flavor = "multi_thread")]
async fn catchup_skips_pending_intent_target_then_resume_renames_once() {
    let fx = Fx::new();
    let rename = fx.rule(
        "Renomme",
        vec![],
        vec![Action::Rename {
            template: "{name}-r".into(),
        }],
    );
    let before = Utc::now() - TimeDelta::hours(1);
    let input = fx.write("in/a.txt");
    let target = fx.p("in/a-r.txt");
    let id = {
        let store = fx.store.lock().unwrap();
        let print = fingerprint(&std::fs::metadata(&input).unwrap());
        let Enqueued::New(id) = store.enqueue_job(&input, &print, Utc::now()).unwrap() else {
            panic!("not enqueued");
        };
        store
            .claim_job(id, "ancienne", Utc::now())
            .unwrap()
            .unwrap();
        store
            .freeze_rule(id, "ancienne", &rename, Utc::now())
            .unwrap();
        let intent = StepIntent {
            index: 0,
            node_id: Some("n1".into()),
            action: rename.flow.actions().next().unwrap().1.clone(),
            input: input.clone(),
            target: target.clone(),
            partial: Some(partial_path(&fx.p("in"), &id.to_string(), 0)),
            phase: IntentPhase::Planned,
            made_from: None,
        };
        store
            .record_intent(id, "ancienne", &intent, Utc::now())
            .unwrap();
        std::fs::hard_link(&input, &target).unwrap();
        assert_eq!(store.requeue_orphans(Utc::now()).unwrap(), 1);
        id
    };

    let restarted = fx.dispatcher(vec![rename]);
    let result = catch_up(
        &restarted,
        &fx.folders(),
        Some(before),
        Utc::now(),
        &QueueOpts::default(),
    );
    assert_eq!(result, CatchUp::Enqueued(0));
    assert_eq!(fx.active(), vec![input]);

    let results = restarted.drain().await;
    assert!(
        matches!(results.as_slice(), [JobResult::Done(_)]),
        "{results:?}"
    );
    let mut names: Vec<String> = std::fs::read_dir(fx.p("in"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["a-r.txt".to_string()]);
    let store = fx.store.lock().unwrap();
    assert_eq!(store.get_job(id).unwrap().unwrap().state, JobState::Done);
    assert_eq!(store.list_runs(10).unwrap().len(), 1);
}

#[test]
fn catchup_beyond_max_gap_enqueues_nothing() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    for name in ["a.txt", "b.txt", "c.txt", "d.tmp"] {
        fx.write(&format!("in/{name}"));
    }
    let now = Utc::now();

    let result = catch_up(
        &d,
        &fx.folders(),
        Some(now - TimeDelta::days(8)),
        now,
        &QueueOpts::default(),
    );

    assert_eq!(result, CatchUp::TooOld(3));
    assert!(fx.active().is_empty());
    let calls = fx.notifier.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, CATCHUP_TITLE);
    assert_eq!(CATCHUP_TITLE, "Winflow — rattrapage");
    assert!(
        calls[0]
            .1
            .starts_with("3 fichier(s) arrivé(s) pendant un arrêt de plus de 7 jours"),
        "{}",
        calls[0].1
    );
    assert_eq!(
        calls[0].1,
        "3 fichier(s) arrivé(s) pendant un arrêt de plus de 7 jours : non traité(s)."
    );
}

#[test]
fn catchup_skipped_without_or_with_future_checkpoint() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    fx.write("in/a.txt");
    let now = Utc::now();
    let opts = QueueOpts::default();

    assert_eq!(
        catch_up(&d, &fx.folders(), None, now, &opts),
        CatchUp::Skipped
    );
    assert_eq!(
        catch_up(
            &d,
            &fx.folders(),
            Some(now + TimeDelta::hours(1)),
            now,
            &opts
        ),
        CatchUp::Skipped
    );
    assert!(fx.active().is_empty());
    assert!(fx.notifier.calls().is_empty());
}

#[test]
fn catchup_notifies_count() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    fx.write("in/a.txt");
    fx.write("in/b.txt");
    let now = Utc::now();

    let result = catch_up(
        &d,
        &fx.folders(),
        Some(now - TimeDelta::hours(1)),
        now,
        &QueueOpts::default(),
    );

    assert_eq!(result, CatchUp::Enqueued(2));
    assert_eq!(
        fx.notifier.calls(),
        vec![(
            CATCHUP_TITLE.to_string(),
            "2 fichier(s) arrivé(s) pendant l'arrêt de l'agent en cours de traitement.".to_string()
        )]
    );
}

/// Shutdown during the catch-up: nothing more is enqueued, nothing is notified.
#[test]
fn catchup_stops_on_shutdown() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    fx.write("in/a.txt");
    fx.write("in/b.txt");
    let now = Utc::now();
    let shutdown = CancellationToken::new();
    shutdown.cancel();

    let result = winflow_agent::catchup::catch_up(
        &d,
        &fx.folders(),
        Some(now - TimeDelta::hours(1)),
        now,
        &QueueOpts::default(),
        &shutdown,
    );

    assert_eq!(result, CatchUp::Stopped(0));
    assert!(fx.active().is_empty());
    assert!(fx.notifier.calls().is_empty());
}

#[test]
fn catchup_without_new_file_does_not_notify() {
    let fx = Fx::new();
    let d = fx.dispatcher(vec![fx.rule("Tri", vec![], vec![mv(&fx.p("out"))])]);
    let now = Utc::now();

    let result = catch_up(
        &d,
        &fx.folders(),
        Some(now - TimeDelta::hours(1)),
        now,
        &QueueOpts::default(),
    );

    assert_eq!(result, CatchUp::Enqueued(0));
    assert!(fx.notifier.calls().is_empty());
}

#[test]
fn scan_since_recurses_only_when_asked_and_filters() {
    let fx = Fx::new();
    std::fs::create_dir_all(fx.p("in/sub")).unwrap();
    let top = fx.write("in/top.txt");
    let deep = fx.write("in/sub/deep.txt");
    fx.write("in/~$lock.docx");
    fx.write("in/sub/download.crdownload");
    let epoch = SystemTime::UNIX_EPOCH;

    let mut flat = scan_since(&[(fx.p("in"), false)], epoch);
    flat.sort();
    assert_eq!(flat, vec![top.clone()]);

    let mut all = scan_since(&[(fx.p("in"), true)], epoch);
    all.sort();
    let mut expected = vec![deep, top];
    expected.sort();
    assert_eq!(all, expected);

    // Files only: `sub` itself is never returned; a later bound returns nothing.
    assert!(scan_since(
        &[(fx.p("in"), true)],
        SystemTime::now() + Duration::from_secs(3600)
    )
    .is_empty());
}
