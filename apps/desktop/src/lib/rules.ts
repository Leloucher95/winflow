import type { Rule } from "../bindings/Rule";

/** A new, unsaved rule: blank name, enabled, no folder, no step. */
export function emptyRule(): Rule {
  return {
    id: null,
    name: "",
    enabled: true,
    trigger: { type: "fileAppeared", folder: "", recursive: false },
    flow: { triggerPosition: null, nodes: [], edges: [] },
  };
}
