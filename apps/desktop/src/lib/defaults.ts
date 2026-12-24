// Default value of each action / condition type. Pure data (no React) so the draft reducer can use it.
import type { Action } from "../bindings/Action";
import type { Case } from "../bindings/Case";
import type { Condition } from "../bindings/Condition";
import type { Trigger } from "../bindings/Trigger";

/** Idle, or AtTime without a folder: the rule acts on no file. */
export function isSystemTrigger(t: Trigger): boolean {
  return t.type === "idle" || (t.type === "atTime" && t.folders.length === 0);
}

/** What a test cannot know about a rule that replaces its previous results; empty for the others. */
export const replaceNote = (t: Trigger) =>
  t.type === "fileAppeared" && t.changes && t.replace
    ? "Un résultat précédent de cette règle, s'il est intact, sera remplacé : le nom peut alors perdre son numéro."
    : "";

export type ActionType = Action["type"];
export type ConditionType = Condition["type"];

export const ACTION_DEFAULTS: { [K in ActionType]: () => Extract<Action, { type: K }> } = {
  rename: () => ({ type: "rename", template: "{date}_{name}" }),
  move: () => ({ type: "move", destination: "" }),
  copy: () => ({ type: "copy", destination: "" }),
  convertToPdf: () => ({ type: "convertToPdf", keepSource: true }),
  changeExtension: () => ({ type: "changeExtension", extension: "cbz" }),
  extract: () => ({ type: "extract" }),
  compress: () => ({ type: "compress", keepSource: true }),
  notify: () => ({ type: "notify", title: "Winflow", body: "{name}.{ext}" }),
  power: () => ({ type: "power", mode: "shutdown", countdownSecs: 60 }),
  runScript: () => ({ type: "runScript", script: "", timeoutSecs: 300 }),
};

export const CONDITION_DEFAULTS: { [K in ConditionType]: () => Extract<Condition, { type: K }> } = {
  extension: () => ({ type: "extension", anyOf: [] }),
  nameContains: () => ({ type: "nameContains", text: "", caseSensitive: false }),
  nameGlob: () => ({ type: "nameGlob", pattern: "" }),
  sizeAtLeast: () => ({ type: "sizeAtLeast", bytes: 0 }),
  sizeAtMost: () => ({ type: "sizeAtMost", bytes: 0 }),
  archiveContent: () => ({ type: "archiveContent", anyOf: [], only: true }),
};

/** A case starts with the most common condition. */
export const newCase = (id: string, label: string): Case => ({
  id,
  label,
  matchMode: "all",
  conditions: [{ negate: false, condition: CONDITION_DEFAULTS.extension() }],
});

export type TriggerType = Trigger["type"];

export const TRIGGER_DEFAULTS: { [K in TriggerType]: () => Extract<Trigger, { type: K }> } = {
  fileAppeared: () => ({ type: "fileAppeared", folders: [""], recursive: false, changes: false, replace: false }),
  atTime: () => ({ type: "atTime", time: "23:00", days: [], date: null, folders: [], recursive: false }),
  idle: () => ({ type: "idle", minutes: 15, maxNetworkKibPerS: 50, maxCpuPercent: 10 }),
};
