//! Runs a rule's PowerShell script (`Action::RunScript`) in a hidden `powershell.exe`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;
use wait_timeout::ChildExt;
use winflow_core::script::ScriptRunner;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Prepended to every script so PowerShell 5.1 writes UTF-8 whatever the console code page is.
const UTF8_PRELUDE: &str = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\r\n";
const EXCERPT_CHARS: usize = 500;

pub struct PowerShellRunner {
    tmp_dir: PathBuf,
}

impl PowerShellRunner {
    pub fn new(tmp_dir: PathBuf) -> PowerShellRunner {
        PowerShellRunner { tmp_dir }
    }
}

/// Deletes the temp script however `run` ends.
struct TempScript(PathBuf);

impl Drop for TempScript {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn drain<R: Read + Send + 'static>(mut r: R) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    })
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
        bytes.extend_from_slice(UTF8_PRELUDE.as_bytes());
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
                let _ = out.join();
                let _ = err.join();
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
        let stdout = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
        let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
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
        fn script_temp_file_removed() {
            let d = tempfile::tempdir().unwrap();
            let r = runner(d.path());
            r.run("exit 0", None, "r", Duration::from_secs(60)).unwrap();
            let _ = r.run("exit 1", None, "r", Duration::from_secs(60));
            assert_eq!(fs::read_dir(d.path().join("tmp")).unwrap().count(), 0);
        }
    }
}
