//! Run history, pruned to the newest `MAX_RUNS` rows.

use crate::{Store, StoreError};
use chrono::{DateTime, Local, SecondsFormat, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use winflow_core::engine::{RunReport, RunStatus, StepRecord};

pub const MAX_RUNS: u32 = 1000;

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
}

/// UTC with a fixed width, so that text order is chronological order.
fn timestamp(t: &DateTime<Local>) -> String {
    t.with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Store {
    pub fn insert_run(&self, report: &RunReport) -> Result<i64, StoreError> {
        let status = match report.status {
            RunStatus::Success => "success",
            RunStatus::Failed => "failed",
            RunStatus::Skipped => return Err(StoreError::SkippedRun),
        };
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO runs (rule_id, rule_name, source_path, final_path, status, error, steps, started_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                report.rule_id,
                report.rule_name,
                report.source.to_string_lossy(),
                report.final_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                status,
                report.error,
                serde_json::to_string(&report.steps)?,
                timestamp(&report.started_at),
                timestamp(&report.finished_at),
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "DELETE FROM runs WHERE id NOT IN (SELECT id FROM runs ORDER BY started_at DESC, id DESC LIMIT ?1)",
            [MAX_RUNS],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Newest first.
    pub fn list_runs(&self, limit: u32) -> Result<Vec<RunRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, rule_id, rule_name, source_path, final_path, status, error, steps, started_at, finished_at, job_id
             FROM runs ORDER BY started_at DESC, id DESC LIMIT ?1",
        )?;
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
                    },
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(mut row, steps)| {
                row.steps = serde_json::from_str(&steps)?;
                Ok(row)
            })
            .collect()
    }
}
