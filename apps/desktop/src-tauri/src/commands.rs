//! Tauri commands. The logic lives in `*_impl` functions, testable without a Tauri runtime.
//! Saving never depends on the agent: the database is the source of truth, `Reload` is best effort.

use crate::agent_process::{agent_exe_path, spawn_detached};
use chrono::{DateTime, Local, Utc};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::State;
use winflow_core::paths::fingerprint;
use winflow_core::paths::sanitize_file_stem;
use winflow_core::scan::{files_in_all, RunNowPreview, RunNowResult, ScanError};
use winflow_core::simulate::Simulation;
use winflow_core::template::{render, TemplateContext};
use winflow_core::Rule;
use winflow_ipc::{AgentStatus, IpcError, Request, Response};
use winflow_store::{Enqueued, JobRow, LastRun, RunRow, Store, StoreError};

pub struct AppState {
    pub store: Mutex<Store>,
}

fn store_error(e: StoreError) -> String {
    // `Invalid` displays its messages joined by "\n".
    e.to_string()
}

pub fn list_jobs_impl(store: &Store) -> Result<Vec<JobRow>, String> {
    store.list_active_jobs().map_err(store_error)
}

/// « Réessayer » on a failed or dead job (spec §6.6.8); the error is the French message from the store.
pub fn retry_job_impl(store: &Store, job_id: i64, now: DateTime<Utc>) -> Result<(), String> {
    store.retry_job(job_id, now).map_err(store_error)
}

/// An agent of another version could not read the saved rule and would go on with the old ones.
fn refuse_outdated(agent: Option<AgentStatus>) -> Result<(), String> {
    match agent {
        Some(a) if a.version != env!("CARGO_PKG_VERSION") => {
            Err("L'agent se met à jour : réessayez dans quelques secondes.".into())
        }
        _ => Ok(()),
    }
}

pub fn save_rule_impl(store: &Store, rule: Rule) -> Result<Rule, String> {
    store.save_rule(&rule).map_err(store_error)
}

/// Full file name (extension kept) that `Rename { template }` would give `sample_file_name`.
pub fn preview_template_impl(
    template: &str,
    sample_file_name: &str,
    now: DateTime<Local>,
) -> Result<String, String> {
    let sample = Path::new(sample_file_name);
    let stem = sample
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = sample.extension().map(|e| e.to_string_lossy().into_owned());
    let ctx = TemplateContext {
        stem,
        ext: ext.clone(),
        now,
        modified: now,
    };
    let rendered = render(template, &ctx).map_err(|e| e.to_string())?;
    let stem = sanitize_file_stem(&rendered);
    Ok(match ext {
        Some(ext) => format!("{stem}.{ext}"),
        None => stem,
    })
}

/// Dry run of `rule` on `file` (spec §6.5). The rule is normalized and validated first.
pub fn simulate_rule_impl(
    rule: Rule,
    file: &Path,
    now: DateTime<Local>,
) -> Result<Simulation, String> {
    let rule = rule.normalized();
    rule.validate().map_err(|errors| errors.join("\n"))?;
    if !file.is_file() {
        return Err("Fichier introuvable.".into());
    }
    Ok(winflow_core::simulate::simulate_rule(&rule, file, now))
}

/// `async`: off the window's thread, a file or an archive may be slow to read.
#[tauri::command(async, rename_all = "camelCase")]
pub fn simulate_rule(rule: Rule, file: String) -> Result<Simulation, String> {
    simulate_rule_impl(rule, Path::new(&file), Local::now())
}

/// Most files « Exécuter maintenant » will look at in one folder.
pub const RUN_NOW_MAX_FILES: usize = 1000;

/// The enabled rule `rule_id`, or the French message explaining why it cannot be run now.
fn runnable_rule(store: &Store, rule_id: i64) -> Result<Rule, String> {
    let rule = store
        .get_rule(rule_id)
        .map_err(store_error)?
        .ok_or("Règle introuvable.")?;
    if !rule.enabled {
        return Err("Activez la règle pour l'exécuter.".into());
    }
    Ok(rule.normalized())
}

/// Files already in the watched folder that `rule_id` would handle, in scan order.
#[cfg(test)]
pub fn preview_run_now_impl(
    store: &Store,
    rule_id: i64,
    now: DateTime<Local>,
) -> Result<RunNowPreview, String> {
    scan_and_simulate(&runnable_rule(store, rule_id)?, now)
}

/// The folder scan and the simulations, without the store (the command releases its lock before this).
fn scan_and_simulate(rule: &Rule, now: DateTime<Local>) -> Result<RunNowPreview, String> {
    let (folders, recursive) = rule.trigger.folders();
    if folders.is_empty() {
        return Err("Cette règle ne porte sur aucun dossier.".into());
    }
    let scan = files_in_all(folders, recursive, RUN_NOW_MAX_FILES).map_err(|e| match e {
        ScanError::TooMany => format!(
            "Plus de {RUN_NOW_MAX_FILES} fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier."
        ),
        ScanError::Unreadable(e) => format!("Dossier surveillé illisible : {e}"),
    })?;
    let mut matched = vec![];
    let mut unmatched = 0u32;
    for file in scan.files {
        let sim = winflow_core::simulate::simulate_rule(rule, &file, now);
        // Unreadable for now: shown with its error, and the agent tries again.
        if sim.matched || sim.error.is_some() {
            matched.push(sim);
        } else {
            unmatched += 1;
        }
    }
    Ok(RunNowPreview {
        matched,
        unmatched,
        unreadable: scan.unreadable,
    })
}

/// Queues `files` as jobs pinned to `rule_id`; vanished, already queued or already processed files are skipped.
pub fn run_now_impl(
    store: &Store,
    rule_id: i64,
    files: Vec<PathBuf>,
    now: DateTime<Utc>,
) -> Result<RunNowResult, String> {
    runnable_rule(store, rule_id)?;
    let mut result = RunNowResult {
        enqueued: 0,
        skipped: 0,
    };
    for file in files {
        match std::fs::metadata(&file) {
            Ok(meta) if meta.is_file() => {
                match store
                    .enqueue_pinned_job(&file, &fingerprint(&meta), rule_id, now)
                    .map_err(store_error)?
                {
                    Enqueued::New(_) => result.enqueued += 1,
                    Enqueued::AlreadyActive | Enqueued::AlreadyProcessed => result.skipped += 1,
                }
            }
            _ => result.skipped += 1,
        }
    }
    Ok(result)
}

fn with_store<T>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&Store) -> Result<T, String>,
) -> Result<T, String> {
    let store = state
        .store
        .lock()
        .map_err(|_| "Base de données indisponible.".to_string())?;
    f(&store)
}

/// Asks the agent to re-read the rules; ignored when the agent is not running.
fn reload_agent_in_background() {
    tauri::async_runtime::spawn(async {
        if let Err(e) = winflow_ipc::request(&Request::Reload).await {
            if !matches!(e, winflow_ipc::IpcError::Unavailable) {
                eprintln!("reload: {e}");
            }
        }
    });
}

#[tauri::command]
pub fn list_rules(state: State<'_, AppState>) -> Result<Vec<Rule>, String> {
    with_store(&state, |s| s.list_rules().map_err(store_error))
}

#[tauri::command]
pub async fn save_rule(state: State<'_, AppState>, rule: Rule) -> Result<Rule, String> {
    refuse_outdated(agent_status().await)?;
    let saved = with_store(&state, |s| save_rule_impl(s, rule))?;
    reload_agent_in_background();
    Ok(saved)
}

#[tauri::command]
pub fn delete_rule(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_store(&state, |s| s.delete_rule(id).map_err(store_error))?;
    reload_agent_in_background();
    Ok(())
}

#[tauri::command]
pub fn set_rule_enabled(state: State<'_, AppState>, id: i64, enabled: bool) -> Result<(), String> {
    with_store(&state, |s| s.set_enabled(id, enabled).map_err(store_error))?;
    reload_agent_in_background();
    Ok(())
}

#[tauri::command]
pub fn list_runs(state: State<'_, AppState>, limit: u32) -> Result<Vec<RunRow>, String> {
    with_store(&state, |s| s.list_runs(limit).map_err(store_error))
}

#[tauri::command]
pub fn last_runs(state: State<'_, AppState>) -> Result<Vec<LastRun>, String> {
    with_store(&state, |s| s.last_runs().map_err(store_error))
}

#[tauri::command]
pub fn list_jobs(state: State<'_, AppState>) -> Result<Vec<JobRow>, String> {
    with_store(&state, list_jobs_impl)
}

#[tauri::command(rename_all = "camelCase")]
pub fn retry_job(state: State<'_, AppState>, job_id: i64) -> Result<(), String> {
    with_store(&state, |s| retry_job_impl(s, job_id, Utc::now()))
}

#[tauri::command(async, rename_all = "camelCase")]
pub fn preview_run_now(state: State<'_, AppState>, rule_id: i64) -> Result<RunNowPreview, String> {
    // The store lock is held only to read the rule, not during the scan and the simulations.
    let rule = with_store(&state, |s| runnable_rule(s, rule_id))?;
    scan_and_simulate(&rule, Local::now())
}

#[tauri::command(rename_all = "camelCase")]
pub fn run_now(
    state: State<'_, AppState>,
    rule_id: i64,
    files: Vec<String>,
) -> Result<RunNowResult, String> {
    let files = files.into_iter().map(PathBuf::from).collect();
    with_store(&state, |s| run_now_impl(s, rule_id, files, Utc::now()))
}

#[tauri::command]
pub async fn agent_status() -> Option<AgentStatus> {
    match winflow_ipc::request(&Request::Status).await {
        Ok(Response::Status(status)) => Some(status),
        _ => None,
    }
}

fn undo_result(r: Result<Response, IpcError>) -> Result<(), String> {
    match r {
        Ok(Response::Error { message }) => Err(message),
        Ok(_) => Ok(()),
        Err(IpcError::Unavailable) => Err("Démarrez l'agent pour annuler.".into()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn undo_run(run_id: i64) -> Result<(), String> {
    let req = Request::UndoRun { run_id };
    undo_result(winflow_ipc::request_with_timeout(&req, std::time::Duration::from_secs(60)).await)
}

#[tauri::command]
pub async fn pause_agent(minutes: Option<u32>) -> Result<(), String> {
    agent_answer(&Request::Pause { minutes }).await
}

#[tauri::command]
pub async fn resume_agent() -> Result<(), String> {
    agent_answer(&Request::Resume).await
}

#[tauri::command]
pub async fn decide_held(process: bool) -> Result<(), String> {
    agent_answer(&Request::DecideHeld { process }).await
}

/// The agent's own message is shown as is.
async fn agent_answer(request: &Request) -> Result<(), String> {
    match winflow_ipc::request(request).await {
        Ok(Response::Error { message }) => Err(message),
        Ok(_) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub async fn cancel_power() -> Result<(), String> {
    // The agent's own message (« Aucune action système en attente. ») is shown as is.
    undo_result(winflow_ipc::request(&Request::CancelPower).await)
}

#[tauri::command]
pub fn start_agent() -> Result<(), String> {
    spawn_detached(&agent_exe_path()).map_err(|e| format!("Impossible de démarrer l'agent : {e}"))
}

/// Toast shown when the UI sees a running agent stop (killed, crashed). The agent itself cannot announce it.
#[tauri::command]
pub fn notify_agent_stopped() {
    use winflow_core::notifier::Notifier;
    let notifier = if cfg!(debug_assertions) {
        winflow_platform::ToastNotifier::development()
    } else {
        winflow_platform::ToastNotifier {
            app_id: winflow_platform::ToastNotifier::INSTALLED_APP_ID.to_string(),
        }
    };
    notifier.notify(
        "Winflow — agent arrêté",
        "Les règles ne s'appliquent plus. Ouvrez Winflow et cliquez sur « Démarrer ».",
    );
}

#[tauri::command]
pub fn get_autostart() -> Result<bool, String> {
    winflow_platform::is_autostart_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    winflow_platform::set_autostart(enabled, &agent_exe_path()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn preview_template(template: String, sample_file_name: String) -> Result<String, String> {
    preview_template_impl(&template, &sample_file_name, Local::now())
}

#[tauri::command]
pub fn converter_name() -> Option<String> {
    winflow_platform::detect_converter().map(|c| c.name().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};
    use winflow_core::{Action, MatchMode, Rule, RuleV1, Trigger};
    use winflow_store::Store;

    #[test]
    fn undo_result_maps_responses_and_errors() {
        assert_eq!(undo_result(Ok(Response::Ok)), Ok(()));
        assert_eq!(
            undo_result(Ok(Response::Error {
                message: "Exécution déjà annulée.".into()
            })),
            Err("Exécution déjà annulée.".to_string())
        );
        assert_eq!(
            undo_result(Err(IpcError::Unavailable)),
            Err("Démarrez l'agent pour annuler.".to_string())
        );
        assert_eq!(
            undo_result(Err(IpcError::Timeout)),
            Err(IpcError::Timeout.to_string())
        );
    }

    fn status(version: &str) -> AgentStatus {
        AgentStatus {
            version: version.into(),
            pid: 1,
            started_at: String::new(),
            active_rules: 0,
            watched_folders: vec![],
            pending_power: None,
            pause: None,
            held_files: 0,
        }
    }

    #[test]
    fn save_is_refused_while_the_agent_is_outdated() {
        assert_eq!(refuse_outdated(None), Ok(()));
        assert_eq!(
            refuse_outdated(Some(status(env!("CARGO_PKG_VERSION")))),
            Ok(())
        );
        assert_eq!(
            refuse_outdated(Some(status("0.0.1"))).unwrap_err(),
            "L'agent se met à jour : réessayez dans quelques secondes."
        );
    }

    fn rule(name: &str) -> Rule {
        RuleV1 {
            id: None,
            name: name.into(),
            enabled: true,
            trigger: Trigger::FileAppeared {
                folders: vec![std::env::temp_dir().join("entree")],
                recursive: false,
                changes: false,
                replace: false,
            },
            match_mode: MatchMode::All,
            conditions: vec![],
            actions: vec![Action::Move {
                destination: std::env::temp_dir().join("classes"),
            }],
        }
        .into()
    }

    #[test]
    fn preview_keeps_original_extension() {
        let now = Local.with_ymd_and_hms(2026, 3, 5, 0, 0, 0).unwrap();
        assert_eq!(
            preview_template_impl("{date}_{name}", "scan.PDF", now).unwrap(),
            "2026-03-05_scan.PDF"
        );
        assert_eq!(
            preview_template_impl("{date:%d/%m}", "a.txt", now).unwrap(),
            "05_03.txt"
        );
        assert!(preview_template_impl("{nope}", "a.txt", now)
            .unwrap_err()
            .contains("jeton inconnu"));
    }

    #[test]
    fn save_rule_returns_validation_messages() {
        let store = Store::open_in_memory().unwrap();
        let err = save_rule_impl(&store, rule("")).unwrap_err();
        assert!(err.contains("Le nom de la règle est obligatoire."), "{err}");
    }

    #[test]
    fn save_rule_succeeds_when_agent_is_down() {
        let store = Store::open_in_memory().unwrap();
        let saved = save_rule_impl(&store, rule("Factures")).unwrap();
        assert!(saved.id.is_some());
    }

    #[test]
    fn simulate_rejects_invalid_rule() {
        let file = std::env::temp_dir().join("winflow-sim-invalid.pdf");
        std::fs::write(&file, "x").unwrap();
        let err = simulate_rule_impl(rule(""), &file, Local::now()).unwrap_err();
        assert!(err.contains("Le nom de la règle est obligatoire."), "{err}");
    }

    #[test]
    fn simulate_missing_file() {
        let missing = std::env::temp_dir().join("winflow-absent-7f3a.pdf");
        assert_eq!(
            simulate_rule_impl(rule("Factures"), &missing, Local::now()).unwrap_err(),
            "Fichier introuvable."
        );
    }

    #[test]
    fn retry_job_reports_already_queued() {
        use winflow_core::engine::{RunReport, RunStatus};
        use winflow_store::{Enqueued, JobEnd};

        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        let path = Path::new("a.txt");
        let Enqueued::New(dead) = store.enqueue_job(path, "f", now).unwrap() else {
            panic!("expected a new job");
        };
        store.claim_job(dead, "w", now).unwrap().unwrap();
        let at = Local::now();
        let report = RunReport {
            rule_id: None,
            rule_name: "R".into(),
            source: path.to_path_buf(),
            final_path: None,
            status: RunStatus::Failed,
            error: Some("e".into()),
            steps: vec![],
            produced: vec![],
            started_at: at,
            finished_at: at,
            undo: None,
        };
        store
            .finish_job(dead, "w", JobEnd::Dead(&report), now)
            .unwrap();
        assert!(matches!(
            store.enqueue_job(path, "other", now).unwrap(),
            Enqueued::New(_)
        ));
        assert_eq!(
            retry_job_impl(&store, dead, now).unwrap_err(),
            "Ce fichier est déjà en file d'attente."
        );
        assert_eq!(
            retry_job_impl(&store, 9999, now).unwrap_err(),
            "Ce travail ne peut pas être relancé."
        );
        assert_eq!(list_jobs_impl(&store).unwrap().len(), 1);
    }

    fn saved_zip_rule(store: &Store, folder: &Path, enabled: bool) -> Rule {
        let mut r = rule("Zips");
        r.enabled = enabled;
        r.trigger = Trigger::FileAppeared {
            folders: vec![folder.to_path_buf()],
            recursive: false,
            changes: false,
            replace: false,
        };
        let zip = winflow_core::Condition::Extension {
            any_of: vec!["zip".into()],
        };
        let actions = r.flow.actions().map(|(_, a)| a.clone()).collect();
        r.flow = RuleV1::into_flow(&r.trigger, MatchMode::All, vec![zip], actions);
        store.save_rule(&r).unwrap()
    }

    #[test]
    fn preview_lists_matching_files_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), "x").unwrap();
        std::fs::write(dir.path().join("b.txt"), "x").unwrap();
        let store = Store::open_in_memory().unwrap();
        let r = saved_zip_rule(&store, dir.path(), true);
        let preview = preview_run_now_impl(&store, r.id.unwrap(), Local::now()).unwrap();
        assert_eq!(preview.matched.len(), 1);
        assert_eq!(preview.matched[0].file, dir.path().join("a.zip"));
        assert_eq!(preview.unmatched, 1);
    }

    #[test]
    fn preview_refuses_disabled_rule() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let r = saved_zip_rule(&store, dir.path(), false);
        assert_eq!(
            preview_run_now_impl(&store, r.id.unwrap(), Local::now()).unwrap_err(),
            "Activez la règle pour l'exécuter."
        );
        assert_eq!(
            preview_run_now_impl(&store, 9999, Local::now()).unwrap_err(),
            "Règle introuvable."
        );
    }

    #[test]
    fn preview_refuses_too_many_files() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..=RUN_NOW_MAX_FILES {
            std::fs::File::create(dir.path().join(format!("f{i}.zip"))).unwrap();
        }
        let store = Store::open_in_memory().unwrap();
        let r = saved_zip_rule(&store, dir.path(), true);
        assert_eq!(
            preview_run_now_impl(&store, r.id.unwrap(), Local::now()).unwrap_err(),
            "Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier."
        );
    }

    #[test]
    fn run_now_counts_missing_and_active_as_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.zip");
        std::fs::write(&a, "x").unwrap();
        let gone = dir.path().join("gone.zip");
        let store = Store::open_in_memory().unwrap();
        let r = saved_zip_rule(&store, dir.path(), true);
        let id = r.id.unwrap();
        let now = Utc::now();
        let files = vec![a, gone];
        assert_eq!(
            run_now_impl(&store, id, files.clone(), now).unwrap(),
            RunNowResult {
                enqueued: 1,
                skipped: 1
            }
        );
        assert_eq!(
            run_now_impl(&store, id, files, now).unwrap(),
            RunNowResult {
                enqueued: 0,
                skipped: 2
            }
        );
    }

    #[test]
    fn run_now_jobs_are_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.zip");
        std::fs::write(&a, "x").unwrap();
        let store = Store::open_in_memory().unwrap();
        let r = saved_zip_rule(&store, dir.path(), true);
        run_now_impl(&store, r.id.unwrap(), vec![a], Utc::now()).unwrap();
        let rows = store.list_active_jobs().unwrap();
        assert_eq!(rows.len(), 1);
        let job = store.get_job(rows[0].id).unwrap().unwrap();
        assert_eq!(job.pinned_rule_id, r.id);
    }
}
