//! The pause: rules suspended for a while, or until someone resumes. What arrives meanwhile is held in the queue,
//! and waits for a decision once the pause is over: hand it to the rules, or leave it alone.

use crate::dispatcher::Dispatcher;
use crate::power::PowerRunner;
use chrono::{DateTime, Local, SecondsFormat, TimeDelta, Utc};
use std::sync::{Arc, Mutex, MutexGuard};
use winflow_core::notifier::Notifier;
use winflow_ipc::PauseInfo;
use winflow_store::Store;

pub const RESUMED_TITLE: &str = "Winflow — fin de la pause";
pub const ERR_DURATION: &str = "Durée de pause invalide.";
/// Holds a [`PauseInfo`] as JSON; empty: no pause. It outlives the agent.
const KEY: &str = "pause";
/// Between two looks at the held files.
const LOOK_EVERY: TimeDelta = TimeDelta::seconds(5);
/// A week.
const MAX_MINUTES: u32 = 7 * 24 * 60;

/// What the tray icon shows; it lives on its own thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayPause {
    pub pause: Option<PauseInfo>,
    pub held: usize,
}

pub static TRAY_PAUSE: Mutex<TrayPause> = Mutex::new(TrayPause {
    pause: None,
    held: 0,
});

pub struct Pauser {
    store: Arc<Mutex<Store>>,
    dispatcher: Arc<Dispatcher>,
    power: Arc<PowerRunner>,
    notifier: Arc<dyn Notifier>,
    state: Mutex<Option<PauseInfo>>,
    held: Mutex<Held>,
}

/// What the last look at the held files gave.
#[derive(Default)]
struct Held {
    count: usize,
    looked: Option<DateTime<Utc>>,
    gone: Vec<i64>,
    /// A pause just ended (by itself?): to be told with the count.
    to_tell: Option<bool>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn end_of(pause: &PauseInfo) -> Option<DateTime<Utc>> {
    let until = DateTime::parse_from_rfc3339(pause.until.as_deref()?).ok()?;
    Some(until.with_timezone(&Utc))
}

/// « en pause jusqu'à 15:30 »; with the day when it is not today.
pub fn pause_label(pause: &PauseInfo, now: DateTime<Local>) -> String {
    match end_of(pause).map(|end| end.with_timezone(&Local)) {
        Some(end) if end.date_naive() == now.date_naive() => {
            format!("en pause jusqu'à {}", end.format("%H:%M"))
        }
        Some(end) => format!("en pause jusqu'au {}", end.format("%d/%m à %H:%M")),
        None => "en pause".into(),
    }
}

impl Pauser {
    /// Takes up the pause the last agent left, even one that ended meanwhile: what the catch-up finds may have
    /// arrived during it, so it is held too. [`Pauser::tick`] then ends it.
    pub fn new(
        store: Arc<Mutex<Store>>,
        dispatcher: Arc<Dispatcher>,
        power: Arc<PowerRunner>,
        notifier: Arc<dyn Notifier>,
    ) -> Pauser {
        let saved = lock(&store).agent_value(KEY).unwrap_or_else(|e| {
            tracing::error!("lecture de la pause : {e}");
            None
        });
        let pause = saved.and_then(|json| serde_json::from_str(&json).ok());
        dispatcher.set_paused(pause.is_some());
        Pauser {
            store,
            dispatcher,
            power,
            notifier,
            state: Mutex::new(pause),
            held: Mutex::default(),
        }
    }

    /// Suspends the rules, or changes the length of the pause. A pending system action is cancelled.
    pub fn pause(&self, minutes: Option<u32>, now: DateTime<Utc>) -> Result<(), String> {
        if minutes.is_some_and(|m| !(1..=MAX_MINUTES).contains(&m)) {
            return Err(ERR_DURATION.into());
        }
        let until = minutes.map(|m| now + TimeDelta::minutes(m.into()));
        let pause = PauseInfo {
            until: until.map(|t| {
                t.with_timezone(&Local)
                    .to_rfc3339_opts(SecondsFormat::Secs, false)
            }),
        };
        let mut state = lock(&self.state);
        let json = serde_json::to_string(&pause).map_err(|e| e.to_string())?;
        lock(&self.store)
            .set_agent_value(KEY, &json)
            .map_err(|e| e.to_string())?;
        tracing::info!(until = pause.until.as_deref().unwrap_or("reprise"), "pause");
        *state = Some(pause);
        self.dispatcher.set_paused(true);
        self.power.cancel();
        drop(state);
        self.publish();
        Ok(())
    }

    /// Ends the pause, if any. `by_itself`: its time is up, nobody asked. The next [`Pauser::tick`] tells what is
    /// waiting: looking for the files can be slow.
    pub fn resume(&self, by_itself: bool, now: DateTime<Utc>) -> Result<(), String> {
        let mut state = lock(&self.state);
        let Some(pause) = state.as_ref() else {
            return Ok(());
        };
        let end = end_of(pause).map_or(now, |end| end.min(now));
        lock(&self.store)
            .set_agent_value(KEY, "")
            .map_err(|e| e.to_string())?;
        *state = None;
        lock(&self.held).to_tell = Some(by_itself);
        self.dispatcher.resume_from(end);
        drop(state);
        tracing::info!(by_itself, "fin de la pause");
        self.publish();
        Ok(())
    }

    /// Hands the held files to the rules, or leaves them alone for good.
    pub fn decide(&self, process: bool) -> Result<(), String> {
        {
            let store = lock(&self.store);
            let held = store.held_jobs().map_err(|e| e.to_string())?;
            let ids: Vec<i64> = held.into_iter().map(|(id, _)| id).collect();
            store
                .decide_held(&ids, process, Utc::now())
                .map_err(|e| e.to_string())?;
            tracing::info!(
                files = ids.len(),
                process,
                "fichiers arrivés pendant la pause"
            );
        }
        lock(&self.held).count = 0;
        self.dispatcher.wake();
        self.publish();
        Ok(())
    }

    pub fn info(&self) -> Option<PauseInfo> {
        lock(&self.state).clone()
    }

    /// Files waiting for a decision, as last counted: never touches the disk, so an agent always answers.
    pub fn held(&self) -> usize {
        lock(&self.held).count
    }

    /// Ends a pause whose time is up, counts the held files, and tells about them after a pause. Called every
    /// second, off the async threads: a file on an unreachable share takes seconds to look up.
    pub fn tick(&self, now: DateTime<Utc>) {
        if self
            .info()
            .is_some_and(|p| end_of(&p).is_some_and(|end| end <= now))
        {
            if let Err(e) = self.resume(true, now) {
                tracing::error!("fin de la pause : {e}");
            }
        }
        let due = {
            let held = lock(&self.held);
            held.to_tell.is_some() || held.looked.is_none_or(|at| (now - at).abs() >= LOOK_EVERY)
        };
        if due {
            self.look(now);
        }
        self.publish();
    }

    /// Counts the held files still there, and forgets those gone twice in a row (a program that saves by renaming
    /// takes its file away for an instant). On a drive that is unplugged for now, they count.
    fn look(&self, now: DateTime<Utc>) {
        let jobs = match lock(&self.store).held_jobs() {
            Ok(jobs) => jobs,
            Err(e) => return tracing::error!("fichiers arrivés pendant la pause : {e}"),
        };
        let gone: Vec<i64> = jobs
            .iter()
            .filter(|(_, path)| !path.exists() && path.parent().is_none_or(|dir| dir.exists()))
            .map(|(id, _)| *id)
            .collect();
        let paused = self.info().is_some();
        let (to_tell, forget) = {
            let mut held = lock(&self.held);
            let forget: Vec<i64> = gone
                .iter()
                .copied()
                .filter(|id| held.gone.contains(id))
                .collect();
            // A scheduled time that came during the pause may be seen only after it, on waking up.
            let none_yet = held.looked.is_some() && held.count == 0;
            held.count = jobs.len() - gone.len();
            let late = (!paused && none_yet && held.count > 0).then_some(false);
            held.gone = gone;
            held.looked = Some(now);
            (held.to_tell.take().or(late), forget)
        };
        if let Err(e) = lock(&self.store).forget_held(&forget) {
            tracing::error!("fichiers arrivés pendant la pause : {e}");
        }
        match (to_tell, self.held()) {
            (None, _) | (Some(false), 0) => {}
            (Some(true), 0) => self
                .notifier
                .notify(RESUMED_TITLE, "Les règles s'appliquent de nouveau."),
            (Some(_), n) => self.notifier.notify(
                RESUMED_TITLE,
                &format!(
                    "{n} fichier(s) arrivé(s) pendant la pause : ouvrez Winflow ou son icône pour les traiter ou les ignorer."
                ),
            ),
        }
    }

    fn publish(&self) {
        let pause = self.info();
        // During a pause there is nothing to decide yet.
        let held = if pause.is_some() { 0 } else { self.held() };
        *lock(&TRAY_PAUSE) = TrayPause { pause, held };
    }
}
