//! Durable job queue: every accepted file becomes a job before any processing (spec §6.6).

use crate::{Store, StoreError};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use winflow_core::engine::StepRecord;
use winflow_core::paths::path_key;
use winflow_core::{Rule, StepIntent};

/// Attempts (claims) allowed before a job is `dead` (spec §6.6.4).
pub const MAX_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Ignored,
    Failed,
    Dead,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Done => "done",
            JobState::Ignored => "ignored",
            JobState::Failed => "failed",
            JobState::Dead => "dead",
        }
    }
}

impl FromStr for JobState {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "queued" => JobState::Queued,
            "running" => JobState::Running,
            "done" => JobState::Done,
            "ignored" => JobState::Ignored,
            "failed" => JobState::Failed,
            "dead" => JobState::Dead,
            other => return Err(format!("état de travail inconnu : {other}")),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: i64,
    pub source_path: PathBuf,
    pub path_key: String,
    pub fingerprint: String,
    pub state: JobState,
    pub attempts: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub owner: Option<String>,
    pub rule_id: Option<i64>,
    pub rule_snapshot: Option<Rule>,
    pub current_path: PathBuf,
    pub step_index: usize,
    pub step_intent: Option<StepIntent>,
    pub steps: Vec<StepRecord>,
    pub produced: Vec<PathBuf>,
    pub last_error: Option<String>,
    pub first_started_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    New(i64),
    /// A `queued` or `running` job already exists for this file.
    AlreadyActive,
    /// A finished job exists for this file with the same fingerprint.
    AlreadyProcessed,
}

/// UTC with a fixed width, so that text order is chronological order (same as `runs`).
pub(crate) fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn conversion_error(
    index: usize,
    e: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(e))
}

fn parse_ts(index: usize, s: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| conversion_error(index, e))
}

fn json<T: serde::de::DeserializeOwned>(index: usize, s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| conversion_error(index, e))
}

pub(crate) const JOB_COLUMNS: &str = "id, source_path, path_key, fingerprint, state, attempts, next_attempt_at, owner, rule_id, rule_snapshot, current_path, step_index, step_intent, steps, produced, last_error, first_started_at";

fn job_from_row(r: &Row<'_>) -> rusqlite::Result<Job> {
    let state: String = r.get(4)?;
    let next_attempt_at: String = r.get(6)?;
    let snapshot: Option<String> = r.get(9)?;
    let intent: Option<String> = r.get(12)?;
    let steps: String = r.get(13)?;
    let produced: String = r.get(14)?;
    let first_started_at: Option<String> = r.get(16)?;
    Ok(Job {
        id: r.get(0)?,
        source_path: PathBuf::from(r.get::<_, String>(1)?),
        path_key: r.get(2)?,
        fingerprint: r.get(3)?,
        state: state.parse().map_err(|e: String| {
            conversion_error(4, std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?,
        attempts: r.get(5)?,
        next_attempt_at: parse_ts(6, &next_attempt_at)?,
        owner: r.get(7)?,
        rule_id: r.get(8)?,
        rule_snapshot: snapshot.map(|s| json(9, &s)).transpose()?,
        current_path: PathBuf::from(r.get::<_, String>(10)?),
        step_index: r.get::<_, i64>(11)? as usize,
        step_intent: intent.map(|s| json(12, &s)).transpose()?,
        steps: json(13, &steps)?,
        produced: json(14, &produced)?,
        last_error: r.get(15)?,
        first_started_at: first_started_at.map(|s| parse_ts(16, &s)).transpose()?,
    })
}

fn immediate(conn: &rusqlite::Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

fn claim_in(
    tx: &Transaction<'_>,
    id: i64,
    owner: &str,
    now: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let now = ts(now);
    let changed = tx.execute(
        "UPDATE jobs SET state = 'running', owner = ?2, attempts = attempts + 1,
                first_started_at = COALESCE(first_started_at, ?3), updated_at = ?3
         WHERE id = ?1 AND state = 'queued' AND next_attempt_at <= ?3",
        params![id, owner, now],
    )?;
    Ok(changed == 1)
}

fn read_job(conn: &rusqlite::Connection, id: i64) -> Result<Option<Job>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id = ?1"),
            [id],
            job_from_row,
        )
        .optional()?)
}

impl Store {
    /// Records a file as a job, or absorbs the event (spec §6.6.3).
    pub fn enqueue_job(
        &self,
        path: &Path,
        fingerprint: &str,
        now: DateTime<Utc>,
    ) -> Result<Enqueued, StoreError> {
        let key = path_key(path);
        let tx = immediate(&self.conn)?;
        let active: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE path_key = ?1 AND state IN ('queued','running'))",
            [&key],
            |r| r.get(0),
        )?;
        if active {
            return Ok(Enqueued::AlreadyActive);
        }
        let processed: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE path_key = ?1 AND fingerprint = ?2
                            AND state IN ('done','ignored','failed','dead'))",
            params![key, fingerprint],
            |r| r.get(0),
        )?;
        if processed {
            return Ok(Enqueued::AlreadyProcessed);
        }
        let source = path.to_string_lossy();
        let now = ts(now);
        tx.execute(
            "INSERT INTO jobs (source_path, path_key, fingerprint, state, next_attempt_at, current_path, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'queued', ?4, ?1, ?4, ?4)",
            params![source, key, fingerprint, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Enqueued::New(id))
    }

    /// Claims up to `limit` due `queued` jobs, by `next_attempt_at` then `id` (spec §6.6.4).
    pub fn claim_due_jobs(
        &self,
        owner: &str,
        now: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<Job>, StoreError> {
        let tx = immediate(&self.conn)?;
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM jobs WHERE state = 'queued' AND next_attempt_at <= ?1
                 ORDER BY next_attempt_at, id LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![ts(now), limit as i64], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut jobs = Vec::with_capacity(ids.len());
        for id in ids {
            if claim_in(&tx, id, owner, now)? {
                jobs.extend(read_job(&tx, id)?);
            }
        }
        tx.commit()?;
        Ok(jobs)
    }

    /// Claims this job only if it is `queued` and due.
    pub fn claim_job(
        &self,
        id: i64,
        owner: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Job>, StoreError> {
        let tx = immediate(&self.conn)?;
        let job = if claim_in(&tx, id, owner, now)? {
            read_job(&tx, id)?
        } else {
            None
        };
        tx.commit()?;
        Ok(job)
    }

    /// Startup: a job left `running` belongs to a dead instance. `attempts` is kept (spec §6.6.4).
    pub fn requeue_orphans(&self, now: DateTime<Utc>) -> Result<usize, StoreError> {
        let now = ts(now);
        Ok(self.conn.execute(
            "UPDATE jobs SET state = 'queued', owner = NULL, next_attempt_at = ?1, updated_at = ?1
             WHERE state = 'running'",
            [now],
        )?)
    }

    /// Gives a claimed job back without counting the attempt (e.g. shutdown before it started).
    pub fn release_job(&self, id: i64, owner: &str) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET state = 'queued', owner = NULL, attempts = attempts - 1
             WHERE id = ?1 AND state = 'running' AND owner = ?2 AND attempts > 0",
            params![id, owner],
        )?;
        if changed == 0 {
            return Err(StoreError::LostJob(id));
        }
        Ok(())
    }

    pub fn get_job(&self, id: i64) -> Result<Option<Job>, StoreError> {
        read_job(&self.conn, id)
    }

    pub fn last_alive(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM agent_state WHERE key = 'last_alive_at'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(value.map(|s| parse_ts(0, &s)).transpose()?)
    }

    pub fn set_last_alive(&self, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO agent_state (key, value) VALUES ('last_alive_at', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [ts(at)],
        )?;
        Ok(())
    }
}
