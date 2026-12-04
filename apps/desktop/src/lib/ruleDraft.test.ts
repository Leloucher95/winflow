import { expect, test } from "vitest";
import { ACTION_KINDS, CONDITION_KINDS } from "./kinds";
import { ruleDraftReducer } from "./ruleDraft";
import { emptyRule } from "./rules";
import type { Rule } from "../bindings/Rule";

function deepFreeze<T>(value: T): T {
  if (value && typeof value === "object") {
    Object.values(value).forEach(deepFreeze);
    Object.freeze(value);
  }
  return value;
}

test("addAction ajoute l'action par défaut du registre", () => {
  const rule = ruleDraftReducer(emptyRule(), { type: "addAction", kind: "move" });
  expect(rule.actions).toHaveLength(1);
  expect(rule.actions[0].type).toBe("move");
  expect(rule.actions[0]).toEqual(ACTION_KINDS.move.create());
});

test("moveAction réordonne et ignore les bornes", () => {
  let rule: Rule = emptyRule();
  rule = ruleDraftReducer(rule, { type: "addAction", kind: "rename" });
  rule = ruleDraftReducer(rule, { type: "addAction", kind: "notify" });
  const swapped = ruleDraftReducer(rule, { type: "moveAction", index: 1, direction: -1 });
  expect(swapped.actions.map((a) => a.type)).toEqual(["notify", "rename"]);
  const unchanged = ruleDraftReducer(rule, { type: "moveAction", index: 0, direction: -1 });
  expect(unchanged.actions.map((a) => a.type)).toEqual(["rename", "notify"]);
});

test("le reducer ne mute pas la règle d'entrée", () => {
  let rule = ruleDraftReducer(emptyRule(), { type: "addAction", kind: "rename" });
  rule = ruleDraftReducer(rule, { type: "addCondition", kind: "extension" });
  const frozen = deepFreeze(rule);
  const actions: Parameters<typeof ruleDraftReducer>[1][] = [
    { type: "setName", name: "x" },
    { type: "setEnabled", enabled: false },
    { type: "setMatchMode", matchMode: "any" },
    { type: "setTrigger", trigger: { type: "fileAppeared", folder: "C:\\in", recursive: true } },
    { type: "addCondition", kind: "nameGlob" },
    { type: "updateCondition", index: 0, condition: { type: "sizeAtLeast", bytes: 1 } },
    { type: "removeCondition", index: 0 },
    { type: "addAction", kind: "copy" },
    { type: "updateAction", index: 0, action: { type: "notify", title: "t", body: "b" } },
    { type: "moveAction", index: 0, direction: 1 },
    { type: "removeAction", index: 0 },
  ];
  for (const action of actions) {
    const next = ruleDraftReducer(frozen, action);
    expect(next).not.toBe(frozen);
  }
});

test("chaque variante a une entrée de registre", () => {
  expect(Object.keys(ACTION_KINDS).sort()).toEqual(["changeExtension", "convertToPdf", "copy", "move", "notify", "power", "rename", "runScript"]);
  expect(Object.keys(CONDITION_KINDS).sort()).toEqual([
    "extension",
    "nameContains",
    "nameGlob",
    "sizeAtLeast",
    "sizeAtMost",
  ]);
});

test("passer à un déclencheur système garde les conditions du brouillon (effacer un dossier ne les perd pas)", () => {
  let rule = ruleDraftReducer(emptyRule(), { type: "addCondition", kind: "nameGlob" });
  rule = ruleDraftReducer(rule, { type: "updateCondition", index: 0, condition: { type: "nameGlob", pattern: "[" } });
  const idle = ruleDraftReducer(rule, {
    type: "setTrigger",
    trigger: { type: "idle", minutes: 30, maxNetworkKibPerS: null, maxCpuPercent: null },
  });
  expect(idle.conditions).toHaveLength(1);
  const atTime = ruleDraftReducer(rule, {
    type: "setTrigger",
    trigger: { type: "atTime", time: "22:00", days: [], date: null, folder: null, recursive: false },
  });
  expect(atTime.conditions).toHaveLength(1);
  const files = ruleDraftReducer(rule, {
    type: "setTrigger",
    trigger: { type: "fileAppeared", folder: "C:\in", recursive: true },
  });
  expect(files.conditions).toHaveLength(1);
});
