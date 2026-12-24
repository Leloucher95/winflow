//! Recycle Bin (spec undo-run): files undone by Winflow stay recoverable.

use std::io;
use std::path::Path;

/// Whether the drive of `path` keeps what is deleted: a disk of this PC, not a share nor a USB key.
pub fn has_recycle_bin(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
        /// `DRIVE_FIXED`
        const FIXED: u32 = 3;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut root = vec![0u16; path.len().max(260)];
        // SAFETY: `path` is NUL-terminated and `root` is as long as announced; both outlive the calls.
        unsafe {
            GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
                && GetDriveTypeW(root.as_ptr()) == FIXED
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

/// Sends the file to the Recycle Bin (Windows); deletes it elsewhere. `path` must be absolute.
/// Windows may delete permanently when the file cannot be recycled (no Recycle Bin on that drive, too large).
pub fn move_to_recycle_bin(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "chemin relatif refusé",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::null;
        use windows_sys::Win32::UI::Shell::{
            SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
            FO_DELETE, SHFILEOPSTRUCTW,
        };
        // pFrom is a list of paths ending with two NULs.
        let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as _,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: null(),
        };
        // SAFETY: `op` is fully initialised and `from` outlives the call.
        let code = unsafe { SHFileOperationW(&mut op) };
        if code != 0 {
            return Err(io::Error::other(format!(
                "corbeille : échec (code {code:#x})"
            )));
        }
        if op.fAnyOperationsAborted != 0 {
            return Err(io::Error::other("corbeille : opération annulée"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_is_refused() {
        let e = move_to_recycle_bin(Path::new("x.txt")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(windows)]
    #[test]
    fn a_share_keeps_nothing() {
        assert!(has_recycle_bin(&std::env::temp_dir().join("x.txt")));
        assert!(!has_recycle_bin(Path::new(
            r"\\localhost\winflow-absent\x.txt"
        )));
    }

    #[test]
    fn removes_a_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.txt");
        std::fs::write(&f, "x").unwrap();
        move_to_recycle_bin(&f).unwrap();
        assert!(!f.exists());
    }
}
