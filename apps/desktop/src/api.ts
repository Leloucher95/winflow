// Typed wrappers around the Tauri commands (src-tauri/src/commands.rs).
// Types come only from ts-rs (src/bindings), never written by hand.
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { AgentStatus } from "./bindings/AgentStatus";
import type { Rule } from "./bindings/Rule";
import type { LastRun } from "./bindings/LastRun";
import type { JobRow } from "./bindings/JobRow";
import type { RunRow } from "./bindings/RunRow";
import type { RunNowPreview } from "./bindings/RunNowPreview";
import type { RunNowResult } from "./bindings/RunNowResult";
import type { Simulation } from "./bindings/Simulation";

export const listRules = () => invoke<Rule[]>("list_rules");

export const saveRule = (rule: Rule) => invoke<Rule>("save_rule", { rule });

export const deleteRule = (id: number) => invoke<void>("delete_rule", { id });

export const setRuleEnabled = (id: number, enabled: boolean) =>
  invoke<void>("set_rule_enabled", { id, enabled });

export const listRuns = (limit: number) => invoke<RunRow[]>("list_runs", { limit });

/** Newest run of each rule. */
export const lastRuns = () => invoke<LastRun[]>("last_runs");

export const listJobs = () => invoke<JobRow[]>("list_jobs");

export const retryJob = (jobId: number) => invoke<void>("retry_job", { jobId });

export const undoRun = (runId: number) => invoke<void>("undo_run", { runId });

export const agentStatus = () => invoke<AgentStatus | null>("agent_status");

export const startAgent = () => invoke<void>("start_agent");

/** Windows toast « Agent Winflow arrêté », shown when the UI sees a running agent stop. */
export const notifyAgentStopped = () => invoke<void>("notify_agent_stopped");

/** Calls `ask` instead of closing when the person closes the window. Returns how to stop. */
export const onWindowClose = (ask: () => void) =>
  getCurrentWindow().onCloseRequested((event) => {
    event.preventDefault();
    ask();
  });

/** Closes the window without asking. */
export const closeWindow = () => getCurrentWindow().destroy();

/** Cancels the pending system action. Rejects with the agent's message if none is pending. */
export const cancelPower = () => invoke<void>("cancel_power");

/** Suspends the rules; `null`: until someone resumes. Rejects with a French message to show as is. */
export const pauseAgent = (minutes: number | null) => invoke<void>("pause_agent", { minutes });

/** Ends the pause now. Rejects with a French message to show as is. */
export const resumeAgent = () => invoke<void>("resume_agent");

/** Handles (`true`) or ignores the files that arrived during the pause. Rejects with a French message to show as is. */
export const decideHeld = (process: boolean) => invoke<void>("decide_held", { process });

export const getAutostart = () => invoke<boolean>("get_autostart");

export const setAutostart = (enabled: boolean) => invoke<void>("set_autostart", { enabled });

export const previewTemplate = (template: string, sampleFileName: string) =>
  invoke<string>("preview_template", { template, sampleFileName });

export const converterName = () => invoke<string | null>("converter_name");

/** Dry run of a (possibly unsaved) rule on one file: nothing is modified. */
export const simulateRule = (rule: Rule, file: string) => invoke<Simulation>("simulate_rule", { rule, file });

export const previewRunNow = (ruleId: number) => invoke<RunNowPreview>("preview_run_now", { ruleId });
export const runNow = (ruleId: number, files: string[]) => invoke<RunNowResult>("run_now", { ruleId, files });
