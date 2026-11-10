//! Test doubles shared with the other crates' tests. Always compiled, never used in production paths.

use crate::convert::{ConvertError, PdfConverter};
use crate::engine::StepRecord;
use crate::journal::{Journal, StepIntent};
use crate::notifier::Notifier;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Records every notification instead of showing it.
#[derive(Debug, Default)]
pub struct RecordingNotifier {
    calls: Mutex<Vec<(String, String)>>,
}

impl RecordingNotifier {
    pub fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

impl Notifier for RecordingNotifier {
    fn notify(&self, title: &str, body: &str) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((title.to_string(), body.to_string()));
        }
    }
}

/// Writes `{stem}.pdf` containing `%PDF-fake` into `out_dir`.
#[derive(Debug, Default)]
pub struct FakeConverter {
    calls: AtomicUsize,
}

impl FakeConverter {
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl PdfConverter for FakeConverter {
    fn name(&self) -> &'static str {
        "Fake"
    }

    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let stem = input.file_stem().unwrap_or_default();
        let mut name = stem.to_os_string();
        name.push(".pdf");
        let out = out_dir.join(name);
        std::fs::write(&out, "%PDF-fake").map_err(|e| ConvertError::Failed(e.to_string()))?;
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum JournalCall {
    Intent(StepIntent),
    Placed(StepIntent),
    StepDone { index: usize, next: PathBuf },
}

/// Records every journal call, in order, and accepts them all.
#[derive(Debug, Default)]
pub struct RecordingJournal {
    calls: Mutex<Vec<JournalCall>>,
}

impl RecordingJournal {
    pub fn calls(&self) -> Vec<JournalCall> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }

    fn push(&self, call: JournalCall) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(call);
        }
    }
}

impl Journal for RecordingJournal {
    fn intent(&self, i: &StepIntent) -> Result<(), String> {
        self.push(JournalCall::Intent(i.clone()));
        Ok(())
    }

    fn placed(&self, i: &StepIntent) -> Result<(), String> {
        self.push(JournalCall::Placed(i.clone()));
        Ok(())
    }

    fn step_done(
        &self,
        index: usize,
        _: &StepRecord,
        _: &[PathBuf],
        next: &Path,
    ) -> Result<(), String> {
        self.push(JournalCall::StepDone {
            index,
            next: next.to_path_buf(),
        });
        Ok(())
    }
}
