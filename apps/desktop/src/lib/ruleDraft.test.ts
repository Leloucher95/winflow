import { expect, test } from "vitest";
import type { Rule } from "../bindings/Rule";
import { act, deepFreeze, edge, line, move, notify, ruleWith, tri, watch } from "../test/flows";
import { target, unlinked } from "./flow";
import { ACTION_KINDS, CONDITION_KINDS } from "./kinds";
import { COLUMN, layout } from "./layout";
import { mergeKey, ruleDraftReducer as reduce } from "./ruleDraft";

const chain = (r: Rule) => {
  const ids = [];
  for (let id = target(r.flow, "trigger", "out"); id; id = target(r.flow, id, "out")) ids.push(id);
  return ids;
};

test("insérer sur une sortie libre relie la nouvelle étape, avec les réglages par défaut", () => {
  const r = reduce(ruleWith(line()), { type: "insert", id: "n1", kind: "move", at: { from: "trigger", port: "out" } });
  expect(chain(r)).toEqual(["n1"]);
  expect(r.flow.nodes[0].kind).toEqual({ type: "action", action: ACTION_KINDS.move.create() });
});

test("insérer sur un lien place l'étape entre les deux", () => {
  const r = reduce(ruleWith(line(move("a"), notify)), {
    type: "insert",
    id: "n3",
    kind: "copy",
    at: { from: "n1", port: "out" },
  });
  expect(chain(r)).toEqual(["n1", "n3", "n2"]);
});

test("un embranchement inséré garde la suite sur son premier cas", () => {
  const r = reduce(ruleWith(line(move("a"))), { type: "insert", id: "n2", kind: "branch", at: { from: "trigger", port: "out" } });
  expect(r.flow.nodes[1].kind).toEqual({
    type: "branch",
    cases: [
      { id: "c1", label: "Cas 1", matchMode: "all", conditions: [{ negate: false, condition: { type: "extension", anyOf: [] } }] },
    ],
  });
  expect(target(r.flow, "trigger", "out")).toBe("n2");
  expect(target(r.flow, "n2", "c1")).toBe("n1");
  expect(target(r.flow, "n2", "else")).toBeNull();
});

test("une extinction ne s'insère pas devant une étape", () => {
  const rule = ruleWith(line(move("a")));
  expect(reduce(rule, { type: "insert", id: "n2", kind: "power", at: { from: "trigger", port: "out" } })).toBe(rule);
});

test("insérer dans un flux déjà disposé pousse la suite, et rien d'autre", () => {
  let r = ruleWith(tri());
  const before = layout(r.flow);
  r = reduce(r, { type: "place", positions: before });
  r = reduce(r, { type: "insert", id: "n5", kind: "copy", at: { from: "n1", port: "c1" } });
  const at = layout(r.flow);
  expect(at.n5).toEqual({ x: before.n1.x + COLUMN, y: before.n2.y });
  expect(at.n2).toEqual({ x: before.n2.x + COLUMN, y: before.n2.y });
  expect(at.n4.x).toBe(before.n4.x + COLUMN);
  expect(at.n3).toEqual(before.n3);
});

test("supprimer une action recoud le chemin, même à une jonction", () => {
  const r = reduce(ruleWith(line(move("a"), notify, notify)), { type: "remove", id: "n2" });
  expect(chain(r)).toEqual(["n1", "n3"]);

  const flow = tri();
  flow.nodes.push(act("n5", notify));
  flow.edges.push(edge("n4", "out", "n5"));
  const joined = reduce(ruleWith(flow), { type: "remove", id: "n4" });
  expect(target(joined.flow, "n2", "out")).toBe("n5");
  expect(target(joined.flow, "n3", "out")).toBe("n5");
});

test("supprimer un embranchement garde la suite de son premier cas relié", () => {
  const flow = tri();
  flow.edges = flow.edges.filter((e) => e.port !== "c1");
  const r = reduce(ruleWith(flow), { type: "remove", id: "n1" });
  expect(target(r.flow, "trigger", "out")).toBe("n3");
  expect([...unlinked(r.flow)]).toEqual(["n2"]);
});

test("un cas retiré emporte son lien, et rien d'autre", () => {
  const rule = ruleWith(tri());
  const kind = rule.flow.nodes[0].kind;
  if (kind.type !== "branch") throw new Error("embranchement attendu");
  const r = reduce(rule, { type: "setCases", id: "n1", cases: [kind.cases[1]] });
  expect(r.flow.edges).toEqual(rule.flow.edges.filter((e) => e.port !== "c1"));
  expect([...unlinked(r.flow)]).toEqual(["n2"]);
});

test("relier remplace le lien de la sortie, ou le retire", () => {
  const rule = ruleWith(tri());
  const r = reduce(rule, { type: "link", from: "n1", port: "c1", to: "n3" });
  expect(target(r.flow, "n1", "c1")).toBe("n3");
  expect(r.flow.edges).toHaveLength(rule.flow.edges.length);
  expect(target(reduce(rule, { type: "link", from: "n1", port: "c1", to: null }).flow, "n1", "c1")).toBeNull();
});

test("un lien impossible ne change rien", () => {
  const rule = ruleWith(tri());
  for (const [from, to] of [["n4", "n1"], ["n2", "n2"], ["n4", "trigger"], ["n4", "inconnu"]]) {
    expect(reduce(rule, { type: "link", from, port: "out", to })).toBe(rule);
  }
});

test("Ranger oublie toutes les positions", () => {
  const placed = reduce(ruleWith(tri()), { type: "place", positions: layout(tri()) });
  expect(placed.flow.nodes.every((n) => n.position !== null)).toBe(true);
  expect(placed.flow.triggerPosition).not.toBeNull();
  expect(reduce(placed, { type: "tidy" }).flow).toEqual(tri());
});

test("le reducer ne mute pas la règle d'entrée", () => {
  const frozen = deepFreeze(ruleWith(tri()));
  const actions: Parameters<typeof reduce>[1][] = [
    { type: "setName", name: "x" },
    { type: "setEnabled", enabled: false },
    { type: "setTrigger", trigger: watch("D:\\") },
    { type: "insert", id: "n9", kind: "branch", at: { from: "n1", port: "c1" } },
    { type: "setAction", id: "n2", action: notify },
    { type: "setCases", id: "n1", cases: [] },
    { type: "remove", id: "n4" },
    { type: "link", from: "n1", port: "else", to: "n4" },
    { type: "place", positions: layout(tri()) },
    { type: "tidy" },
  ];
  for (const action of actions) expect(reduce(frozen, action)).not.toBe(frozen);
});

test("changer de déclencheur garde le flux", () => {
  const rule = ruleWith(tri());
  const idle = { type: "idle" as const, minutes: 30, maxNetworkKibPerS: null, maxCpuPercent: null };
  expect(reduce(rule, { type: "setTrigger", trigger: idle }).flow).toBe(rule.flow);
});

test("chaque variante a une entrée de registre", () => {
  expect(Object.keys(ACTION_KINDS).sort()).toEqual(["changeExtension", "compress", "convertToPdf", "copy", "extract", "move", "notify", "power", "rename", "runScript"]);
  expect(Object.keys(CONDITION_KINDS).sort()).toEqual(["archiveContent", "extension", "nameContains", "nameGlob", "sizeAtLeast", "sizeAtMost"]);
});

test("taper un dossier s'annule d'un coup, en ajouter ou en retirer un est une étape à part", () => {
  const typing = mergeKey({ type: "setTrigger", trigger: watch("C:\\i") });
  expect(typing).not.toBeNull();
  expect(mergeKey({ type: "setTrigger", trigger: watch("C:\\in") })).toBe(typing);
  expect(mergeKey({ type: "setTrigger", trigger: watch("C:\\in", ""), ownStep: true })).toBeNull();
});
