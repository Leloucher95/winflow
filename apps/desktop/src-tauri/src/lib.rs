mod agent_process;
mod commands;

use commands::AppState;
use std::sync::Mutex;
use winflow_store::{data_dir, default_db_path, Store};

/// First launch: enable autostart. Every launch: start the agent if it does not answer.
fn bootstrap_agent() {
    let marker = data_dir().join(".initialized");
    // A development build must not register target/debug/winflow-agent.exe to run at logon.
    if !marker.exists() && !cfg!(debug_assertions) {
        if let Err(e) = winflow_platform::set_autostart(true, &agent_process::agent_exe_path()) {
            eprintln!("autostart: {e}");
        }
        let _ = std::fs::write(&marker, "");
    }
    tauri::async_runtime::spawn(async {
        if commands::agent_status().await.is_none() {
            if let Err(e) = agent_process::spawn_detached(&agent_process::agent_exe_path()) {
                eprintln!("agent: {e}");
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let dir = data_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("{}: {e}", dir.display());
    }
    let store = match Store::open(&default_db_path()) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("Base de données inaccessible : {e}");
            std::process::exit(1);
        }
    };

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            store: Mutex::new(store),
        })
        .setup(|_| {
            bootstrap_agent();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_rules,
            commands::save_rule,
            commands::delete_rule,
            commands::set_rule_enabled,
            commands::list_runs,
            commands::list_jobs,
            commands::retry_job,
            commands::undo_run,
            commands::preview_run_now,
            commands::run_now,
            commands::agent_status,
            commands::cancel_power,
            commands::start_agent,
            commands::notify_agent_stopped,
            commands::get_autostart,
            commands::set_autostart,
            commands::preview_template,
            commands::converter_name,
            commands::simulate_rule,
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("Winflow : {e}");
        std::process::exit(1);
    }
}
