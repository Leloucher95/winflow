import type { Rule } from "../bindings/Rule";
import { TRIGGER_DEFAULTS } from "./defaults";

/** A new, unsaved rule: blank name, enabled, no folder, no step. */
export function emptyRule(): Rule {
  return {
    id: null,
    name: "",
    enabled: true,
    trigger: TRIGGER_DEFAULTS.fileAppeared(),
    flow: { triggerPosition: null, nodes: [], edges: [] },
  };
}

/** An unsaved copy, under the first free name: « X (copie) », « X (copie 2) »… A copy of a copy counts on. */
export function duplicateRule(rule: Rule, rules: Rule[]): Rule {
  const taken = new Set(rules.map((r) => r.name));
  const base = `${rule.name.replace(/ \(copie(?: \d+)?\)$/, "")} (copie`;
  let name = `${base})`;
  for (let n = 2; taken.has(name); n++) name = `${base} ${n})`;
  return { ...rule, id: null, name };
}
