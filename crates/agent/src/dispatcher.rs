//! Event pipeline on the durable queue (spec §6.1, §6.6.4 to §6.6.6): filter → loop guard → enqueue; a claimed
//! job then goes through stability → loop guard → run slot → first matching rule (frozen in the job) → journaled
//! chain → outcome (done, retry, failed or dead).

use crate::filter::{is_ignored, RecentWrites, RECENT_WRITES_TTL};
use crate::queue::{instance_id, retry_delay, QueueOpts};
use crate::stability::{wait_until_stable, StabilityError, StabilityOpts};
use chrono::{DateTime, Local, Utc};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use winflow_core::actions::{ActionContext, ActionError};
use winflow_core::conditions::{matches, FileFacts};
use winflow_core::convert::PdfConverter;
use winflow_core::engine::{
    run_chain_durable, trigger_covers, ChainOutcome, ChainState, RunReport, RunStatus, StepRecord,
};
use winflow_core::notifier::Notifier;
use winflow_core::paths::fingerprint;
use winflow_core::{Journal, Rule, StepIntent};
use winflow_store::{Enqueued, Job, JobEnd, Store, StoreError};

pub const FAILURE_TITLE: &str = "Winflow — échec";
const STILL_WRITING: &str = "Le fichier est resté en cours d'écriture";
const ENGINE_PANIC: &str = "Erreur interne du moteur";
const AGENT_STOPPED: &str = "L'agent s'est arrêté pendant le traitement de ce fichier";

/// How a claimed job ended (spec §6.6.2).
#[derive(Debug, Clone, PartialEq)]
pub enum JobResult {
    Done(RunReport),
    /// No rule matched, or the file went away: no run.
    Ignored,
    /// Transient failure: the job is `queued` again, due at `at`.
    Retry {
        at: DateTime<Utc>,
        error: String,
    },
    Failed(RunReport),
    /// Transient failures until the last attempt.
    Dead(RunReport),
    /// Given back to the queue without counting the attempt.
    Released,
    /// The job no longer belongs to this instance: nothing more was written.
    Lost,
}

pub struct Dispatcher {
    store: Arc<Mutex<Store>>,
    converter: Option<Arc<dyn PdfConverter>>,
    notifier: Arc<dyn Notifier>,
    stability: StabilityOpts,
    queue: QueueOpts,
    /// This instance's `owner` on the jobs it claims.
    owner: String,
    rules: Mutex<Vec<Rule>>,
    recent: Mutex<RecentWrites>,
    runs: Semaphore,
    wake: Notify,
}

/// A poisoned lock only means another task panicked; the data is still usable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The job was taken over by another instance (`StoreError::LostJob`): stop writing to it.
struct Lost;

/// `Err(Lost)` for `LostJob`; any other store error is logged and the result kept.
fn lost_or_log<T>(result: Result<T, StoreError>, what: &str) -> Result<Option<T>, Lost> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(StoreError::LostJob(_)) => Err(Lost),
        Err(e) => {
            tracing::error!("{what} : {e}");
            Ok(None)
        }
    }
}

/// An error that stops a job, before its outcome is classified (spec §6.6.6).
struct Failure {
    error: String,
    transient: bool,
}

impl Failure {
    fn transient(error: impl Into<String>) -> Failure {
        Failure {
            error: error.into(),
            transient: true,
        }
    }
}

/// The rule selected for a fresh job, or the job's outcome when none runs.
enum Selection<'a> {
    Run(Rule, SemaphorePermit<'a>),
    Over(JobResult),
}

impl Dispatcher {
    pub fn new(
        store: Arc<Mutex<Store>>,
        converter: Option<Arc<dyn PdfConverter>>,
        notifier: Arc<dyn Notifier>,
        stability: StabilityOpts,
        queue: QueueOpts,
    ) -> Arc<Dispatcher> {
        Arc::new(Dispatcher {
            store,
            converter,
            notifier,
            stability,
            runs: Semaphore::new(queue.max_runs),
            queue,
            owner: instance_id(),
            rules: Mutex::new(vec![]),
            recent: Mutex::new(RecentWrites::new(RECENT_WRITES_TTL)),
            wake: Notify::new(),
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

    /// The `owner` this instance writes on the jobs it claims.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Tells the queue reader that a job may be due now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Spec §6.1-2 to 4: filter, loop guard, covering rule, then the file becomes a job. Returns the new job's
    /// id; `None` when the path was dropped or the event absorbed (an active job, or the same fingerprint done).
    pub fn enqueue_path(&self, path: &Path) -> Option<i64> {
        let file = path.display();
        if is_ignored(path) {
            tracing::debug!(%file, "ignoré : fichier temporaire ou système");
            return None;
        }
        if lock(&self.recent).contains(path) {
            tracing::debug!(%file, "ignoré : produit par Winflow");
            return None;
        }
        if !self
            .rules()
            .iter()
            .any(|r| trigger_covers(&r.trigger, path))
        {
            tracing::info!(%file, "ignoré : aucune règle active ne surveille ce dossier");
            return None;
        }
        let meta = match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => meta,
            Ok(_) => {
                tracing::debug!(%file, "ignoré : pas un fichier");
                return None;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(%file, "ignoré : le fichier a disparu");
                return None;
            }
            Err(e) => {
                tracing::warn!(%file, "ignoré : lecture impossible ({e})");
                return None;
            }
        };
        let enqueued = lock(&self.store).enqueue_job(path, &fingerprint(&meta), Utc::now());
        match enqueued {
            Ok(Enqueued::New(id)) => {
                tracing::info!(%file, job = id, "nouveau fichier : mis en file");
                self.wake();
                Some(id)
            }
            Ok(Enqueued::AlreadyActive) => {
                tracing::debug!(%file, "ignoré : déjà en file d'attente");
                None
            }
            Ok(Enqueued::AlreadyProcessed) => {
                tracing::debug!(%file, "ignoré : déjà traité");
                None
            }
            Err(e) => {
                tracing::error!(%file, "file d'attente : {e}");
                None
            }
        }
    }

    /// Enqueues `path`, claims that job and runs it at once. `Some` for a final outcome with a run (done,
    /// failed, dead); `None` otherwise (dropped, absorbed, ignored, retry scheduled).
    pub async fn handle_path(self: &Arc<Self>, path: PathBuf) -> Option<RunReport> {
        let id = self.enqueue_path(&path)?;
        let claimed = lock(&self.store).claim_job(id, &self.owner, Utc::now());
        let job = match claimed {
            Ok(job) => job?,
            Err(e) => {
                tracing::error!(job = id, "file d'attente : {e}");
                return None;
            }
        };
        match self.run_job(job).await {
            JobResult::Done(report) | JobResult::Failed(report) | JobResult::Dead(report) => {
                Some(report)
            }
            JobResult::Ignored
            | JobResult::Retry { .. }
            | JobResult::Released
            | JobResult::Lost => None,
        }
    }

    /// Claims and runs every due job, again and again, until none is due. For tests.
    pub async fn drain(self: &Arc<Self>) -> Vec<JobResult> {
        let mut results = vec![];
        loop {
            let claimed = lock(&self.store).claim_due_jobs(
                &self.owner,
                Utc::now(),
                self.queue.max_in_flight.max(1),
            );
            let jobs = match claimed {
                Ok(jobs) if !jobs.is_empty() => jobs,
                Ok(_) => break,
                Err(e) => {
                    tracing::error!("file d'attente : {e}");
                    break;
                }
            };
            let tasks: Vec<_> = jobs
                .into_iter()
                .map(|job| {
                    let this = Arc::clone(self);
                    tokio::spawn(async move { this.run_job(job).await })
                })
                .collect();
            for task in tasks {
                match task.await {
                    Ok(result) => results.push(result),
                    Err(e) => tracing::error!("travail interrompu : {e}"),
                }
            }
        }
        results
    }

    /// Runs a job this instance claimed (spec §6.6.4), up to its outcome (spec §6.6.6).
    pub async fn run_job(self: &Arc<Self>, job: Job) -> JobResult {
        match self.run_claimed(&job).await {
            Ok(result) => result,
            Err(Lost) => {
                tracing::warn!(
                    job = job.id,
                    file = %job.current_path.display(),
                    "travail repris par une autre instance : abandonné"
                );
                JobResult::Lost
            }
        }
    }

    async fn run_claimed(self: &Arc<Self>, job: &Job) -> Result<JobResult, Lost> {
        if job.attempts > self.queue.max_attempts {
            return self.abandon(job);
        }
        let (rule, _permit) = match &job.rule_snapshot {
            // A resumed chain: no stability wait, the frozen rule goes on where it stopped.
            Some(rule) => match self.runs.acquire().await {
                Ok(permit) => (rule.clone(), permit),
                Err(_) => return self.release(job),
            },
            None => match self.select(job).await? {
                Selection::Run(rule, permit) => (rule, permit),
                Selection::Over(result) => return Ok(result),
            },
        };
        self.run_chain(job, rule).await
    }

    /// Every allowed attempt was claimed and none reached an outcome: the agent died each time (spec §6.6.4).
    /// The job goes `dead` without running again, so a file that kills the agent cannot loop forever.
    fn abandon(&self, job: &Job) -> Result<JobResult, Lost> {
        let rule = job.rule_snapshot.clone().or_else(|| {
            self.rules()
                .into_iter()
                .find(|r| trigger_covers(&r.trigger, &job.current_path))
        });
        let Some(rule) = rule else {
            tracing::info!(
                file = %job.current_path.display(),
                "ignoré : aucune règle active ne surveille ce dossier"
            );
            return self.ignore(job);
        };
        let error = job
            .last_error
            .clone()
            .unwrap_or_else(|| AGENT_STOPPED.to_string());
        self.conclude(job, &rule, Some(Failure::transient(error)), None)
    }

    /// A fresh job: stability (spec §6.1-6), loop guard, run slot, then the first matching rule with the rules
    /// of the moment (spec §6.1-7), frozen in the job.
    async fn select(self: &Arc<Self>, job: &Job) -> Result<Selection<'_>, Lost> {
        let path = job.current_path.as_path();
        let file = path.display();
        tracing::info!(%file, "nouveau fichier : attente de la fin d'écriture");
        match wait_until_stable(path, &self.stability).await {
            Err(StabilityError::Gone) => {
                tracing::info!(%file, "ignoré : le fichier a disparu pendant l'attente");
                return self.ignore(job).map(Selection::Over);
            }
            Err(StabilityError::Timeout) => {
                // No rule is selected yet: the outcome goes to the first rule covering the file.
                let covering = self
                    .rules()
                    .into_iter()
                    .find(|r| trigger_covers(&r.trigger, path));
                let Some(rule) = covering else {
                    tracing::info!(%file, "ignoré : aucune règle active ne surveille ce dossier");
                    return self.ignore(job).map(Selection::Over);
                };
                return self
                    .conclude(job, &rule, Some(Failure::transient(STILL_WRITING)), None)
                    .map(Selection::Over);
            }
            Ok(()) => {}
        }
        // The engine may have produced this path while we were waiting (e.g. a rename followed by a slow step).
        if lock(&self.recent).contains(path) {
            tracing::debug!(%file, "ignoré : produit par Winflow");
            return self.ignore(job).map(Selection::Over);
        }
        let Ok(permit) = self.runs.acquire().await else {
            return self.release(job).map(Selection::Over);
        };

        let facts = match FileFacts::from_path(path) {
            Ok(facts) => facts,
            Err(e) => {
                tracing::warn!(%file, "ignoré : lecture impossible ({e})");
                return self.ignore(job).map(Selection::Over);
            }
        };
        let selected = self.rules().into_iter().find(|r| {
            trigger_covers(&r.trigger, path) && matches(r.match_mode, &r.conditions, &facts)
        });
        let Some(rule) = selected else {
            tracing::info!(%file, "ignoré : aucune règle dont les conditions correspondent");
            return self.ignore(job).map(Selection::Over);
        };

        let frozen = lock(&self.store).freeze_rule(job.id, &self.owner, &rule, Utc::now());
        match frozen {
            Ok(()) => Ok(Selection::Run(rule, permit)),
            Err(StoreError::LostJob(_)) => Err(Lost),
            Err(e) => {
                let error = ActionError::Journal(e.to_string()).to_string();
                self.conclude(job, &rule, Some(Failure::transient(error)), None)
                    .map(Selection::Over)
            }
        }
    }

    /// Runs `rule` from where the job stands, in `spawn_blocking`, every step journaled in the store.
    async fn run_chain(self: &Arc<Self>, job: &Job, rule: Rule) -> Result<JobResult, Lost> {
        let state = ChainState {
            next_index: job.step_index,
            current: job.current_path.clone(),
            intent: job.step_intent.clone(),
        };
        let lost = Arc::new(AtomicBool::new(false));
        let joined = {
            let this = Arc::clone(self);
            let lost = Arc::clone(&lost);
            let (id, actions) = (job.id, rule.actions.clone());
            tokio::task::spawn_blocking(move || {
                let ctx = ActionContext {
                    now: Local::now(),
                    converter: this.converter.as_deref(),
                    notifier: this.notifier.as_ref(),
                };
                let journal = StoreJournal {
                    dispatcher: &this,
                    id,
                    lost: &lost,
                };
                // Each target is known to the loop guard before it exists on disk, so the watcher event that
                // follows is ignored even while the rest of the chain is still running.
                let record = |target: &Path| lock(&this.recent).record(target);
                run_chain_durable(&actions, state, &ctx, &journal, &id.to_string(), &record)
            })
            .await
        };
        if lost.load(Ordering::SeqCst) {
            return Err(Lost);
        }
        let outcome = match joined {
            Ok(outcome) => outcome,
            Err(e) => {
                tracing::error!(job = job.id, "moteur : {e}");
                return self.conclude(job, &rule, Some(Failure::transient(ENGINE_PANIC)), None);
            }
        };
        // Steps found finished by reconciliation never reported their targets: record every output here.
        {
            let mut recent = lock(&self.recent);
            for produced in outcome.produced.iter().chain([&outcome.final_path]) {
                recent.record(produced);
            }
        }
        tracing::info!(
            file = %job.source_path.display(),
            rule = %rule.name,
            error = outcome.error.as_deref().unwrap_or(""),
            "exécution terminée"
        );
        let failure = outcome.error.clone().map(|error| Failure {
            error,
            transient: outcome.transient,
        });
        self.conclude(job, &rule, failure, Some(&outcome))
    }

    /// Classifies the job's outcome (spec §6.6.6) and writes it: done, retry, failed or dead.
    fn conclude(
        &self,
        job: &Job,
        rule: &Rule,
        failure: Option<Failure>,
        outcome: Option<&ChainOutcome>,
    ) -> Result<JobResult, Lost> {
        let now = Utc::now();
        let (end, error) = match failure {
            None => (End::Done, None),
            Some(Failure {
                error,
                transient: true,
            }) if job.attempts < self.queue.max_attempts => {
                let delay = chrono::TimeDelta::from_std(retry_delay(&self.queue, job.attempts))
                    .unwrap_or(chrono::TimeDelta::MAX);
                let at = now
                    .checked_add_signed(delay)
                    .unwrap_or(DateTime::<Utc>::MAX_UTC);
                let scheduled =
                    lock(&self.store).schedule_retry(job.id, &self.owner, &error, at, now);
                lost_or_log(scheduled, "file d'attente")?;
                tracing::info!(
                    file = %job.current_path.display(),
                    attempt = job.attempts,
                    %at,
                    %error,
                    "nouvel essai programmé"
                );
                return Ok(JobResult::Retry { at, error });
            }
            Some(Failure {
                error,
                transient: true,
            }) => {
                let error = format!(
                    "{error} (abandonné après {} tentatives)",
                    self.queue.max_attempts
                );
                (End::Dead, Some(error))
            }
            Some(Failure { error, .. }) => (End::Failed, Some(error)),
        };

        let report = self.report(job, rule, error, outcome)?;
        let finished = lock(&self.store).finish_job(
            job.id,
            &self.owner,
            match end {
                End::Done => JobEnd::Done(&report),
                End::Failed => JobEnd::Failed(&report),
                End::Dead => JobEnd::Dead(&report),
            },
            now,
        );
        lost_or_log(finished, "historique")?;
        if let Some(error) = &report.error {
            self.notifier
                .notify(FAILURE_TITLE, &format!("{} : {error}", report.rule_name));
        }
        Ok(match end {
            End::Done => JobResult::Done(report),
            End::Failed => JobResult::Failed(report),
            End::Dead => JobResult::Dead(report),
        })
    }

    /// The run of a final outcome. The store is the source of truth for the steps done (on every attempt);
    /// the step that failed is only in `outcome`.
    fn report(
        &self,
        job: &Job,
        rule: &Rule,
        error: Option<String>,
        outcome: Option<&ChainOutcome>,
    ) -> Result<RunReport, Lost> {
        let reloaded = lock(&self.store).get_job(job.id);
        let stored = match reloaded {
            Ok(Some(stored)) => stored,
            Ok(None) => return Err(Lost),
            Err(e) => {
                // Best effort: what the job held when claimed, plus what this attempt ran.
                tracing::error!(job = job.id, "file d'attente : {e}");
                let mut fallback = job.clone();
                if let Some(o) = outcome {
                    fallback
                        .steps
                        .extend(o.steps.iter().filter(|s| s.error.is_none()).cloned());
                    fallback.current_path = o.final_path.clone();
                    fallback.step_index += o.steps.len();
                }
                fallback
            }
        };
        let mut steps = stored.steps;
        if error.is_some() {
            let failed: Option<&StepRecord> = outcome
                .and_then(|o| o.steps.last())
                .filter(|s| s.error.is_some());
            steps.extend(failed.cloned());
        }
        let mut produced = stored.produced;
        for p in outcome.iter().flat_map(|o| o.produced.iter()) {
            if !produced.contains(p) {
                produced.push(p.clone());
            }
        }
        let finished_at = Local::now();
        Ok(RunReport {
            rule_id: rule.id,
            rule_name: rule.name.clone(),
            source: job.source_path.clone(),
            // Nothing ran (e.g. the file never stopped growing): no final path.
            final_path: (outcome.is_some() || stored.step_index > 0).then_some(stored.current_path),
            status: if error.is_some() {
                RunStatus::Failed
            } else {
                RunStatus::Success
            },
            error,
            steps,
            produced,
            started_at: job
                .first_started_at
                .map(|t| t.with_timezone(&Local))
                .unwrap_or(finished_at),
            finished_at,
        })
    }

    /// No rule runs on this job: `ignored`, no run (spec §6.1-6 and 7).
    fn ignore(&self, job: &Job) -> Result<JobResult, Lost> {
        let finished =
            lock(&self.store).finish_job(job.id, &self.owner, JobEnd::Ignored, Utc::now());
        lost_or_log(finished, "file d'attente")?;
        Ok(JobResult::Ignored)
    }

    /// Gives the job back without counting the attempt (no run slot: the dispatcher is shutting down).
    fn release(&self, job: &Job) -> Result<JobResult, Lost> {
        let released = lock(&self.store).release_job(job.id, &self.owner);
        lost_or_log(released, "file d'attente")?;
        Ok(JobResult::Released)
    }
}

#[derive(Debug, Clone, Copy)]
enum End {
    Done,
    Failed,
    Dead,
}

/// The step journal of one job in the store (spec §6.6.5); finished steps also feed the loop guard.
struct StoreJournal<'a> {
    dispatcher: &'a Dispatcher,
    id: i64,
    /// Set when the store says the job is no longer ours.
    lost: &'a AtomicBool,
}

impl StoreJournal<'_> {
    fn written(&self, result: Result<(), StoreError>) -> Result<(), String> {
        result.map_err(|e| {
            if matches!(e, StoreError::LostJob(_)) {
                self.lost.store(true, Ordering::SeqCst);
            }
            e.to_string()
        })
    }
}

impl Journal for StoreJournal<'_> {
    fn intent(&self, i: &StepIntent) -> Result<(), String> {
        let d = self.dispatcher;
        let written = lock(&d.store).record_intent(self.id, &d.owner, i, Utc::now());
        self.written(written)
    }

    fn placed(&self, i: &StepIntent) -> Result<(), String> {
        self.intent(i)
    }

    fn step_done(
        &self,
        _index: usize,
        record: &StepRecord,
        produced: &[PathBuf],
        next: &Path,
    ) -> Result<(), String> {
        let d = self.dispatcher;
        {
            let mut recent = lock(&d.recent);
            for p in produced.iter().map(PathBuf::as_path).chain([next]) {
                recent.record(p);
            }
        }
        let written =
            lock(&d.store).record_step(self.id, &d.owner, record, produced, next, Utc::now());
        self.written(written)
    }
}
