# Canvas and Branches Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the form editor with a node canvas, and let one rule send each file down a different path, with branches that can join again.

**Architecture:** A rule becomes `trigger` + `flow` (nodes and edges). A file always walks a single path, so a run stays a linear list of journaled steps: queue, crash recovery and undo keep their logic, and each crossed branch is one more step. The UI edits the flow with a pure reducer; React Flow only draws it. Rules saved by v0.3 are converted when read.

**Tech Stack:** Rust (serde, ts-rs, rusqlite, windows-sys), Tauri 2, React 18 + TypeScript, `@xyflow/react` 13, Tailwind 4, Vitest.

**Spec:** `docs/superpowers/specs/2026-12-22-canvas-branches-design.md`. It amends `docs/ARCHITECTURE.md` §5, §6, §10, §14.

## Global Constraints

- **Branch:** all work on `feat/canvas-branches`, cut from `main`. Never add a Claude co-author or a "Generated with" line to a commit or PR.
- **One dependency added:** `@xyflow/react` `^13`. Nothing else, in Rust or in JS.
- **v0.3 rules behave exactly as before.** Existing tests keep their assertions. They may only change how they *build* a rule (`RuleV1 { … }.into()`), except where a task names the assertion that changes.
- **Never overwrite, lose or process a file twice.** No engine shortcut may weaken §6.6.
- **"Progress" means actions, never crossed branches.** Anything that today tests `step_index > 0` must count steps whose `action != "branch"`.
- **TS types come only from ts-rs** (`cargo test -p winflow-core -p winflow-store -p winflow-ipc` regenerates `apps/desktop/src/bindings`). Never edit them by hand.
- **French UI, sentence case.** No `<select>` left in the rule editor. Color is never the only signal. Text contrast ≥ 4.5:1.
- **pnpm:** call `corepack pnpm@11.25.0 …` from `apps/desktop`; the global pnpm refuses this project.
- **Between Task 3 and Task 9 the UI does not type-check** (the bindings change first). Tasks 3–6 are gated by `cargo test -p <crate>`, Tasks 7–8 by the named Vitest files, Task 9 restores `tsc`.
- **Verbatim texts:**
  - Else port label: `Sinon`. Converted case label: `Correspond`.
  - `L'étape « {étape} » n'est reliée à rien.`
  - `Le flux contient une boucle.`
  - `Une sortie ne peut mener qu'à une étape.`
  - `Un lien mène à une étape inconnue.`
  - `Donnez un nom à chaque cas.`
  - `Le cas « {cas} » n'a aucune condition.`
  - `Une seule conversion PDF par chemin.` (replaces `… par règle.`)
  - `Une seule action « Éteindre / redémarrer / veille » par règle.`
  - `Cette règle ne porte sur aucun fichier : l'embranchement n'est pas possible.`
  - `Copie de sauvegarde impossible : {erreur}`
  - `L'agent se met à jour : réessayez dans quelques secondes.`

## Review Focus

1. **A file saved again just after its run crossed a branch and failed.** The new save must be processed: crossing a branch must not mark the source as Winflow's own output. Test: Task 5 `branch_crossing_does_not_hide_a_new_save`.
2. **A file changed while the agent was off, whose earlier job only crossed a branch.** Catch-up must still pick it up. Test: Task 4 `engine_outputs_ignores_crossed_branches`.
3. **Suppr or Ctrl+Z pressed while typing in the panel.** They edit the text; no step disappears and the flow does not step back. Test: Task 9 `typing keys never touch the flow`.
4. **No room or no right to write the safety copy of the database.** The save is refused with a clear message and no rule is rewritten. Test: Task 4 `failed_backup_refuses_the_save`.
5. **A power step merged into from several branches in a folder batch.** One countdown at the end of the batch, never one per file. Test: Task 5 `merged_power_fires_once_per_batch`.

## File Map

| File | Responsibility |
|---|---|
| `crates/core/src/flow.rs` (new) | Flow types, walking, choosing a case |
| `crates/core/src/rule_v1.rs` (new) | v0.3 rule shape and its conversion |
| `crates/core/src/{model,engine,validate,simulate,undo}.rs` | Rule on a flow; run, validate and simulate it |
| `crates/store/src/{rules,jobs}.rs`, `backup.rs` (new) | Format 2, old snapshots, retry, safety copy |
| `crates/agent/src/{dispatcher,scheduler}.rs` | Selection, batch power, system rules |
| `crates/platform/src/process.rs` (new), `apps/desktop/src-tauri/src/agent_process.rs` | Replace an outdated agent |
| `apps/desktop/src/lib/{flow,layout,undoable,ruleDraft,validate,kinds}.ts(x)` | Editing logic, no canvas |
| `apps/desktop/src/features/editor/*` (new) | Canvas, nodes, panel, library, test path |
| `apps/desktop/src/features/shell/*` (new), `features/rules/*`, `features/history/*` | Sidebar, list with mini-flows, history trail |

---

### Task 1: Core — flow model and v0.3 conversion

**Files:**
- Create: `crates/core/src/flow.rs`, `crates/core/src/rule_v1.rs` (+ `pub mod` and re-exports in `lib.rs`)
- Test: `crates/core/tests/flow.rs`

**Interfaces (produced):** all serde camelCase and `#[ts(export)]`, except `RuleV1`.

```rust
pub const TRIGGER: &str = "trigger";
pub const OUT: &str = "out";
pub const ELSE: &str = "else";
pub const ELSE_LABEL: &str = "Sinon";
/// `StepRecord::action` and `PlannedStep::action` of a crossed branch.
pub const BRANCH: &str = "branch";

pub struct Position { pub x: f64, pub y: f64 }
pub struct Flow { pub trigger_position: Option<Position>, pub nodes: Vec<Node>, pub edges: Vec<Edge> }  // Default
pub struct Node { pub id: String, pub position: Option<Position>, pub kind: NodeKind }
#[serde(tag = "type")]
pub enum NodeKind { Action { action: Action }, Branch { cases: Vec<Case> } }
pub struct Case { pub id: String, pub label: String, pub match_mode: MatchMode, pub conditions: Vec<Check> }
pub struct Check { pub negate: bool, pub condition: Condition }
pub struct Edge { pub from: String, pub port: String, pub to: String }

impl Flow {
    /// Actions chained from the trigger; ids `n1`, `n2`, …
    pub fn line(actions: Vec<Action>) -> Flow;
    pub fn node(&self, id: &str) -> Option<&Node>;
    pub fn next(&self, from: &str, port: &str) -> Option<&Node>;
    /// Whether this file reaches an action from the trigger.
    pub fn takes(&self, facts: &FileFacts) -> bool;
    /// The rule's only `Power` action, wherever it is.
    pub fn power(&self) -> Option<(PowerMode, u32)>;
    /// The nodes in link order when no branch exists; `None` with a branch.
    pub fn as_line(&self) -> Option<Vec<&Node>>;
}
/// First case that holds, top to bottom, as (port, label); else `(ELSE, ELSE_LABEL)`.
pub fn choose<'a>(cases: &'a [Case], facts: &FileFacts) -> (&'a str, &'a str);

/// The rule as v0.3 stored it (today's `Rule` fields).
pub struct RuleV1 { pub id, pub name, pub enabled, pub trigger, pub match_mode, pub conditions, pub actions }
impl RuleV1 { pub fn into_flow(trigger: &Trigger, match_mode: MatchMode, conditions: Vec<Condition>, actions: Vec<Action>) -> Flow; }
```

A walk is bounded by `nodes.len()` steps, so a corrupt cyclic flow ends instead of hanging.

- [ ] **Step 1: Write the failing tests**

```rust
// Fixture `tri()`: trigger → b{ c1 "Images" ext jpg ; c2 "Factures" name contains "facture" } ;
// c1 → move Photos → notify ; c2 → rename → notify ; else → nothing. One shared `notify` node.
#[test] fn first_true_case_wins()        // facture.jpg → ("c1", "Images")
#[test] fn else_when_no_case_holds()     // notes.txt → ("else", "Sinon")
#[test] fn negate_inverts_one_condition()// ext jpg AND NOT name contains "brouillon": a.jpg holds, brouillon.jpg does not
#[test] fn case_mode_any_and_all()
#[test] fn takes_is_false_when_the_path_ends_before_an_action() // notes.txt
#[test] fn two_branches_can_share_the_next_node() // next(move,"out") and next(rename,"out") are the same id
#[test] fn cyclic_flow_does_not_hang()   // two branches pointing at each other: takes() == false
#[test] fn v1_with_conditions_becomes_branch_then_line() {
    let f = RuleV1::into_flow(&watch(), All, vec![ext("pdf")], vec![rename(), mv()]);
    assert_eq!(ids(&f), ["n1", "n2", "n3"]);
    assert_eq!(f.edges, [e("trigger","out","n1"), e("n1","c1","n2"), e("n2","out","n3")]);
    // n1 = one case, id "c1", label "Correspond", every `negate` false
}
#[test] fn v1_without_conditions_has_no_branch()  // equals Flow::line(actions)
#[test] fn v1_system_rule_drops_hidden_conditions()
#[test] fn flow_json_is_camel_case()     // contains "matchMode", "triggerPosition", {"type":"branch"}
```

- [ ] **Step 2: Run** `cargo test -p winflow-core --test flow` — Expected: FAIL, unresolved imports.
- [ ] **Step 3: Implement** both modules with the signatures above. `Rule` is untouched in this task.
- [ ] **Step 4: Run** `cargo test -p winflow-core` — Expected: PASS, new `Flow.ts`, `Node.ts`, `NodeKind.ts`, `Case.ts`, `Check.ts`, `Edge.ts`, `Position.ts` bindings.
- [ ] **Step 5: Commit** `feat(core): flow model with branches, and conversion of v0.3 rules`

---

### Task 2: Core — run a flow, durably

**Files:**
- Modify: `crates/core/src/engine.rs`, `journal.rs` (`StepIntent`), `actions.rs` (`StepEnv`), `testing.rs` (`CrashingJournal::resume_state`)
- Test: `crates/core/tests/{engine,crash_points,undo}.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:

```rust
// StepRecord derives Default and gains, all #[serde(default)]:
pub node_id: Option<String>, pub port: Option<String>, pub label: Option<String>
// StepIntent gains #[serde(default)] pub node_id: Option<String>
// StepEnv gains pub node_id: Option<&'a str>, copied into every intent.

pub struct ChainState {
    pub next_index: usize,          // steps already recorded, branches included; names the work files
    pub current: PathBuf,
    /// Last finished node and the port it left by; `None`: start at the trigger.
    pub after: Option<(String, String)>,
    /// Reconciled first; its node is then the one to run, whatever `after` says.
    pub intent: Option<StepIntent>,
}
/// `after` as the recorded steps give it: the last step's node, with its port or `OUT`.
pub fn position_after(steps: &[StepRecord]) -> Option<(String, String)>;
/// Whether a step is an action (progress), not a crossed branch.
pub fn is_action(step: &StepRecord) -> bool;
pub fn run_flow_durable(flow: &Flow, state: ChainState, ctx: &ActionContext, journal: &dyn Journal,
                        token: &str, on_target: &dyn Fn(&Path)) -> ChainOutcome;
```

`run_chain_durable` disappears; `run_chain` and `run_chain_with` keep their signatures over `Flow::line`.

Behavior the tests pin:
- A branch reads `FileFacts::from_path(current)` at that moment, then calls `journal.step_done` with `action: "branch"`, `input == output == current`, its `node_id`, `port`, `label`, and no produced file. It writes no intent.
- If the file cannot be read there: `NotFound` gives `SourceMissing`, anything else `ActionError::from(io)`; the failed record carries the branch's `node_id`.
- A port with no link ends the run normally.

- [ ] **Step 1: Write the failing tests**

```rust
// engine.rs
#[test] fn each_file_follows_its_own_path()        // plage.jpg, facture.pdf, notes.txt on `tri()`
#[test] fn conditions_see_the_file_after_a_conversion() // convert → branch(ext pdf) → move A | else → move B: ends in A
#[test] fn conditions_see_the_new_name_after_a_rename()
#[test] fn after_a_copy_the_branch_sees_the_original()
#[test] fn crossed_branches_are_recorded() {
    // steps: [branch(port c1, label "Images", input == output), move, notify], each with its node_id
}
#[test] fn unreadable_file_at_a_branch_fails_with_source_missing()
// crash_points.rs
#[test] fn every_crash_point_in_a_branched_flow_resumes_to_the_same_result() {
    // flow: rename → branch → (c1: copy → move) → join → convert(keep_source false) → notify
    // for crash_at in 1..=calls, with `new` and `before_commit`: same names in in/, out/, out2/ as the reference
}
#[test] fn an_intent_wins_over_the_branch_that_led_to_it() {
    // intent on the move of c1, file already renamed so that c2 would now be chosen: the move of c1 is finished
}
// undo.rs
#[test] fn undo_ignores_crossed_branches()         // plan() of [branch, move] == plan() of [move]
```

Existing tests in these files build flows with `Flow::line(actions)` and keep their assertions.

- [ ] **Step 2: Run** `cargo test -p winflow-core` — Expected: FAIL to compile on `run_flow_durable`.
- [ ] **Step 3: Implement.** `resume_state` in `testing.rs` fills `after` from the last `StepDone`: `JournalCall::StepDone` gains `after: Option<(String, String)>`.
- [ ] **Step 4: Run** `cargo test -p winflow-core` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): run a branched flow, resumable at every step`

---

### Task 3: Core — rules use the flow

**Files:**
- Modify: `crates/core/src/{model,validate,simulate,engine,rule_v1,lib}.rs`, `actions.rs` (`PlannedStep`)
- Test: `crates/core/tests/{model,simulate,engine,common/mod}.rs`

**Interfaces:**
- `Rule { id, name, enabled, trigger, flow: Flow }`; `impl From<RuleV1> for Rule`.
- `RuleV1` derives `Deserialize`.
- `pub fn rule_from_json(json: &str) -> Result<Rule, serde_json::Error>`: a `flow` key means the current shape, otherwise `RuleV1`.
- `PlannedStep` gains `node_id`, `port`, `label` (`Option<String>`); a crossed branch is a planned step with `target == next == input`.
- `Simulation.matched` = an action was reached. When `false`, `steps` still lists the branches crossed.
- `run_rule` returns `Skipped` when no action was reached.

- [ ] **Step 1: Write the failing tests.** `common::sample_rule()` and local builders become `RuleV1 { … }.into()`. New tests:

```rust
// model.rs — each asserts the exact verbatim message
#[test] fn validate_rejects_an_unlinked_step()      // "L'étape « Déplacer vers » n'est reliée à rien."
#[test] fn validate_rejects_a_loop()
#[test] fn validate_rejects_two_links_from_one_port()
#[test] fn validate_rejects_a_link_to_an_unknown_step()
#[test] fn validate_rejects_a_case_without_name_or_condition()
#[test] fn validate_rejects_a_flow_without_action()  // branch only: "Ajoutez au moins une action."
#[test] fn validate_rejects_two_power_steps()
#[test] fn validate_rejects_a_step_after_power()     // existing message « … doit être la dernière. »
#[test] fn pdf_twice_on_one_path_is_refused_but_once_per_branch_is_fine()
#[test] fn system_rule_rejects_a_branch()
#[test] fn an_empty_else_is_valid()
#[test] fn normalized_cleans_extensions_inside_cases()
#[test] fn rule_from_json_reads_both_shapes()
// simulate.rs
#[test] fn simulation_matches_the_real_run_on_every_path() // each file of `tri()`: same final path
#[test] fn simulation_lists_the_branches_of_an_unmatched_file()
#[test] fn size_conditions_after_a_simulated_conversion_use_the_original_size()
```

`validate_rejects_two_pdf_conversions` changes its expected text to `Une seule conversion PDF par chemin.`

- [ ] **Step 2: Run** `cargo test -p winflow-core` — Expected: FAIL to compile.
- [ ] **Step 3: Implement.** Order of messages: name, trigger, folder, "au moins une action", links (duplicate port, unknown target, loop, unlinked), cases, then today's action checks in node order. When links are broken, skip the path-dependent checks (PDF, power last) so that one mistake gives one message. A duplicate node id reports `Un lien mène à une étape inconnue.`
- [ ] **Step 4: Run** `cargo test -p winflow-core && cargo clippy -p winflow-core --all-targets -- -D warnings` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(core)!: a rule is a trigger and a flow`

---

### Task 4: Store — format 2, old snapshots, retry, safety copy

**Files:**
- Create: `crates/store/src/backup.rs`
- Modify: `crates/store/src/{lib,rules,jobs}.rs`
- Test: `crates/store/tests/{store,jobs}.rs`

**Interfaces:**
- `DEFINITION_SCHEMA_VERSION = 2`; `definition` = `{schemaVersion: 2, trigger, flow}`. Version 1, or none, decodes through `RuleV1`.
- `StoreError::Backup(String)`, displayed `Copie de sauvegarde impossible : {erreur}`.
- `Store::last_runs(&self) -> Result<Vec<LastRun>, StoreError>`; `pub struct LastRun { pub rule_id: i64, pub status: String, pub started_at: String }` (`#[ts(export)]`): newest run of each rule.
- `Store::batch_wants_power(&self, rule_id: i64, created_at: DateTime<Utc>) -> Result<bool, StoreError>`: `true` if no job of that pinned batch is `done`, or if a `done` one has a step `power`.
- `Job` keeps its fields. When a job's snapshot is a v0.3 one, `job_from_row` gives `steps[i].node_id` the id of action `i`, and the intent the id of action `intent.index`.
- `JobRow.step_index` = finished actions. `step_count` = number of actions when `flow.nodes` is one line after an optional first branch; otherwise `None`.

- [ ] **Step 1: Write the failing tests**

```rust
// store.rs
#[test] fn v1_definition_reads_as_a_flow_and_is_not_rewritten() // raw v1 row: list_rules OK, column text unchanged, set_enabled too
#[test] fn saving_writes_format_2()                 // replaces the assertion of `definition_is_versioned`
#[test] fn first_save_over_v1_rules_copies_the_database() {
    // winflow-avant-0.4.db exists beside the db, opens, and still holds "schemaVersion":1 for the edited rule
}
#[test] fn the_copy_is_never_overwritten()          // second save: same bytes
#[test] fn no_copy_without_v1_rules()
#[test] fn failed_backup_refuses_the_save()         // a directory named winflow-avant-0.4.db.tmp blocks it: Err(Backup), row unchanged
#[test] fn last_runs_gives_one_row_per_rule()
// jobs.rs
#[test] fn v03_job_in_flight_resumes_on_the_right_action() // raw v1 snapshot, 1 step done: steps[0].node_id == id of action 0
#[test] fn v03_intent_is_attached_to_its_action()
#[test] fn retry_after_only_branches_reselects_the_rule() {
    // [branch] recorded then failed: after retry_job → rule_snapshot None, steps [], step_index 0
}
#[test] fn retry_takes_the_edited_rule_when_the_walked_path_is_unchanged() // an untouched other branch was edited
#[test] fn retry_keeps_the_frozen_rule_when_a_walked_node_or_link_changed()
#[test] fn retry_ignores_moved_positions()          // only `position` differs: edited rule taken
#[test] fn engine_outputs_ignores_crossed_branches()
#[test] fn kept_source_after_convert_in_a_branch_is_already_processed() // `left_in_place` finds the action by node_id
#[test] fn batch_wants_power_table()                // empty batch, all ignored: true ; done with power: true ; done without: false
```

- [ ] **Step 2: Run** `cargo test -p winflow-store` — Expected: FAIL to compile.
- [ ] **Step 3: Implement.**
  - Copy: in `save_rule`, before the write, when the database is a file, a v1 definition exists and `winflow-avant-0.4.db` does not: `VACUUM INTO` a `.tmp` beside it (removed first if it is a leftover file), then rename.
  - Walked path, for retry: for each recorded step, its node (compare `kind` only) and the link that left it by its port, plus the link that entered it. The node of a pending intent must also still exist; its content may differ, as today (`retry_with_intent_but_no_step_takes_the_edited_rule`).
- [ ] **Step 4: Run** `cargo test -p winflow-store && cargo clippy -p winflow-store --all-targets -- -D warnings` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(store): rule format 2, with a safety copy and v0.3 jobs resumed`

---

### Task 5: Agent — selection, branches in the queue, system actions

**Files:**
- Modify: `crates/agent/src/{dispatcher,scheduler,power}.rs`
- Test: `crates/agent/tests/{dispatcher,queue,power,scheduler,watch_e2e,catchup,app,binary_e2e}.rs`

**Interfaces:** consumes `Flow::{takes, power, as_line}`, `run_flow_durable`, `position_after`, `is_action`, `Store::batch_wants_power`. Produces nothing new.

- [ ] **Step 1: Write the failing tests**

```rust
// dispatcher.rs
#[tokio::test] async fn a_rule_whose_path_ends_early_leaves_the_file_to_the_next_rule()
#[tokio::test] async fn branched_rule_sorts_three_files()       // through the real queue, history steps checked
#[tokio::test] async fn a_run_that_reaches_no_action_is_ignored() // file changed between selection and run: no history row
#[tokio::test] async fn branch_crossing_does_not_hide_a_new_save() // branch → move to a full/locked target fails; file rewritten: new job runs
#[tokio::test] async fn file_rule_power_only_on_its_branch()    // other branch done: no countdown
#[tokio::test] async fn batch_power_table()                     // via a scheduled folder: reached → fires ; none taken → fires ; all elsewhere → does not
#[tokio::test] async fn merged_power_fires_once_per_batch()
// queue.rs
#[tokio::test] async fn kill_inside_a_branch_then_restart_resumes() // single copy, source gone, one history row
// scheduler.rs
#[tokio::test] async fn system_rule_runs_scripts_in_link_order()   // nodes stored in reverse order
```

- [ ] **Step 2: Run** `cargo test -p winflow-agent` — Expected: FAIL to compile.
- [ ] **Step 3: Implement.**
  - `select`: `matches(…)` becomes `rule.flow.takes(&facts)`.
  - `run_chain`: `after: position_after(&job.steps)`. With no error and no action among the job's and the outcome's steps, call `ignore`.
  - `StoreJournal::step_done` and the end-of-run recording skip the loop guard for a `branch` step.
  - `report`: `final_path` and `undo` depend on "one action done", not on `step_index`.
  - `power_after`: a non-pinned job must have a `power` step in the store; a pinned batch asks `batch_wants_power`. The checks on failures, missed times and restarts stay as they are.
  - `fire_system` and the empty-folder case use `flow.as_line()` and `flow.power()`; script steps carry their `node_id`.
- [ ] **Step 4: Run** `cargo test -p winflow-agent && cargo clippy --workspace --exclude winflow-desktop --all-targets -- -D warnings` — Expected: PASS, all pre-existing agent tests included.
- [ ] **Step 5: Commit** `feat(agent): files follow branches, system actions follow them too`

---

### Task 6: Desktop backend — commands, test isolation, outdated agent

**Files:**
- Create: `crates/platform/src/process.rs`
- Modify: `crates/ipc/src/lib.rs`, `crates/agent/src/main.rs`, `crates/platform/src/lib.rs`, `apps/desktop/src-tauri/src/{commands,agent_process,lib}.rs`
- Test: `crates/platform/tests/process.rs`, `crates/ipc/tests/ipc.rs`, tests in `commands.rs` and `agent_process.rs`

**Interfaces:**
- `winflow_ipc::socket_name() -> String`: `WINFLOW_SOCKET` when set and not empty, else `SOCKET_NAME`. Used by `request`, `request_with_timeout` and the agent's `main`.
- `winflow_platform::stop_process(pid: u32, exe_name: &str) -> std::io::Result<()>`: opens the process, compares the file name of its image (case-insensitive), terminates it and waits up to 5 s. Another name gives `ErrorKind::PermissionDenied`; a missing process gives `Ok`. Non-Windows: `ErrorKind::Unsupported`.
- `agent_process::must_replace(status: &AgentStatus, running_jobs: bool) -> Replace`, with `enum Replace { No, Wait, Now }`: same version → `No`; a running job or a pending power action → `Wait`; else `Now`.
- Commands: `last_runs() -> Vec<LastRun>` (new); `save_rule` becomes `async` and first refuses, with the verbatim text, while an answering agent has another version. An agent that does not answer never blocks a save.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn socket_name_follows_the_environment()
#[cfg(windows)] #[test] fn stop_process_ends_the_named_process()      // spawn `ping -n 30 127.0.0.1`
#[cfg(windows)] #[test] fn stop_process_refuses_another_program()     // same child, name "winflow-agent.exe": Err, child alive
#[test] fn replace_table()                                            // No / Wait (job) / Wait (power) / Now
#[test] fn save_is_refused_while_the_agent_is_outdated()              // pure helper on Option<AgentStatus>
```

- [ ] **Step 2: Run** `cargo test -p winflow-ipc -p winflow-platform` — Expected: FAIL.
- [ ] **Step 3: Implement.** `bootstrap_agent` checks the status at start, then every 2 s while the answer is `Wait`. On `Now`: `stop_process(status.pid, "winflow-agent.exe")`, then `spawn_detached`. An error is printed and retried at the next tick.
- [ ] **Step 4: Run** `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-agent.ps1 -Configuration debug`, then `cargo test --workspace` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(desktop): replace an outdated agent, and allow an isolated test profile`

---

### Task 7: UI logic — editing a flow

**Files:**
- Create: `apps/desktop/src/lib/{flow,layout,undoable}.ts`
- Modify: `apps/desktop/src/lib/{ruleDraft,validate,rules,defaults,jobs}.ts`, `src/api.ts`
- Test: `flow.test.ts`, `layout.test.ts`, `undoable.test.ts`, `ruleDraft.test.ts`, `validate.test.ts`, `jobs.test.ts` in `src/lib`

**Interfaces:**

```ts
// flow.ts
export const TRIGGER = "trigger", OUT = "out", ELSE = "else";
export type StepKind = ActionType | "branch";
export function ports(flow: Flow, id: string): { id: string; label: string }[]; // branch: cases then Sinon; power: none
export function target(flow: Flow, from: string, port: string): string | null;
export function wouldLoop(flow: Flow, from: string, to: string): boolean;
export function freshId(flow: Flow): string;            // "n" + (largest number used + 1)
export function unlinked(flow: Flow): Set<string>;      // node ids not reachable from the trigger
export function mapWalk(steps: PlannedStep[]): { nodes: Set<string>; links: Map<string, string> }; // link key `${from}:${port}` → file name

// ruleDraft.ts — replaces the condition/action cases
| { type: "setName" | "setEnabled" | "setTrigger", … }  // unchanged
| { type: "insert"; id: string; kind: StepKind; at: { from: string; port: string } }
| { type: "setAction"; id: string; action: Action }
| { type: "setCases"; id: string; cases: Case[] }       // links of removed cases go with them
| { type: "remove"; id: string }
| { type: "link"; from: string; port: string; to: string | null }
| { type: "place"; positions: Record<string, Position> } // every node and the trigger
| { type: "tidy" }                                       // forgets every position

// layout.ts
export const COLUMN = 260, ROW = 110;
export function layout(flow: Flow): Record<string, Position>; // stored positions win; missing ones are computed

// undoable.ts
export function useUndoable<S, A extends { type: string }>(reducer, initial: S):
  { state: S; dispatch: Dispatch<A>; undo(): void; redo(): void; dirty: boolean };

// validate.ts
export type Problem = { nodeId: string | null; message: string };
export function validateRule(rule: Rule): Problem[];     // same messages as the Rust side
// api.ts: lastRuns(): Promise<LastRun[]>
```

- [ ] **Step 1: Write the failing tests**, one per line:
  - `insert` on a free port links the new step; on a used port puts it between the two; a branch inserted there keeps the rest on its first case.
  - `insert` when positions are stored: the new node sits at `x + COLUMN` of its source, and everything after it moves by `COLUMN`.
  - `insert` of `branch` starts with one case, label `Cas 1`, `matchMode: "all"`, one `extension` condition.
  - `remove` of a middle action joins both sides; with several incoming links, all are joined.
  - `remove` of a branch keeps the target of its first linked port; the other targets are in `unlinked()`.
  - `setCases` without a linked case drops its link; the rest of the rule is unchanged.
  - `link` replaces the old link of the port; to `null` removes it; making a loop, to itself, or to the trigger returns the same object.
  - The reducer never mutates its input (kept from today's test).
  - `layout`: a converted v0.3 rule gives one row with growing `x`; three branches give three rows, the branch centered on them; a joined node is right of all its sources; no two nodes share a place; an unlinked node goes below.
  - `useUndoable`: consecutive `setAction` on the same id, or `setName`, undo as one; any other action starts a new entry; `redo` is lost after a new change; `dirty` is false again after undoing everything.
  - `validateRule`: every verbatim message of this plan, with the right `nodeId`; two problems on two nodes give two entries.
  - `jobStatusLabel`: `stepCount: null` gives `En cours (étape 2)`; a known count keeps `étape 2/3`.
- [ ] **Step 2: Run** `corepack pnpm@11.25.0 vitest run src/lib` — Expected: FAIL.
- [ ] **Step 3: Implement.** `layout`: column = longest path from the trigger; rows given depth-first in port order, a parent centered on the children it was first to reach.
- [ ] **Step 4: Run** the same command — Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): edit a flow without a canvas`

---

### Task 8: UI — step kinds, panel forms, colors

**Files:**
- Create: `apps/desktop/src/components/ui/{segmented,tag-input}.tsx`; `src/features/editor/{StepLibrary,TriggerForm,BranchForm,StepPanel}.tsx`
- Modify: `src/lib/kinds.tsx`, `src/index.css`
- Delete: `src/features/rules/{TriggerSection,ConditionsSection,ActionsSection}.tsx`, `TriggerSection.test.tsx` (its assertions move to `TriggerForm.test.tsx`)
- Test: `src/features/editor/{StepLibrary,TriggerForm,BranchForm,StepPanel}.test.tsx`

**Interfaces:**
- `ActionKindDef` and `ConditionKindDef` gain `icon: LucideIcon`; `ConditionKindDef` gains `negatedLabel: string` (`L'extension n'est pas`, `Le nom ne contient pas`, `Le nom ne correspond pas au motif`, `Plus petit que (Ko)`, `Plus grand que (Ko)`).
- `TRIGGER_KINDS: Record<TriggerType, { label: string; icon: LucideIcon; summary(t): string }>`, `BRANCH_KIND = { label: "Embranchement", icon: LucideIcon }`, `EXTENSION_SETS` = Images `jpg jpeg png gif webp heic`, Documents `pdf doc docx xls xlsx ppt pptx odt txt`, Vidéos `mp4 mkv avi mov webm`, Archives `zip rar 7z tar gz`.
- `<Segmented label options value onChange />`: native radio inputs under a `fieldset`, so arrow keys work without code.
- `<TagInput label value: string[] onChange />`: Enter, comma or leaving the field adds a tag; Backspace in an empty field removes the last one.
- `<StepLibrary system={boolean} hasNext={boolean} onPick(kind: StepKind) />`: tiles in two groups, `Si` and `Alors`. A tile that cannot be used stays visible, `aria-disabled`, with its reason: `Demande un dossier` (system rule), `Doit être la dernière étape` (power before another step), `Déjà dans cette règle` (second power).
- `<StepPanel rule selected problems hasConverter dispatch onSelect onDelete />`: the form of the selection, its problems, then « Sorties » : one row per port with its target and a « Changer » button that lists the possible targets and `Rien`.
- CSS tokens in `:root`: `--when`, `--if`, `--then` and `--when-soft`, `--if-soft`, `--then-soft`, exposed in `@theme inline` as `--color-*`. Hues 195, 295, 50; text lightness ≤ 0.5, soft lightness ≥ 0.95.

- [ ] **Step 1: Write the failing tests:**
  - `TriggerForm`: today's six trigger assertions, with the kind chosen by tile; changing kind and coming back does not keep another kind's fields.
  - `BranchForm`: add, rename, reorder and remove a case; the last case cannot be removed; switching a condition to « n'est pas » sets `negate`; « Images » fills the extensions; `2` in « Taille minimale (Ko) » gives `2048` bytes.
  - `StepLibrary`: each disabled reason above; picking a disabled tile does nothing.
  - `StepPanel`: the script warning, the missing converter message and the rename preview still show; « Changer » relinks a port with the keyboard only; targets that would make a loop are not offered.
  - No form in `kinds.tsx` renders a `combobox` role.
- [ ] **Step 2: Run** `corepack pnpm@11.25.0 vitest run src/features/editor` — Expected: FAIL.
- [ ] **Step 3: Implement.** Power modes become four tiles through `Segmented`. `NativeSelect` is deleted with its last use.
- [ ] **Step 4: Run** the same command — Expected: PASS. Check the contrast of each color on its soft pair and on white: ≥ 4.5:1.
- [ ] **Step 5: Commit** `feat(ui): step library and panel forms, without drop-down menus`

---

### Task 9: UI — the canvas editor

**Files:**
- Create: `apps/desktop/src/features/editor/{FlowCanvas,nodes,FlowEdge,RuleEditor}.tsx`, `src/test/reactFlow.ts`
- Modify: `package.json`, `pnpm-lock.yaml`, `src/features/rules/RulesPage.tsx` (import only), `src/test/setup.ts`
- Delete: `src/features/rules/{RuleEditor.tsx,RuleEditor.test.tsx}`
- Test: `src/features/editor/RuleEditor.test.tsx`

**Interfaces:**
- `<RuleEditor initial?: Rule onDone(saved: Rule) onCancel() />`: same contract as today.
- `<FlowCanvas rule selected problems walk={ReturnType<typeof mapWalk> | null} onSelect onInsert(at) dispatch />`.
- Node cards are 200 px wide; long texts are cut with an ellipsis and a `title`.

- [ ] **Step 1: Add the dependency and the test shim.** Run `corepack pnpm@11.25.0 add @xyflow/react@^13`. `src/test/reactFlow.ts` holds the ResizeObserver / DOMMatrixReadOnly / offset / getBBox shim from the React Flow testing guide, called from `setup.ts`.
- [ ] **Step 2: Write the failing tests:**
  - A new rule shows the trigger tiles and one trigger node.
  - « + » after the trigger, then « Déplacer vers », then a destination, then « Enregistrer » calls `saveRule` with one node linked to the trigger.
  - « + » on a link inserts between both steps.
  - A converted v0.3 rule saved untouched sends the same `flow` it received.
  - Saving without a name shows the message, calls nothing, and focuses the field; a faulty step has a badge, and clicking its message selects it.
  - Suppr on a selected step removes it; `typing keys never touch the flow`: Suppr and Ctrl+Z inside a panel field change neither nodes nor history.
  - Ctrl+Z and Ctrl+Y outside a field undo and redo an insertion.
  - Leaving with changes asks `Quitter sans enregistrer ?` with `Continuer l'édition` and `Quitter` ; leaving without changes does not.
  - A save refused by the backend keeps the editor open with each line of the message.
  - « Ranger » after a drag sends a flow whose positions are all `null`.
- [ ] **Step 3: Run** `corepack pnpm@11.25.0 vitest run src/features/editor` — Expected: FAIL.
- [ ] **Step 4: Implement.** The reducer owns nodes and links: React Flow is controlled, and only drag-in-progress positions live in local state, sent as one `place` when the drag ends. `isValidConnection` uses `wouldLoop`. `deleteKeyCode="Delete"`. `ariaLabelConfig` in French. Below 1000 px of width the panel covers the right of the canvas and closes with Échap.
- [ ] **Step 5: Run** `corepack pnpm@11.25.0 vitest run && corepack pnpm@11.25.0 tsc --noEmit && corepack pnpm@11.25.0 build` — Expected: `RulesPage`, `HistoryPage` and shell tests may still need fixtures with `flow`; update those fixtures here. All PASS.
- [ ] **Step 6: Look at it.** Start Vite, open the editor at 1100 × 720 and 800 × 560, screenshot both.
- [ ] **Step 7: Commit** `feat(ui): canvas editor`

---

### Task 10: UI — see a file travel

**Files:**
- Create: `apps/desktop/src/features/editor/TestBar.tsx`
- Modify: `RuleEditor.tsx`, `FlowCanvas.tsx`, `FlowEdge.tsx`, `nodes.tsx`
- Delete: `src/features/rules/SimulationPanel.tsx` and its test (assertions move)
- Test: `src/features/editor/TestBar.test.tsx`

**Interfaces:** `<TestBar rule onProblems(p: Problem[]) onResult(s: Simulation | null) />`; consumes `mapWalk`.

- [ ] **Step 1: Write the failing tests:**
  - « Tester » on an invalid rule opens no file picker and shows the problems.
  - After a file is chosen: walked nodes carry `data-walk="on"`, the others `data-walk="off"`; each walked link shows the file name at that point; `Simulation : aucun fichier n'a été modifié.` is shown.
  - An unmatched file lights the branch and « Sinon », with `Ce fichier ne correspond pas aux conditions : rien ne serait fait.`
  - A step error is shown on its node.
  - After a conversion or a script: `Taille et contenu inconnus après cette étape.`
  - Any change to the rule clears the path. With reduced motion, the whole path lights at once.
- [ ] **Step 2: Run** the file — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** — Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): the tested file lights its path`

---

### Task 11: UI — sidebar, rules as mini-flows

**Files:**
- Create: `src/features/shell/{Sidebar,PowerBanner,useAgentStatus}.tsx`, `src/features/rules/MiniFlow.tsx`
- Modify: `src/App.tsx`, `src/features/rules/RulesPage.tsx`, `src/features/agent/AutostartToggle.tsx`, `index.html` (title `Winflow`)
- Delete: `src/features/agent/AgentBanner.tsx` (its tests move to `src/features/shell/Shell.test.tsx`)
- Test: `Shell.test.tsx`, `MiniFlow.test.tsx`, `RulesPage.test.tsx`

**Interfaces:** `<MiniFlow rule />`: icons in order along the first linked path, at most 7 then `+n`; a branch shows its number of ports (`3 chemins`). The whole has one text alternative, for example `Fichier arrivé, embranchement à 3 chemins, déplacer vers, notifier`.

- [ ] **Step 1: Write the failing tests:**
  - Every assertion of `AgentBanner.test.tsx` still holds (stopped, start, one toast per stop, countdown, cancel, cancel error), with one polling for the whole app.
  - The countdown banner shows on both pages and inside the editor.
  - A rule row shows its last run (`Réussi` or `Échec`, and the date), or `Jamais exécutée`; a failure of `lastRuns` hides that text and keeps the list.
  - Clicking the name opens the editor; the switch, « Exécuter maintenant » and « Supprimer » do not.
  - `MiniFlow`: line, branch, 10 steps, trigger only.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `vitest run` and `tsc --noEmit` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): sidebar and rules shown as flows`

---

### Task 12: UI — history as a trail

**Files:**
- Create: `src/features/history/RunTrail.tsx`
- Modify: `src/features/history/{HistoryPage,QueueSection}.tsx`, `src/lib/kinds.tsx` (`stepLabel("branch")` = `Embranchement`)
- Test: `RunTrail.test.tsx`, `HistoryPage.test.tsx`

- [ ] **Step 1: Write the failing tests:**
  - A branched run shows its steps in order, `Cas : Images` at the branch, and the file name after each step that changed it.
  - The failed step carries its error, an icon and the text `Échec`; steps after it do not exist.
  - A run from v0.3 (no `nodeId`) and a script run without a file both render.
  - A run with no step shows `run.error`.
  - Retry, undo, queue and confirmation assertions of today still pass.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `vitest run` and `tsc --noEmit` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): a run is shown as the path it took`

---

### Task 13: Version, documents, installer

**Files:**
- Modify: `Cargo.toml`, `crates/agent/Cargo.toml`, `apps/desktop/src-tauri/{Cargo.toml,tauri.conf.json}`, `apps/desktop/package.json`, `Cargo.lock`; `README.md`; `docs/ARCHITECTURE.md`; `docs/ACCEPTANCE.md`
- Create, only if step 2 shows it is needed: `apps/desktop/src-tauri/installer-hooks.nsh`

- [ ] **Step 1: Set 0.4.0** in the five files; `cargo check --workspace` updates the lock.
- [ ] **Step 2: Installer with a running agent.** Run `corepack pnpm@11.25.0 tauri build`, then read the generated `target/release/nsis/x64/installer.nsi`. If it only stops the main program and not `winflow-agent.exe`, add an `NSIS_HOOK_PREINSTALL` that stops `winflow-agent.exe`, declared in `bundle.windows.nsis.installerHooks`, and rebuild. Write down which case it was.
- [ ] **Step 3: Documents.** ARCHITECTURE: §5 (format 2), §6 (branch step, file seen at that moment, progress in actions, batch power), §10 (canvas), §13.4 done, §14 (joins allowed, trigger outside `nodes`). README: branches, canvas, no way back to v0.3, `winflow-avant-0.4.db`. ACCEPTANCE: a new section « v0.4 — recette menée par Claude » with the ten scenarios of the spec, each with columns *Résultat attendu*, *Observé*, *OK*.
- [ ] **Step 4: Run everything CI runs:**

```bash
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd apps/desktop && corepack pnpm@11.25.0 vitest run && corepack pnpm@11.25.0 tsc --noEmit
```

Expected: PASS, and `git status` shows no bindings left to commit.
- [ ] **Step 5: Commit** `chore: v0.4.0`

---

### Task 14: Real tests on the author's PC

Not delegated to a subagent: it needs the author's permission and drives their desktop.

**Files:** Modify `docs/ACCEPTANCE.md` (results). Bugs found go back to the owning task: failing test first, then the fix.

- [ ] **Step 1: Ask the author** for desktop control, saying what will be opened and for how long. If desktop control is not available in the session, drive the real app's own window through WebView2 remote debugging (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`) and say which steps (native file picker, notifications) stay for the author to check.
- [ ] **Step 2: Prepare the isolated profile.** A fresh folder under the session's scratchpad for data and test files; `WINFLOW_DATA_DIR` and `WINFLOW_SOCKET=winflow-agent-recette` set for the app and the agent. Record the size and modification time of `%APPDATA%\Winflow\winflow.db` first, to compare at the end.
- [ ] **Step 3: Build v0.3 material** for scenarios 6 and 10 from tag `v0.3.0` in a temporary git worktree: its agent, and a database holding a line rule, a rule with conditions, a system rule and one job in flight.
- [ ] **Step 4: Play scenarios 1 to 10 of the spec**, one by one, a screenshot each. Never let a power countdown end: cancel it, and keep the countdown at 600 s so that a slow click cannot shut the PC down. Never tick autostart.
- [ ] **Step 5: Clean up.** Stop the test agent by its pid, remove the worktree and the test folder, check that the real database is unchanged and that `%LOCALAPPDATA%\Winflow` was not touched.
- [ ] **Step 6: Write the results**, failures included, in ACCEPTANCE, then commit `docs: recette v0.4`
