//! Versioned schema migrations, tracked by `PRAGMA user_version`.

use rusqlite::{Connection, Transaction, TransactionBehavior};

const MIGRATIONS: &[&str] = &[
    // 1 — initial schema (spec §5.3)
    "CREATE TABLE rules (
       id          INTEGER PRIMARY KEY,
       name        TEXT    NOT NULL,
       enabled     INTEGER NOT NULL,
       definition  TEXT    NOT NULL,
       created_at  TEXT    NOT NULL,
       updated_at  TEXT    NOT NULL
     );
     CREATE TABLE runs (
       id          INTEGER PRIMARY KEY,
       rule_id     INTEGER REFERENCES rules(id) ON DELETE SET NULL,
       rule_name   TEXT    NOT NULL,
       source_path TEXT    NOT NULL,
       final_path  TEXT,
       status      TEXT    NOT NULL CHECK (status IN ('success','failed')),
       error       TEXT,
       steps       TEXT    NOT NULL,
       started_at  TEXT    NOT NULL,
       finished_at TEXT    NOT NULL
     );
     CREATE INDEX runs_started_at ON runs(started_at DESC);",
    // 2 — durable job queue (spec §5.3, §6.6)
    "CREATE TABLE jobs (
       id               INTEGER PRIMARY KEY,
       source_path      TEXT    NOT NULL,
       path_key         TEXT    NOT NULL,
       fingerprint      TEXT    NOT NULL,
       state            TEXT    NOT NULL CHECK (state IN ('queued','running','done','ignored','failed','dead')),
       attempts         INTEGER NOT NULL DEFAULT 0,
       next_attempt_at  TEXT    NOT NULL,
       owner            TEXT,
       rule_id          INTEGER REFERENCES rules(id) ON DELETE SET NULL,
       rule_snapshot    TEXT,
       current_path     TEXT    NOT NULL,
       step_index       INTEGER NOT NULL DEFAULT 0,
       step_intent      TEXT,
       steps            TEXT    NOT NULL DEFAULT '[]',
       produced         TEXT    NOT NULL DEFAULT '[]',
       last_error       TEXT,
       first_started_at TEXT,
       created_at       TEXT    NOT NULL,
       updated_at       TEXT    NOT NULL
     );
     CREATE UNIQUE INDEX jobs_one_active_per_file ON jobs(path_key) WHERE state IN ('queued','running');
     CREATE INDEX jobs_due ON jobs(state, next_attempt_at);
     CREATE INDEX jobs_by_fingerprint ON jobs(path_key, fingerprint);
     CREATE TABLE agent_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
     ALTER TABLE runs ADD COLUMN job_id INTEGER REFERENCES jobs(id) ON DELETE SET NULL;
     CREATE INDEX runs_job_id ON runs(job_id);",
    // 3 — jobs pinned to one rule (« Exécuter maintenant »)
    "ALTER TABLE jobs ADD COLUMN pinned_rule_id INTEGER;",
    // 4 — undo data (JSON) and undone timestamp on runs
    "ALTER TABLE runs ADD COLUMN undo TEXT; ALTER TABLE runs ADD COLUMN undone_at TEXT;",
    // 5 — files that arrived during a pause, and files saved again
    "ALTER TABLE jobs ADD COLUMN held INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE jobs ADD COLUMN changed INTEGER NOT NULL DEFAULT 0;",
];

/// Applies the missing migrations, each in its own `BEGIN IMMEDIATE` transaction that re-reads `user_version`:
/// the UI and the agent opening an old database at the same moment never apply a migration twice.
pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    if user_version(conn)? >= MIGRATIONS.len() as i64 {
        return Ok(());
    }
    loop {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        let current = user_version(&tx)?.max(0);
        let Some(sql) = MIGRATIONS.get(current as usize) else {
            // Another connection finished the work; the empty transaction rolls back.
            return Ok(());
        };
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", current + 1)?;
        tx.commit()?;
    }
}

fn user_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}
