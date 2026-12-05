//! Runs a rule's PowerShell script (`Action::RunScript`) in a hidden `powershell.exe`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;
use winflow_core::script::ScriptRunner;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// How long the readers get, once PowerShell is gone, to hand back what a surviving child still holds open.
const READER_GRACE: Duration = Duration::from_secs(2);
const EXCERPT_CHARS: usize = 500;

pub struct PowerShellRunner {
    tmp_dir: PathBuf,
}

impl PowerShellRunner {
    pub fn new(tmp_dir: PathBuf) -> PowerShellRunner {
        PowerShellRunner { tmp_dir }
    }

    /// Deletes the scripts an agent crash left behind. Only call while no script can be running.
    pub fn purge_stale(&self) {
        let Ok(entries) = fs::read_dir(&self.tmp_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("winflow-script-") && name.ends_with(".ps1") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Deletes the temp script however `run` ends.
struct TempScript(PathBuf);

impl Drop for TempScript {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// What a pipe's reader has gathered so far, and a signal for when the pipe closed.
struct Drain {
    data: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

fn drain<R: Read + Send + 'static>(mut r: R) -> Drain {
    let data = Arc::new(Mutex::new(Vec::new()));
    let (tx, done) = mpsc::channel();
    let shared = Arc::clone(&data);
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = r.read(&mut chunk) {
            if n == 0 {
                break;
            }
            shared.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
        let _ = tx.send(());
    });
    Drain { data, done }
}

impl Drain {
    /// Waits until `deadline` for the pipe to close, then returns what was read. A child that outlived
    /// PowerShell and still holds the pipe cannot block the run past that.
    fn collect(self, deadline: Instant) -> String {
        let _ = self
            .done
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let bytes = self.data.lock().unwrap().clone();
        decode(&bytes)
    }
}

/// PowerShell 5.1 writes in the console's OEM code page; valid UTF-8 (PowerShell 7, ASCII) is kept as is.
fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        #[cfg(windows)]
        Err(_) => crate::system::win::oem_to_string(bytes),
        #[cfg(not(windows))]
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The last 500 characters (never splitting one), trimmed.
fn tail(text: &str) -> String {
    let text = text.trim();
    let skip = text.chars().count().saturating_sub(EXCERPT_CHARS);
    text.chars()
        .skip(skip)
        .collect::<String>()
        .trim()
        .to_string()
}

impl ScriptRunner for PowerShellRunner {
    fn run(
        &self,
        script: &str,
        file: Option<&Path>,
        rule_name: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(&self.tmp_dir)
            .map_err(|e| format!("Impossible de préparer le script : {e}"))?;
        let path = self.tmp_dir.join(format!(
            "winflow-script-{}-{}.ps1",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // UTF-8 with BOM: PowerShell 5.1 reads a BOM-less file as ANSI and mangles accents.
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(script.as_bytes());
        fs::write(&path, bytes).map_err(|e| format!("Impossible de préparer le script : {e}"))?;
        let _temp = TempScript(path.clone());

        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&path)
        .env("WINFLOW_RULE", rule_name)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        if let Some(file) = file {
            cmd.env("WINFLOW_FILE", file);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Impossible de lancer PowerShell : {e}"))?;
        // Both pipes are read at once: a chatty script must not block on a full pipe.
        let out = drain(child.stdout.take().expect("stdout is piped"));
        let err = drain(child.stderr.take().expect("stderr is piped"));

        let status = match child.wait_timeout(timeout) {
            Ok(Some(status)) => status,
            Ok(None) => {
                kill_tree(&mut child);
                let _ = out.collect(Instant::now() + READER_GRACE);
                return Err(format!(
                    "Le script a dépassé {} s : arrêté.",
                    timeout.as_secs()
                ));
            }
            Err(e) => {
                kill_tree(&mut child);
                return Err(format!("Le script a échoué : {e}"));
            }
        };
        let deadline = Instant::now() + READER_GRACE;
        let stdout = out.collect(deadline);
        let stderr = err.collect(deadline);
        if status.success() {
            return Ok(());
        }
        let detail = if stderr.trim().is_empty() {
            tail(&stdout)
        } else {
            tail(&stderr)
        };
        Err(format!(
            "Le script a échoué (code {}) : {detail}",
            status.code().unwrap_or(-1)
        ))
    }
}

/// Kills PowerShell and what it started, then reaps it.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill.exe")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_keeps_the_last_chars_without_splitting() {
        let long = format!("début{}", "é".repeat(600));
        let t = tail(&long);
        assert_eq!(t.chars().count(), 500);
        assert!(t.chars().all(|c| c == 'é'));
        assert_eq!(tail("  court \n"), "court");
    }

    #[test]
    fn decode_prefers_utf8() {
        assert_eq!(decode("Été".as_bytes()), "Été");
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use std::time::Instant;

        fn runner(dir: &Path) -> PowerShellRunner {
            PowerShellRunner::new(dir.join("tmp"))
        }

        #[test]
        fn script_reads_accents_and_env() {
            let d = tempfile::tempdir().unwrap();
            let file = d.path().join("rapport été.txt");
            fs::write(&file, "x").unwrap();
            let out = d.path().join("out.txt");
            let script = format!(
                "$t = $env:WINFLOW_FILE + \"|\" + $env:WINFLOW_RULE + \"|Été\"\r\n[IO.File]::WriteAllText('{}', $t, (New-Object Text.UTF8Encoding $false))",
                out.display()
            );
            runner(d.path())
                .run(&script, Some(&file), "Règle é", Duration::from_secs(60))
                .unwrap();
            let got = fs::read_to_string(&out).unwrap();
            assert_eq!(got, format!("{}|Règle é|Été", file.display()));
        }

        #[test]
        fn script_exit_code_reported() {
            let d = tempfile::tempdir().unwrap();
            let err = runner(d.path())
                .run(
                    "[Console]::Error.WriteLine('boum été'); exit 3",
                    None,
                    "r",
                    Duration::from_secs(60),
                )
                .unwrap_err();
            assert_eq!(err, "Le script a échoué (code 3) : boum été");
        }

        #[test]
        fn script_timeout_kills_process() {
            let d = tempfile::tempdir().unwrap();
            let start = Instant::now();
            let err = runner(d.path())
                .run("Start-Sleep 999", None, "r", Duration::from_secs(1))
                .unwrap_err();
            assert_eq!(err, "Le script a dépassé 1 s : arrêté.");
            assert!(start.elapsed() < Duration::from_secs(30));
            assert_eq!(fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
        }

        #[test]
        fn parse_error_accents_are_readable() {
            let d = tempfile::tempdir().unwrap();
            let err = runner(d.path())
                .run("Write-Output été }", None, "r", Duration::from_secs(60))
                .unwrap_err();
            assert!(err.contains("été") && !err.contains('\u{FFFD}'), "{err}");
        }

        #[test]
        fn error_line_numbers_match_the_users_script() {
            let d = tempfile::tempdir().unwrap();
            let err = runner(d.path())
                .run(
                    "Write-Output 1\r\nthrow 'boum'",
                    None,
                    "r",
                    Duration::from_secs(60),
                )
                .unwrap_err();
            assert!(err.contains(":2 "), "{err}");
        }

        #[test]
        fn lingering_child_does_not_hold_the_run() {
            let d = tempfile::tempdir().unwrap();
            let start = Instant::now();
            runner(d.path())
                .run(
                    "Start-Process powershell.exe -ArgumentList '-NoProfile','-Command','Start-Sleep 25' -NoNewWindow",
                    None,
                    "r",
                    Duration::from_secs(60),
                )
                .unwrap();
            assert!(start.elapsed() < Duration::from_secs(15));
        }

        #[test]
        fn purge_stale_removes_leftover_scripts() {
            let d = tempfile::tempdir().unwrap();
            let r = runner(d.path());
            fs::create_dir_all(d.path().join("tmp")).unwrap();
            fs::write(d.path().join("tmp/winflow-script-1-0.ps1"), "x").unwrap();
            fs::write(d.path().join("tmp/autre.txt"), "x").unwrap();
            r.purge_stale();
            assert!(!d.path().join("tmp/winflow-script-1-0.ps1").exists());
            assert!(d.path().join("tmp/autre.txt").exists());
        }

        #[test]
        fn accented_stderr_survives() {
            let d = tempfile::tempdir().unwrap();
            let err = runner(d.path())
                .run(
                    "[Console]::Error.WriteLine(\"Échec é\"); exit 2",
                    None,
                    "r",
                    Duration::from_secs(60),
                )
                .unwrap_err();
            assert_eq!(err, "Le script a échoué (code 2) : Échec é");
        }

        #[test]
        fn param_first_line_runs() {
            let d = tempfile::tempdir().unwrap();
            runner(d.path())
                .run(
                    "param()
Write-Output ok",
                    None,
                    "r",
                    Duration::from_secs(60),
                )
                .unwrap();
        }

        #[test]
        fn script_temp_file_removed() {
            let d = tempfile::tempdir().unwrap();
            let r = runner(d.path());
            r.run("exit 0", None, "r", Duration::from_secs(60)).unwrap();
            let _ = r.run("exit 1", None, "r", Duration::from_secs(60));
            assert_eq!(fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
        }
    }
}
