//! Versioned schema migrations, tracked by `PRAGMA user_version`.

use rusqlite::Connection;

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
];

pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (index, sql) in (0i64..)
        .zip(MIGRATIONS.iter())
        .skip(current.max(0) as usize)
    {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", index + 1)?;
        tx.commit()?;
    }
    Ok(())
}
