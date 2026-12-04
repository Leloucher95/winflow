//! Scheduled (`AtTime`) and idle (`Idle`) triggers (spec « Déclencheurs planifiés »): one loop wakes every
//! [`EVERY`], runs the rules that are due, and feeds the idle trackers.

use crate::dispatcher::Dispatcher;
use crate::power::PowerRunner;
use chrono::{DateTime, Local, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use winflow_core::paths::fingerprint;
use winflow_core::scan::files_in;
use winflow_core::schedule::{due, IdleTracker, Sample, MISSED_TOLERANCE};
use winflow_core::{Action, Rule, Trigger};
use winflow_store::Store;

/// Between two passes.
const EVERY: Duration = Duration::from_secs(10);
/// Same cap as « Exécuter maintenant ».
const MAX_FILES: usize = 1000;

pub struct SchedulerCtx {
    pub store: Arc<Mutex<Store>>,
    pub dispatcher: Arc<Dispatcher>,
    pub power: Arc<PowerRunner>,
    /// Set by a reload: the idle trackers start over (their parameters may have changed).
    pub reloaded: AtomicBool,
}

impl SchedulerCtx {
    pub fn new(
        store: Arc<Mutex<Store>>,
        dispatcher: Arc<Dispatcher>,
        power: Arc<PowerRunner>,
    ) -> SchedulerCtx {
        SchedulerCtx {
            store,
            dispatcher,
            power,
            reloaded: AtomicBool::new(false),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn disable(store: &Mutex<Store>, id: i64) {
    if let Err(e) = lock(store).set_enabled(id, false) {
        tracing::error!(rule = id, "désactivation de la règle ponctuelle : {e}");
    }
}

/// The rule's last `Power` action (the only system action for now).
fn power_action(rule: &Rule) -> Option<(winflow_core::PowerMode, u32)> {
    rule.actions.iter().rev().find_map(|a| match a {
        Action::Power {
            mode,
            countdown_secs,
        } => Some((*mode, *countdown_secs)),
        _ => None,
    })
}

/// Asks the runner for the rule's power action. `on_done` runs when it is over, or at once if refused.
fn request_power(
    ctx: &SchedulerCtx,
    rule: &Rule,
    cancel_on_input: bool,
    on_done: Option<Box<dyn FnOnce() + Send>>,
) {
    let Some((mode, secs)) = power_action(rule) else {
        tracing::warn!(rule = %rule.name, "règle système sans action « Éteindre / Redémarrer / Veille » : rien à faire");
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
    if !ctx
        .power
        .request_then(rule, mode, countdown, cancel_on_input, Some(done))
    {
        // Refused (another action is pending): the occurrence is lost, a one-off rule is over all the same.
        if let Some(f) = lock(&refused).take() {
            f();
        }
    }
}

/// Queues the files of the rule's folder as jobs pinned to it.
fn enqueue_folder(ctx: &SchedulerCtx, rule: &Rule, id: i64) {
    let Some((folder, recursive)) = rule.trigger.folder() else {
        return;
    };
    let files = match files_in(folder, recursive, MAX_FILES) {
        Ok(files) => files,
        Err(e) => {
            tracing::warn!(rule = %rule.name, "dossier planifié ignoré : {e:?}");
            return;
        }
    };
    let now = Utc::now();
    for file in files {
        let Ok(meta) = std::fs::metadata(&file) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if let Err(e) = lock(&ctx.store).enqueue_pinned_job(&file, &fingerprint(&meta), id, now) {
            tracing::error!(file = %file.display(), "file d'attente : {e}");
        }
    }
    ctx.dispatcher.wake();
}

/// One pass over the `AtTime` rules.
pub fn tick(ctx: &SchedulerCtx, now: DateTime<Local>) {
    for rule in ctx.dispatcher.rules() {
        let (Some(id), Trigger::AtTime { date, .. }) = (rule.id, &rule.trigger) else {
            continue;
        };
        let key = format!("schedule:{id}");
        let stored = lock(&ctx.store).agent_value(&key);
        let last = match stored {
            Ok(Some(v)) => DateTime::parse_from_rfc3339(&v)
                .ok()
                .map(|t| t.with_timezone(&Local)),
            Ok(None) => None,
            Err(e) => {
                tracing::error!(rule = id, "lecture de l'état : {e}");
                continue;
            }
        };
        // First sight: a rule created at 22:05 for 22:00 runs tomorrow, never at once.
        let Some(last) = last else {
            if let Err(e) = lock(&ctx.store).set_agent_value(&key, &now.to_rfc3339()) {
                tracing::error!(rule = id, "écriture de l'état : {e}");
            }
            continue;
        };
        let Some(t) = due(&rule.trigger, last, now) else {
            continue;
        };
        // Stored first: a crash during the run does not repeat it.
        if let Err(e) = lock(&ctx.store).set_agent_value(&key, &now.to_rfc3339()) {
            tracing::error!(rule = id, "écriture de l'état : {e}");
            continue;
        }
        let one_off = date.is_some();
        if rule.trigger.is_system() {
            if (now - t).to_std().is_ok_and(|late| late > MISSED_TOLERANCE) {
                tracing::info!(rule = %rule.name, "heure manquée : action système ignorée");
                if one_off {
                    disable(&ctx.store, id);
                }
                continue;
            }
            tracing::info!(rule = %rule.name, "heure atteinte : action système");
            let on_done = one_off.then(|| {
                let store = ctx.store.clone();
                Box::new(move || disable(&store, id)) as Box<dyn FnOnce() + Send>
            });
            request_power(ctx, &rule, false, on_done);
        } else {
            tracing::info!(rule = %rule.name, "heure atteinte : dossier planifié");
            enqueue_folder(ctx, &rule, id);
            if one_off {
                disable(&ctx.store, id);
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
            request_power(ctx, &rule, true, None);
        }
    }
}

fn has_idle_rule(ctx: &SchedulerCtx) -> bool {
    ctx.dispatcher
        .rules()
        .iter()
        .any(|r| matches!(r.trigger, Trigger::Idle { .. }))
}

/// The loop: schedule pass, then idle pass. Never panics on a store or probe error (logged). Holds a
/// `KeepAwake` while an `Idle` rule is enabled, so the machine does not sleep before the quiet period ends.
pub fn spawn(ctx: Arc<SchedulerCtx>, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut trackers = HashMap::new();
        let mut keep_awake = None;
        loop {
            // shortcut: runs on an async thread; the pass is short (a store read, a folder scan only when due).
            tick(&ctx, Local::now());
            if ctx.reloaded.swap(false, Ordering::SeqCst) {
                trackers.clear();
            }
            if has_idle_rule(&ctx) {
                keep_awake.get_or_insert_with(winflow_platform::KeepAwake::new);
                match winflow_platform::sample() {
                    Ok(sample) => idle_tick(&mut trackers, &sample, &ctx),
                    Err(e) => tracing::warn!("mesure d'inactivité : {e}"),
                }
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
