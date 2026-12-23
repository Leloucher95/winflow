import { expect, test } from "vitest";
import type { PlannedStep } from "../bindings/PlannedStep";
import { act, line, notify, tri } from "../test/flows";
import { freshId, mapWalk, ports, target, unlinked, wouldLoop } from "./flow";

test("sorties : les cas puis Sinon, une seule pour une action, aucune pour une extinction", () => {
  const flow = tri();
  expect(ports(flow, "n1")).toEqual([
    { id: "c1", label: "Images" },
    { id: "c2", label: "Factures" },
    { id: "else", label: "Sinon" },
  ]);
  expect(ports(flow, "n2")).toEqual([{ id: "out", label: "" }]);
  expect(ports(flow, "trigger")).toEqual([{ id: "out", label: "" }]);
  const off = { ...flow, nodes: [act("p", { type: "power", mode: "sleep", countdownSecs: 60 })] };
  expect(ports(off, "p")).toEqual([]);
  expect(target(flow, "n1", "c2")).toBe("n3");
  expect(target(flow, "n1", "else")).toBeNull();
});

test("une boucle est détectée, une jonction ne l'est pas", () => {
  const flow = tri();
  expect(wouldLoop(flow, "n4", "n1")).toBe(true);
  expect(wouldLoop(flow, "n2", "n2")).toBe(true);
  expect(wouldLoop(flow, "n1", "n4")).toBe(false);
});

test("un nouvel identifiant n'est jamais réutilisé tant qu'il existe", () => {
  expect(freshId(line())).toBe("n1");
  expect(freshId({ ...tri(), nodes: [...tri().nodes, act("n12", notify), act("autre", notify)] })).toBe("n13");
});

test("étapes non reliées", () => {
  const flow = tri();
  expect(unlinked(flow).size).toBe(0);
  flow.edges = flow.edges.filter((e) => e.to !== "n2");
  expect([...unlinked(flow)]).toEqual(["n2"]);
});

const step = (over: Partial<PlannedStep>): PlannedStep => ({
  action: "move",
  input: "",
  target: "",
  next: "",
  note: null,
  nodeId: null,
  port: null,
  label: null,
  ...over,
});

test("le parcours donne les étapes traversées et le nom du fichier sur chaque lien", () => {
  const walk = mapWalk([
    step({ action: "branch", nodeId: "n1", port: "c2", input: "C:\\in\\facture.pdf", next: "C:\\in\\facture.pdf" }),
    step({ action: "rename", nodeId: "n3", input: "C:\\in\\facture.pdf", next: "C:\\in\\F_facture.pdf" }),
  ]);
  expect([...walk.nodes]).toEqual(["trigger", "n1", "n3"]);
  expect(Object.fromEntries(walk.links)).toEqual({
    "trigger:out": "facture.pdf",
    "n1:c2": "facture.pdf",
    "n3:out": "F_facture.pdf",
  });
  expect(mapWalk([]).links.size).toBe(0);
});
