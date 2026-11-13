//! Locating and launching the background agent (spec §10).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
