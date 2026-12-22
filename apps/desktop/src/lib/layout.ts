// Automatic placement of a flow, left to right: a column per step, a row per path.
import type { Flow } from "../bindings/Flow";
import type { Position } from "../bindings/Position";
import { nodeOf, ports, target, TRIGGER } from "./flow";

export const COLUMN = 280;
export const ROW = 110;
export const NODE_WIDTH = 200;
const CARD = 60;
export const PORT_ROW = 28;

/** Heights are fixed by kind, so that the layout knows them before anything is drawn. */
export function nodeHeight(flow: Flow, id: string): number {
  return nodeOf(flow, id)?.kind.type === "branch" ? CARD + ports(flow, id).length * PORT_ROW : CARD;
}

/** Top-left corner of every node and of the trigger. Stored positions win. */
export function layout(flow: Flow): Record<string, Position> {
  const sources = new Map<string, string[]>();
  for (const e of flow.edges) sources.set(e.to, [...(sources.get(e.to) ?? []), e.from]);
  const columns = new Map<string, number>([[TRIGGER, 0]]);
  const column = (id: string): number => {
    const known = columns.get(id);
    if (known !== undefined) return known;
    columns.set(id, 1); // a loop, if ever there is one, ends here
    const value = Math.max(0, ...(sources.get(id) ?? []).map(column)) + 1;
    columns.set(id, value);
    return value;
  };

  const rows = new Map<string, number>();
  let free = 0;
  const place = (id: string) => {
    if (rows.has(id)) return;
    rows.set(id, free);
    const first = free;
    const mine = ports(flow, id)
      .map((p) => target(flow, id, p.id))
      .filter((to): to is string => to !== null && !rows.has(to));
    mine.forEach(place);
    const span = Math.ceil(nodeHeight(flow, id) / ROW);
    free = Math.max(free, first + span);
    const reached = mine.map((to) => rows.get(to) ?? first);
    // Centered on what it leads to, but never above its own rows: a tall branch may lead to a single step.
    const center = first + (span - 1) / 2;
    rows.set(id, reached.length > 0 ? Math.max(center, (Math.min(...reached) + Math.max(...reached)) / 2) : center);
  };
  place(TRIGGER);
  // Unlinked steps go below, each with what follows it.
  const heads = flow.nodes.filter((n) => !sources.has(n.id));
  [...heads, ...flow.nodes].forEach((n) => place(n.id));

  const at = (id: string, stored: Position | null): [string, Position] => [
    id,
    stored ?? { x: column(id) * COLUMN, y: (rows.get(id) ?? 0) * ROW - nodeHeight(flow, id) / 2 },
  ];
  return Object.fromEntries([at(TRIGGER, flow.triggerPosition), ...flow.nodes.map((n) => at(n.id, n.position))]);
}
