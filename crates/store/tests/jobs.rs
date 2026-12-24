use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use winflow_core::engine::{position_after, RunReport, RunStatus, StepRecord};
use winflow_core::paths::path_key;
use winflow_core::{
    Action, Case, Condition, Edge, Flow, IntentPhase, MatchMode, Node, NodeKind, Rule, RuleV1,
    StepIntent, Trigger,
};
use winflow_store::*;

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, 5, 10, 0, 0).unwrap()
}

fn new_id(e: Enqueued) -> i64 {
    match e {
        Enqueued::New(id) => id,
        other => panic!("expected New, got {other:?}"),
    }
}

/// A database as Winflow v1 left it (WAL, as every v1 store set it), with one run.
fn v1_database(db: &Path) {
    Connection::open(db)
        .unwrap()
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE rules (
               id INTEGER PRIMARY KEY, name TEXT NOT NULL, enabled INTEGER NOT NULL,
               definition TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
             );
             CREATE TABLE runs (
               id INTEGER PRIMARY KEY,
               rule_id INTEGER REFERENCES rules(id) ON DELETE SET NULL,
               rule_name TEXT NOT NULL, source_path TEXT NOT NULL, final_path TEXT,
               status TEXT NOT NULL CHECK (status IN ('success','failed')),
               error TEXT, steps TEXT NOT NULL, started_at TEXT NOT NULL, finished_at TEXT NOT NULL
             );
             CREATE INDEX runs_started_at ON runs(started_at DESC);
             INSERT INTO runs (rule_name, source_path, status, steps, started_at, finished_at)
               VALUES ('Factures', 'a.pdf', 'success', '[]',
                       '2026-03-05T10:00:00.000Z', '2026-03-05T10:00:01.000Z');
             PRAGMA user_version = 1;",
        )
        .unwrap();
}

fn user_version(db: &Path) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn migrates_a_v1_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("winflow.db");
    v1_database(&db);
    let store = Store::open(&db).unwrap();
    let runs = store.list_runs(10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].job_id, None);
    assert_eq!(user_version(&db), 5);
    store
        .enqueue_job(Path::new("x.pdf"), "1:2:3", t0())
        .unwrap();
    let indexed: bool = Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'runs_job_id')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(indexed, "runs_job_id index missing");
}

/// The UI and the agent may upgrade the same v1 database at the same moment: migration 2 runs once.
#[test]
fn concurrent_opens_migrate_a_v1_database_once() {
    for _ in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("winflow.db");
        v1_database(&db);
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let openers: Vec<_> = (0..2)
            .map(|_| {
                let (db, start) = (db.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    Store::open(&db).map(|_| ())
                })
            })
            .collect();
        for opener in openers {
            opener.join().unwrap().unwrap();
        }
        assert_eq!(user_version(&db), 5);
    }
}

#[test]
fn enqueue_absorbs_active_duplicate() {
    let store = Store::open_in_memory().unwrap();
    let p = Path::new("C:\\in\\a.pdf");
    new_id(store.enqueue_job(p, "1:2:3", t0()).unwrap());
    assert_eq!(
        store.enqueue_job(p, "1:2:3", t0()).unwrap(),
        Enqueued::AlreadyActive
    );
    #[cfg(windows)]
    assert_eq!(
        store
            .enqueue_job(Path::new("C:\\IN\\A.PDF"), "1:2:3", t0())
            .unwrap(),
        Enqueued::AlreadyActive
    );
}

/// Puts every job of a file database in a terminal state, through a second connection
/// (the terminal transitions belong to the next task).
fn finish_all(db: &Path, state: &str) {
    Connection::open(db)
        .unwrap()
        .execute("UPDATE jobs SET state = ?1, owner = NULL", [state])
        .unwrap();
}

#[test]
fn enqueue_absorbs_processed_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("winflow.db");
    let store = Store::open(&db).unwrap();
    let p = Path::new("C:\\in\\a.pdf");
    new_id(store.enqueue_job(p, "1:2:3", t0()).unwrap());
    finish_all(&db, "done");
    assert_eq!(
        store.enqueue_job(p, "1:2:3", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
    new_id(store.enqueue_job(p, "9:2:3", t0()).unwrap());
}

/// A file the rule moved out, then put back at the same path with every date kept (Explorer move on the
/// same volume, Recycle Bin restore): not « déjà traité ».
#[test]
fn file_moved_back_after_its_job_moved_it_is_a_new_job() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store
        .record_step(
            id,
            "w",
            &record("out/a.txt"),
            &[],
            Path::new("out/a.txt"),
            t0(),
        )
        .unwrap();
    store
        .finish_job(
            id,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            t0(),
        )
        .unwrap();
    new_id(store.enqueue_job(Path::new("a.txt"), "f", t0()).unwrap());
}

/// The job left the file where it was (a Copy-only rule): the same fingerprint is already processed.
#[test]
fn file_left_in_place_by_its_job_is_already_processed() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store
        .record_step(
            id,
            "w",
            &record("a.txt"),
            &[PathBuf::from("out/a.txt")],
            Path::new("a.txt"),
            t0(),
        )
        .unwrap();
    store
        .finish_job(
            id,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            t0(),
        )
        .unwrap();
    assert_eq!(
        store.enqueue_job(Path::new("a.txt"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );

    let ignored = running(&store, "b.txt");
    store
        .finish_job(ignored, "w", JobEnd::Ignored, t0())
        .unwrap();
    assert_eq!(
        store.enqueue_job(Path::new("b.txt"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
}

/// A done job whose frozen rule is `[ConvertToPdf { keep_source }]` on `source`: `current_path` is the PDF.
fn converted(store: &Store, source: &str, pdf: &str, keep_source: bool) {
    let id = running(store, source);
    let rule = rule_with("PDF", vec![Action::ConvertToPdf { keep_source }]);
    store.freeze_rule(id, "w", &rule, t0()).unwrap();
    let step = StepRecord {
        action: "convertToPdf".into(),
        input: source.into(),
        output: Some(pdf.into()),
        error: None,
        ..Default::default()
    };
    store
        .record_step(id, "w", &step, &[PathBuf::from(pdf)], Path::new(pdf), t0())
        .unwrap();
    store
        .finish_job(
            id,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            t0(),
        )
        .unwrap();
}

/// « Convertir en PDF » keeping the source hands the PDF on but leaves the source where it was: already
/// processed, even though `current_path` is the PDF (spec §6.6.3, §6.6.7).
#[test]
fn kept_source_after_convert_is_already_processed() {
    let store = Store::open_in_memory().unwrap();
    converted(&store, "a.docx", "a.pdf", true);
    assert_eq!(
        store.enqueue_job(Path::new("a.docx"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
}

/// The conversion deleted the source: a file with the same fingerprint at that path was put back.
#[test]
fn source_deleted_by_convert_is_a_new_job() {
    let store = Store::open_in_memory().unwrap();
    converted(&store, "a.docx", "a.pdf", false);
    new_id(store.enqueue_job(Path::new("a.docx"), "f", t0()).unwrap());
}

/// A step that ends where it started (rename to the same name, « Convertir en PDF » of a PDF) left the file in
/// place, even with `keep_source == false`.
#[test]
fn step_ending_on_its_own_input_left_the_file_in_place() {
    let store = Store::open_in_memory().unwrap();
    converted(&store, "a.pdf", "a.pdf", false);
    assert_eq!(
        store.enqueue_job(Path::new("a.pdf"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
}

/// Only the steps on the source count: a later move of the PDF does not move the kept source.
#[test]
fn kept_source_then_pdf_moved_is_already_processed() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.docx");
    let rule = rule_with(
        "PDF",
        vec![Action::ConvertToPdf { keep_source: true }, mv("out")],
    );
    store.freeze_rule(id, "w", &rule, t0()).unwrap();
    let steps = [
        ("convertToPdf", "a.docx", "a.pdf"),
        ("move", "a.pdf", "out/a.pdf"),
    ];
    for (action, input, output) in steps {
        let step = StepRecord {
            action: action.into(),
            input: input.into(),
            output: Some(output.into()),
            error: None,
            ..Default::default()
        };
        store
            .record_step(id, "w", &step, &[], Path::new(output), t0())
            .unwrap();
    }
    store
        .finish_job(
            id,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            t0(),
        )
        .unwrap();
    assert_eq!(
        store.enqueue_job(Path::new("a.docx"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
}

#[test]
fn same_path_new_creation_time_is_a_new_job() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("winflow.db");
    let store = Store::open(&db).unwrap();
    let p = Path::new("C:\\in\\a.pdf");
    new_id(store.enqueue_job(p, "10:1000:2000", t0()).unwrap());
    finish_all(&db, "done");
    new_id(store.enqueue_job(p, "10:1000:9000", t0()).unwrap());
}

#[test]
fn claim_respects_due_time_and_limit() {
    let store = Store::open_in_memory().unwrap();
    let a = new_id(store.enqueue_job(Path::new("a"), "f", t0()).unwrap());
    // `next_attempt_at` of a new job is its enqueue time: "b" is not due yet below.
    store
        .enqueue_job(Path::new("b"), "f", t0() + Duration::hours(1))
        .unwrap();
    let c = new_id(
        store
            .enqueue_job(Path::new("c"), "f", t0() + Duration::seconds(1))
            .unwrap(),
    );
    let now = t0() + Duration::minutes(1);
    let first = store.claim_due_jobs("w1", now, 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, a);
    assert_eq!(first[0].state, JobState::Running);
    assert_eq!(first[0].attempts, 1);
    assert_eq!(first[0].owner.as_deref(), Some("w1"));
    assert_eq!(first[0].first_started_at, Some(now));
    let second = store.claim_due_jobs("w1", now, 1).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id, c);
    assert!(store.claim_due_jobs("w1", now, 1).unwrap().is_empty());
}

#[test]
fn claim_job_only_takes_queued_due_jobs() {
    let store = Store::open_in_memory().unwrap();
    let id = new_id(store.enqueue_job(Path::new("a"), "f", t0()).unwrap());
    assert!(store
        .claim_job(id, "w", t0() - Duration::seconds(1))
        .unwrap()
        .is_none());
    let job = store.claim_job(id, "w", t0()).unwrap().unwrap();
    assert_eq!(job.attempts, 1);
    assert!(store.claim_job(id, "w2", t0()).unwrap().is_none());
    assert!(store.claim_job(999, "w", t0()).unwrap().is_none());
}

#[test]
fn requeue_orphans_keeps_attempts() {
    let store = Store::open_in_memory().unwrap();
    let id = new_id(store.enqueue_job(Path::new("a"), "f", t0()).unwrap());
    store.claim_due_jobs("old", t0(), 5).unwrap();
    let later = t0() + Duration::minutes(5);
    assert_eq!(store.requeue_orphans(later).unwrap(), 1);
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.attempts, 1);
    assert_eq!(job.owner, None);
    assert_eq!(job.next_attempt_at, later);
}

#[test]
fn release_gives_back_the_attempt() {
    let store = Store::open_in_memory().unwrap();
    let id = new_id(store.enqueue_job(Path::new("a"), "f", t0()).unwrap());
    store.claim_due_jobs("w", t0(), 1).unwrap();
    assert!(matches!(
        store.release_job(id, "intrus"),
        Err(StoreError::LostJob(n)) if n == id
    ));
    store.release_job(id, "w").unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.attempts, 0);
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.owner, None);
    assert!(store.release_job(id, "w").is_err());
}

#[test]
fn last_alive_roundtrip() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(store.last_alive().unwrap(), None);
    store.set_last_alive(t0()).unwrap();
    assert_eq!(store.last_alive().unwrap(), Some(t0()));
    store.set_last_alive(t0() + Duration::seconds(30)).unwrap();
    assert_eq!(
        store.last_alive().unwrap(),
        Some(t0() + Duration::seconds(30))
    );
}

fn rule_with(name: &str, actions: Vec<Action>) -> Rule {
    RuleV1 {
        id: None,
        name: name.into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folders: vec![std::env::temp_dir().join("in")],
            recursive: false,
            changes: false,
            replace: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![],
        actions,
    }
    .into()
}

fn rename(t: &str) -> Action {
    Action::Rename { template: t.into() }
}

fn mv(d: &str) -> Action {
    Action::Move {
        destination: std::env::temp_dir().join(d),
    }
}

fn intent(index: usize) -> StepIntent {
    StepIntent {
        index,
        node_id: Some(format!("n{}", index + 1)),
        action: rename("x"),
        input: PathBuf::from("a.txt"),
        target: PathBuf::from("b.txt"),
        partial: None,
        phase: IntentPhase::Planned,
        made_from: None,
    }
}

fn record(out: &str) -> StepRecord {
    StepRecord {
        action: "rename".into(),
        input: "a.txt".into(),
        output: Some(out.into()),
        error: None,
        ..Default::default()
    }
}

fn report(status: RunStatus, error: Option<&str>) -> RunReport {
    let t = Local.with_ymd_and_hms(2026, 3, 5, 10, 5, 0).unwrap();
    RunReport {
        rule_id: None,
        rule_name: "R".into(),
        source: PathBuf::from("a.txt"),
        final_path: None,
        status,
        error: error.map(Into::into),
        steps: vec![record("b.txt")],
        produced: vec![],
        started_at: t,
        finished_at: t,
        undo: None,
    }
}

/// A job on `name` claimed by owner "w" at `t0()`.
fn running(store: &Store, name: &str) -> i64 {
    let id = new_id(store.enqueue_job(Path::new(name), "f", t0()).unwrap());
    store.claim_job(id, "w", t0()).unwrap().unwrap();
    id
}

fn failed_report() -> RunReport {
    report(RunStatus::Failed, Some("e"))
}

#[test]
fn record_step_advances_atomically() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store.record_intent(id, "w", &intent(0), t0()).unwrap();
    assert!(store.get_job(id).unwrap().unwrap().step_intent.is_some());
    store
        .record_step(
            id,
            "w",
            &record("b.txt"),
            &[PathBuf::from("t.tmp")],
            Path::new("b.txt"),
            t0(),
        )
        .unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.step_index, 1);
    assert_eq!(job.current_path, PathBuf::from("b.txt"));
    assert_eq!(job.step_intent, None);
    assert_eq!(job.steps.len(), 1);
    assert_eq!(job.produced, vec![PathBuf::from("t.tmp")]);
}

#[test]
fn worker_writes_require_ownership() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    let lost =
        |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::LostJob(n)) if n == id));
    lost(store.record_step(id, "other", &record("b"), &[], Path::new("b"), t0()));
    lost(store.record_intent(id, "other", &intent(0), t0()));
    lost(store.freeze_rule(id, "other", &rule_with("R", vec![rename("x")]), t0()));
    lost(store.schedule_retry(id, "other", "e", t0(), t0()));
    assert!(matches!(
        store.finish_job(id, "other", JobEnd::Ignored, t0()),
        Err(StoreError::LostJob(_))
    ));
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.step_index, 0);
    assert_eq!(job.state, JobState::Running);
}

#[test]
fn freeze_rule_sets_snapshot_and_id() {
    let store = Store::open_in_memory().unwrap();
    let saved = store.save_rule(&rule_with("R", vec![rename("x")])).unwrap();
    let id = running(&store, "a.txt");
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.rule_id, saved.id);
    assert_eq!(job.rule_snapshot, Some(saved));
}

#[test]
fn retry_keeps_intent() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store.record_intent(id, "w", &intent(0), t0()).unwrap();
    let at = t0() + Duration::seconds(30);
    store
        .schedule_retry(id, "w", "verrouillé", at, t0())
        .unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Queued);
    assert!(job.step_intent.is_some());
    assert_eq!(job.last_error.as_deref(), Some("verrouillé"));
    assert_eq!(job.next_attempt_at, at);
    assert_eq!(job.owner, None);
}

#[test]
fn finish_writes_run_with_job_id() {
    let store = Store::open_in_memory().unwrap();
    let a = running(&store, "a.txt");
    store.record_intent(a, "w", &intent(0), t0()).unwrap();
    let run = store
        .finish_job(
            a,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            t0(),
        )
        .unwrap()
        .unwrap();
    let rows = store.list_runs(10).unwrap();
    assert_eq!(rows[0].id, run);
    assert_eq!(rows[0].job_id, Some(a));
    assert!(!rows[0].can_retry);
    let job = store.get_job(a).unwrap().unwrap();
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.step_intent, None);
    assert_eq!(job.owner, None);
    // started_at is the first claim, not the report's.
    assert_eq!(rows[0].started_at, "2026-03-05T10:00:00.000Z");

    let b = running(&store, "b.txt");
    store.record_intent(b, "w", &intent(0), t0()).unwrap();
    store
        .finish_job(
            b,
            "w",
            JobEnd::Dead(&report(RunStatus::Failed, Some("trop d'essais"))),
            t0(),
        )
        .unwrap();
    let rows = store.list_runs(10).unwrap();
    let dead = rows.iter().find(|r| r.job_id == Some(b)).unwrap();
    assert!(dead.can_retry);
    assert_eq!(dead.error.as_deref(), Some("trop d'essais"));
    let job = store.get_job(b).unwrap().unwrap();
    assert_eq!(job.state, JobState::Dead);
    assert!(job.step_intent.is_some());
}

#[test]
fn ignored_writes_no_run() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    assert_eq!(
        store.finish_job(id, "w", JobEnd::Ignored, t0()).unwrap(),
        None
    );
    assert!(store.list_runs(10).unwrap().is_empty());
    assert_eq!(store.get_job(id).unwrap().unwrap().state, JobState::Ignored);
}

#[test]
fn can_retry_only_on_latest_run_of_job() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    store.retry_job(id, t0()).unwrap();
    store.claim_job(id, "w", t0()).unwrap().unwrap();
    store
        .finish_job(
            id,
            "w",
            JobEnd::Failed(&report(RunStatus::Failed, Some("e2"))),
            t0(),
        )
        .unwrap();
    let rows = store.list_runs(10).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|r| r.can_retry).count(), 1);
    assert!(rows.iter().find(|r| r.can_retry).unwrap().error.as_deref() == Some("e2"));
}

#[test]
fn undone_run_cannot_be_retried() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    let run = store
        .finish_job(id, "w", JobEnd::Dead(&failed_report()), t0())
        .unwrap()
        .unwrap();
    assert!(store.list_runs(10).unwrap()[0].can_retry);
    store.mark_run_undone(run, t0()).unwrap();
    assert!(!store.list_runs(10).unwrap()[0].can_retry);
}

#[test]
fn only_the_latest_run_of_a_job_can_be_undone() {
    let store = Store::open_in_memory().unwrap();
    let mut first = failed_report();
    first.undo = Some(winflow_core::undo::UndoData::default());
    let id = running(&store, "a.txt");
    let old = store
        .finish_job(id, "w", JobEnd::Failed(&first), t0())
        .unwrap()
        .unwrap();
    assert!(store.list_runs(10).unwrap()[0].can_undo);
    assert!(store.run_undo(old).unwrap().is_some());
    store.retry_job(id, t0()).unwrap();
    store.claim_job(id, "w", t0()).unwrap().unwrap();
    let mut second = report(RunStatus::Success, None);
    second.undo = Some(winflow_core::undo::UndoData::default());
    let new = store
        .finish_job(id, "w", JobEnd::Done(&second), t0())
        .unwrap()
        .unwrap();
    let rows = store.list_runs(10).unwrap();
    assert!(!rows.iter().find(|r| r.id == old).unwrap().can_undo);
    assert!(rows.iter().find(|r| r.id == new).unwrap().can_undo);
    assert!(store.run_undo(old).unwrap().is_none());
    assert!(store.run_undo(new).unwrap().is_some());
}

/// The run of a « Réessayer » is dated by its own first claim, so it sorts as a new run (spec §6.6.8).
#[test]
fn retried_run_starts_at_its_own_claim() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    let later = t0() + Duration::hours(3);
    store.retry_job(id, later).unwrap();
    assert_eq!(store.get_job(id).unwrap().unwrap().first_started_at, None);
    let claimed = store.claim_job(id, "w", later).unwrap().unwrap();
    assert_eq!(claimed.first_started_at, Some(later));
    let run = store
        .finish_job(
            id,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            later,
        )
        .unwrap()
        .unwrap();
    let rows = store.list_runs(10).unwrap();
    let retried = rows.iter().find(|r| r.id == run).unwrap();
    assert_eq!(retried.started_at, "2026-03-05T13:00:00.000Z");
    assert_eq!(rows[0].id, run, "the new run is the most recent");
}

#[test]
fn purge_only_old_terminal_jobs() {
    let store = Store::open_in_memory().unwrap();
    let now = t0() + Duration::days(40);
    let old_done = running(&store, "old.txt");
    store
        .finish_job(
            old_done,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            now - Duration::days(31),
        )
        .unwrap();
    let recent = running(&store, "recent.txt");
    store
        .finish_job(
            recent,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            now - Duration::days(1),
        )
        .unwrap();
    let queued = new_id(
        store
            .enqueue_job(Path::new("q.txt"), "f", now - Duration::days(35))
            .unwrap(),
    );
    assert_eq!(store.purge_jobs(now - Duration::days(30)).unwrap(), 1);
    assert!(store.get_job(old_done).unwrap().is_none());
    assert!(store.get_job(recent).unwrap().is_some());
    assert!(store.get_job(queued).unwrap().is_some());
    let rows = store.list_runs(10).unwrap();
    assert_eq!(rows.len(), 2);
    let purged: Vec<_> = rows.iter().filter(|r| r.job_id.is_none()).collect();
    assert_eq!(purged.len(), 1);
    assert_eq!(purged[0].steps.len(), 1);
    assert!(!purged[0].can_retry);
}

fn dead_job(store: &Store, name: &str) -> i64 {
    let id = running(store, name);
    store
        .finish_job(id, "w", JobEnd::Dead(&failed_report()), t0())
        .unwrap();
    id
}

#[test]
fn retry_refused_when_file_already_queued() {
    let store = Store::open_in_memory().unwrap();
    let dead = dead_job(&store, "a.txt");
    new_id(
        store
            .enqueue_job(Path::new("a.txt"), "other", t0())
            .unwrap(),
    );
    assert!(matches!(
        store.retry_job(dead, t0()),
        Err(StoreError::AlreadyQueued)
    ));
    let job = store.get_job(dead).unwrap().unwrap();
    assert_eq!(job.state, JobState::Dead);
    assert_eq!(job.attempts, 1);
    assert_eq!(
        StoreError::AlreadyQueued.to_string(),
        "Ce fichier est déjà en file d'attente."
    );
    assert_eq!(
        StoreError::NotRetryable(1).to_string(),
        "Ce travail ne peut pas être relancé."
    );
}

#[test]
fn retry_without_progress_reselects_rule() {
    let store = Store::open_in_memory().unwrap();
    let saved = store.save_rule(&rule_with("R", vec![rename("x")])).unwrap();
    let id = running(&store, "a.txt");
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    let now = t0() + Duration::hours(2);
    store.retry_job(id, now).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.rule_snapshot, None);
    assert_eq!(job.attempts, 0);
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.next_attempt_at, now);
    assert_eq!(job.last_error, None);
    assert_eq!(job.owner, None);
    assert_eq!(store.claim_job(id, "w2", now).unwrap().unwrap().attempts, 1);
}

/// Freezes `[Rename A, Move X]`, completes step 0, then fails the job.
fn failed_mid_chain(store: &Store, file: &str) -> (i64, i64) {
    let saved = store
        .save_rule(&rule_with("R", vec![rename("A"), mv("X")]))
        .unwrap();
    let id = running(store, file);
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    store
        .record_step(id, "w", &record("A.txt"), &[], Path::new("A.txt"), t0())
        .unwrap();
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    (id, saved.id.unwrap())
}

#[test]
fn retry_mid_chain_uses_current_rule_when_prefix_unchanged() {
    let store = Store::open_in_memory().unwrap();
    let (id, rid) = failed_mid_chain(&store, "a.txt");
    let mut edited = store.get_rule(rid).unwrap().unwrap();
    edited.flow = Flow::line(vec![rename("A"), mv("Y")]);
    store.save_rule(&edited).unwrap();
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(
        actions(&job.rule_snapshot.unwrap()),
        vec![rename("A"), mv("Y")]
    );
    assert_eq!(job.step_index, 1);
    assert_eq!(job.current_path, PathBuf::from("A.txt"));
    assert_eq!(job.attempts, 0);
}

#[test]
fn retry_mid_chain_keeps_frozen_when_prefix_changed_or_rule_deleted() {
    let store = Store::open_in_memory().unwrap();
    let (id, rid) = failed_mid_chain(&store, "a.txt");
    let mut edited = store.get_rule(rid).unwrap().unwrap();
    edited.flow = Flow::line(vec![rename("B"), mv("Y")]);
    store.save_rule(&edited).unwrap();
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(
        actions(&job.rule_snapshot.unwrap()),
        vec![rename("A"), mv("X")]
    );

    let (id2, rid2) = failed_mid_chain(&store, "b.txt");
    store.delete_rule(rid2).unwrap();
    store.retry_job(id2, t0()).unwrap();
    let job = store.get_job(id2).unwrap().unwrap();
    assert_eq!(
        actions(&job.rule_snapshot.unwrap()),
        vec![rename("A"), mv("X")]
    );
}

/// A step was started: the rule is not selected again (a snapshot stays) and the intent is kept.
#[test]
fn retry_with_intent_but_no_step_keeps_a_snapshot_and_the_intent() {
    let store = Store::open_in_memory().unwrap();
    let saved = store.save_rule(&rule_with("R", vec![rename("A")])).unwrap();
    let id = running(&store, "a.txt");
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    store.record_intent(id, "w", &intent(0), t0()).unwrap();
    store
        .finish_job(id, "w", JobEnd::Dead(&failed_report()), t0())
        .unwrap();
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert!(job.rule_snapshot.is_some());
    assert!(job.step_intent.is_some());
}

/// With `step_index = 0` the compared prefix is empty: the edited rule becomes the snapshot, while the frozen
/// intent (its action included) still drives the reconciliation of step 0.
#[test]
fn retry_with_intent_but_no_step_takes_the_edited_rule() {
    let store = Store::open_in_memory().unwrap();
    let saved = store.save_rule(&rule_with("R", vec![mv("X")])).unwrap();
    let id = running(&store, "a.txt");
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    let pending = StepIntent {
        action: mv("X"),
        ..intent(0)
    };
    store.record_intent(id, "w", &pending, t0()).unwrap();
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    let mut edited = saved.clone();
    edited.flow = Flow::line(vec![mv("Y")]);
    store.save_rule(&edited).unwrap();

    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(actions(&job.rule_snapshot.unwrap()), vec![mv("Y")]);
    assert_eq!(job.step_index, 0);
    assert_eq!(job.step_intent, Some(pending));
}

#[test]
fn retry_refused_for_done_job() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store
        .finish_job(
            id,
            "w",
            JobEnd::Done(&report(RunStatus::Success, None)),
            t0(),
        )
        .unwrap();
    assert!(matches!(
        store.retry_job(id, t0()),
        Err(StoreError::NotRetryable(n)) if n == id
    ));
    assert!(matches!(
        store.retry_job(999, t0()),
        Err(StoreError::NotRetryable(999))
    ));
}

#[test]
fn engine_outputs_lists_produced_and_current() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    running(&store, "untouched.txt");
    store
        .record_step(
            id,
            "w",
            &record("b.txt"),
            &[PathBuf::from("T.tmp")],
            Path::new("b.txt"),
            t0(),
        )
        .unwrap();
    let outputs = store.engine_outputs().unwrap();
    assert!(outputs.contains(&path_key(Path::new("T.tmp"))));
    assert!(outputs.contains(&path_key(Path::new("b.txt"))));
    assert!(!outputs.contains(&path_key(Path::new("untouched.txt"))));
}

/// A crash after the link to `T` but before `step_done`: `T` is the engine's, even at step 0.
#[test]
fn engine_outputs_lists_pending_intent_target_and_work_file() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    let pending = StepIntent {
        partial: Some(PathBuf::from(".winflow-1-0.partial")),
        ..intent(0)
    };
    store.record_intent(id, "w", &pending, t0()).unwrap();
    let outputs = store.engine_outputs().unwrap();
    assert!(outputs.contains(&path_key(Path::new("b.txt"))));
    assert!(outputs.contains(&path_key(Path::new(".winflow-1-0.partial"))));
    // The input of step 0 is the file itself, not an output.
    assert!(!outputs.contains(&path_key(Path::new("a.txt"))));
}

#[test]
fn list_active_jobs_shows_frozen_progress() {
    let store = Store::open_in_memory().unwrap();
    let saved = store
        .save_rule(&rule_with("Factures", vec![rename("A"), mv("X"), mv("Y")]))
        .unwrap();
    let id = running(&store, "a.txt");
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    store
        .record_step(id, "w", &record("A.txt"), &[], Path::new("A.txt"), t0())
        .unwrap();
    let plain = new_id(store.enqueue_job(Path::new("z.txt"), "f", t0()).unwrap());
    let done = running(&store, "d.txt");
    store.finish_job(done, "w", JobEnd::Ignored, t0()).unwrap();
    let rows = store.list_active_jobs().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, id);
    assert!(rows[0].frozen);
    assert_eq!(rows[0].step_count, Some(3));
    assert_eq!(rows[0].step_index, 1);
    assert_eq!(rows[0].rule_name.as_deref(), Some("Factures"));
    assert_eq!(rows[0].state, "running");
    assert_eq!(rows[0].max_attempts, MAX_ATTEMPTS);
    assert_eq!(rows[0].current_path, "A.txt");
    assert_eq!(rows[1].id, plain);
    assert!(!rows[1].frozen);
    assert_eq!(rows[1].step_count, None);
    assert_eq!(rows[1].rule_name, None);
}

#[test]
fn pinned_enqueue_records_the_rule() {
    let store = Store::open_in_memory().unwrap();
    store
        .enqueue_pinned_job(Path::new("a.txt"), "f", 7, t0())
        .unwrap();
    let jobs = store.claim_due_jobs("w", t0(), 10).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].pinned_rule_id, Some(7));
}

#[test]
fn plain_enqueue_is_unpinned() {
    let store = Store::open_in_memory().unwrap();
    store.enqueue_job(Path::new("a.txt"), "f", t0()).unwrap();
    let jobs = store.claim_due_jobs("w", t0(), 10).unwrap();
    assert_eq!(jobs[0].pinned_rule_id, None);
}

#[test]
fn pinned_enqueue_absorbs_like_plain() {
    let store = Store::open_in_memory().unwrap();
    new_id(
        store
            .enqueue_pinned_job(Path::new("a.txt"), "f", 7, t0())
            .unwrap(),
    );
    assert_eq!(
        store
            .enqueue_pinned_job(Path::new("a.txt"), "f", 7, t0())
            .unwrap(),
        Enqueued::AlreadyActive
    );
}

/// Brings a job on `a.txt` (fingerprint "f") to the finished `ignored` state.
fn ignored_job(store: &Store) {
    let id = running(store, "a.txt");
    store.finish_job(id, "w", JobEnd::Ignored, t0()).unwrap();
}

#[test]
fn pinned_enqueue_after_ignored_job_is_new() {
    let store = Store::open_in_memory().unwrap();
    ignored_job(&store);
    assert!(matches!(
        store
            .enqueue_pinned_job(Path::new("a.txt"), "f", 7, t0())
            .unwrap(),
        Enqueued::New(_)
    ));
}

#[test]
fn plain_enqueue_after_ignored_job_still_absorbed() {
    let store = Store::open_in_memory().unwrap();
    ignored_job(&store);
    assert_eq!(
        store.enqueue_job(Path::new("a.txt"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
}

#[test]
fn retry_keeps_the_pin() {
    let store = Store::open_in_memory().unwrap();
    let id = new_id(
        store
            .enqueue_pinned_job(Path::new("a.txt"), "f", 7, t0())
            .unwrap(),
    );
    store.claim_due_jobs("w", t0(), 10).unwrap();
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    store.retry_job(id, t0()).unwrap();
    assert_eq!(store.get_job(id).unwrap().unwrap().pinned_rule_id, Some(7));
}

#[test]
fn migrates_a_v2_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("winflow.db");
    v1_database(&db);
    drop(Store::open(&db).unwrap());
    {
        let c = Connection::open(&db).unwrap();
        c.execute_batch("ALTER TABLE jobs DROP COLUMN held; ALTER TABLE jobs DROP COLUMN changed; ALTER TABLE jobs DROP COLUMN pinned_rule_id; ALTER TABLE runs DROP COLUMN undo; ALTER TABLE runs DROP COLUMN undone_at;")
            .ok();
        c.execute_batch("PRAGMA user_version = 2;").unwrap();
        c.execute(
            "INSERT INTO jobs (source_path, path_key, fingerprint, state, next_attempt_at, current_path, created_at, updated_at)
             VALUES ('q.txt', 'q', 'f', 'queued', '2026-03-05T10:00:00.000Z', 'q.txt', '2026-03-05T10:00:00.000Z', '2026-03-05T10:00:00.000Z')",
            [],
        )
        .unwrap();
    }
    assert_eq!(user_version(&db), 2);
    let store = Store::open(&db).unwrap();
    assert_eq!(user_version(&db), 5);
    let jobs = store.claim_due_jobs("w", t0(), 10).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].pinned_rule_id, None);
}

#[test]
fn migrates_a_v3_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("winflow.db");
    v1_database(&db);
    drop(Store::open(&db).unwrap());
    {
        let c = Connection::open(&db).unwrap();
        c.execute_batch("ALTER TABLE jobs DROP COLUMN held; ALTER TABLE jobs DROP COLUMN changed; ALTER TABLE runs DROP COLUMN undo; ALTER TABLE runs DROP COLUMN undone_at; PRAGMA user_version = 3;")
            .ok();
    }
    assert_eq!(user_version(&db), 3);
    let store = Store::open(&db).unwrap();
    assert_eq!(user_version(&db), 5);
    let runs = store.list_runs(10).unwrap();
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].can_undo);
    assert_eq!(runs[0].undone_at, None);
}

#[test]
fn active_pinned_jobs_counts_queued_and_running_of_that_rule() {
    let store = Store::open_in_memory().unwrap();
    store
        .enqueue_pinned_job(Path::new("a.txt"), "f", 7, t0())
        .unwrap();
    store
        .enqueue_pinned_job(Path::new("b.txt"), "f", 7, t0())
        .unwrap();
    store
        .enqueue_pinned_job(Path::new("c.txt"), "f", 8, t0())
        .unwrap();
    store.enqueue_job(Path::new("d.txt"), "f", t0()).unwrap();
    assert_eq!(store.active_pinned_jobs(7).unwrap(), 2);
    let job = store.claim_due_jobs("w", t0(), 1).unwrap().remove(0);
    assert_eq!(store.active_pinned_jobs(7).unwrap(), 2);
    store
        .finish_job(job.id, "w", winflow_store::JobEnd::Ignored, t0())
        .unwrap();
    let left = store.active_pinned_jobs(7).unwrap() + store.active_pinned_jobs(8).unwrap();
    assert_eq!(left, 2);
}

fn script_intent() -> StepIntent {
    StepIntent {
        action: Action::RunScript {
            script: "exit 1".into(),
            timeout_secs: 60,
        },
        ..intent(0)
    }
}

/// A failed job whose step 0 was started with `intent`.
fn failed_with_intent(store: &Store, intent: &StepIntent) -> i64 {
    let id = running(store, "a.txt");
    store.record_intent(id, "w", intent, t0()).unwrap();
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    id
}

#[test]
fn retry_clears_a_script_intent() {
    let store = Store::open_in_memory().unwrap();
    let id = failed_with_intent(&store, &script_intent());
    assert!(store.get_job(id).unwrap().unwrap().step_intent.is_some());
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.step_intent, None);
    assert_eq!(job.state, JobState::Queued);
}

#[test]
fn retry_keeps_other_intents() {
    let store = Store::open_in_memory().unwrap();
    let id = failed_with_intent(&store, &intent(0));
    store.retry_job(id, t0()).unwrap();
    assert_eq!(
        store.get_job(id).unwrap().unwrap().step_intent,
        Some(intent(0))
    );
}

#[test]
fn restart_keeps_a_script_intent() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store
        .record_intent(id, "w", &script_intent(), t0())
        .unwrap();
    store.requeue_orphans(t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.step_intent, Some(script_intent()));
}

fn actions(r: &Rule) -> Vec<Action> {
    r.flow.actions().map(|(_, a)| a.clone()).collect()
}

/// « Photos » (jpg) → A ; « Sinon » → rename then B.
fn forked() -> Rule {
    let node = |id: &str, kind| Node {
        id: id.into(),
        position: None,
        kind,
    };
    let action = |id: &str, action| node(id, NodeKind::Action { action });
    let edge = |from: &str, port: &str, to: &str| Edge {
        from: from.into(),
        port: port.into(),
        to: to.into(),
    };
    let jpg = Condition::Extension {
        any_of: vec!["jpg".into()],
    };
    Rule {
        flow: Flow {
            trigger_position: None,
            nodes: vec![
                node(
                    "b",
                    NodeKind::Branch {
                        cases: vec![Case {
                            id: "c1".into(),
                            label: "Photos".into(),
                            match_mode: MatchMode::All,
                            conditions: vec![jpg.into()],
                        }],
                    },
                ),
                action("photo", mv("A")),
                action("nom", rename("x_{name}")),
                action("autre", mv("B")),
            ],
            edges: vec![
                edge("trigger", "out", "b"),
                edge("b", "c1", "photo"),
                edge("b", "else", "nom"),
                edge("nom", "out", "autre"),
            ],
        },
        ..rule_with("Tri", vec![rename("x")])
    }
}

fn crossed(path: &str) -> StepRecord {
    StepRecord {
        action: "branch".into(),
        input: path.into(),
        output: Some(path.into()),
        node_id: Some("b".into()),
        port: Some("else".into()),
        label: Some("Sinon".into()),
        ..Default::default()
    }
}

fn step_on(node: &str, action: &str, input: &str, output: &str) -> StepRecord {
    StepRecord {
        action: action.into(),
        input: input.into(),
        output: Some(output.into()),
        node_id: Some(node.into()),
        ..Default::default()
    }
}

/// A failed job of [`forked`] that crossed the branch, then ran `steps`.
fn failed_after(store: &Store, steps: &[StepRecord]) -> (i64, Rule) {
    let saved = store.save_rule(&forked()).unwrap();
    let id = running(store, "a.txt");
    store.freeze_rule(id, "w", &saved, t0()).unwrap();
    for s in [crossed("a.txt")].iter().chain(steps) {
        let next = s.output.clone().unwrap();
        store.record_step(id, "w", s, &[], &next, t0()).unwrap();
    }
    store
        .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
        .unwrap();
    (id, saved)
}

fn renamed() -> StepRecord {
    step_on("nom", "rename", "a.txt", "x_a.txt")
}

fn set_action(r: &mut Rule, id: &str, new: Action) {
    let node = r.flow.nodes.iter_mut().find(|n| n.id == id).unwrap();
    node.kind = NodeKind::Action { action: new };
}

const V03_RULE: &str = r#"{"id":null,"name":"R","enabled":true,
    "trigger":{"type":"fileAppeared","folder":"C:\\in","recursive":false},
    "matchMode":"all","conditions":[{"type":"extension","anyOf":["txt"]}],
    "actions":[{"type":"rename","template":"A"},{"type":"move","destination":"C:\\X"}]}"#;

/// A database as v0.3 leaves it: one queued job, its first action done, its second started.
fn v03_job(db: &Path, steps: &str, step_index: i64, intent: Option<&str>) -> i64 {
    let store = Store::open(db).unwrap();
    let id = new_id(store.enqueue_job(Path::new("a.txt"), "f", t0()).unwrap());
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "UPDATE jobs SET rule_snapshot = ?2, steps = ?3, step_index = ?4, step_intent = ?5 WHERE id = ?1",
            rusqlite::params![id, V03_RULE, steps, step_index, intent],
        )
        .unwrap();
    id
}

const V03_STEP: &str = r#"[{"action":"rename","input":"a.txt","output":"A.txt","error":null}]"#;

#[test]
fn v03_job_in_flight_resumes_on_the_right_action() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("w.db");
    let id = v03_job(&db, V03_STEP, 1, None);
    let job = Store::open(&db).unwrap().get_job(id).unwrap().unwrap();
    let flow = job.rule_snapshot.unwrap().flow;
    // n1 is the converted conditions: the first action is n2.
    assert_eq!(job.steps[0].node_id.as_deref(), Some("n2"));
    let (from, port) = position_after(&job.steps).unwrap();
    assert_eq!(flow.next(&from, &port).unwrap().id, "n3");
}

#[test]
fn v03_intent_is_attached_to_its_action() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("w.db");
    let intent = r#"{"index":1,"action":{"type":"move","destination":"C:\\X"},"input":"A.txt",
        "target":"C:\\X\\A.txt","partial":null,"phase":"planned"}"#;
    let id = v03_job(&db, V03_STEP, 1, Some(intent));
    let job = Store::open(&db).unwrap().get_job(id).unwrap().unwrap();
    assert_eq!(job.step_intent.unwrap().node_id.as_deref(), Some("n3"));
}

#[test]
fn v03_failed_job_is_retried_with_its_edited_rule() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("w.db");
    let id = v03_job(&db, V03_STEP, 1, None);
    let store = Store::open(&db).unwrap();
    let mut edited: Rule = winflow_core::rule_from_json(V03_RULE).unwrap();
    edited.trigger = rule_with("R", vec![]).trigger;
    set_action(&mut edited, "n3", mv("Y"));
    let rid = store.save_rule(&edited).unwrap().id;
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE jobs SET state = 'failed', rule_id = ?1", [rid])
        .unwrap();
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(
        actions(&job.rule_snapshot.unwrap()),
        vec![rename("A"), mv("Y")]
    );
}

#[test]
fn retry_after_only_branches_reselects_the_rule() {
    let store = Store::open_in_memory().unwrap();
    let (id, _) = failed_after(&store, &[]);
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.rule_snapshot, None);
    assert_eq!(job.steps, []);
    assert_eq!(job.step_index, 0);
}

#[test]
fn retry_takes_the_edited_rule_when_the_walked_path_is_unchanged() {
    let store = Store::open_in_memory().unwrap();
    let (id, mut edited) = failed_after(&store, &[renamed()]);
    set_action(&mut edited, "autre", mv("C")); // the step to come
    set_action(&mut edited, "photo", mv("D")); // a path not taken
    for n in &mut edited.flow.nodes {
        n.position = Some(winflow_core::Position { x: 1.0, y: 2.0 });
    }
    let edited = store.save_rule(&edited).unwrap();
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.rule_snapshot, Some(edited));
    assert_eq!(job.step_index, 2);
}

/// As v0.3 did: the file already went through, so new conditions do not put the frozen rule back.
#[test]
fn retry_takes_the_edited_rule_when_only_conditions_changed() {
    let store = Store::open_in_memory().unwrap();
    let (id, mut edited) = failed_after(&store, &[renamed()]);
    let NodeKind::Branch { cases } = &mut edited.flow.nodes[0].kind else {
        panic!("a branch comes first");
    };
    cases[0].conditions[0].negate = true;
    let edited = store.save_rule(&edited).unwrap();
    store.retry_job(id, t0()).unwrap();
    let job = store.get_job(id).unwrap().unwrap();
    assert_eq!(job.rule_snapshot, Some(edited));
}

#[test]
fn retry_keeps_the_frozen_rule_when_a_walked_node_or_link_changed() {
    type Edit = fn(&mut Rule);
    let edits: [(&str, Edit); 3] = [
        ("walked action", |r| set_action(r, "nom", rename("y"))),
        ("walked link", |r| r.flow.edges[2].to = "autre".into()),
        ("first link", |r| {
            r.flow.nodes.push(Node {
                id: "avant".into(),
                position: None,
                kind: NodeKind::Action {
                    action: rename("z"),
                },
            });
            r.flow.edges[0].to = "avant".into();
            r.flow.edges.push(Edge {
                from: "avant".into(),
                port: "out".into(),
                to: "b".into(),
            });
        }),
    ];
    for (what, edit) in edits {
        let store = Store::open_in_memory().unwrap();
        let (id, frozen) = failed_after(&store, &[renamed()]);
        let mut edited = frozen.clone();
        edit(&mut edited);
        if what == "walked link" {
            edited.flow.nodes.retain(|n| n.id != "nom");
            edited.flow.edges.retain(|e| e.from != "nom");
        }
        store.save_rule(&edited).unwrap();
        store.retry_job(id, t0()).unwrap();
        let job = store.get_job(id).unwrap().unwrap();
        assert_eq!(job.rule_snapshot, Some(frozen), "{what}");
    }
}

/// Resuming at an output that is gone would end the run at once, as a success, with the file left unprocessed.
#[test]
fn retry_keeps_the_frozen_rule_when_the_output_taken_last_is_gone() {
    let edit_case = |edit: fn(&mut Case)| {
        let store = Store::open_in_memory().unwrap();
        // trigger → nom (rename) → b: « Photos » → photo
        let mut rule = forked();
        rule.flow.nodes.retain(|n| n.id != "autre");
        for (edge, (from, port, to)) in rule.flow.edges.iter_mut().zip([
            ("trigger", "out", "nom"),
            ("nom", "out", "b"),
            ("b", "c1", "photo"),
        ]) {
            (edge.from, edge.port, edge.to) = (from.into(), port.into(), to.into());
        }
        rule.flow.edges.truncate(3);
        let frozen = store.save_rule(&rule).unwrap();
        let id = running(&store, "a.jpg");
        store.freeze_rule(id, "w", &frozen, t0()).unwrap();
        let branch = StepRecord {
            port: Some("c1".into()),
            ..crossed("x_a.jpg")
        };
        for s in [step_on("nom", "rename", "a.jpg", "x_a.jpg"), branch] {
            let next = s.output.clone().unwrap();
            store.record_step(id, "w", &s, &[], &next, t0()).unwrap();
        }
        store
            .finish_job(id, "w", JobEnd::Failed(&failed_report()), t0())
            .unwrap();
        let mut edited = frozen.clone();
        for node in &mut edited.flow.nodes {
            if let NodeKind::Branch { cases } = &mut node.kind {
                edit(&mut cases[0]);
                edited.flow.edges[2].port = cases[0].id.clone();
            }
        }
        let edited = store.save_rule(&edited).unwrap();
        store.retry_job(id, t0()).unwrap();
        let snapshot = store.get_job(id).unwrap().unwrap().rule_snapshot.unwrap();
        (snapshot == frozen, snapshot == edited)
    };
    assert_eq!(edit_case(|c| c.id = "c2".into()), (true, false));
    assert_eq!(edit_case(|c| c.label = "Images".into()), (false, true));
}

#[test]
fn engine_outputs_ignores_crossed_branches() {
    let store = Store::open_in_memory().unwrap();
    failed_after(&store, &[]);
    let a = path_key(Path::new("a.txt"));
    assert!(!store.engine_outputs().unwrap().contains(&a));

    let store = Store::open_in_memory().unwrap();
    failed_after(&store, &[renamed()]);
    let outputs = store.engine_outputs().unwrap();
    assert!(outputs.contains(&path_key(Path::new("x_a.txt"))));
}

#[test]
fn kept_source_after_convert_in_a_branch_is_already_processed() {
    for keep_source in [true, false] {
        let store = Store::open_in_memory().unwrap();
        let mut rule = forked();
        set_action(&mut rule, "nom", Action::ConvertToPdf { keep_source });
        let id = running(&store, "a.docx");
        store.freeze_rule(id, "w", &rule, t0()).unwrap();
        for s in [
            crossed("a.docx"),
            step_on("nom", "convertToPdf", "a.docx", "a.pdf"),
        ] {
            let next = s.output.clone().unwrap();
            store.record_step(id, "w", &s, &[], &next, t0()).unwrap();
        }
        let done = report(RunStatus::Success, None);
        store
            .finish_job(id, "w", JobEnd::Done(&done), t0())
            .unwrap();
        let again = store.enqueue_job(Path::new("a.docx"), "f", t0()).unwrap();
        assert_eq!(again == Enqueued::AlreadyProcessed, keep_source);
    }
}

#[test]
fn queue_counts_actions_not_branches() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store.freeze_rule(id, "w", &forked(), t0()).unwrap();
    store
        .record_step(id, "w", &crossed("a.txt"), &[], Path::new("a.txt"), t0())
        .unwrap();
    let row = &store.list_active_jobs().unwrap()[0];
    assert_eq!((row.step_index, row.step_count), (0, None));

    // A converted v0.3 rule keeps its « étape 1/2 ».
    let converted = winflow_core::rule_from_json(V03_RULE).unwrap();
    store.freeze_rule(id, "w", &converted, t0()).unwrap();
    let row = &store.list_active_jobs().unwrap()[0];
    assert_eq!(row.step_count, Some(2));
}

#[test]
fn batch_wants_power_table() {
    let store = Store::open_in_memory().unwrap();
    let wants = |s: &Store| s.batch_wants_power(7, t0()).unwrap();
    assert!(wants(&store), "empty batch");

    let pinned = |name: &str, steps: &[StepRecord], ignored: bool| {
        let id = new_id(
            store
                .enqueue_pinned_job(Path::new(name), "f", 7, t0())
                .unwrap(),
        );
        store.claim_job(id, "w", t0()).unwrap().unwrap();
        for s in steps {
            let next = s.output.clone().unwrap();
            store.record_step(id, "w", s, &[], &next, t0()).unwrap();
        }
        let done = report(RunStatus::Success, None);
        let end = if ignored {
            JobEnd::Ignored
        } else {
            JobEnd::Done(&done)
        };
        store.finish_job(id, "w", end, t0()).unwrap();
    };
    pinned("i.txt", &[], true);
    assert!(wants(&store), "no file taken");
    pinned("a.txt", &[step_on("m", "move", "a.txt", "b.txt")], false);
    assert!(!wants(&store), "handled, but elsewhere");
    pinned("c.txt", &[step_on("p", "power", "c.txt", "c.txt")], false);
    assert!(wants(&store), "one file reached it");
}

#[test]
fn a_held_job_waits_for_a_decision() {
    let store = Store::open_in_memory().unwrap();
    let held = Arrival {
        held: true,
        ..Arrival::default()
    };
    let add = |name: &str| {
        new_id(
            store
                .enqueue_arrival(Path::new(name), "f", held, t0())
                .unwrap(),
        )
    };
    let (a, b) = (add("a.txt"), add("b.txt"));
    assert!(store.claim_due_jobs("w", t0(), 10).unwrap().is_empty());
    assert!(store.claim_job(a, "w", t0()).unwrap().is_none());
    assert!(store.list_active_jobs().unwrap().iter().all(|j| j.held));
    assert_eq!(store.held_jobs().unwrap().len(), 2);

    store.decide_held(&[a], true, t0()).unwrap();
    store.decide_held(&[b], false, t0()).unwrap();
    assert_eq!(store.held_jobs().unwrap(), []);
    let claimed = store.claim_due_jobs("w", t0(), 10).unwrap();
    assert_eq!(claimed.iter().map(|j| j.id).collect::<Vec<_>>(), [a]);
    // Left alone for good: the startup catch-up must not bring it back.
    assert_eq!(
        store.enqueue_job(Path::new("b.txt"), "f", t0()).unwrap(),
        Enqueued::AlreadyProcessed
    );
}

#[test]
fn a_postponed_job_loses_no_attempt() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.xlsx");
    let later = t0() + Duration::seconds(30);
    store.postpone_job(id, "w", later).unwrap();
    assert!(store.claim_job(id, "w", t0()).unwrap().is_none());
    assert_eq!(
        store.claim_job(id, "w", later).unwrap().unwrap().attempts,
        1
    );
}

#[test]
fn the_fingerprint_is_the_one_of_the_content_processed() {
    let store = Store::open_in_memory().unwrap();
    let id = running(&store, "a.txt");
    store.refresh_fingerprint(id, "w", "final").unwrap();
    store.finish_job(id, "w", JobEnd::Ignored, t0()).unwrap();
    assert_eq!(
        store
            .enqueue_job(Path::new("a.txt"), "final", t0())
            .unwrap(),
        Enqueued::AlreadyProcessed
    );
    assert!(matches!(
        store.refresh_fingerprint(id, "w", "x"),
        Err(StoreError::LostJob(_))
    ));
}
