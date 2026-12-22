//! Test doubles shared with the other crates' tests. Always compiled, never used in production paths.

use crate::convert::{ConvertError, PdfConverter};
use crate::engine::{position_after, ChainState, StepRecord};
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
        write_fake_pdf(input, out_dir)
    }
}

fn write_fake_pdf(input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
    let stem = input.file_stem().unwrap_or_default();
    let mut name = stem.to_os_string();
    name.push(".pdf");
    let out = out_dir.join(name);
    std::fs::write(&out, "%PDF-fake").map_err(|e| ConvertError::Failed(e.to_string()))?;
    Ok(out)
}

/// Returns `error` for the first `failures` conversions, then behaves like [`FakeConverter`].
#[derive(Debug)]
pub struct FlakyConverter {
    failures: AtomicUsize,
    error: ConvertError,
}

impl FlakyConverter {
    pub fn new(failures: usize, error: ConvertError) -> FlakyConverter {
        FlakyConverter {
            failures: AtomicUsize::new(failures),
            error,
        }
    }
}

impl PdfConverter for FlakyConverter {
    fn name(&self) -> &'static str {
        "Flaky"
    }

    fn convert(&self, input: &Path, out_dir: &Path) -> Result<PathBuf, ConvertError> {
        let mut left = self.failures.load(Ordering::SeqCst);
        while left > 0 {
            match self.failures.compare_exchange_weak(
                left,
                left - 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Err(self.error.clone()),
                Err(actual) => left = actual,
            }
        }
        write_fake_pdf(input, out_dir)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum JournalCall {
    Intent(StepIntent),
    Placed(StepIntent),
    StepDone {
        index: usize,
        next: PathBuf,
        /// `position_after` this step.
        after: Option<(String, String)>,
    },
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
        record: &StepRecord,
        _: &[PathBuf],
        next: &Path,
    ) -> Result<(), String> {
        self.push(JournalCall::StepDone {
            index,
            next: next.to_path_buf(),
            after: position_after(std::slice::from_ref(record)),
        });
        Ok(())
    }
}

/// Records like [`RecordingJournal`], but its `crash_at`-th call (counted from 1) returns `Err("crash")`
/// *after* being recorded: a commit followed by a kill. Every later call is refused unrecorded (the process
/// is gone). [`CrashingJournal::resume_state`] rebuilds what the store holds at that point.
#[derive(Debug)]
pub struct CrashingJournal {
    pub crash_at: usize,
    /// `false` ([`CrashingJournal::before_commit`]): the crashing call is refused *unrecorded*, a kill
    /// before the transaction committed.
    pub commits_crashing_call: bool,
    seen: AtomicUsize,
    recorded: RecordingJournal,
}

impl CrashingJournal {
    pub fn new(crash_at: usize) -> CrashingJournal {
        CrashingJournal {
            crash_at,
            commits_crashing_call: true,
            seen: AtomicUsize::new(0),
            recorded: RecordingJournal::default(),
        }
    }

    /// Like [`CrashingJournal::new`], but the crashing call is lost: the store never saw it.
    pub fn before_commit(crash_at: usize) -> CrashingJournal {
        CrashingJournal {
            commits_crashing_call: false,
            ..CrashingJournal::new(crash_at)
        }
    }

    /// The committed calls, the crashing one included.
    pub fn calls(&self) -> Vec<JournalCall> {
        self.recorded.calls()
    }

    /// The chain's state as the store holds it after the crash: `next_index` and `current` from the last
    /// `StepDone`, `intent` = the last `Intent` or `Placed` not followed by a `StepDone`.
    pub fn resume_state(&self, start: &Path) -> ChainState {
        let mut state = ChainState {
            next_index: 0,
            current: start.to_path_buf(),
            after: None,
            intent: None,
        };
        for call in self.calls() {
            match call {
                JournalCall::Intent(i) | JournalCall::Placed(i) => state.intent = Some(i),
                JournalCall::StepDone { index, next, after } => {
                    state.after = after;
                    state.next_index = index + 1;
                    state.current = next;
                    state.intent = None;
                }
            }
        }
        state
    }

    fn commit(&self, call: JournalCall) -> Result<(), String> {
        let n = self.seen.fetch_add(1, Ordering::SeqCst) + 1;
        if n > self.crash_at || (n == self.crash_at && !self.commits_crashing_call) {
            return Err("crash".into());
        }
        self.recorded.push(call);
        if n == self.crash_at {
            Err("crash".into())
        } else {
            Ok(())
        }
    }
}

impl Journal for CrashingJournal {
    fn intent(&self, i: &StepIntent) -> Result<(), String> {
        self.commit(JournalCall::Intent(i.clone()))
    }

    fn placed(&self, i: &StepIntent) -> Result<(), String> {
        self.commit(JournalCall::Placed(i.clone()))
    }

    fn step_done(
        &self,
        index: usize,
        record: &StepRecord,
        _: &[PathBuf],
        next: &Path,
    ) -> Result<(), String> {
        self.commit(JournalCall::StepDone {
            index,
            next: next.to_path_buf(),
            after: position_after(std::slice::from_ref(record)),
        })
    }
}
