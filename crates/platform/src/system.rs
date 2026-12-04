//! System probes (idle, network, CPU), power actions and keep-awake for scheduled/idle triggers.

use std::io;
use winflow_core::model::PowerMode;
use winflow_core::schedule::Sample;

/// Takes one sample of the cumulative counters. Zeros off Windows.
pub fn sample() -> io::Result<Sample> {
    #[cfg(windows)]
    {
        let (cpu_busy, cpu_total) = win::cpu()?;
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

/// Seconds since the last keyboard or mouse input (`u64::MAX` off Windows).
pub fn input_idle_secs() -> io::Result<u64> {
    #[cfg(windows)]
    {
        win::idle_secs()
    }
    #[cfg(not(windows))]
    {
        Ok(u64::MAX)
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
                win::enable_shutdown_privilege()?;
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
                win::oem_to_string(&out.stdout).trim(),
                win::oem_to_string(&out.stderr).trim()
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
    #[must_use]
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };
            let (stop, rx) = std::sync::mpsc::channel::<()>();
            let thread = std::thread::spawn(move || {
                // SAFETY: plain FFI calls, no pointers.
                if unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } == 0 {
                    tracing::warn!("SetThreadExecutionState a échoué : l'ordinateur pourra se mettre en veille");
                }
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
pub(crate) mod win {
    use std::io;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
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
        // SAFETY: `NumEntries` rows follow the header in the returned block; no reference to the
        // header is formed (the declared array has length 1).
        unsafe {
            let rows = std::ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>();
            for i in 0..(*table).NumEntries as usize {
                let r = &*rows.add(i);
                // bit0 HardwareInterface, bit1 FilterInterface: skip NDIS filter/virtual layers.
                let flags = r.InterfaceAndOperStatusFlags._bitfield;
                if flags & 1 != 0
                    && flags & 2 == 0
                    && r.OperStatus == IfOperStatusUp
                    && r.Type != IF_TYPE_SOFTWARE_LOOPBACK
                {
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
    pub fn cpu() -> io::Result<(u64, u64)> {
        let z = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (z, z, z);
        // SAFETY: three valid out pointers.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let total = ft(kernel) + ft(user);
        Ok((total.saturating_sub(ft(idle)), total))
    }

    /// Enables SeShutdownPrivilege in the process token (disabled by default), required by SetSuspendState.
    pub fn enable_shutdown_privilege() -> io::Result<()> {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID,
        };
        use windows_sys::Win32::Security::{
            AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES,
            SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: valid out pointer; the token is closed on every path below.
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let name: Vec<u16> = "SeShutdownPrivilege\0".encode_utf16().collect();
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        let result = unsafe {
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) == 0 {
                Err(io::Error::last_os_error())
            } else {
                let tp = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES {
                        Luid: luid,
                        Attributes: SE_PRIVILEGE_ENABLED,
                    }],
                };
                if AdjustTokenPrivileges(
                    token,
                    0,
                    &tp,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) == 0
                {
                    Err(io::Error::last_os_error())
                } else if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
                    Err(io::Error::other("privilège d'arrêt non accordé"))
                } else {
                    Ok(())
                }
            }
        };
        unsafe { CloseHandle(token) };
        result
    }

    /// Decodes console output (OEM code page); lossy UTF-8 if the conversion fails.
    pub fn oem_to_string(b: &[u8]) -> String {
        use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP};
        if b.is_empty() {
            return String::new();
        }
        // SAFETY: the first call sizes the buffer, the second fills exactly that many units.
        unsafe {
            let n = MultiByteToWideChar(
                CP_OEMCP,
                0,
                b.as_ptr(),
                b.len() as i32,
                std::ptr::null_mut(),
                0,
            );
            if n <= 0 {
                return String::from_utf8_lossy(b).into_owned();
            }
            let mut w = vec![0u16; n as usize];
            MultiByteToWideChar(CP_OEMCP, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
            String::from_utf16_lossy(&w)
        }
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
    fn shutdown_privilege_can_be_enabled() {
        win::enable_shutdown_privilege().unwrap();
    }

    #[test]
    fn keep_awake_drops_cleanly() {
        let k = KeepAwake::new();
        drop(k);
    }
}
