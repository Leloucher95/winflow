// Rule builders shared by the tests.
import type { Action } from "../bindings/Action";
import type { Condition } from "../bindings/Condition";
import type { Flow } from "../bindings/Flow";
import type { Node } from "../bindings/Node";
import type { Rule } from "../bindings/Rule";
import type { Trigger } from "../bindings/Trigger";
import { emptyRule } from "../lib/rules";

export const act = (id: string, action: Action): Node => ({ id, position: null, kind: { type: "action", action } });

export const branch = (id: string, cases: [id: string, label: string, condition: Condition][]): Node => ({
  id,
  position: null,
  kind: {
    type: "branch",
    cases: cases.map(([id, label, condition]) => ({
      id,
      label,
      matchMode: "all",
      conditions: [{ negate: false, condition }],
    })),
  },
});

export const edge = (from: string, port: string, to: string) => ({ from, port, to });

export const ext = (...anyOf: string[]): Condition => ({ type: "extension", anyOf });
export const move = (destination: string): Action => ({ type: "move", destination });
/** Watches these folders, with nothing else checked. */
export const watch = (...folders: string[]): Trigger => ({
  type: "fileAppeared",
  folders,
  recursive: false,
  changes: false,
  replace: false,
});
export const notify: Action = { type: "notify", title: "Rangé", body: "{name}" };

/** Actions chained from the trigger, ids n1, n2… */
export function line(...actions: Action[]): Flow {
  return {
    triggerPosition: null,
    nodes: actions.map((a, i) => act(`n${i + 1}`, a)),
    edges: actions.map((_, i) => (i === 0 ? edge("trigger", "out", "n1") : edge(`n${i}`, "out", `n${i + 1}`))),
  };
}

/** trigger → n1: « Images » → n2 (move) ; « Factures » → n3 (rename) ; both → n4 (notify) ; « Sinon » → nothing. */
export function tri(): Flow {
  return {
    triggerPosition: null,
    nodes: [
      branch("n1", [
        ["c1", "Images", ext("jpg")],
        ["c2", "Factures", { type: "nameContains", text: "facture", caseSensitive: false }],
      ]),
      act("n2", move("C:\\Photos")),
      act("n3", { type: "rename", template: "F_{name}" }),
      act("n4", notify),
    ],
    edges: [
      edge("trigger", "out", "n1"),
      edge("n1", "c1", "n2"),
      edge("n1", "c2", "n3"),
      edge("n2", "out", "n4"),
      edge("n3", "out", "n4"),
    ],
  };
}

export function ruleWith(flow: Flow, over: Partial<Rule> = {}): Rule {
  return {
    ...emptyRule(),
    name: "Tri",
    trigger: watch("C:\\in"),
    flow,
    ...over,
  };
}

export function deepFreeze<T>(value: T): T {
  if (value && typeof value === "object") {
    Object.values(value).forEach(deepFreeze);
    Object.freeze(value);
  }
  return value;
}
