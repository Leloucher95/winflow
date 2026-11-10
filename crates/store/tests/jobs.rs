use chrono::{DateTime, Duration, TimeZone, Utc};
use rusqlite::Connection;
use std::path::Path;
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

#[test]
fn migrates_a_v1_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("winflow.db");
    {
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE rules (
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
    let store = Store::open(&db).unwrap();
    let runs = store.list_runs(10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].job_id, None);
    let v: i64 = Connection::open(&db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 2);
    store
        .enqueue_job(Path::new("x.pdf"), "1:2:3", t0())
        .unwrap();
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
