//! Event pipeline (spec §6.1): filter → loop guard → stability → first matching rule → run → history.

use crate::filter::{is_ignored, RecentWrites, RECENT_WRITES_TTL};
use crate::stability::{wait_until_stable, StabilityError, StabilityOpts};
use chrono::Local;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Semaphore;
use winflow_core::actions::ActionContext;
use winflow_core::conditions::{matches, FileFacts};
use winflow_core::convert::PdfConverter;
use winflow_core::engine::{run_rule_with, trigger_covers, RunReport, RunStatus};
use winflow_core::notifier::Notifier;
use winflow_core::Rule;
use winflow_store::Store;

pub const MAX_CONCURRENT_RUNS: usize = 4;
pub const FAILURE_TITLE: &str = "Winflow — échec";
const STILL_WRITING: &str = "Le fichier est resté en cours d'écriture";

pub struct Dispatcher {
    store: Arc<Mutex<Store>>,
    converter: Option<Arc<dyn PdfConverter>>,
    notifier: Arc<dyn Notifier>,
    stability: StabilityOpts,
    rules: Mutex<Vec<Rule>>,
    recent: Mutex<RecentWrites>,
    /// Paths being processed right now: a second event for the same file is dropped.
    in_flight: Mutex<HashSet<PathBuf>>,
    runs: Semaphore,
}

/// A poisoned lock only means another task panicked; the data is still usable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Dispatcher {
    pub fn new(
        store: Arc<Mutex<Store>>,
        converter: Option<Arc<dyn PdfConverter>>,
        notifier: Arc<dyn Notifier>,
        stability: StabilityOpts,
    ) -> Arc<Dispatcher> {
        Arc::new(Dispatcher {
            store,
            converter,
            notifier,
            stability,
            rules: Mutex::new(vec![]),
            recent: Mutex::new(RecentWrites::new(RECENT_WRITES_TTL)),
            in_flight: Mutex::new(HashSet::new()),
            runs: Semaphore::new(MAX_CONCURRENT_RUNS),
        })
    }

    /// Keeps the enabled rules only, ordered by increasing id ("the first rule wins").
    pub fn set_rules(&self, rules: Vec<Rule>) {
        let mut rules: Vec<Rule> = rules.into_iter().filter(|r| r.enabled).collect();
        rules.sort_by_key(|r| r.id.unwrap_or(i64::MAX));
        *lock(&self.rules) = rules;
    }

    pub fn rules(&self) -> Vec<Rule> {
        lock(&self.rules).clone()
    }

    /// Runs the pipeline for one path. `None` when nothing ran and nothing was recorded.
    pub async fn handle_path(self: &Arc<Self>, path: PathBuf) -> Option<RunReport> {
        let file = path.display();
        if is_ignored(&path) {
            tracing::debug!(%file, "ignoré : fichier temporaire ou système");
            return None;
        }
        if lock(&self.recent).contains(&path) {
            tracing::debug!(%file, "ignoré : produit par Winflow");
            return None;
        }
        let covering: Vec<Rule> = self
            .rules()
            .into_iter()
            .filter(|r| trigger_covers(&r.trigger, &path))
            .collect();
        let Some(first_covering) = covering.first().cloned() else {
            tracing::info!(%file, "ignoré : aucune règle active ne surveille ce dossier");
            return None;
        };

        if !lock(&self.in_flight).insert(path.clone()) {
            tracing::debug!(%file, "ignoré : déjà en cours de traitement");
            return None;
        }
        tracing::info!(%file, "nouveau fichier : attente de la fin d'écriture");
        let report = self.process(&path, &covering, first_covering).await;
        lock(&self.in_flight).remove(&path);
        report
    }

    async fn process(
        self: &Arc<Self>,
        path: &Path,
        covering: &[Rule],
        first: Rule,
    ) -> Option<RunReport> {
        match wait_until_stable(path, &self.stability).await {
            Err(StabilityError::Gone) => {
                tracing::info!(file = %path.display(), "ignoré : le fichier a disparu pendant l'attente");
                return None;
            }
            Err(StabilityError::Timeout) => {
                let now = Local::now();
                let report = RunReport {
                    rule_id: first.id,
                    rule_name: first.name.clone(),
                    source: path.to_path_buf(),
                    final_path: None,
                    status: RunStatus::Failed,
                    error: Some(STILL_WRITING.into()),
                    steps: vec![],
                    produced: vec![],
                    started_at: now,
                    finished_at: now,
                };
                self.finish(&report);
                return Some(report);
            }
            Ok(()) => {}
        }
        // The engine may have produced this path while we were waiting (e.g. a rename followed by a slow step).
        if lock(&self.recent).contains(path) {
            tracing::debug!(file = %path.display(), "ignoré : produit par Winflow");
            return None;
        }

        let facts = match FileFacts::from_path(path) {
            Ok(facts) => facts,
            Err(e) => {
                tracing::warn!(file = %path.display(), "ignoré : lecture impossible ({e})");
                return None;
            }
        };
        let Some(rule) = covering
            .iter()
            .find(|r| matches(r.match_mode, &r.conditions, &facts))
            .cloned()
        else {
            tracing::info!(file = %path.display(), "ignoré : aucune règle dont les conditions correspondent");
            return None;
        };

        let _permit = self.runs.acquire().await.ok()?;
        let this = Arc::clone(self);
        let file = path.to_path_buf();
        let report = tokio::task::spawn_blocking(move || {
            let ctx = ActionContext {
                now: Local::now(),
                converter: this.converter.as_deref(),
                notifier: this.notifier.as_ref(),
            };
            // Each target is known to the loop guard before it exists on disk, so the watcher event that
            // follows is ignored even while the rest of the chain is still running.
            let record = |target: &Path| lock(&this.recent).record(target);
            run_rule_with(&rule, &file, &ctx, &record)
        })
        .await
        .ok()?;

        if report.status == RunStatus::Skipped {
            return None;
        }
        tracing::info!(
            file = %path.display(),
            rule = %report.rule_name,
            status = ?report.status,
            error = report.error.as_deref().unwrap_or(""),
            "exécution terminée"
        );
        {
            let mut recent = lock(&self.recent);
            for produced in report.produced.iter().chain(report.final_path.iter()) {
                recent.record(produced);
            }
        }
        self.finish(&report);
        Some(report)
    }

    /// Records the run and announces failures.
    fn finish(&self, report: &RunReport) {
        if let Err(e) = lock(&self.store).insert_run(report) {
            tracing::error!("historique : {e}");
        }
        if report.status == RunStatus::Failed {
            let error = report.error.as_deref().unwrap_or("erreur inconnue");
            self.notifier
                .notify(FAILURE_TITLE, &format!("{} : {error}", report.rule_name));
        }
    }
}
