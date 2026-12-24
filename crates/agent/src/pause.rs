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

    /// Ends the pause, if any. `by_itself`: its time is up, nobody asked.
    pub fn resume(&self, by_itself: bool) -> Result<(), String> {
        let mut state = lock(&self.state);
        if state.is_none() {
            return Ok(());
        }
        lock(&self.store)
            .set_agent_value(KEY, "")
            .map_err(|e| e.to_string())?;
        *state = None;
        self.dispatcher.set_paused(false);
        drop(state);
        tracing::info!(by_itself, "fin de la pause");
        match self.held() {
            0 if by_itself => self
                .notifier
                .notify(RESUMED_TITLE, "Les règles s'appliquent de nouveau."),
            0 => {}
            n => self.notifier.notify(
                RESUMED_TITLE,
                &format!(
                    "{n} fichier(s) arrivé(s) pendant la pause : ouvrez Winflow ou son icône pour les traiter ou les ignorer."
                ),
            ),
        }
        self.publish();
        Ok(())
    }

    /// Hands the held files to the rules, or leaves them alone for good.
    pub fn decide(&self, process: bool) -> Result<(), String> {
        {
            let store = lock(&self.store);
            let ids: Vec<i64> = store
                .held_jobs()
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            store
                .decide_held(&ids, process, Utc::now())
                .map_err(|e| e.to_string())?;
            tracing::info!(
                files = ids.len(),
                process,
                "fichiers arrivés pendant la pause"
            );
        }
        self.dispatcher.wake();
        self.publish();
        Ok(())
    }

    pub fn info(&self) -> Option<PauseInfo> {
        lock(&self.state).clone()
    }

    /// Held files still there: those sorted by hand during the pause ask for nothing. On a drive that is unplugged
    /// for now, they still count.
    pub fn held(&self) -> usize {
        let held = lock(&self.store).held_jobs();
        held.unwrap_or_default()
            .iter()
            .filter(|(_, path)| path.exists() || path.parent().is_some_and(|dir| !dir.exists()))
            .count()
    }

    /// Ends a pause whose time is up; once it is over, forgets held files that are all gone. Called every second.
    pub fn tick(&self, now: DateTime<Utc>) {
        let pause = self.info();
        match &pause {
            Some(p) if end_of(p).is_some_and(|end| end <= now) => {
                if let Err(e) = self.resume(true) {
                    tracing::error!("fin de la pause : {e}");
                }
            }
            Some(_) => {}
            None => {
                let any = lock(&self.store).held_jobs().is_ok_and(|h| !h.is_empty());
                if any && self.held() == 0 {
                    // Handed over: each one ends as any file that went away.
                    if let Err(e) = self.decide(true) {
                        tracing::error!("fichiers arrivés pendant la pause : {e}");
                    }
                }
            }
        }
        self.publish();
    }

    fn publish(&self) {
        let pause = self.info();
        // During a pause there is nothing to decide yet.
        let held = if pause.is_some() { 0 } else { self.held() };
        *lock(&TRAY_PAUSE) = TrayPause { pause, held };
    }
}
