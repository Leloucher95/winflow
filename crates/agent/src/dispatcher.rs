//! Event pipeline on the durable queue (spec §6.1, §6.6.4 to §6.6.6): filter → loop guard → enqueue; a claimed
//! job then goes through stability → loop guard → run slot → first matching rule (frozen in the job) → journaled
//! chain → outcome (done, retry, failed or dead). The scheduler loop claims due jobs (spec §6.6.4) and gives the
//! waiting ones back on shutdown.

use crate::filter::{is_ignored, RecentWrites, ScriptWindows, RECENT_WRITES_TTL};
use crate::power::PowerRunner;
use crate::queue::{instance_id, retry_delay, QueueOpts};
use crate::stability::{wait_until_readable, StabilityError, StabilityOpts};
use chrono::{DateTime, Local, SubsecRound, Utc};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, SystemTime};
use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use winflow_core::actions::{ActionContext, ActionError, PreviousResult};
use winflow_core::archive::is_archive;
use winflow_core::conditions::FileFacts;
use winflow_core::convert::PdfConverter;
use winflow_core::engine::{
    event_covers, folder_covers, is_action, position_after, run_flow_durable, ChainOutcome,
    ChainState, RunReport, RunStatus, StepRecord,
};
use winflow_core::notifier::Notifier;
use winflow_core::paths::{fingerprint, fingerprint_path, is_version_of, path_key};
use winflow_core::script::ScriptRunner;
use winflow_core::undo::UndoData;
use winflow_core::{Journal, PowerMode, Rule, StepIntent};
use winflow_store::{Arrival, Enqueued, Job, JobEnd, Store, StoreError};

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
    /// Takes over a rule's final `Power` action once its job is done; absent in tests that ignore it.
    power: OnceLock<Arc<PowerRunner>>,
    /// Runs `RunScript` steps; absent: they fail with "Exécution de script indisponible."
    script: OnceLock<Arc<dyn ScriptRunner>>,
    stability: StabilityOpts,
    queue: QueueOpts,
    /// This instance's `owner` on the jobs it claims.
    owner: String,
    rules: Mutex<Vec<Rule>>,
    /// Nothing is claimed, and what arrives is held (see `pause`).
    paused: AtomicBool,
    recent: Mutex<RecentWrites>,
    /// Folders where a file rule's script runs: what it writes there is not a new file to handle.
    script_windows: Arc<Mutex<ScriptWindows>>,
    runs: Semaphore,
    wake: Notify,
    /// Claimed jobs that have not started their chain yet: waiting for stability or a run slot (spec §6.6.4).
    waiting: Mutex<Waiting>,
    /// Cancelled on shutdown, once the waiting jobs were given back: their waits end at once.
    stopping: CancellationToken,
    /// Work begun before this never powers off: no shutdown at boot (spec anti-goal).
    started: DateTime<Utc>,
    /// Rules whose last scheduled folder firing was missed: their pinned jobs created up to then never power off.
    missed: Mutex<HashMap<i64, DateTime<Utc>>>,
    /// When the last pause ended: a time that came before it came during it.
    pause_end: Mutex<Option<DateTime<Utc>>>,
}

#[derive(Default)]
struct Waiting {
    ids: HashSet<i64>,
    /// Shutdown: no job enters the set any more.
    closed: bool,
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
enum Selection {
    Run(Rule),
    Over(JobResult),
}

/// How a claimed job's wait for its turn ended.
enum Waited<'a> {
    /// Stable (fresh job), not produced by the engine, and holding a run slot.
    Slot(SemaphorePermit<'a>),
    Gone,
    StillWriting,
    OwnOutput,
    /// The dispatcher is shutting down.
    Stopped,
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
            power: OnceLock::new(),
            script: OnceLock::new(),
            stability,
            runs: Semaphore::new(queue.max_runs),
            queue,
            owner: instance_id(),
            rules: Mutex::new(vec![]),
            paused: AtomicBool::new(false),
            recent: Mutex::new(RecentWrites::new(RECENT_WRITES_TTL)),
            script_windows: Arc::default(),
            wake: Notify::new(),
            waiting: Mutex::new(Waiting::default()),
            stopping: CancellationToken::new(),
            // The store keeps milliseconds: a job claimed in this very millisecond is this agent's.
            started: Utc::now().trunc_subsecs(3),
            missed: Mutex::default(),
            pause_end: Mutex::default(),
        })
    }

    /// Hands the final `Power` action of file rules to `runner` (set once), and lets its countdowns end once
    /// their rule is no longer live.
    pub fn set_power_runner(self: &Arc<Self>, runner: Arc<PowerRunner>) {
        // Weak: the runner must not keep the dispatcher alive.
        let this: Weak<Dispatcher> = Arc::downgrade(self);
        runner.set_liveness(Arc::new(move |id| {
            this.upgrade().is_some_and(|d| d.live_power(id).is_some())
        }));
        let _ = self.power.set(runner);
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
        self.wake();
    }

    /// Ends the pause, over since `at`.
    pub fn resume_from(&self, at: DateTime<Utc>) {
        *lock(&self.pause_end) = Some(at);
        self.set_paused(false);
    }

    /// Whether `at`, now past, came during a pause (one that ended before it was looked at included).
    pub fn paused_at(&self, at: DateTime<Utc>) -> bool {
        self.is_paused() || lock(&self.pause_end).is_some_and(|end| at <= end)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Rule `id` as it stands now, with its final `Power` action; `None` once it was deleted, disabled or
    /// edited without one, and during a pause. Power is always requested from this, never from an older copy of the rule.
    pub fn live_power(&self, id: i64) -> Option<(Rule, PowerMode, u32)> {
        if self.is_paused() {
            return None;
        }
        let rule = lock(&self.rules).iter().find(|r| r.id == Some(id))?.clone();
        let (mode, secs) = rule.flow.power()?;
        Some((rule, mode, secs))
    }

    /// A scheduled folder firing of rule `id`, whose jobs are created at `at` if it was missed (`None`: on time).
    pub fn set_missed(&self, id: i64, at: Option<DateTime<Utc>>) {
        // An earlier missed batch may still wait for a decision: its mark stays, later batches are past it.
        if let Some(at) = at {
            lock(&self.missed).insert(id, at);
        }
    }

    /// Sets the runner of `RunScript` steps (once).
    pub fn set_script_runner(&self, runner: Arc<dyn ScriptRunner>) {
        let guarded = GuardedScripts {
            inner: runner,
            windows: self.script_windows.clone(),
        };
        let _ = self.script.set(Arc::new(guarded));
    }

    /// Keeps the enabled rules only, ordered by increasing id ("the first rule wins").
    pub fn set_rules(&self, rules: Vec<Rule>) {
        let mut rules: Vec<Rule> = rules.into_iter().filter(|r| r.enabled).collect();
        rules.sort_by_key(|r| r.id.unwrap_or(i64::MAX));
        *lock(&self.rules) = rules;
    }

    /// Drops one rule, under the same lock as `set_rules`: a reload running meanwhile is not undone.
    pub fn remove_rule(&self, id: i64) {
        lock(&self.rules).retain(|r| r.id != Some(id));
    }

    pub fn rules(&self) -> Vec<Rule> {
        lock(&self.rules).clone()
    }

    /// Tells the loop guard that Winflow itself writes `path` (an undo restoring a file).
    pub fn record_write(&self, path: &Path) {
        lock(&self.recent).record(path);
    }

    /// The `owner` this instance writes on the jobs it claims.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Tells the queue reader that a job may be due now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Keys of the files the engine produced or moved to (catch-up leaves them alone, spec §6.6.7).
    pub(crate) fn engine_outputs(&self) -> Result<HashSet<String>, StoreError> {
        lock(&self.store).engine_outputs()
    }

    pub(crate) fn notify(&self, title: &str, body: &str) {
        self.notifier.notify(title, body);
    }

    /// The queue reader (spec §6.6.4): every `poll`, on `wake` and whenever a job ends, claims due jobs while
    /// fewer than `max_in_flight` are in hand, and runs each one in its own task. Once `shutdown` is cancelled it
    /// claims nothing more and gives back every job still waiting for stability or a run slot, without counting
    /// the attempt; then it waits for the chains already running, `queue.shutdown_wait` at most, and ends. A chain
    /// still running after that resumes at the next start.
    pub fn spawn_scheduler(self: &Arc<Self>, shutdown: CancellationToken) -> JoinHandle<()> {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut in_flight: JoinSet<JobResult> = JoinSet::new();
            loop {
                // No claim once shutdown is asked, even if it came before the first pass.
                if shutdown.is_cancelled() {
                    break;
                }
                let free = if this.is_paused() {
                    0
                } else {
                    this.queue.max_in_flight.saturating_sub(in_flight.len())
                };
                if free > 0 {
                    let claimed = lock(&this.store).claim_due_jobs(&this.owner, Utc::now(), free);
                    match claimed {
                        Ok(jobs) => {
                            for job in jobs {
                                // Tracked before its task starts: a shutdown right now still gives it back.
                                if !this.begin_wait(job.id) {
                                    let _ = this.release(&job);
                                    continue;
                                }
                                let runner = Arc::clone(&this);
                                in_flight.spawn(async move { runner.run_tracked(job).await });
                            }
                        }
                        Err(e) => tracing::error!("file d'attente : {e}"),
                    }
                }
                // Shutdown wins over a stored wake, a finished job or the poll tick.
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    _ = this.wake.notified() => {}
                    _ = tokio::time::sleep(this.queue.poll) => {}
                    Some(ended) = in_flight.join_next(), if !in_flight.is_empty() => log_join(ended),
                }
                while let Some(ended) = in_flight.try_join_next() {
                    log_join(ended);
                }
            }
            let released = this.release_waiting();
            tracing::info!(
                released,
                running = in_flight.len(),
                "file d'attente arrêtée"
            );
            // The released jobs' tasks end at once; a running chain is waited for, so that no step (a plain copy
            // on FAT32/exFAT) is cut in the middle (spec §6.6.4).
            let finished = tokio::time::timeout(this.queue.shutdown_wait, async {
                while let Some(ended) = in_flight.join_next().await {
                    log_join(ended);
                }
            })
            .await;
            if finished.is_err() {
                tracing::warn!(
                    running = in_flight.len(),
                    wait = ?this.queue.shutdown_wait,
                    "arrêt : chaîne encore en cours, reprise au prochain démarrage"
                );
                in_flight.detach_all();
            }
        })
    }

    /// Adds a claimed job to the waiting set; `false` once the dispatcher is shutting down.
    fn begin_wait(&self, id: i64) -> bool {
        let mut waiting = lock(&self.waiting);
        if waiting.closed {
            return false;
        }
        waiting.ids.insert(id);
        true
    }

    /// Takes the job out of the waiting set: `false` when the shutdown already gave it back.
    fn end_wait(&self, id: i64) -> bool {
        lock(&self.waiting).ids.remove(&id)
    }

    /// Shutdown (spec §6.6.4): every job still waiting goes back to `queued` with `attempts − 1`.
    fn release_waiting(&self) -> usize {
        let ids: Vec<i64> = {
            let mut waiting = lock(&self.waiting);
            waiting.closed = true;
            waiting.ids.drain().collect()
        };
        let mut released = 0;
        for id in ids {
            match lock(&self.store).release_job(id, &self.owner) {
                Ok(()) => released += 1,
                Err(e) => tracing::warn!(job = id, "arrêt : travail non rendu ({e})"),
            }
        }
        self.stopping.cancel();
        released
    }

    /// Spec §6.1-2 to 4: filter, loop guard, covering rule, then the file becomes a job. Returns the new job's
    /// id; `None` when the path was dropped or the event absorbed (an active job, or the same fingerprint done).
    pub fn enqueue_path(&self, path: &Path) -> Option<i64> {
        self.enqueue(path, false)
    }

    /// [`enqueue_path`](Self::enqueue_path), for a file already there that was saved again when `changed`: only the
    /// rules that take changes count, and the job is only worth it if one of them does something with the file.
    pub fn enqueue(&self, path: &Path, changed: bool) -> Option<i64> {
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
            .any(|r| event_covers(&r.trigger, path, changed) && (!changed || may_take(r, path)))
        {
            // A program may save the same file all day long: not worth a line each time.
            if changed {
                tracing::debug!(%file, "ignoré : aucune règle ne suit ce changement");
                return None;
            }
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
        let arrival = Arrival {
            pinned: None,
            held: self.is_paused(),
            changed,
        };
        let enqueued =
            lock(&self.store).enqueue_arrival(path, &fingerprint(&meta), arrival, Utc::now());
        match enqueued {
            Ok(Enqueued::New(id)) => {
                tracing::info!(%file, job = id, changed, held = arrival.held, "fichier mis en file");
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
            if self.is_paused() {
                break;
            }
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
        if !self.begin_wait(job.id) {
            // Shutting down: the job goes back to the queue at once.
            return self.settle(&job, self.release(&job));
        }
        self.run_tracked(job).await
    }

    /// `run_job` for a job already in the waiting set.
    async fn run_tracked(self: &Arc<Self>, job: Job) -> JobResult {
        let result = self.run_claimed(&job).await;
        self.settle(&job, result)
    }

    fn settle(&self, job: &Job, result: Result<JobResult, Lost>) -> JobResult {
        match result {
            Ok(result) => {
                // A save made while the job was active was absorbed: the content processed was the one before.
                if matches!(
                    result,
                    JobResult::Done(_)
                        | JobResult::Ignored
                        | JobResult::Failed(_)
                        | JobResult::Dead(_)
                ) && job.source_path.is_file()
                {
                    self.enqueue(&job.source_path, true);
                }
                result
            }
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
            if !self.end_wait(job.id) {
                return Ok(JobResult::Released);
            }
            return self.abandon(job);
        }
        let waited = self.wait_turn(job).await;
        if !self.end_wait(job.id) {
            // Given back by the shutdown while it waited: nothing more is written.
            return Ok(JobResult::Released);
        }
        if self.is_paused() {
            return self.release(job);
        }
        let path = job.current_path.as_path();
        let file = path.display();
        let _permit = match waited {
            Waited::Slot(permit) => permit,
            Waited::Gone => {
                tracing::info!(%file, "ignoré : le fichier a disparu pendant l'attente");
                return self.ignore(job);
            }
            Waited::StillWriting => {
                // No rule is selected yet: the outcome goes to the pinned rule, else the first one covering the file.
                let Some(rule) = self.rule_for(job) else {
                    tracing::info!(%file, "ignoré : aucune règle active ne surveille ce dossier");
                    return self.ignore(job);
                };
                if rule.trigger.takes_changes() {
                    // Open in Excel all morning, say: no failure, its turn comes when it is closed.
                    let delay = chrono::TimeDelta::from_std(self.queue.retry_base)
                        .unwrap_or(chrono::TimeDelta::MAX);
                    let postponed =
                        lock(&self.store).postpone_job(job.id, &self.owner, Utc::now() + delay);
                    lost_or_log(postponed, "file d'attente")?;
                    return Ok(JobResult::Released);
                }
                return self.conclude(job, &rule, Some(Failure::transient(STILL_WRITING)), None);
            }
            Waited::OwnOutput => {
                tracing::debug!(%file, "ignoré : produit par Winflow");
                return self.ignore(job);
            }
            Waited::Stopped => return self.release(job),
        };
        let rule = match &job.rule_snapshot {
            // A resumed chain: no stability wait, the frozen rule goes on where it stopped.
            Some(rule) => {
                // Nothing done yet: the content handled is today's. With a step begun, it may be the one before.
                if job.step_intent.is_none() && !job.steps.iter().any(is_action) {
                    if let Ok(print) = fingerprint_path(path) {
                        let refreshed =
                            lock(&self.store).refresh_fingerprint(job.id, &self.owner, &print);
                        lost_or_log(refreshed, "file d'attente")?;
                    }
                }
                rule.clone()
            }
            None => match self.select(job)? {
                Selection::Run(rule) => rule,
                Selection::Over(result) => return Ok(result),
            },
        };
        self.run_chain(job, rule).await
    }

    /// A claimed job's turn: for a fresh job, stability (spec §6.1-6) and the loop guard; then a run slot. Ends
    /// early on shutdown.
    async fn wait_turn(&self, job: &Job) -> Waited<'_> {
        let path = job.current_path.as_path();
        let turn = async {
            if job.rule_snapshot.is_none() {
                tracing::info!(file = %path.display(), "nouveau fichier : attente de la fin d'écriture");
                let in_office = self
                    .rule_for(job)
                    .is_some_and(|r| r.trigger.takes_changes() && r.flow.leaves_the_file());
                match wait_until_readable(path, &self.stability, in_office).await {
                    Err(StabilityError::Gone) => return Waited::Gone,
                    Err(StabilityError::Timeout) => return Waited::StillWriting,
                    Ok(()) => {}
                }
                // The engine may have produced this path while we were waiting (e.g. a rename followed by a
                // slow step).
                if lock(&self.recent).contains(path) {
                    return Waited::OwnOutput;
                }
            }
            let permit = match self.runs.acquire().await {
                Ok(permit) => permit,
                Err(_) => return Waited::Stopped,
            };
            // Again once the slot is held, right before selection: while every slot was busy, a resumed chain
            // may have finished a step whose output is this very file (e.g. its target after a crash).
            if job.rule_snapshot.is_none() && lock(&self.recent).contains(path) {
                return Waited::OwnOutput;
            }
            Waited::Slot(permit)
        };
        tokio::select! {
            biased;
            _ = self.stopping.cancelled() => Waited::Stopped,
            waited = turn => waited,
        }
    }

    /// The active rule a not-yet-selected job belongs to: its pinned rule, else the first one that would take its
    /// file, else the first one covering it.
    fn rule_for(&self, job: &Job) -> Option<Rule> {
        let rules = self.rules();
        if let Some(pinned) = job.pinned_rule_id {
            return rules.into_iter().find(|r| r.id == Some(pinned));
        }
        let path = &job.current_path;
        let covers = |r: &&Rule| event_covers(&r.trigger, path, job.changed);
        let mut covering = rules.iter().filter(covers);
        covering
            .clone()
            .find(|r| may_take(r, path))
            .or_else(|| covering.next())
            .cloned()
    }

    /// Every allowed attempt was claimed and none reached an outcome: the agent died each time (spec §6.6.4).
    /// The job goes `dead` without running again, so a file that kills the agent cannot loop forever.
    fn abandon(&self, job: &Job) -> Result<JobResult, Lost> {
        let rule = job.rule_snapshot.clone().or_else(|| self.rule_for(job));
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

    fn written_by_script(&self, path: &Path) -> bool {
        let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else {
            return false;
        };
        lock(&self.script_windows).covers(path, modified, SystemTime::now())
    }

    /// A fresh job holding a run slot: the first matching rule with the rules of the moment (spec §6.1-7),
    /// frozen in the job.
    fn select(&self, job: &Job) -> Result<Selection, Lost> {
        let path = job.current_path.as_path();
        let file = path.display();
        let read = std::fs::metadata(path)
            .map(|meta| fingerprint(&meta))
            .and_then(|print| Ok((print, FileFacts::from_path(path)?)));
        let (print, mut facts) = match read {
            Ok(read) => read,
            Err(e) => {
                tracing::warn!(%file, "ignoré : lecture impossible ({e})");
                return self.ignore(job).map(Selection::Over);
            }
        };
        // Queued while it was still being written: what counts is the content handled now.
        let refreshed = lock(&self.store).refresh_fingerprint(job.id, &self.owner, &print);
        lost_or_log(refreshed, "file d'attente")?;
        // A new file event only (not « Exécuter maintenant », not a resumed chain).
        if job.pinned_rule_id.is_none()
            && job.rule_snapshot.is_none()
            && self.written_by_script(path)
        {
            tracing::info!(%file, "ignoré : écrit par le script d'une règle pendant son exécution");
            return self.ignore(job).map(Selection::Over);
        }
        if self.rules().iter().any(|r| r.flow.looks_inside()) {
            facts = match facts.with_entries() {
                Ok(facts) => facts,
                Err(e) => {
                    let Some(rule) = self.rule_for(job) else {
                        return self.ignore(job).map(Selection::Over);
                    };
                    let error = ActionError::from(e);
                    let failure = Failure {
                        error: error.to_string(),
                        transient: error.is_transient(),
                    };
                    return self
                        .conclude(job, &rule, Some(failure), None)
                        .map(Selection::Over);
                }
            };
        }
        let selected = if let Some(pinned) = job.pinned_rule_id {
            // « Exécuter maintenant » : only the requested rule is a candidate, conditions rechecked.
            let Some(rule) = self.rules().into_iter().find(|r| r.id == Some(pinned)) else {
                tracing::info!(%file, "ignoré : la règle demandée est désactivée ou supprimée");
                return self.ignore(job).map(Selection::Over);
            };
            (folder_covers(&rule.trigger, path) && rule.flow.takes(&facts)).then_some(rule)
        } else {
            self.rules()
                .into_iter()
                .find(|r| event_covers(&r.trigger, path, job.changed) && r.flow.takes(&facts))
        };
        let Some(rule) = selected else {
            tracing::info!(%file, "ignoré : aucune règle ne mène ce fichier à une action");
            return self.ignore(job).map(Selection::Over);
        };

        let frozen = lock(&self.store).freeze_rule(job.id, &self.owner, &rule, Utc::now());
        match frozen {
            Ok(()) => Ok(Selection::Run(rule)),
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
            after: position_after(&job.steps),
            intent: job.step_intent.clone(),
        };
        let lost = Arc::new(AtomicBool::new(false));
        let joined = {
            let this = Arc::clone(self);
            let lost = Arc::clone(&lost);
            let (id, flow, rule_name) = (job.id, rule.flow.clone(), rule.name.clone());
            // Moved away, the file is not « the same one, saved again » next time: another one took its name.
            let earlier = rule
                .id
                .filter(|_| rule.trigger.replaces() && rule.flow.leaves_the_file());
            let source = job.source_path.clone();
            tokio::task::spawn_blocking(move || {
                let scripts = this.script.get().map(|inner| OwnEdits {
                    inner: inner.as_ref(),
                    dispatcher: &this,
                    job: id,
                    source: &source,
                });
                let ctx = ActionContext {
                    now: Local::now(),
                    converter: this.converter.as_deref(),
                    notifier: this.notifier.as_ref(),
                    script: scripts.as_ref().map(|s| s as &dyn ScriptRunner),
                    rule_name: &rule_name,
                };
                let journal = StoreJournal {
                    dispatcher: &this,
                    id,
                    lost: &lost,
                };
                // Each target is known to the loop guard before it exists on disk, so the watcher event that
                // follows is ignored even while the rest of the chain is still running.
                let record = |target: &Path| lock(&this.recent).record(target);
                let previous = earlier.map(|rule_id| Earlier {
                    dispatcher: &this,
                    rule_id,
                    source: &source,
                });
                run_flow_durable(
                    &flow,
                    state,
                    &ctx,
                    &journal,
                    &id.to_string(),
                    previous.as_ref().map(|p| p as &dyn PreviousResult),
                    &record,
                )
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
        let acted = job.steps.iter().chain(&outcome.steps).any(is_action);
        if !acted && outcome.error.is_none() {
            // The file changed since the selection: its path now ends before any action.
            return self.ignore(job);
        }
        // Steps found finished by reconciliation never reported their targets: record every output here. The file
        // itself, where nothing was written, is still the user's: a new save of it must be seen.
        for produced in &outcome.produced {
            lock(&self.recent).record(produced);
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
        self.power_after(job, Some(rule), matches!(end, End::Done));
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
        let final_path =
            (outcome.is_some() || steps.iter().any(is_action)).then_some(stored.current_path);
        // Nothing ran: nothing to undo.
        let undo = final_path.is_some().then(|| UndoData {
            source: Some(stored.fingerprint),
            ..UndoData::capture(final_path.as_deref(), &produced)
        });
        Ok(RunReport {
            rule_id: rule.id,
            rule_name: rule.name.clone(),
            source: job.source_path.clone(),
            // Nothing ran (e.g. the file never stopped growing): no final path.
            final_path,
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
            undo,
        })
    }

    /// No rule runs on this job: `ignored`, no run (spec §6.1-6 and 7).
    fn ignore(&self, job: &Job) -> Result<JobResult, Lost> {
        let finished =
            lock(&self.store).finish_job(job.id, &self.owner, JobEnd::Ignored, Utc::now());
        lost_or_log(finished, "file d'attente")?;
        self.power_after(job, None, false);
        Ok(JobResult::Ignored)
    }

    /// Spec « Actions système »: a finished job requests its rule's final `Power` action — a job done, or for
    /// pinned jobs (scheduled folder, « Exécuter maintenant ») the end of their batch with no file failed. Never
    /// for work begun before this agent started, a missed time, or a rule since deleted, disabled or without
    /// `Power`. `rule` is the job's frozen rule, if one was selected.
    fn power_after(&self, job: &Job, rule: Option<&Rule>, done: bool) {
        let Some(power) = self.power.get() else {
            return;
        };
        if rule.is_some_and(|r| r.flow.power().is_none()) {
            return;
        }
        let Some((current, mode, secs)) = job
            .pinned_rule_id
            .or(rule.and_then(|r| r.id))
            .and_then(|id| self.live_power(id))
        else {
            return;
        };
        let begun = match job.pinned_rule_id {
            None if !done || !self.reached_power(job) => return,
            None => job.first_started_at,
            Some(id) => {
                let (active, failed, wanted) = {
                    let store = lock(&self.store);
                    (
                        store.due_pinned_jobs(id),
                        store.failed_pinned_jobs(id, job.created_at),
                        store.batch_wants_power(id, job.created_at),
                    )
                };
                if !active.is_ok_and(|n| n == 0) {
                    // Not the last job of its batch.
                    return;
                }
                if !failed.is_ok_and(|n| n == 0) {
                    tracing::info!(rule = %current.name, "action système ignorée : un fichier du lot a échoué");
                    return;
                }
                if !wanted.is_ok_and(|w| w) {
                    tracing::info!(rule = %current.name, "action système ignorée : aucun fichier du lot ne l'a atteinte");
                    return;
                }
                if lock(&self.missed)
                    .get(&id)
                    .is_some_and(|at| job.created_at <= *at)
                {
                    tracing::info!(rule = %current.name, "heure manquée : action système ignorée");
                    return;
                }
                // The batch, not only this job: one resumed after a restart must not power off at boot.
                Some(job.created_at)
            }
        };
        if begun.is_some_and(|t| t < self.started) {
            tracing::info!(rule = %current.name, "action système ignorée : travail commencé avant le démarrage de l'agent");
            return;
        }
        let countdown = std::time::Duration::from_secs(u64::from(secs));
        power.request(&current, mode, countdown, false);
    }

    /// Whether the job's own path went through the system action.
    fn reached_power(&self, job: &Job) -> bool {
        let stored = lock(&self.store).get_job(job.id);
        stored.is_ok_and(|j| j.is_some_and(|j| j.steps.iter().any(|s| s.action == "power")))
    }

    /// Gives the job back without counting the attempt (the dispatcher is shutting down).
    fn release(&self, job: &Job) -> Result<JobResult, Lost> {
        let released = lock(&self.store).release_job(job.id, &self.owner);
        lost_or_log(released, "file d'attente")?;
        Ok(JobResult::Released)
    }
}

fn log_join(ended: Result<JobResult, tokio::task::JoinError>) {
    if let Err(e) = ended {
        tracing::error!("travail interrompu : {e}");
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
        // Only what was written: a copy, a notification or a branch leave the user's file where it is, and a new
        // save of it must be seen.
        for p in produced {
            lock(&d.recent).record(p);
        }
        let written =
            lock(&d.store).record_step(self.id, &d.owner, record, produced, next, Utc::now());
        self.written(written)
    }
}

/// A script may edit the very file being handled: its own edit is not a new version to handle. A save made by the
/// user while it runs cannot be told from it.
struct OwnEdits<'a> {
    inner: &'a dyn ScriptRunner,
    dispatcher: &'a Dispatcher,
    job: i64,
    source: &'a Path,
}

impl ScriptRunner for OwnEdits<'_> {
    fn run(
        &self,
        script: &str,
        file: Option<&Path>,
        rule_name: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let d = self.dispatcher;
        let print = || fingerprint_path(self.source).ok();
        let handled = lock(&d.store).get_job(self.job).ok().flatten();
        // Saved since an earlier step: that version is still to be handled.
        let follows = print().is_some_and(|p| handled.is_some_and(|job| job.fingerprint == p));
        let result = self.inner.run(script, file, rule_name, timeout);
        if let Some(after) = print().filter(|_| follows) {
            let refreshed = lock(&d.store).refresh_fingerprint(self.job, &d.owner, &after);
            if let Err(e) = refreshed {
                tracing::error!(job = self.job, "file d'attente : {e}");
            }
        }
        result
    }
}

/// Whether `rule` may do something with this file as it is; what an archive holds is only read later.
fn may_take(rule: &Rule, path: &Path) -> bool {
    FileFacts::from_path(path).is_ok_and(|f| {
        rule.flow.takes(&f) || (rule.flow.looks_inside() && is_archive(f.extension.as_deref()))
    })
}

/// What rule `rule_id` made from the version before of the file `source` (`Trigger::replaces`).
struct Earlier<'a> {
    dispatcher: &'a Dispatcher,
    rule_id: i64,
    source: &'a Path,
}

impl PreviousResult for Earlier<'_> {
    fn clear(&self, dir: &Path, stem: &str, ext: Option<&str>) {
        let created = |print: &str| print.rsplit(':').next().map(str::to_string);
        // The source as it is now, or, already moved away by this very chain, nothing: then it replaces nothing.
        let Some(now) = fingerprint_path(self.source)
            .ok()
            .as_deref()
            .and_then(created)
        else {
            return;
        };
        let runs = match lock(&self.dispatcher.store).results_of(self.rule_id, self.source) {
            Ok(runs) => runs,
            Err(e) => return tracing::error!("historique : {e}"),
        };
        // Another file that came under the same name was created at another time.
        let same_file =
            |run: &UndoData| run.source.as_deref().and_then(created) == Some(now.clone());
        let last = runs.into_iter().filter(same_file).find_map(|run| {
            run.fingerprints.into_iter().find(|(p, _)| {
                run.produced.contains(p)
                    && path_key(p) != path_key(self.source)
                    && is_version_of(p, dir, stem, ext)
            })
        });
        let Some((path, print)) = last else { return };
        // Gone for good there, without a word: better one more version.
        if !winflow_platform::has_recycle_bin(&path) {
            return;
        }
        // Edited or replaced by someone since: not ours any more.
        if fingerprint_path(&path).ok() != Some(print) {
            return;
        }
        if let Err(e) = winflow_platform::move_to_recycle_bin(&path) {
            tracing::warn!(file = %path.display(), "version précédente laissée en place : {e}");
        }
    }
}

/// Opens a [`ScriptWindows`] entry on the handled file's folder for the duration of each script run.
struct GuardedScripts {
    inner: Arc<dyn ScriptRunner>,
    windows: Arc<Mutex<ScriptWindows>>,
}

impl ScriptRunner for GuardedScripts {
    fn run(
        &self,
        script: &str,
        file: Option<&Path>,
        rule_name: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        // Ended on drop, so a panicking runner does not leave the folder guarded for good.
        struct Window<'a>(&'a Mutex<ScriptWindows>, u64);
        impl Drop for Window<'_> {
            fn drop(&mut self) {
                lock(self.0).end(self.1, SystemTime::now());
            }
        }
        let _window = file.and_then(Path::parent).map(|dir| {
            Window(
                &self.windows,
                lock(&self.windows).begin(dir, SystemTime::now()),
            )
        });
        self.inner.run(script, file, rule_name, timeout)
    }
}
