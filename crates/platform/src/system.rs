//! System probes (idle, network, CPU), power actions and keep-awake for scheduled/idle triggers.

use std::io;
use winflow_core::model::PowerMode;
use winflow_core::schedule::Sample;

/// Takes one sample of the cumulative counters. Zeros off Windows.
pub fn sample() -> io::Result<Sample> {
    #[cfg(windows)]
    {
        let (cpu_busy, cpu_total) = win::cpu();
        Ok(Sample {
            at: chrono::Utc::now(),
            input_idle_secs: win::idle_secs()?,
            net_bytes: win::net_bytes()?,
            cpu_busy,
            cpu_total,
        })
    }
    #[cfg(not(windows))]
    {
        Ok(Sample {
            at: chrono::Utc::now(),
            input_idle_secs: 0,
            net_bytes: 0,
            cpu_busy: 0,
            cpu_total: 0,
        })
    }
}

/// Performs the power action now. Shutdown/restart never use `/f`: apps may still veto.
pub fn power(mode: PowerMode) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::SetSuspendState;
        let flag = match mode {
            PowerMode::Shutdown => "/s",
            PowerMode::Restart => "/r",
            PowerMode::Sleep | PowerMode::Hibernate => {
                // SAFETY: plain FFI call, no pointers.
                let ok = unsafe { SetSuspendState(mode == PowerMode::Hibernate, false, false) };
                return if ok {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                };
            }
        };
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("shutdown.exe")
            .args([flag, "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "shutdown.exe : {} {}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = mode;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Keeps the system awake while alive. The execution state is per-thread, so a dedicated thread sets and clears it.
pub struct KeepAwake {
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl KeepAwake {
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };
            let (stop, rx) = std::sync::mpsc::channel::<()>();
            let thread = std::thread::spawn(move || {
                // SAFETY: plain FFI calls, no pointers.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                let _ = rx.recv(); // returns on drop of the sender too
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            });
            Self {
                stop: Some(stop),
                thread: Some(thread),
            }
        }
        #[cfg(not(windows))]
        {
            Self {
                stop: None,
                thread: None,
            }
        }
    }
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(windows)]
mod win {
    use std::io;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;

    pub fn idle_secs() -> io::Result<u64> {
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is initialised with the right cbSize.
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // dwTime is a 32-bit tick count: compare modulo 2^32 to survive the 49.7-day wrap.
        let now = unsafe { GetTickCount64() } as u32;
        Ok(u64::from(now.wrapping_sub(info.dwTime) / 1000))
    }

    pub fn net_bytes() -> io::Result<u64> {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        // SAFETY: on success `table` points to an allocation we free below.
        let rc = unsafe { GetIfTable2(&mut table) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let mut total = 0u64;
        // SAFETY: `NumEntries` rows follow the header in the returned block.
        unsafe {
            let t = &*table;
            let rows = std::slice::from_raw_parts(t.Table.as_ptr(), t.NumEntries as usize);
            for r in rows {
                if r.OperStatus == IfOperStatusUp && r.Type != IF_TYPE_SOFTWARE_LOOPBACK {
                    total = total.saturating_add(r.InOctets).saturating_add(r.OutOctets);
                }
            }
            FreeMibTable(table as _);
        }
        Ok(total)
    }

    fn ft(f: FILETIME) -> u64 {
        (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
    }

    /// (busy, total); kernel time includes idle.
    pub fn cpu() -> (u64, u64) {
        let z = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (z, z, z);
        // SAFETY: three valid out pointers.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return (0, 0);
        }
        let total = ft(kernel) + ft(user);
        (total.saturating_sub(ft(idle)), total)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn sample_returns_increasing_counters() {
        let a = sample().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let b = sample().unwrap();
        assert!(b.cpu_total > a.cpu_total);
        assert!(b.net_bytes >= a.net_bytes);
        assert!(b.at > a.at);
    }

    #[test]
    fn keep_awake_drops_cleanly() {
        let k = KeepAwake::new();
        drop(k);
    }
}
