# Déclencheurs planifiés et actions système — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the `À une heure` and `Quand le PC est inactif` triggers and an `Éteindre / redémarrer / veille` action with a cancellable countdown, all driven by the agent with no admin rights.

**Architecture:**
- **Core:** new trigger and action variants, plus two pure units: schedule math (`next_after`) and an idle tracker (`IdleTracker`).
- **Platform:** the Windows probes (input idle, network bytes, CPU times), the power calls, and the keep-awake call.
- **Agent:**
  - a scheduler loop (30 s) and an idle loop (15 s);
  - a `PowerRunner` that holds one pending action with a countdown, cancelled from the tray, over IPC or by user input;
  - system runs written to the history.
- **UI:** a trigger-kind selector, the forms, and the pending-action banner.

**Tech Stack:** Rust (chrono, serde, ts-rs, windows-sys 0.61, tray-icon), Tauri 2, React 18 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-12-04-schedule-power-design.md`. It amends `docs/ARCHITECTURE.md` §5, §6.1, §8, §9, §10 and §13.1.

## Global Constraints

- **Additive model.** `schemaVersion` stays 1, and existing `FileAppeared` rules read and behave exactly as before.
- **No admin rights.** No Windows scheduled task, and never `shutdown /f`.
- **Selection.** On a file event, catch-up or unpinned job, only `FileAppeared` rules are candidates. Pinned jobs also accept a rule's `AtTime` folder.
- **Missed times.** A missed time older than 10 min is skipped for system rules and run once for folder rules. A one-off (`date`) rule disables itself after running.
- **Verbatim texts** (spec §Validation / §Comportement):
  - `Heure invalide : utilisez HH:MM.`
  - `Date invalide : utilisez AAAA-MM-JJ.`
  - `La durée d'inactivité doit être d'au moins 5 minutes.`
  - `Le seuil processeur doit être entre 1 et 100 %.`
  - `Le compte à rebours doit être entre 30 et 600 secondes.`
  - `Cette règle ne porte sur aucun fichier : l'action « {libellé} » n'est pas possible.`
  - `L'action « {libellé} » doit être la dernière.`
  - mode labels: `Éteindre le PC`, `Redémarrer le PC`, `Mettre en veille`, `Mettre en veille prolongée`
  - action kind label: `Éteindre / redémarrer / veille`; summary: `{libellé} (après {n} s)`
  - trigger labels: `Quand un fichier apparaît`, `À une heure`, `Quand le PC est inactif`
  - toast: `Winflow — {libellé} dans {n} s` / `Ouvrez Winflow ou l'icône de notification pour annuler.`
  - tray item: `Annuler l'action programmée`
  - banner: `{libellé} à {HH:MM:SS}` with button `Annuler`
  - cancelled run error: `Annulé par l'utilisateur`
  - power step note: `Action système programmée`
  - keep-awake note: `Tant que cette règle est active, Winflow empêche la mise en veille automatique.`
  - too-many notification: `Winflow — {règle}` / `Plus de 1000 fichiers dans ce dossier : affinez la règle ou choisissez un sous-dossier.`
- **Constants:**
  - scheduler tick 30 s;
  - idle tick 15 s;
  - missed-time tolerance 10 min;
  - countdown 30 to 600 s, default 60;
  - idle minutes at least 5;
  - `agent_state` key `schedule:{id}`.
- TS types come only from ts-rs; never edit `apps/desktop/src/bindings` by hand.

## Review Focus

1. **An `AtTime` folder rule and a `FileAppeared` rule on the same folder:** a file arriving is handled by the `FileAppeared` rule only, never by the scheduled one. Test: Task 1 `scheduled_folder_rule_is_never_a_file_event_candidate`.
2. **User returns during an idle countdown:** the action is cancelled and the run is recorded as `Annulé par l'utilisateur`. Test: Task 4 `idle_power_is_cancelled_by_input`.
3. **PC off at the scheduled shutdown time, turned on next morning:** nothing shuts down at boot. Test: Task 5 `missed_system_time_is_skipped`.
4. **DST or a time that does not exist locally (e.g. 02:30 on spring-forward day):** no panic, and the run goes to the next valid instant. Test: Task 2 `next_after_handles_nonexistent_local_time`.
5. **A brief network spike in the middle of the idle window:** it resets the quiet period, so no shutdown mid-download. Test: Task 2 `idle_tracker_resets_on_spike`.

---

### Task 1: Core model, validation, selection; UI still compiles

**Files:**
- Modify:
  - `crates/core/src/model.rs`: `Trigger::AtTime`, `Trigger::Idle`, `Day`, `Action::Power`, `PowerMode`, and the helper methods.
  - `crates/core/src/validate.rs`
  - `crates/core/src/engine.rs`: `trigger_covers` becomes `FileAppeared`-only; new `folder_covers`.
  - `crates/core/src/actions.rs`: `Power` plans and applies as a no-op step with note `Action système programmée`.
  - `crates/agent/src/watcher.rs` and `crates/agent/src/dispatcher.rs`: the pinned branch uses `folder_covers`.
  - `apps/desktop/src-tauri/src/commands.rs`: run-now uses `Trigger::folder()`.
  - UI files that read `rule.trigger.folder` (`RulesPage.tsx`, `SimulationPanel.tsx`, `TriggerSection.tsx`, `lib/validate.ts`, `lib/defaults.ts`, `lib/kinds.tsx`): minimal narrowing plus the `power` registry entry, so `tsc` passes. The full forms come in Task 6.
- Test: `crates/core/tests/model.rs`, `crates/core/tests/engine.rs`, `crates/agent/tests/dispatcher.rs`, `apps/desktop/src/lib/ruleDraft.test.ts` (registry keys gain `power`).

**Interfaces (produced):**
- `enum Trigger`:
  - `AtTime { time: String, days: Vec<Day>, date: Option<String>, folder: Option<PathBuf>, recursive: bool }`
  - `Idle { minutes: u32, max_network_kib_per_s: Option<u32>, max_cpu_percent: Option<u32> }`
  - serde tags `"atTime"` / `"idle"`, `rename_all_fields = "camelCase"`.
- `enum Day { Mon, Tue, Wed, Thu, Fri, Sat, Sun }` (camelCase, ts-exported).
- `Action::Power { mode: PowerMode, countdown_secs: u32 }` with `enum PowerMode { Shutdown, Restart, Sleep, Hibernate }`. Kind `"power"`.
- `impl Trigger`:
  - `fn folder(&self) -> Option<(&Path, bool)>`: `FileAppeared` → `Some`; `AtTime` → its folder; `Idle` → `None`.
  - `fn is_system(&self) -> bool`: `folder().is_none()`.
- `impl Action { fn needs_file(&self) -> bool }`: false only for `Power` (and `RunScript` in the next plan).
- `impl PowerMode { fn label(&self) -> &'static str }`: the verbatim labels.
- `engine::trigger_covers(&Trigger, &Path) -> bool`: true only for `FileAppeared` (behaviour unchanged for it).
- `engine::folder_covers(&Trigger, &Path) -> bool`: same test on `Trigger::folder()`.
- Validation adds:
  - `time` must parse as `HH:MM` (00–23, 00–59);
  - `date` must parse as `%Y-%m-%d`;
  - an `AtTime` folder must be absolute;
  - the idle bounds;
  - the countdown bounds;
  - a system rule with any `needs_file()` action → the « ne porte sur aucun fichier » message, with the label from `Action::kind()` mapped to the UI label (`power` → `Éteindre / redémarrer / veille`; file actions use their existing UI labels: `Renommer`, `Déplacer vers`, `Copier vers`, `Convertir en PDF`, `Changer l'extension`, `Notifier`);
  - a `Power` action anywhere but last → « doit être la dernière ».

- [ ] **Step 1: failing tests.**
  - `at_time_json_round_trip`: `{"type":"atTime","time":"22:00","days":["mon"],"date":null,"folder":null,"recursive":false}`.
  - `idle_json_round_trip`.
  - `power_kind_and_json`: `{"type":"power","mode":"shutdown","countdownSecs":60}`.
  - `validate_rejects_bad_time` (`"25:00"`) and `validate_rejects_bad_date` (`"2026-13-01"`).
  - `validate_idle_minimum`: 4 minutes → error.
  - `validate_countdown_bounds`: 29 and 601 → error.
  - `system_rule_rejects_file_action`: `Idle` + `Move` → `Cette règle ne porte sur aucun fichier : l'action « Déplacer vers » n'est pas possible.`
  - `power_must_be_last`.
  - `scheduled_folder_rule_is_never_a_file_event_candidate` (dispatcher): rules `[AtTime on in/ → move x, FileAppeared on in/ → move y]`; a file event goes to `y`.
  - `pinned_job_accepts_scheduled_folder_rule` (dispatcher): a pinned job for the `AtTime` rule runs it.
- [ ] **Step 2:** `cargo test -p winflow-core -p winflow-agent` → FAIL.
- [ ] **Step 3:** implement. The watcher and catch-up skip non-`FileAppeared` rules. `RulesPage` shows the folder or `—` for a system rule, until Task 6 adds a better summary.
- [ ] **Step 4:** `cargo test --workspace`, clippy, fmt, `pnpm vitest run`, `pnpm tsc --noEmit` → PASS. Commit the bindings.
- [ ] **Step 5:** commit `feat(core): scheduled and idle triggers, power action (model)`.

### Task 2: Core — schedule math and idle tracker (pure)

**Files:**
- Create: `crates/core/src/schedule.rs` (+ `pub mod schedule;`).
- Test: `crates/core/tests/schedule.rs`.

**Interfaces (produced):**
- `schedule::next_after(time: &str, days: &[Day], date: Option<&str>, after: DateTime<Local>) -> Option<DateTime<Local>>`:
  - the first instant strictly after `after`;
  - with `date`: that day only, or `None` once it has passed;
  - a local time that does not exist (DST gap) resolves to the first valid instant after it, via `LocalResult::None` → add an hour; an ambiguous one takes the earliest.
- `schedule::due(trigger: &Trigger, last: DateTime<Local>, now: DateTime<Local>) -> Option<DateTime<Local>>`: the occurrence in `(last, now]`, if any; only for `AtTime`.
- `schedule::MISSED_TOLERANCE: Duration` = 10 min.
- `pub struct Sample { pub at: DateTime<Utc>, pub input_idle_secs: u64, pub net_bytes: u64, pub cpu_busy: u64, pub cpu_total: u64 }`: cumulative counters.
- `pub struct IdleTracker` with:
  - `IdleTracker::new(minutes: u32, max_kib_per_s: Option<u32>, max_cpu_percent: Option<u32>)`;
  - `observe(&mut self, s: &Sample) -> bool`: true exactly once when the rule fires.
- `IdleTracker` algorithm:
  - Rates come from the previous sample: KiB/s = Δbytes / 1024 / Δsecs; CPU % = Δbusy / Δtotal.
  - A sample over a threshold (or with `input_idle_secs` below its Δsecs, meaning input happened) resets `quiet_since` to that sample.
  - It fires when `input_idle_secs ≥ minutes·60` and `now − quiet_since ≥ minutes·60`.
  - After firing it stays disarmed until a sample shows input activity.

- [ ] **Step 1: failing tests.**
  - `next_after_daily` (21:00 → today 22:00; 23:00 → tomorrow).
  - `next_after_weekdays_only`.
  - `next_after_one_off_date_then_none`.
  - `next_after_handles_nonexistent_local_time`: a pure-function test on a DST-gap date for a zone with DST. Use `chrono_tz` only if it is already in the dependency graph; otherwise inject the local-time resolution through a small internal function taking a `TimeZone` generic, and test with a fixed-offset or mock zone.
  - `due_returns_occurrence_in_window`.
  - `idle_tracker_fires_after_quiet_minutes`.
  - `idle_tracker_resets_on_spike` (one 2 MiB/s sample mid-window delays firing by a full window).
  - `idle_tracker_ignores_unset_thresholds`.
  - `idle_tracker_rearms_only_after_input`.
- [ ] **Step 2:** `cargo test -p winflow-core --test schedule` → FAIL.
- [ ] **Step 3:** implement.
- [ ] **Step 4:** PASS; clippy, fmt.
- [ ] **Step 5:** commit `feat(core): schedule math and idle tracker`.

### Task 3: Platform — probes, power, keep-awake

**Files:**
- Modify: `crates/platform/Cargo.toml`. Add windows-sys features `Win32_UI_Input_KeyboardAndMouse`, `Win32_NetworkManagement_IpHelper`, `Win32_NetworkManagement_Ndis`, `Win32_System_Threading`, `Win32_System_Power`, `Win32_System_SystemInformation`, and any others the calls require.
- Create: `crates/platform/src/system.rs` (+ export).

**Interfaces (produced):**
- `pub fn sample() -> io::Result<winflow_core::schedule::Sample>`:
  - `GetLastInputInfo` + `GetTickCount64` for idle seconds;
  - `GetIfTable2`: sum of `InOctets + OutOctets` over interfaces that are up and not `IF_TYPE_SOFTWARE_LOOPBACK`; free the table with `FreeMibTable`;
  - `GetSystemTimes`: busy = kernel + user − idle, total = kernel + user;
  - non-Windows: a stub returning zeros.
- `pub fn power(mode: PowerMode) -> io::Result<()>`:
  - shutdown/restart: `shutdown.exe /s /t 0` or `/r /t 0`, no window, never `/f`; a non-zero exit is an error carrying the output;
  - sleep/hibernate: `SetSuspendState(hibernate, 0, 0)`;
  - non-Windows: `Err(Unsupported)`.
- `pub struct KeepAwake` (RAII): owns a dedicated thread that calls `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` and clears it on drop.

- [ ] **Step 1: tests** (Windows-only `#[cfg(windows)]`, no power call ever executed):
  - `sample_returns_increasing_counters`: two samples 200 ms apart; `cpu_total` grows and `net_bytes` does not decrease.
  - `keep_awake_drops_cleanly`.
- [ ] **Step 2:** FAIL → implement → PASS. clippy, fmt.
- [ ] **Step 3:** commit `feat(platform): system probes, power and keep-awake`.

### Task 4: Agent — PowerRunner, IPC, tray, history

**Files:**
- Create: `crates/agent/src/power.rs`.
- Modify:
  - `crates/agent/src/app.rs`: owns the runner; `Request::CancelPower`; `AgentStatus.pending_power`.
  - `crates/ipc/src/lib.rs`
  - `crates/agent/src/tray.rs`: menu item enabled only while pending.
  - `crates/agent/src/dispatcher.rs`: after a successful job whose rule's last action is `Power`, hand it to the runner.
  - `crates/store/src/runs.rs`: a system run insert with `source_path = ""`.
- Test: `crates/agent/tests/power.rs` (new), `crates/ipc/tests/ipc.rs`.

**Interfaces:**
- Consumes: `winflow_platform::{power, sample}`, `PowerMode::label`.
- Produces:
  - `PowerRunner::new(executor: Arc<dyn Fn(PowerMode) -> io::Result<()> + Send + Sync>, notifier, store, input_probe: Arc<dyn Fn() -> u64 + Send + Sync>)`;
  - `request(&self, rule: &Rule, mode: PowerMode, countdown: Duration, cancel_on_input: bool) -> bool` (false if one is already pending);
  - `cancel(&self) -> bool`;
  - `pending(&self) -> Option<PendingPower>`.
- `PendingPower { mode: PowerMode, at: String /* RFC 3339 */, rule_name: String }` is ts-exported. `AgentStatus` gains `pending_power: Option<PendingPower>`. `Request::CancelPower` → `Response::Ok`.
- Countdown loop: polls every second. With `cancel_on_input`, an input-idle value below the elapsed time cancels. When the countdown ends it calls the executor. The run is recorded:
  - success → `RunStatus::Success`;
  - error → `Failed` with the error text;
  - cancel → `Failed` with `Annulé par l'utilisateur`.
- The toast and tray texts are verbatim.

- [ ] **Step 1: failing tests** with a fake executor and a fake input probe; short countdown via a test-only constructor parameter, never a real power call.
  - `power_runs_after_countdown`: the executor is called once and a run is recorded `Success` with an empty source.
  - `idle_power_is_cancelled_by_input`: the probe reports input → the executor is not called and the run says `Annulé par l'utilisateur`.
  - `cancel_over_ipc` (app e2e harness): `Status` shows `pendingPower`, `CancelPower` → Ok, then nothing runs.
  - `second_request_ignored_while_pending`.
  - `file_rule_power_runs_after_job_success` (dispatcher fixture).
  - ipc: `CancelPower` serde tag `{"type":"cancelPower"}`.
- [ ] **Step 2:** FAIL → implement → PASS (`cargo test --workspace`, clippy, fmt). Commit the bindings.
- [ ] **Step 3:** commit `feat(agent): power runner with cancellable countdown`.

### Task 5: Agent — scheduler and idle monitor

**Files:**
- Create: `crates/agent/src/scheduler.rs`.
- Modify:
  - `crates/agent/src/app.rs`: spawn the loops, rebuilt on `Reload`.
  - `crates/store/src/jobs.rs` (or a small `state.rs`): `agent_value(key) -> Option<String>` and `set_agent_value(key, value)`.
  - `crates/store/src/rules.rs`: uses the existing `set_rule_enabled`.
- Test: `crates/agent/tests/scheduler.rs` (new).

**Interfaces:**
- Consumes:
  - `schedule::{due, next_after, MISSED_TOLERANCE, IdleTracker, Sample}`;
  - `PowerRunner`;
  - `files_in` and `enqueue_pinned_job` (as the desktop `run_now_impl` does: fingerprint each file, cap 1000);
  - `KeepAwake`.
- Produces:
  - `scheduler::tick(ctx: &SchedulerCtx, now: DateTime<Local>)`: one pass over the `AtTime` rules, callable from tests with an injected `now`. `SchedulerCtx` holds the store, the dispatcher, the runner and the notifier.
  - The idle loop `idle_tick(trackers: &mut HashMap<i64, IdleTracker>, sample: &Sample, ctx)`.
- Per `AtTime` rule on each tick:
  - `last` = `schedule:{id}`, or now on first sight (store it).
  - If `due(...)` returns `Some(t)`:
    - if `now − t > MISSED_TOLERANCE` and the rule is a system rule → log and skip;
    - otherwise run it: a folder rule enqueues pinned jobs; a system rule passes the `Power` action to the runner with `cancel_on_input = false`.
  - Then store `last = now`. A one-off rule is disabled after running.
- Idle loop:
  - holds a `KeepAwake` while any enabled `Idle` rule exists;
  - a tracker firing → `runner.request(..., cancel_on_input = true)`.

- [ ] **Step 1: failing tests** with injected `now` and a fake runner or executor.
  - `scheduled_system_rule_fires_once`.
  - `missed_system_time_is_skipped` (`last` = yesterday 21:00, rule 22:00, `now` = today 08:00 → no power request; `last` updated).
  - `missed_folder_time_runs_once`.
  - `one_off_rule_disables_itself`.
  - `scheduled_folder_rule_enqueues_pinned_jobs`.
  - `idle_rule_requests_power_with_cancel_on_input`.
- [ ] **Step 2:** FAIL → implement → PASS (workspace, clippy, fmt).
- [ ] **Step 3:** commit `feat(agent): scheduler and idle monitor`.

### Task 6: UI — triggers, power action, banner; docs

**Files:**
- Modify:
  - `apps/desktop/src/features/rules/TriggerSection.tsx`: a kind selector with the three verbatim labels, then the form per kind.
    - `AtTime`: time input, day toggles (L M M J V S D), optional date, optional folder plus « Inclure les sous-dossiers ».
    - `Idle`: minutes, optional network KiB/s, optional CPU %, plus the keep-awake note.
  - `lib/defaults.ts`:
    - `power` → `{ mode: "shutdown", countdownSecs: 60 }`;
    - trigger defaults `atTime` `{ time: "23:00", days: [], date: null, folder: null, recursive: false }`;
    - `idle` `{ minutes: 15, maxNetworkKibPerS: 50, maxCpuPercent: 10 }`.
  - `lib/kinds.tsx`: the `power` form (mode select plus countdown) and summary.
  - `lib/validate.ts`: mirrors the new messages.
  - `RulesPage.tsx`: trigger summary, e.g. `Chaque jour à 23:00`, `Lun, Mer à 07:30`, `Le 2026-12-24 à 22:00`, `Inactif 15 min (< 50 Kio/s, < 10 % CPU)`.
  - `features/agent/AgentBanner.tsx`: `{libellé} à {HH:MM:SS}` + `Annuler` (calls a new `cancelPower` command).
  - `features/history/HistoryPage.tsx`: `—` for an empty source.
  - `src-tauri/src/commands.rs` + `lib.rs`: `cancel_power`.
  - `api.ts`.
- Test: `TriggerSection.test.tsx` (new), `AgentBanner.test.tsx`, `RuleEditor.test.tsx`, `validate.test.ts`.
- Docs:
  - `docs/ARCHITECTURE.md`: §5 model, §6.1 selection, §8 agent loops, §9 IPC, §13.1 `✅ Fait :`.
  - `docs/ACCEPTANCE.md` scenarios 22–24:
    - 22: shutdown at a time with a 60 s countdown, then cancel from the banner;
    - 23: idle shutdown during a download with a threshold of 50 KiB/s; it must not fire while the download runs, and moving the mouse during the countdown cancels;
    - 24: a nightly folder rule.

- [ ] **Step 1: failing tests.**
  - The trigger selector switches the forms and dispatches the right defaults.
  - The day toggles update `days`.
  - Validation shows `Heure invalide : utilisez HH:MM.`
  - The banner shows the pending action, and `Annuler` calls `cancelPower`.
  - The history shows `—` for a system run.
- [ ] **Step 2:** FAIL → implement → `pnpm vitest run`, `pnpm tsc --noEmit`, `cargo test --workspace`, clippy, fmt → PASS.
- [ ] **Step 3:** commit `feat(ui): scheduled and idle triggers, power action, pending banner`.
