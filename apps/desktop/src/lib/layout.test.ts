import { expect, test } from "vitest";
import type { Flow } from "../bindings/Flow";
import { act, branch, edge, ext, line, move, notify, tri } from "../test/flows";
import { COLUMN, layout, nodeHeight } from "./layout";

/** Vertical middle of a node. */
const middle = (flow: Flow, id: string) => layout(flow)[id].y + nodeHeight(flow, id) / 2;

test("une ligne reste une ligne", () => {
  const flow = line(move("a"), notify, notify);
  const at = layout(flow);
  const ids = ["trigger", "n1", "n2", "n3"];
  expect(ids.map((id) => at[id].x)).toEqual([0, COLUMN, 2 * COLUMN, 3 * COLUMN]);
  expect(new Set(ids.map((id) => middle(flow, id))).size).toBe(1);
});

test("un embranchement est centré sur ses branches, et une jonction vient après toutes ses sources", () => {
  const flow = tri();
  flow.nodes.push(act("n5", move("b")));
  flow.edges.push(edge("n1", "else", "n5"));
  const at = layout(flow);
  const rows = ["n2", "n3", "n5"].map((id) => middle(flow, id));
  expect(rows[0]).toBeLessThan(rows[1]);
  expect(rows[1]).toBeLessThan(rows[2]);
  expect(middle(flow, "n1")).toBe((rows[0] + rows[2]) / 2);
  expect(middle(flow, "trigger")).toBe(middle(flow, "n1"));
  expect(at.n4.x).toBeGreaterThan(Math.max(at.n2.x, at.n3.x));
});

test("aucune étape n'en recouvre une autre", () => {
  const flow = tri();
  const many = ["c1", "c2", "c3", "c4", "c5", "c6"].map((c) => [c, c, ext("a")] as [string, string, ReturnType<typeof ext>]);
  flow.nodes.push(branch("n5", many), act("n6", notify), act("n7", notify));
  flow.edges.push(edge("n1", "else", "n5"), edge("n5", "c1", "n6"));
  const at = layout(flow);
  const ids = Object.keys(at);
  expect(ids).toHaveLength(8);
  for (const a of ids) {
    for (const b of ids) {
      if (a === b || at[a].x !== at[b].x) continue;
      const [top, bottom] = at[a].y < at[b].y ? [a, b] : [b, a];
      expect(at[top].y + nodeHeight(flow, top), `${top} / ${bottom}`).toBeLessThan(at[bottom].y);
    }
  }
});

test("une étape non reliée passe sous le reste", () => {
  const flow = line(move("a"));
  flow.nodes.push(act("seul", notify));
  expect(layout(flow).seul.y).toBeGreaterThan(layout(flow).n1.y);
});

test("les positions enregistrées sont respectées", () => {
  const flow = line(move("a"));
  flow.triggerPosition = { x: 5, y: 6 };
  flow.nodes[0].position = { x: -40, y: 300 };
  expect(layout(flow)).toEqual({ trigger: { x: 5, y: 6 }, n1: { x: -40, y: 300 } });
});
