//! Durable job queue: every accepted file becomes a job before any processing (spec §6.6).

use crate::runs::insert_run_in;
use crate::{Store, StoreError};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use ts_rs::TS;
use winflow_core::engine::{is_action, RunReport, StepRecord};
use winflow_core::paths::path_key;
use winflow_core::{rule_from_json, Action, Flow, NodeKind, Rule, StepIntent, ELSE, OUT, TRIGGER};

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
    /// Set by « Exécuter maintenant »: only this rule may process the job.
    pub pinned_rule_id: Option<i64>,
    /// When the job was enqueued; the jobs of one pinned batch share it.
    pub created_at: DateTime<Utc>,
    /// Arrived during a pause: never claimed until someone decides.
    pub held: bool,
    /// The file was already there and was saved again: only the rules that take changes may process it.
    pub changed: bool,
}

/// How a file came to the queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Arrival {
    /// Only this rule may process it.
    pub pinned: Option<i64>,
    pub held: bool,
    pub changed: bool,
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

pub(crate) const JOB_COLUMNS: &str = "id, source_path, path_key, fingerprint, state, attempts, next_attempt_at, owner, rule_id, rule_snapshot, current_path, step_index, step_intent, steps, produced, last_error, first_started_at, pinned_rule_id, created_at, held, changed";

/// Jobs started by v0.3 recorded no node: the action of rank `i` ran step `i`.
fn attach_nodes(rule: &Rule, steps: &mut [StepRecord], intent: Option<&mut StepIntent>) {
    let id_of = |rank: usize| rule.flow.actions().nth(rank).map(|(n, _)| n.id.clone());
    for (i, step) in steps.iter_mut().enumerate() {
        if step.node_id.is_none() {
            step.node_id = id_of(i);
        }
    }
    if let Some(intent) = intent.filter(|i| i.node_id.is_none()) {
        intent.node_id = id_of(intent.index);
    }
}

fn job_from_row(r: &Row<'_>) -> rusqlite::Result<Job> {
    let state: String = r.get(4)?;
    let next_attempt_at: String = r.get(6)?;
    let snapshot: Option<String> = r.get(9)?;
    let intent: Option<String> = r.get(12)?;
    let steps: String = r.get(13)?;
    let produced: String = r.get(14)?;
    let first_started_at: Option<String> = r.get(16)?;
    let created_at: String = r.get(18)?;
    let rule_snapshot = snapshot
        .map(|s| rule_from_json(&s).map_err(|e| conversion_error(9, e)))
        .transpose()?;
    let mut step_intent: Option<StepIntent> = intent.map(|s| json(12, &s)).transpose()?;
    let mut steps: Vec<StepRecord> = json(13, &steps)?;
    if let Some(rule) = &rule_snapshot {
        attach_nodes(rule, &mut steps, step_intent.as_mut());
    }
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
        rule_snapshot,
        current_path: PathBuf::from(r.get::<_, String>(10)?),
        step_index: r.get::<_, i64>(11)? as usize,
        step_intent,
        steps,
        produced: json(14, &produced)?,
        last_error: r.get(15)?,
        first_started_at: first_started_at.map(|s| parse_ts(16, &s)).transpose()?,
        pinned_rule_id: r.get(17)?,
        created_at: parse_ts(18, &created_at)?,
        held: r.get(19)?,
        changed: r.get(20)?,
    })
}

/// Whether a finished job left its source (`key`) where it was (spec §6.6.3): none of its completed steps on the
/// source took it away — a rename, a move, or a « Convertir en PDF » that deletes it. A step that ends on its own
/// input (rename to the same name, conversion of a PDF) did not take it away.
fn left_in_place(key: &str, steps: &[StepRecord], rule: Option<&Rule>) -> bool {
    !steps.iter().any(|step| {
        if step.error.is_some() || path_key(&step.input) != key {
            return false;
        }
        if step.output.as_deref().map(path_key).as_deref() == Some(key) {
            return false;
        }
        match step.action.as_str() {
            "rename" | "move" | "changeExtension" => true,
            // Without its frozen action the conversion is assumed to have deleted the source.
            "convertToPdf" | "compress" => !matches!(
                rule.zip(step.node_id.as_deref())
                    .and_then(|(r, id)| r.flow.node(id))
                    .map(|n| &n.kind),
                Some(NodeKind::Action {
                    action: Action::ConvertToPdf { keep_source: true }
                        | Action::Compress { keep_source: true }
                })
            ),
            _ => false,
        }
    })
}

/// Whether `current` still leads a file through the steps `frozen` recorded: same actions, same links, up to
/// the started step if there is one. Conditions may have changed: the file already went through. The output the
/// walk stopped at must still exist, or the rest would be an empty run that looks like a success.
fn same_walk(
    current: &Flow,
    frozen: &Flow,
    steps: &[StepRecord],
    intent: Option<&StepIntent>,
) -> bool {
    let kind = |f: &'_ Flow, id: &str| f.node(id).map(|n| n.kind.clone());
    let leads = |from: &str, port: &str, to: &str| match current.next(from, port) {
        Some(n) if n.id == to => true,
        // A job started by v0.3 did not record the conditions it went through.
        Some(n) if matches!(n.kind, NodeKind::Branch { .. }) => current
            .edges
            .iter()
            .any(|e| e.from == n.id && e.to == to && !steps.iter().any(|s| !is_action(s))),
        _ => false,
    };
    let (mut from, mut port) = (TRIGGER, OUT);
    for step in steps {
        let Some(id) = step.node_id.as_deref() else {
            return false;
        };
        let same = !is_action(step) || kind(current, id) == kind(frozen, id);
        if !same || !leads(from, port, id) {
            return false;
        }
        (from, port) = (id, step.port.as_deref().unwrap_or(OUT));
    }
    let stands = match current.node(from).map(|n| &n.kind) {
        Some(NodeKind::Branch { cases }) => port == ELSE || cases.iter().any(|c| c.id == port),
        _ => port == OUT,
    };
    match intent.map(|i| i.node_id.as_deref()) {
        None => stands,
        Some(id) => id.is_some_and(|id| leads(from, port, id)),
    }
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
         WHERE id = ?1 AND state = 'queued' AND held = 0 AND next_attempt_at <= ?3",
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
        self.enqueue_arrival(path, fingerprint, Arrival::default(), now)
    }

    /// « Exécuter maintenant »: like `enqueue_job`, for a job that only `rule_id` may process.
    pub fn enqueue_pinned_job(
        &self,
        path: &Path,
        fingerprint: &str,
        rule_id: i64,
        now: DateTime<Utc>,
    ) -> Result<Enqueued, StoreError> {
        // Asked for by name: that is a decision for a file the pause held.
        let held: Option<i64> = self
            .conn
            .query_row(
                "UPDATE jobs SET held = 0, changed = 0, pinned_rule_id = ?2, fingerprint = ?3,
                        created_at = ?4, next_attempt_at = ?4, updated_at = ?4
                 WHERE path_key = ?1 AND state = 'queued' AND held = 1 RETURNING id",
                params![path_key(path), rule_id, fingerprint, ts(now)],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = held {
            return Ok(Enqueued::New(id));
        }
        let arrival = Arrival {
            pinned: Some(rule_id),
            ..Arrival::default()
        };
        self.enqueue_arrival(path, fingerprint, arrival, now)
    }

    pub fn enqueue_arrival(
        &self,
        path: &Path,
        fingerprint: &str,
        Arrival {
            pinned,
            held,
            changed,
        }: Arrival,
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
            // A scan (pinned) only found it there.
            if !changed && pinned.is_none() {
                // A new file: the rules that do not take changes count again.
                tx.execute(
                    "UPDATE jobs SET changed = 0
                     WHERE path_key = ?1 AND state = 'queued' AND rule_snapshot IS NULL",
                    [&key],
                )?;
                tx.commit()?;
            }
            return Ok(Enqueued::AlreadyActive);
        }
        // Only a job that left the file at this path processed it: a file the rule moved out and the user put
        // back (same volume move, Recycle Bin restore: every date kept) is new again.
        let processed = {
            // « Exécuter maintenant » (pinned): a job another rule ignored did not process the file.
            let mut stmt = tx.prepare(
                "SELECT steps, rule_snapshot FROM jobs WHERE path_key = ?1 AND fingerprint = ?2
                 AND state IN ('done','ignored','failed','dead')
                 AND NOT (?3 AND state = 'ignored')",
            )?;
            let finished: Vec<(String, Option<String>)> = stmt
                .query_map(params![key, fingerprint, pinned.is_some()], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<Result<_, _>>()?;
            let mut processed = false;
            for (steps, snapshot) in finished {
                let mut steps: Vec<StepRecord> = serde_json::from_str(&steps)?;
                // A version this build cannot read: no frozen action, as for a missing one.
                let rule: Option<Rule> = snapshot.and_then(|s| rule_from_json(&s).ok());
                if let Some(rule) = &rule {
                    attach_nodes(rule, &mut steps, None);
                }
                if left_in_place(&key, &steps, rule.as_ref()) {
                    processed = true;
                    break;
                }
            }
            processed
        };
        if processed {
            return Ok(Enqueued::AlreadyProcessed);
        }
        let source = path.to_string_lossy();
        let now = ts(now);
        tx.execute(
            "INSERT INTO jobs (source_path, path_key, fingerprint, state, next_attempt_at, current_path, created_at, updated_at, pinned_rule_id, held, changed)
             VALUES (?1, ?2, ?3, 'queued', ?4, ?1, ?4, ?4, ?5, ?6, ?7)",
            params![source, key, fingerprint, now, pinned, held, changed],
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
                "SELECT id FROM jobs WHERE state = 'queued' AND held = 0 AND next_attempt_at <= ?1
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

    /// Gives a claimed job back until `at` without counting the attempt: its file is still open in a program.
    pub fn postpone_job(&self, id: i64, owner: &str, at: DateTime<Utc>) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET state = 'queued', owner = NULL, attempts = attempts - 1, next_attempt_at = ?3
             WHERE id = ?1 AND state = 'running' AND owner = ?2 AND attempts > 0",
            params![id, owner, ts(at)],
        )?;
        lost_if_untouched(changed, id)
    }

    /// The content about to be processed: the file may have been written to since it was queued.
    pub fn refresh_fingerprint(
        &self,
        id: i64,
        owner: &str,
        fingerprint: &str,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET fingerprint = ?3 WHERE id = ?1 AND state = 'running' AND owner = ?2",
            params![id, owner, fingerprint],
        )?;
        lost_if_untouched(changed, id)
    }

    /// The files that arrived during a pause and wait for a decision.
    pub fn held_jobs(&self) -> Result<Vec<(i64, PathBuf)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, source_path FROM jobs WHERE state = 'queued' AND held = 1")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Ends the wait of held jobs: due now, or `ignored` (their fingerprint stays: they are not caught up later).
    pub fn decide_held(
        &self,
        ids: &[i64],
        process: bool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let state = if process {
            JobState::Queued
        } else {
            JobState::Ignored
        };
        let tx = immediate(&self.conn)?;
        for id in ids {
            tx.execute(
                "UPDATE jobs SET held = 0, state = ?2, next_attempt_at = ?3, updated_at = ?3
                 WHERE id = ?1 AND state = 'queued' AND held = 1",
                params![id, state.as_str(), ts(now)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets held jobs whose file is gone. Nothing was done with them: the same file, back, is new.
    pub fn forget_held(&self, ids: &[i64]) -> Result<(), StoreError> {
        for id in ids {
            self.conn.execute(
                "DELETE FROM jobs WHERE id = ?1 AND state = 'queued' AND held = 1",
                [id],
            )?;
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

    /// Jobs pinned to `rule_id` that are still `queued` or `running`.
    pub fn active_pinned_jobs(&self, rule_id: i64) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE pinned_rule_id = ?1 AND state IN ('queued','running')",
            [rule_id],
            |r| r.get(0),
        )?)
    }

    /// [`Store::active_pinned_jobs`] without those waiting for a decision.
    pub fn due_pinned_jobs(&self, rule_id: i64) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE pinned_rule_id = ?1 AND held = 0 AND state IN ('queued','running')",
            [rule_id],
            |r| r.get(0),
        )?)
    }

    /// Jobs of the pinned batch (`rule_id`, `created_at`) that ended `failed` or `dead`.
    pub fn failed_pinned_jobs(
        &self,
        rule_id: i64,
        created_at: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE pinned_rule_id = ?1 AND created_at = ?2 AND state IN ('failed','dead')",
            params![rule_id, ts(created_at)],
            |r| r.get(0),
        )?)
    }

    /// Whether the system action of `rule_id` follows from its pinned batch: a file reached it, or the rule took
    /// no file at all (nothing to tidy still means « then power off »).
    pub fn batch_wants_power(
        &self,
        rule_id: i64,
        created_at: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT steps FROM jobs WHERE pinned_rule_id = ?1 AND created_at = ?2 AND state = 'done'",
        )?;
        let taken = stmt
            .query_map(params![rule_id, ts(created_at)], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut wanted = taken.is_empty();
        for steps in taken {
            let steps: Vec<StepRecord> = serde_json::from_str(&steps)?;
            wanted |= steps.iter().any(|s| s.action == "power");
        }
        Ok(wanted)
    }

    /// A free-form value of the agent (the scheduler keeps `schedule:{rule id}` here).
    pub fn agent_value(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM agent_state WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_agent_value(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO agent_state (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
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

/// How a worker ends a job (spec §6.6.8): the report becomes the job's `run`.
#[derive(Debug, Clone, Copy)]
pub enum JobEnd<'a> {
    Done(&'a RunReport),
    /// No rule matched, or the file went away: no `run`.
    Ignored,
    Failed(&'a RunReport),
    Dead(&'a RunReport),
}

/// A job as the UI shows it in « En file d'attente ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobRow {
    #[ts(type = "number")]
    pub id: i64,
    pub source_path: String,
    pub current_path: String,
    pub rule_name: Option<String>,
    pub state: String,
    pub attempts: u32,
    pub max_attempts: u32,
    /// RFC 3339, UTC.
    pub next_attempt_at: String,
    pub last_error: Option<String>,
    /// Actions done; crossed branches do not count.
    pub step_index: u32,
    /// `None` when it depends on the path the file takes.
    pub step_count: Option<u32>,
    /// The rule version is frozen (the job started a chain).
    pub frozen: bool,
    /// Arrived during a pause: waits for a decision.
    pub held: bool,
}

impl From<&Job> for JobRow {
    fn from(j: &Job) -> Self {
        JobRow {
            id: j.id,
            source_path: j.source_path.to_string_lossy().into_owned(),
            current_path: j.current_path.to_string_lossy().into_owned(),
            rule_name: j.rule_snapshot.as_ref().map(|r| r.name.clone()),
            state: j.state.as_str().to_owned(),
            attempts: j.attempts,
            max_attempts: MAX_ATTEMPTS,
            next_attempt_at: ts(j.next_attempt_at),
            last_error: j.last_error.clone(),
            step_index: j.steps.iter().filter(|s| is_action(s)).count() as u32,
            step_count: j.rule_snapshot.as_ref().and_then(|r| step_count(&r.flow)),
            frozen: j.rule_snapshot.is_some(),
            held: j.held,
        }
    }
}

/// Number of actions of a flow with a single way through: at most one branch, and one link per step.
fn step_count(flow: &Flow) -> Option<u32> {
    let actions = flow.actions().count();
    let forks = flow
        .edges
        .iter()
        .enumerate()
        .any(|(i, e)| flow.edges[..i].iter().any(|o| o.from == e.from));
    (!forks && flow.nodes.len() - actions <= 1).then_some(actions as u32)
}

fn lost_if_untouched(changed: usize, id: i64) -> Result<(), StoreError> {
    if changed == 0 {
        Err(StoreError::LostJob(id))
    } else {
        Ok(())
    }
}

impl Store {
    /// Worker write: only the owner of a `running` job may touch it.
    pub fn freeze_rule(
        &self,
        id: i64,
        owner: &str,
        rule: &Rule,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET rule_snapshot = ?3, rule_id = ?4, updated_at = ?5
             WHERE id = ?1 AND owner = ?2 AND state = 'running'",
            params![id, owner, serde_json::to_string(rule)?, rule.id, ts(now)],
        )?;
        lost_if_untouched(changed, id)
    }

    /// Written before the step touches the disk (spec §6.6.5).
    pub fn record_intent(
        &self,
        id: i64,
        owner: &str,
        intent: &StepIntent,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET step_intent = ?3, updated_at = ?4
             WHERE id = ?1 AND owner = ?2 AND state = 'running'",
            params![id, owner, serde_json::to_string(intent)?, ts(now)],
        )?;
        lost_if_untouched(changed, id)
    }

    /// A finished step: one transaction moves the chain forward and clears the intent.
    pub fn record_step(
        &self,
        id: i64,
        owner: &str,
        record: &StepRecord,
        produced: &[PathBuf],
        next: &Path,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let tx = immediate(&self.conn)?;
        let (steps, prev_produced): (String, String) = tx
            .query_row(
                "SELECT steps, produced FROM jobs WHERE id = ?1 AND owner = ?2 AND state = 'running'",
                params![id, owner],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::LostJob(id))?;
        let mut steps: Vec<StepRecord> = serde_json::from_str(&steps)?;
        steps.push(record.clone());
        let mut all: Vec<PathBuf> = serde_json::from_str(&prev_produced)?;
        all.extend_from_slice(produced);
        let changed = tx.execute(
            "UPDATE jobs SET steps = ?3, produced = ?4, current_path = ?5,
                    step_index = step_index + 1, step_intent = NULL, updated_at = ?6
             WHERE id = ?1 AND owner = ?2 AND state = 'running'",
            params![
                id,
                owner,
                serde_json::to_string(&steps)?,
                serde_json::to_string(&all)?,
                next.to_string_lossy(),
                ts(now)
            ],
        )?;
        lost_if_untouched(changed, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Back to `queued` for a later attempt; the intent is kept for reconciliation.
    pub fn schedule_retry(
        &self,
        id: i64,
        owner: &str,
        error: &str,
        at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE jobs SET state = 'queued', next_attempt_at = ?3, last_error = ?4, owner = NULL, updated_at = ?5
             WHERE id = ?1 AND owner = ?2 AND state = 'running'",
            params![id, owner, ts(at), error, ts(now)],
        )?;
        lost_if_untouched(changed, id)
    }

    /// Final outcome: the state change and the history `run` commit together.
    /// Returns the run id (`None` for `Ignored`).
    pub fn finish_job(
        &self,
        id: i64,
        owner: &str,
        end: JobEnd<'_>,
        now: DateTime<Utc>,
    ) -> Result<Option<i64>, StoreError> {
        let (state, report) = match end {
            JobEnd::Done(r) => (JobState::Done, Some(r)),
            JobEnd::Ignored => (JobState::Ignored, None),
            JobEnd::Failed(r) => (JobState::Failed, Some(r)),
            JobEnd::Dead(r) => (JobState::Dead, Some(r)),
        };
        // A failed job keeps its intent: « Réessayer » reconciles it.
        let clear_intent = matches!(state, JobState::Done | JobState::Ignored);
        let tx = immediate(&self.conn)?;
        let changed = tx.execute(
            "UPDATE jobs SET state = ?3, owner = NULL, updated_at = ?4,
                    step_intent = CASE WHEN ?5 THEN NULL ELSE step_intent END,
                    last_error = COALESCE(?6, last_error)
             WHERE id = ?1 AND owner = ?2 AND state = 'running'",
            params![
                id,
                owner,
                state.as_str(),
                ts(now),
                clear_intent,
                report.and_then(|r| r.error.as_deref())
            ],
        )?;
        lost_if_untouched(changed, id)?;
        let run = match report {
            Some(report) => {
                let started: Option<String> = tx.query_row(
                    "SELECT first_started_at FROM jobs WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                let started = started.map(|s| parse_ts(0, &s)).transpose()?;
                Some(insert_run_in(&tx, report, Some(id), started)?)
            }
            None => None,
        };
        tx.commit()?;
        Ok(run)
    }

    /// Deletes terminal jobs last updated before `finished_before`; their runs stay (`job_id` becomes NULL).
    pub fn purge_jobs(&self, finished_before: DateTime<Utc>) -> Result<usize, StoreError> {
        Ok(self.conn.execute(
            "DELETE FROM jobs WHERE state IN ('done','ignored','failed','dead') AND updated_at < ?1",
            [ts(finished_before)],
        )?)
    }

    /// Keys of every file the engine itself produced or moved to, so catch-up does not re-enqueue them: the
    /// outputs of finished steps, and the target and work file of a started step (a crash after the link to
    /// the target but before `step_done` leaves a target with the input's dates).
    pub fn engine_outputs(&self) -> Result<HashSet<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT steps, current_path, produced, step_intent, path_key FROM jobs
             WHERE step_index > 0 OR step_intent IS NOT NULL",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut keys = HashSet::new();
        for (steps, current, produced, intent, source) in rows {
            // Before any action, or after a copy or a notification, the current path is still the user's file.
            let steps: Vec<StepRecord> = serde_json::from_str(&steps)?;
            let current = path_key(Path::new(&current));
            if current != source && steps.iter().any(is_action) {
                keys.insert(current);
            }
            let produced: Vec<PathBuf> = serde_json::from_str(&produced)?;
            keys.extend(produced.iter().map(|p| path_key(p)));
            if let Some(intent) = intent {
                let intent: StepIntent = serde_json::from_str(&intent)?;
                keys.insert(path_key(&intent.target));
                keys.extend(intent.partial.as_deref().map(path_key));
            }
        }
        Ok(keys)
    }

    /// « Réessayer » (spec §6.6.8), in one transaction.
    pub fn retry_job(&self, id: i64, now: DateTime<Utc>) -> Result<(), StoreError> {
        let tx = immediate(&self.conn)?;
        let job = match read_job(&tx, id)? {
            Some(j) if matches!(j.state, JobState::Failed | JobState::Dead) => j,
            _ => return Err(StoreError::NotRetryable(id)),
        };
        let active: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE path_key = ?1 AND state IN ('queued','running'))",
            [&job.path_key],
            |r| r.get(0),
        )?;
        if active {
            return Err(StoreError::AlreadyQueued);
        }
        let job_intent_action = job.step_intent.as_ref().map(|i| i.action.clone());
        // Crossed branches are no progress: they are forgotten, and crossed again.
        let restart = !job.steps.iter().any(is_action) && job.step_intent.is_none();
        let snapshot = if restart {
            // Nothing started: the rule is selected again with today's rules.
            None
        } else {
            let current = match job.rule_id {
                Some(rule_id) => match self.get_rule(rule_id) {
                    Ok(rule) => rule,
                    Err(StoreError::Sqlite(e)) => return Err(StoreError::Sqlite(e)),
                    // A rule this build cannot read is as good as gone: keep the frozen version.
                    Err(_) => None,
                },
                None => None,
            };
            match (current, job.rule_snapshot) {
                (Some(current), Some(frozen))
                    if same_walk(
                        &current.flow,
                        &frozen.flow,
                        &job.steps,
                        job.step_intent.as_ref(),
                    ) =>
                {
                    Some(current)
                }
                (_, frozen) => frozen,
            }
        };
        tx.execute(
            // `first_started_at` is cleared: the new run is dated by its own first claim.
            "UPDATE jobs SET state = 'queued', attempts = 0, next_attempt_at = ?2, last_error = NULL,
                    owner = NULL, rule_snapshot = ?3, first_started_at = NULL, updated_at = ?2,
                    step_intent = CASE WHEN ?4 THEN NULL ELSE step_intent END,
                    steps = CASE WHEN ?5 THEN '[]' ELSE steps END,
                    step_index = CASE WHEN ?5 THEN 0 ELSE step_index END
             WHERE id = ?1",
            params![
                id,
                ts(now),
                snapshot.map(|r| serde_json::to_string(&r)).transpose()?,
                // A manual retry is the go-ahead to run a script again; only a crash replay is forbidden.
                matches!(
                    job_intent_action,
                    Some(Action::RunScript { .. })
                ),
                restart
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// `queued` and `running` jobs, oldest first.
    pub fn list_active_jobs(&self) -> Result<Vec<JobRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {JOB_COLUMNS} FROM jobs WHERE state IN ('queued','running') ORDER BY created_at, id"
        ))?;
        let jobs = stmt
            .query_map([], job_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(jobs.iter().map(JobRow::from).collect())
    }
}
