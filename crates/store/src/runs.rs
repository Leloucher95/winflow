//! Run history, pruned to the newest `MAX_RUNS` rows.

use crate::jobs::ts;
use crate::{Store, StoreError};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ts_rs::TS;
use winflow_core::engine::{RunReport, RunStatus, StepRecord};
use winflow_core::paths::path_key;
use winflow_core::undo::{self, UndoData};

pub const MAX_RUNS: u32 = 1000;

/// SQL: the run has no job, or is its job's most recent run.
const LATEST_OF_ITS_JOB: &str =
    "(runs.job_id IS NULL OR runs.id = (SELECT MAX(r2.id) FROM runs r2 WHERE r2.job_id = runs.job_id))";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RunRow {
    #[ts(type = "number")]
    pub id: i64,
    #[ts(type = "number | null")]
    pub rule_id: Option<i64>,
    pub rule_name: String,
    pub source_path: String,
    pub final_path: Option<String>,
    /// `"success"` or `"failed"`.
    pub status: String,
    pub error: Option<String>,
    pub steps: Vec<StepRecord>,
    /// RFC 3339, UTC.
    pub started_at: String,
    pub finished_at: String,
    /// The job that produced this run; `None` for runs older than the job queue or purged jobs.
    #[ts(type = "number | null")]
    pub job_id: Option<i64>,
    /// The job still exists, is `failed` or `dead`, this is its most recent run (spec §6.6.8), not undone.
    pub can_retry: bool,
    /// Has undo data, not undone yet, something to reverse, and no later run of its job.
    pub can_undo: bool,
    /// RFC 3339, UTC; set once the run has been undone.
    pub undone_at: Option<String>,
}

/// The newest run of a rule, for the rules list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LastRun {
    #[ts(type = "number")]
    pub rule_id: i64,
    /// `"success"` or `"failed"`.
    pub status: String,
    /// RFC 3339, UTC.
    pub started_at: String,
}

/// Inserts a run and prunes the history, inside the caller's transaction.
/// `started_at` replaces the report's when given (a job's first claim).
pub(crate) fn insert_run_in(
    tx: &rusqlite::Connection,
    report: &RunReport,
    job_id: Option<i64>,
    started_at: Option<DateTime<Utc>>,
) -> Result<i64, StoreError> {
    let status = match report.status {
        RunStatus::Success => "success",
        RunStatus::Failed => "failed",
        RunStatus::Skipped => return Err(StoreError::SkippedRun),
    };
    let started = started_at.unwrap_or_else(|| report.started_at.with_timezone(&Utc));
    tx.execute(
        "INSERT INTO runs (rule_id, rule_name, source_path, final_path, status, error, steps, started_at, finished_at, job_id, undo)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            report.rule_id,
            report.rule_name,
            report.source.to_string_lossy(),
            report.final_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            status,
            report.error,
            serde_json::to_string(&report.steps)?,
            ts(started),
            ts(report.finished_at.with_timezone(&Utc)),
            job_id,
            report.undo.as_ref().map(serde_json::to_string).transpose()?,
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "DELETE FROM runs WHERE id NOT IN (SELECT id FROM runs ORDER BY started_at DESC, id DESC LIMIT ?1)",
        [MAX_RUNS],
    )?;
    Ok(id)
}

impl Store {
    pub fn insert_run(&self, report: &RunReport) -> Result<i64, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let id = insert_run_in(&tx, report, None, None)?;
        tx.commit()?;
        Ok(id)
    }

    /// The newest run of each rule that still exists.
    pub fn last_runs(&self) -> Result<Vec<LastRun>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT rule_id, status, started_at FROM runs WHERE id IN
             (SELECT MAX(id) FROM runs WHERE rule_id IS NOT NULL GROUP BY rule_id)",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(LastRun {
                rule_id: r.get(0)?,
                status: r.get(1)?,
                started_at: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Newest first.
    pub fn list_runs(&self, limit: u32) -> Result<Vec<RunRow>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, rule_id, rule_name, source_path, final_path, status, error, steps, started_at, finished_at, job_id,
                    undo, undone_at,
                    EXISTS (SELECT 1 FROM jobs j
                            WHERE j.id = runs.job_id AND j.state IN ('failed','dead')
                              AND runs.undone_at IS NULL AND {LATEST_OF_ITS_JOB}),
                    {LATEST_OF_ITS_JOB}
             FROM runs ORDER BY started_at DESC, id DESC LIMIT ?1",
        ))?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok((
                    RunRow {
                        id: r.get(0)?,
                        rule_id: r.get(1)?,
                        rule_name: r.get(2)?,
                        source_path: r.get(3)?,
                        final_path: r.get(4)?,
                        status: r.get(5)?,
                        error: r.get(6)?,
                        steps: vec![],
                        started_at: r.get(8)?,
                        finished_at: r.get(9)?,
                        job_id: r.get(10)?,
                        can_retry: r.get(13)?,
                        can_undo: false,
                        undone_at: r.get(12)?,
                    },
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, bool>(14)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(mut row, steps, undo, latest)| {
                row.steps = serde_json::from_str(&steps)?;
                if let (Some(undo), None, true) = (undo, &row.undone_at, latest) {
                    // A malformed record only disables the button of its row.
                    row.can_undo = serde_json::from_str::<UndoData>(&undo)
                        .is_ok_and(|data| !undo::plan(&row.steps, &data).is_empty());
                }
                Ok(row)
            })
            .collect()
    }

    /// Steps, undo data and `undone_at` of a run; `None` when it does not exist, predates undo, or a later run
    /// of its job exists (only the latest run of a job can be undone).
    #[allow(clippy::type_complexity)]
    pub fn run_undo(
        &self,
        run_id: i64,
    ) -> Result<Option<(Vec<StepRecord>, UndoData, Option<String>)>, StoreError> {
        let row: Option<(String, Option<String>, Option<String>)> = self
            .conn
            .query_row(
                &format!(
                    "SELECT steps, undo, undone_at FROM runs WHERE id = ?1 AND {LATEST_OF_ITS_JOB}"
                ),
                [run_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((steps, Some(undo), undone_at)) = row else {
            return Ok(None);
        };
        Ok(Some((
            serde_json::from_str(&steps)?,
            serde_json::from_str(&undo)?,
            undone_at,
        )))
    }

    /// What each run of `rule_id` from the file `source` left on the disk, newest first; undone runs left nothing.
    pub fn results_of(
        &self,
        rule_id: i64,
        source: &std::path::Path,
    ) -> Result<Vec<UndoData>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT source_path, undo FROM runs
             WHERE rule_id = ?1 AND undo IS NOT NULL AND undone_at IS NULL ORDER BY id DESC",
        )?;
        let rows = stmt
            .query_map([rule_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let key = path_key(source);
        Ok(rows
            .into_iter()
            .filter(|(path, _)| path_key(std::path::Path::new(path)) == key)
            .filter_map(|(_, undo)| serde_json::from_str(&undo).ok())
            .collect())
    }

    pub fn mark_run_undone(&self, run_id: i64, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE runs SET undone_at = ?1 WHERE id = ?2 AND undone_at IS NULL",
            params![ts(now), run_id],
        )?;
        Ok(())
    }

    /// A queued or running job targets one of `paths` (by its source key or its current path).
    pub fn has_active_job_on(&self, paths: &[PathBuf]) -> Result<bool, StoreError> {
        let keys: Vec<String> = paths.iter().map(|p| path_key(p)).collect();
        let mut stmt = self.conn.prepare(
            "SELECT path_key, current_path FROM jobs WHERE state IN ('queued','running')",
        )?;
        let jobs = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(jobs.iter().any(|(k, cur)| {
            keys.contains(k) || keys.contains(&path_key(std::path::Path::new(cur)))
        }))
    }
}
