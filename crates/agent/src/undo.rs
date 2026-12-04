//! « Annuler une exécution » on the agent side: checks, then the file work, then the mark in the history.

use crate::dispatcher::Dispatcher;
use chrono::Utc;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use winflow_core::undo::{apply, check, plan, UndoOp};
use winflow_store::Store;

const CANNOT: &str = "Cette exécution ne peut pas être annulée.";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Undoes run `run_id`. Blocking (file I/O): call it from `spawn_blocking`. `Err` is the user-facing message.
pub fn undo_run(store: &Mutex<Store>, dispatcher: &Dispatcher, run_id: i64) -> Result<(), String> {
    let loaded = lock(store).run_undo(run_id).map_err(|e| e.to_string())?;
    let Some((steps, data, undone_at)) = loaded else {
        return Err(CANNOT.into());
    };
    if undone_at.is_some() {
        return Err("Exécution déjà annulée.".into());
    }
    let ops = plan(&steps, &data);
    if ops.is_empty() {
        return Err(CANNOT.into());
    }
    let paths: Vec<PathBuf> = ops
        .iter()
        .flat_map(|op| match op {
            UndoOp::Restore { from, to } => vec![from.clone(), to.clone()],
            UndoOp::Trash { path, .. } => vec![path.clone()],
        })
        .collect();
    if lock(store)
        .has_active_job_on(&paths)
        .map_err(|e| e.to_string())?
    {
        return Err("Un traitement est en cours sur ce fichier.".into());
    }
    check(&ops, &data)?;
    apply(&ops, &winflow_platform::move_to_recycle_bin, &|p| {
        dispatcher.record_write(p)
    })
    .map_err(|(n, e)| format!("Annulation interrompue après {n} opération(s) : {e}"))?;
    lock(store)
        .mark_run_undone(run_id, Utc::now())
        .map_err(|e| e.to_string())
}
