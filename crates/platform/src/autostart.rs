//! Start the agent at logon via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (spec §8).

use std::io;
use std::path::Path;

pub const AUTOSTART_VALUE: &str = "Winflow Agent";

pub fn set_autostart(enabled: bool, exe: &Path) -> io::Result<()> {
    set_autostart_named(AUTOSTART_VALUE, enabled, exe)
}

pub fn is_autostart_enabled() -> io::Result<bool> {
    is_autostart_enabled_named(AUTOSTART_VALUE)
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn set(name: &str, enabled: bool, exe: &Path) -> io::Result<()> {
        // Created if missing: a fresh profile (or a CI runner) may not have the Run key yet.
        let (run, _) =
            RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)?;
        if enabled {
            // Quoted: the path may contain spaces.
            run.set_value(name, &format!("\"{}\"", exe.display()))
        } else {
            match run.delete_value(name) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        }
    }

    pub fn is_set(name: &str) -> io::Result<bool> {
        let run = match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_READ)
        {
            Ok(run) => run,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        match run.get_value::<String, _>(name) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::Path;

    pub fn set(_name: &str, _enabled: bool, _exe: &Path) -> io::Result<()> {
        Ok(())
    }

    pub fn is_set(_name: &str) -> io::Result<bool> {
        Ok(false)
    }
}

/// Testable variant: writes the value `name` instead of `Winflow Agent`.
pub fn set_autostart_named(name: &str, enabled: bool, exe: &Path) -> io::Result<()> {
    imp::set(name, enabled, exe)
}

pub fn is_autostart_enabled_named(name: &str) -> io::Result<bool> {
    imp::is_set(name)
}
