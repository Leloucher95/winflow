//! Stopping another process of the user.

use std::io;

/// Ends process `pid` if its program is `exe_name` (process ids are reused), and waits up to 5 s for it to be
/// gone. A process already gone is fine.
#[cfg(windows)]
pub fn stop_process(pid: u32, exe_name: &str) -> io::Result<()> {
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    const GONE_WITHIN_MS: u32 = 5000;

    let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    let handle = unsafe { OpenProcess(rights, 0, pid) };
    if handle.is_null() {
        let e = io::Error::last_os_error();
        // What Windows answers for an id no process has.
        return if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(())
        } else {
            Err(e)
        };
    }
    let result = (|| {
        // Over, but still known to Windows: its name can no longer be read.
        if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        if unsafe { QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut len) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let image = String::from_utf16_lossy(&name[..len as usize]);
        let same = Path::new(&image)
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(exe_name));
        if !same {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("le processus {pid} n'est pas {exe_name} : {image}"),
            ));
        }
        if unsafe { TerminateProcess(handle, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        match unsafe { WaitForSingleObject(handle, GONE_WITHIN_MS) } {
            WAIT_OBJECT_0 => Ok(()),
            _ => Err(io::ErrorKind::TimedOut.into()),
        }
    })();
    unsafe { CloseHandle(handle) };
    result
}

#[cfg(not(windows))]
pub fn stop_process(_: u32, _: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
