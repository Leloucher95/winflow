# « Exécuter un script PowerShell » — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A `RunScript` action that runs inline PowerShell with the current file (or none, in system rules), with a timeout, history output and no automatic re-run.

**Architecture:**
- **Core:** the variant, a `ScriptRunner` trait injected through `ActionContext` (like `PdfConverter`), a simulation note, undo exclusion, and a reconcile policy.
- **Platform:** the PowerShell runner.
- **Agent:** runs scripts for system rules before `Power`.
- **UI:** a registry entry with a warning.

**Tech Stack:** Rust (wait-timeout, already in platform), React 18 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-12-04-run-script-design.md`. This plan follows `2026-12-04-schedule-power.md` on the same branch: it uses `Action::needs_file`, system rules and the agent's system runner.

## Global Constraints

- **Additive model.** `schemaVersion` stays 1. Default timeout 300, range 1 to 3600.
- **Command:** `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File <tmp.ps1>`.
  - `CREATE_NO_WINDOW`.
  - The temp file is UTF-8 **with BOM**, under `{data_dir}\tmp`, deleted afterwards.
  - Environment: `WINFLOW_FILE` (file rules only) and `WINFLOW_RULE`.
- **Never** executed in simulation. **Never** re-run automatically after a crash. A run containing a successful script step is **not undoable**.
- **Verbatim texts:**
  - `Le script est vide.`
  - `Délai du script : entre 1 et 3600 secondes.`
  - `Le script a échoué (code {n}) : {fin de la sortie d'erreur}` (last 500 chars)
  - `Le script a dépassé {n} s : arrêté.`
  - `Script non exécuté en simulation`
  - `Le script a été interrompu par l'arrêt de l'agent : vérifiez son effet avant de réessayer.`
  - label `Exécuter un script`; fields `Script PowerShell`, `Délai maximal (s)`
  - summary `Exécuter un script ({n} ligne(s))`
  - warning `Un script s'exécute avec vos droits et peut tout faire sur ce PC. N'ajoutez que des scripts que vous comprenez. Une règle qui contient un script ne pourra pas être partagée.`

## Review Focus

1. **A script with accents (`Write-Output "Été"`) or a path with accents in `WINFLOW_FILE`:** both are read correctly. Test: Task 1 `script_reads_accents_and_env` (Windows only).
2. **A script that never ends (`Start-Sleep 999`) with `timeout_secs = 1`:** the process is killed and the error text matches. Test: Task 1 `script_timeout_kills_process`.
3. **The agent crashes mid-script, then restarts:** the script is not run again, and the job fails with the verbatim message. Test: Task 1 `reconcile_does_not_rerun_script`.
4. **Undo on a run with a script step:** no button, and the agent refuses. Test: Task 1 `undo_plan_empty_when_script_ran`.
5. **A system rule `Idle` → script → shutdown:** the script runs before the countdown, and a script failure prevents the shutdown. Test: Task 2 `system_rule_script_failure_blocks_power`.

---

### Task 1: Core + platform — the action end to end on files

**Files:**
- Modify:
  - `crates/core/src/model.rs`: `Action::RunScript { script: String, timeout_secs: u32 }`, kind `"runScript"`, `needs_file() == false`.
  - `validate.rs`
  - `actions.rs`: `plan_action` note `Script non exécuté en simulation`, output = input; `apply_step` calls `ctx.script`.
  - `crates/core/src/convert.rs` or a new `script.rs`: `pub trait ScriptRunner: Send + Sync { fn run(&self, script: &str, file: Option<&Path>, rule_name: &str, timeout: Duration) -> Result<(), String>; }`.
  - `ActionContext`: gains `script: Option<&'a dyn ScriptRunner>`; `None` → step error `Exécution de script indisponible.`
  - `reconcile.rs`: a started `RunScript` intent → failed with the verbatim message, not re-run.
  - `undo.rs`: `plan` returns empty if any successful step has action `runScript`.
  - `crates/platform/src/script.rs`: `PowerShellRunner { tmp_dir: PathBuf }` implementing `ScriptRunner`.
  - `crates/agent/src/dispatcher.rs` and `app.rs`: build `PowerShellRunner` with `data_dir/tmp` and pass it in the context.
  - Desktop simulation: unchanged (plan only).
- Test: `crates/core/tests/{model,actions,simulate,reconcile,undo}.rs`, `crates/platform/src/script.rs` tests.

**Interfaces (produced):** `ScriptRunner`, `PowerShellRunner::new(tmp_dir)`, `ActionContext.script`.

- [ ] **Step 1: failing tests.**
  - `run_script_json_round_trip` (`{"type":"runScript","script":"…","timeoutSecs":300}`).
  - `validate_rejects_empty_script` and `validate_script_timeout_bounds`.
  - `script_step_passes_file_and_keeps_path` (fake runner records its args).
  - `script_failure_is_permanent` (fake runner `Err` → step error, not transient).
  - `simulation_marks_script_not_run`.
  - `reconcile_does_not_rerun_script`.
  - `undo_plan_empty_when_script_ran`.
  - platform, `#[cfg(windows)]`:
    - `script_reads_accents_and_env`: the script writes `$env:WINFLOW_FILE` and `"Été"` to an out file; assert the UTF-8 content.
    - `script_exit_code_reported`: `exit 3` → `Le script a échoué (code 3) : …`.
    - `script_timeout_kills_process`.
    - `script_temp_file_removed`.
- [ ] **Step 2:** FAIL → implement → PASS (`cargo test --workspace`, clippy, fmt). Commit the bindings. The UI must keep compiling: add a minimal `runScript` registry entry, whose full form comes in Task 2.
- [ ] **Step 3:** commit `feat(core): run a PowerShell script action`.

### Task 2: System rules, UI, docs

**Files:**
- Modify:
  - The agent system runner (from the schedule plan, Task 4/5): for a system rule, run the `RunScript` actions in order with `file = None`, record one run with a step each, then hand `Power` to the `PowerRunner` only if every script succeeded.
  - `apps/desktop/src/lib/{defaults.ts,kinds.tsx,validate.ts}`:
    - default `{ type: "runScript", script: "", timeoutSecs: 300 }`;
    - the form: a monospace textarea `Script PowerShell`, a number field `Délai maximal (s)`, and the warning always shown above;
    - the summary.
  - `docs/ARCHITECTURE.md` §6.2 (`RunScript` row), §13.2 `✅ Fait :`, §15 (rules with a script are excluded from sharing).
  - `docs/ACCEPTANCE.md` scenario 25: a rule on a folder with the script `Add-Content "$env:WINFLOW_FILE.log" 'vu'`; check the history and the log, then a script with `exit 2` gives the failure message.
- Test: `crates/agent/tests/scheduler.rs` (or `power.rs`), `RuleEditor.test.tsx`, `validate.test.ts`.

- [ ] **Step 1: failing tests.**
  - `system_rule_script_failure_blocks_power`.
  - `system_rule_runs_scripts_then_power`.
  - UI: adding « Exécuter un script » shows the warning and the textarea; an empty script shows `Le script est vide.`
- [ ] **Step 2:** FAIL → implement → full checks PASS.
- [ ] **Step 3:** commit `feat: PowerShell scripts in system rules and the editor`.
