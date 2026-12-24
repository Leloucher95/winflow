//! Locating and launching the background agent (spec §10).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use winflow_ipc::AgentStatus;
use winflow_store::{default_db_path, Store};

const AGENT_EXE: &str = if cfg!(windows) {
    "winflow-agent.exe"
} else {
    "winflow-agent"
};

/// Next to the desktop executable: true in development (shared `target/`) and once installed (sidecar).
pub fn agent_exe_path() -> PathBuf {
    std::env::current_exe()
        .unwrap_or_else(|_| PathBuf::from(AGENT_EXE))
        .with_file_name(AGENT_EXE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replace {
    No,
    /// Outdated, but busy: ask again later.
    Wait,
    Now,
}

/// Whether the running agent comes from another version of Winflow: it would keep applying the rules it read
/// before the update, and could not read those saved since.
pub fn must_replace(status: &AgentStatus, running_jobs: bool) -> Replace {
    if status.version == env!("CARGO_PKG_VERSION") {
        Replace::No
    } else if running_jobs || status.pending_power.is_some() {
        Replace::Wait
    } else {
        Replace::Now
    }
}

/// Unknown counts as running: the agent is only stopped when it is surely idle.
fn has_running_jobs() -> bool {
    Store::open(&default_db_path())
        .and_then(|s| s.list_active_jobs())
        .map_or(true, |jobs| jobs.iter().any(|j| j.state == "running"))
}

/// Starts the agent if none answers `status`, and replaces it once idle if it is outdated. A job started in
/// between is safe: the durable queue resumes it.
pub fn ensure_current(status: impl Fn() -> Option<AgentStatus>) {
    const RETRY: std::time::Duration = std::time::Duration::from_secs(2);
    let start = || {
        if let Err(e) = spawn_detached(&agent_exe_path()) {
            eprintln!("agent: {e}");
        }
    };
    loop {
        let Some(running) = status() else {
            return start();
        };
        match must_replace(&running, has_running_jobs()) {
            Replace::No => return,
            Replace::Wait => {}
            Replace::Now => match winflow_platform::stop_process(running.pid, AGENT_EXE) {
                Ok(()) => return start(),
                Err(e) => eprintln!("agent {} : {e}", running.version),
            },
        }
        std::thread::sleep(RETRY);
    }
}

/// Starts the agent so that it survives the UI being closed.
pub fn spawn_detached(exe: &Path) -> io::Result<()> {
    let mut command = Command::new(exe);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use winflow_ipc::PendingPower;

    #[test]
    fn replace_table() {
        let mut status = AgentStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            pid: 1,
            started_at: String::new(),
            active_rules: 0,
            watched_folders: vec![],
            pending_power: None,
            pause: None,
            held_files: 0,
        };
        assert_eq!(must_replace(&status, true), Replace::No);
        status.version = "0.0.1".into();
        assert_eq!(must_replace(&status, true), Replace::Wait);
        assert_eq!(must_replace(&status, false), Replace::Now);
        status.pending_power = Some(PendingPower {
            mode: winflow_core::PowerMode::Shutdown,
            at: String::new(),
            rule_name: "R".into(),
        });
        assert_eq!(must_replace(&status, false), Replace::Wait);
    }
}
