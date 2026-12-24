//! Scheduled (`AtTime`) and idle (`Idle`) triggers (spec « Déclencheurs planifiés »): one loop does both
//! jobs: every [`EVERY`] (the idle sampling period) it runs the `AtTime` rules that are due, then feeds the idle
//! trackers.

use crate::dispatcher::Dispatcher;
use crate::power::PowerRunner;
use chrono::{DateTime, Local, Utc};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use winflow_core::engine::{RunReport, RunStatus, StepRecord};
use winflow_core::notifier::Notifier;
use winflow_core::paths::fingerprint;
use winflow_core::scan::{files_in_all, Scan, ScanError};
use winflow_core::schedule::{due, next_after, IdleTracker, Sample, MISSED_TOLERANCE};
use winflow_core::script::ScriptRunner;
use winflow_core::{Action, NodeKind, Rule, Trigger};
use winflow_store::{Arrival, Store};

/// Between two passes.
const EVERY: Duration = Duration::from_secs(15);
/// Same cap as « Exécuter maintenant ».
const MAX_FILES: usize = 1000;

pub struct SchedulerCtx {
    pub store: Arc<Mutex<Store>>,
    pub dispatcher: Arc<Dispatcher>,
    pub power: Arc<PowerRunner>,
    pub notifier: Arc<dyn Notifier>,
    pub script: Arc<dyn ScriptRunner>,
    /// Set by a reload: the idle trackers start over (their parameters may have changed).
    pub reloaded: AtomicBool,
    /// Rules whose scripts are running (a script may take an hour: the same rule must not start twice).
    scripting: Arc<Mutex<HashSet<i64>>>,
}

impl SchedulerCtx {
    pub fn new(
        store: Arc<Mutex<Store>>,
        dispatcher: Arc<Dispatcher>,
        power: Arc<PowerRunner>,
        notifier: Arc<dyn Notifier>,
        script: Arc<dyn ScriptRunner>,
    ) -> SchedulerCtx {
        SchedulerCtx {
            store,
            dispatcher,
            power,
            notifier,
            script,
            reloaded: AtomicBool::new(false),
            scripting: Arc::default(),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Disables a one-off rule in the database and drops it from the dispatcher's list (no reload comes).
fn disable(store: &Mutex<Store>, dispatcher: &Dispatcher, id: i64) {
    if let Err(e) = lock(store).set_enabled(id, false) {
        tracing::error!(rule = id, "désactivation de la règle ponctuelle : {e}");
    }
    dispatcher.remove_rule(id);
}

/// What `schedule:{id}` holds: the last pass, and the trigger it was made under. A rule edited since is seen
/// as new (first sight): an occurrence that came before the save is not caught up.
pub fn state_value(trigger: &Trigger, last: DateTime<Local>) -> String {
    format!(
        "{}|{}",
        last.to_rfc3339(),
        serde_json::to_string(trigger).unwrap_or_default()
    )
}

fn parse_state(value: &str, trigger: &Trigger) -> Option<DateTime<Local>> {
    let (last, seen) = value.split_once('|')?;
    // Compared as triggers: v0.4 wrote the same one differently.
    if serde_json::from_str::<Trigger>(seen).ok()? != *trigger {
        return None;
    }
    DateTime::parse_from_rfc3339(last)
        .ok()
        .map(|t| t.with_timezone(&Local))
}

/// A reload: the state of every disabled `AtTime` rule is forgotten, so that re-enabling it is a first sight.
pub fn forget_disabled(store: &Store, rules: &[Rule]) {
    for rule in rules.iter().filter(|r| !r.enabled) {
        if let (Some(id), Trigger::AtTime { .. }) = (rule.id, &rule.trigger) {
            if let Err(e) = store.set_agent_value(&format!("schedule:{id}"), "") {
                tracing::error!(rule = id, "oubli de l'état : {e}");
            }
        }
    }
}

/// A system rule fires: its scripts first (on their own thread, they may take long), then its power action.
/// `on_done` runs exactly once, whatever happens.
fn fire_system(
    ctx: &SchedulerCtx,
    rule: &Rule,
    cancel_on_input: bool,
    on_done: Option<Box<dyn FnOnce() + Send>>,
) {
    // No file, so no branch: the flow is a line.
    let scripts: Vec<(String, String, u32)> = rule
        .flow
        .as_line()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Action {
                action:
                    Action::RunScript {
                        script,
                        timeout_secs,
                    },
            } => Some((n.id.clone(), script.clone(), *timeout_secs)),
            _ => None,
        })
        .collect();
    let id = rule.id.unwrap_or_default();
    if scripts.is_empty() {
        return request_power(&ctx.power, &ctx.dispatcher, id, cancel_on_input, on_done);
    }
    if !lock(&ctx.scripting).insert(id) {
        tracing::warn!(rule = %rule.name, "scripts encore en cours : déclenchement ignoré");
        if let Some(on_done) = on_done {
            on_done();
        }
        return;
    }
    let (rule, runner, store, power, scripting, dispatcher) = (
        rule.clone(),
        ctx.script.clone(),
        ctx.store.clone(),
        ctx.power.clone(),
        ctx.scripting.clone(),
        ctx.dispatcher.clone(),
    );
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let started_at = Local::now();
        // Disabled or deleted meanwhile: nothing more runs.
        let gone = || !dispatcher.rules().iter().any(|r| r.id == rule.id);
        let mut steps = vec![];
        let mut failure = None;
        for (node_id, script, timeout_secs) in &scripts {
            if gone() {
                break;
            }
            // A panic in the runner is a failed script, not a lost `on_done`.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runner.run(
                    script,
                    None,
                    &rule.name,
                    Duration::from_secs(u64::from(*timeout_secs)),
                )
            }))
            .unwrap_or_else(|_| Err("Le script a échoué : erreur interne.".into()));
            failure = result.err();
            steps.push(StepRecord {
                action: Action::RunScript {
                    script: String::new(),
                    timeout_secs: 0,
                }
                .kind()
                .into(),
                input: PathBuf::new(),
                output: None,
                error: failure.clone(),
                node_id: Some(node_id.clone()),
                ..Default::default()
            });
            if failure.is_some() {
                break;
            }
        }
        if !steps.is_empty() {
            let report = RunReport {
                rule_id: rule.id,
                rule_name: rule.name.clone(),
                source: PathBuf::new(),
                final_path: None,
                status: if failure.is_some() {
                    RunStatus::Failed
                } else {
                    RunStatus::Success
                },
                error: failure.clone(),
                steps,
                produced: vec![],
                started_at,
                finished_at: Local::now(),
                undo: None,
            };
            let mut inserted = lock(&store).insert_run(&report);
            if inserted.is_err() {
                // The rule may be gone (foreign key): keep the record without it.
                inserted = lock(&store).insert_run(&RunReport {
                    rule_id: None,
                    ..report
                });
            }
            if let Err(e) = inserted {
                tracing::error!("historique : {e}");
            }
        }
        lock(&scripting).remove(&id);
        let skip = if failure.is_some() {
            None
        } else if gone() {
            Some("règle supprimée ou désactivée pendant les scripts")
        } else if cancel_on_input && power.input_idle_secs() <= started.elapsed().as_secs() {
            Some("activité de l'utilisateur pendant les scripts")
        } else {
            None
        };
        match skip {
            Some(why) => {
                tracing::info!(rule = %rule.name, "action système ignorée : {why}");
                if let Some(on_done) = on_done {
                    on_done();
                }
            }
            None if failure.is_some() => {
                if let Some(on_done) = on_done {
                    on_done();
                }
            }
            None => request_power(&power, &dispatcher, id, cancel_on_input, on_done),
        }
    });
}

/// Asks the runner for rule `id`'s power action as the rule stands now (it may have been edited, disabled or
/// deleted since it fired). `on_done` runs when it is over, or at once if there is none or it is refused.
fn request_power(
    power: &PowerRunner,
    dispatcher: &Dispatcher,
    id: i64,
    cancel_on_input: bool,
    on_done: Option<Box<dyn FnOnce() + Send>>,
) {
    let Some((rule, mode, secs)) = dispatcher.live_power(id) else {
        tracing::info!(
            rule = id,
            "pas d'action système : règle supprimée, désactivée ou sans action « Éteindre / Redémarrer / Veille »"
        );
        if let Some(on_done) = on_done {
            on_done();
        }
        return;
    };
    let refused = Arc::new(Mutex::new(on_done));
    let again = refused.clone();
    let done: Box<dyn FnOnce() + Send> = Box::new(move || {
        if let Some(f) = lock(&again).take() {
            f();
        }
    });
    let countdown = Duration::from_secs(u64::from(secs));
    if !power.request_then(&rule, mode, countdown, cancel_on_input, Some(done)) {
        // Refused (another action is pending): the occurrence is lost, a one-off rule is over all the same.
        if let Some(f) = lock(&refused).take() {
            f();
        }
    }
}

/// The files the rule finds in its folders; `None` if there is nothing to go by (told, or logged).
fn files_of(ctx: &SchedulerCtx, rule: &Rule) -> Option<Scan> {
    let (folders, recursive) = rule.trigger.folders();
    match files_in_all(folders, recursive, MAX_FILES) {
        Ok(scan) => {
            for folder in &scan.unreadable {
                tracing::warn!(rule = %rule.name, folder = %folder.display(), "dossier planifié illisible");
            }
            Some(scan)
        }
        Err(e) => {
            tracing::warn!(rule = %rule.name, "dossier planifié ignoré : {e:?}");
            if e == ScanError::TooMany {
                ctx.notifier.notify(
                    &format!("Winflow — {}", rule.name),
                    "Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier.",
                );
            }
            None
        }
    }
}

/// Queues `files` as jobs pinned to rule `id`, created at `now`.
fn enqueue_files(ctx: &SchedulerCtx, files: &[PathBuf], id: i64, held: bool, now: DateTime<Utc>) {
    let arrival = Arrival {
        pinned: Some(id),
        held,
        changed: false,
    };
    for file in files {
        let Ok(meta) = std::fs::metadata(file) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if let Err(e) = lock(&ctx.store).enqueue_arrival(file, &fingerprint(&meta), arrival, now) {
            tracing::error!(file = %file.display(), "file d'attente : {e}");
        }
    }
    ctx.dispatcher.wake();
}

/// One pass over the `AtTime` rules. A time that comes during a pause is a missed one: no system action; the files
/// of a folder rule are held.
pub fn tick(ctx: &SchedulerCtx, now: DateTime<Local>) {
    for rule in ctx.dispatcher.rules() {
        let (
            Some(id),
            Trigger::AtTime {
                time,
                days,
                date,
                folders,
                ..
            },
        ) = (rule.id, &rule.trigger)
        else {
            continue;
        };
        let key = format!("schedule:{id}");
        let stored = lock(&ctx.store).agent_value(&key);
        let last = match stored {
            Ok(Some(v)) => parse_state(&v, &rule.trigger),
            Ok(None) => None,
            Err(e) => {
                tracing::error!(rule = id, "lecture de l'état : {e}");
                continue;
            }
        };
        // First sight: a rule created at 22:05 for 22:00 runs tomorrow, never at once.
        let Some(last) = last else {
            if let Err(e) = lock(&ctx.store).set_agent_value(&key, &state_value(&rule.trigger, now))
            {
                tracing::error!(rule = id, "écriture de l'état : {e}");
            }
            continue;
        };
        let Some(t) = due(&rule.trigger, last, now) else {
            // A one-off folder rule is disabled once its occurrence is past, its jobs are over and its power
            // countdown too: a reload before that would make the dispatcher ignore them (it keeps enabled rules
            // only), and the countdown ends once its rule is no longer live.
            if date.is_some()
                && !folders.is_empty()
                && next_after(time, days, date.as_deref(), last).is_none()
                && ctx.power.pending().is_none()
                && lock(&ctx.store)
                    .active_pinned_jobs(id)
                    .is_ok_and(|n| n == 0)
            {
                disable(&ctx.store, &ctx.dispatcher, id);
            }
            continue;
        };
        // Stored first: a crash during the run does not repeat it.
        if let Err(e) = lock(&ctx.store).set_agent_value(&key, &state_value(&rule.trigger, now)) {
            tracing::error!(rule = id, "écriture de l'état : {e}");
            continue;
        }
        let one_off = date.is_some();
        let paused = ctx.dispatcher.is_paused();
        let missed = paused || (now - t).to_std().is_ok_and(|late| late > MISSED_TOLERANCE);
        if rule.trigger.is_system() {
            if missed {
                tracing::info!(rule = %rule.name, "heure manquée : action système ignorée");
                if one_off {
                    disable(&ctx.store, &ctx.dispatcher, id);
                }
                continue;
            }
            tracing::info!(rule = %rule.name, "heure atteinte : action système");
            let on_done = one_off.then(|| {
                let (store, dispatcher) = (ctx.store.clone(), ctx.dispatcher.clone());
                Box::new(move || disable(&store, &dispatcher, id)) as Box<dyn FnOnce() + Send>
            });
            fire_system(ctx, &rule, false, on_done);
        } else {
            // Spec: a missed folder time runs its files once, never its system action.
            if missed {
                tracing::info!(rule = %rule.name, "heure manquée : dossier planifié, action système ignorée");
            } else {
                tracing::info!(rule = %rule.name, "heure atteinte : dossier planifié");
            }
            let at = Utc::now();
            let Some(scan) = files_of(ctx, &rule) else {
                continue;
            };
            // Part of the work could not be done: no power off after it either.
            let quiet = missed || !scan.unreadable.is_empty();
            ctx.dispatcher.set_missed(id, quiet.then_some(at));
            enqueue_files(ctx, &scan.files, id, paused, at);
            // Nothing to tidy on time still means « then power off »; otherwise the batch's last job asks.
            if !quiet
                && rule.flow.power().is_some()
                && lock(&ctx.store)
                    .active_pinned_jobs(id)
                    .is_ok_and(|n| n == 0)
            {
                request_power(&ctx.power, &ctx.dispatcher, id, false, None);
            }
        }
    }
}

/// Feeds one sample to the tracker of every enabled `Idle` rule; a tracker that fires requests the action.
pub fn idle_tick(trackers: &mut HashMap<i64, IdleTracker>, sample: &Sample, ctx: &SchedulerCtx) {
    let rules = ctx.dispatcher.rules();
    trackers.retain(|id, _| {
        rules
            .iter()
            .any(|r| r.id == Some(*id) && matches!(r.trigger, Trigger::Idle { .. }))
    });
    for rule in rules {
        let (
            Some(id),
            Trigger::Idle {
                minutes,
                max_network_kib_per_s,
                max_cpu_percent,
            },
        ) = (rule.id, &rule.trigger)
        else {
            continue;
        };
        let tracker = trackers.entry(id).or_insert_with(|| {
            IdleTracker::new(*minutes, *max_network_kib_per_s, *max_cpu_percent)
        });
        if tracker.observe(sample) {
            tracing::info!(rule = %rule.name, "machine inactive : action système");
            fire_system(ctx, &rule, true, None);
        }
    }
}

/// Spec: no automatic sleep while an `Idle` rule waits for its quiet period. A tracker that fired waits for new
/// input: Windows may sleep meanwhile (after waking the PC by itself, it would otherwise stay on).
pub fn needs_keep_awake(trackers: &HashMap<i64, IdleTracker>, rules: &[Rule]) -> bool {
    rules.iter().any(|r| {
        matches!(r.trigger, Trigger::Idle { .. })
            && r.id
                .and_then(|id| trackers.get(&id))
                .is_none_or(IdleTracker::armed)
    })
}

fn has_idle_rule(ctx: &SchedulerCtx) -> bool {
    ctx.dispatcher
        .rules()
        .iter()
        .any(|r| matches!(r.trigger, Trigger::Idle { .. }))
}

/// The loop: schedule pass, then idle pass. Never panics on a store or probe error (logged). Holds a
/// `KeepAwake` while an `Idle` rule waits for its quiet period, or while what it started still runs, so the
/// machine does not sleep before the quiet period ends.
pub fn spawn(ctx: Arc<SchedulerCtx>, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut trackers = HashMap::new();
        let mut keep_awake = None;
        loop {
            // No occurrence is consumed during shutdown.
            if stop.is_cancelled() {
                break;
            }
            // The folder scan and the store writes are blocking.
            let pass = ctx.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || tick(&pass, Local::now())).await {
                tracing::error!("planificateur : {e}");
            }
            if ctx.reloaded.swap(false, Ordering::SeqCst) {
                trackers.clear();
            }
            // A pause starts the quiet period over, and lets the PC sleep.
            let paused = ctx.dispatcher.is_paused();
            if paused {
                trackers.clear();
            }
            let idle_rule = !paused && has_idle_rule(&ctx);
            if idle_rule {
                match winflow_platform::sample() {
                    Ok(sample) => idle_tick(&mut trackers, &sample, &ctx),
                    Err(e) => tracing::warn!("mesure d'inactivité : {e}"),
                }
            }
            // Scripts or a countdown under way: no sleep under them either.
            let busy = !lock(&ctx.scripting).is_empty() || ctx.power.pending().is_some();
            if idle_rule && (busy || needs_keep_awake(&trackers, &ctx.dispatcher.rules())) {
                keep_awake.get_or_insert_with(winflow_platform::KeepAwake::new);
            } else {
                keep_awake = None;
            }
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(EVERY) => {}
            }
        }
    })
}
