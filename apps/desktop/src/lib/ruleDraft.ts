// Draft state of the rule being edited, without React (spec §14.3). An action that would break the flow (a loop,
// a link to nowhere) returns the same rule.
import type { Action } from "../bindings/Action";
import type { Case } from "../bindings/Case";
import type { Flow } from "../bindings/Flow";
import type { NodeKind } from "../bindings/NodeKind";
import type { Position } from "../bindings/Position";
import type { Rule } from "../bindings/Rule";
import type { Trigger } from "../bindings/Trigger";
import { ACTION_DEFAULTS, newCase } from "./defaults";
import { nodeOf, OUT, ports, reachable, target, TRIGGER, wouldLoop, type StepKind } from "./flow";
import { COLUMN, layout } from "./layout";

export type PortRef = { from: string; port: string };

export type RuleDraftAction =
  | { type: "setName"; name: string }
  | { type: "setEnabled"; enabled: boolean }
  /** `ownStep`: not typing (a folder added or removed), so undone alone. */
  | { type: "setTrigger"; trigger: Trigger; ownStep?: boolean }
  | { type: "insert"; id: string; kind: StepKind; at: PortRef }
  | { type: "setAction"; id: string; action: Action }
  | { type: "setCases"; id: string; cases: Case[] }
  | { type: "remove"; id: string }
  | { type: "link"; from: string; port: string; to: string | null }
  | { type: "place"; positions: Record<string, Position> }
  | { type: "tidy" };

/** Typing in one form is undone in one go. */
export function mergeKey(action: RuleDraftAction): string | null {
  switch (action.type) {
    case "setName":
      return "name";
    case "setTrigger":
      return action.ownStep ? null : `trigger:${action.trigger.type}`;
    case "setAction":
      return `action:${action.id}`;
    case "setCases":
      return `cases:${action.id}:${action.cases.map((c) => `${c.id}/${c.conditions.length}`).join()}`;
    default:
      return null;
  }
}

function relink(flow: Flow, { from, port }: PortRef, to: string | null): Flow {
  const others = flow.edges.filter((e) => e.from !== from || e.port !== port);
  return { ...flow, edges: to === null ? others : [...others, { from, port, to }] };
}

function setKind(flow: Flow, id: string, kind: NodeKind): Flow {
  return { ...flow, nodes: flow.nodes.map((n) => (n.id === id ? { ...n, kind } : n)) };
}

function place(flow: Flow, at: Record<string, Position>): Flow {
  return {
    ...flow,
    triggerPosition: at[TRIGGER] ?? flow.triggerPosition,
    nodes: flow.nodes.map((n) => ({ ...n, position: at[n.id] ?? n.position })),
  };
}

function insert(flow: Flow, id: string, kind: StepKind, at: PortRef): Flow {
  const next = target(flow, at.from, at.port);
  if (kind === "power" && next !== null) return flow; // nothing may follow it
  const node = {
    id,
    position: null,
    kind:
      kind === "branch"
        ? { type: "branch" as const, cases: [newCase("c1", "Cas 1")] }
        : { type: "action" as const, action: ACTION_DEFAULTS[kind]() },
  };
  let result = relink({ ...flow, nodes: [...flow.nodes, node] }, at, id);
  if (next !== null) result = relink(result, { from: id, port: kind === "branch" ? "c1" : OUT }, next);
  // Placed by hand: make room for the new step, and leave everything else where it is.
  if (flow.triggerPosition !== null) {
    const places = layout(flow);
    const source = places[at.from];
    const rank = ports(flow, at.from).findIndex((p) => p.id === at.port);
    const y = next !== null ? places[next].y : source.y + rank * 90;
    if (next !== null) {
      for (const moved of reachable(flow, next)) places[moved] = { ...places[moved], x: places[moved].x + COLUMN };
    }
    result = place(result, { ...places, [id]: { x: source.x + COLUMN, y } });
  }
  return result;
}

function remove(flow: Flow, id: string): Flow {
  const next = ports(flow, id)
    .map((p) => target(flow, id, p.id))
    .find((to) => to !== null);
  return {
    ...flow,
    nodes: flow.nodes.filter((n) => n.id !== id),
    edges: flow.edges
      .filter((e) => e.from !== id && (e.to !== id || next))
      .map((e) => (e.to === id && next ? { ...e, to: next } : e)),
  };
}

function step(flow: Flow, action: RuleDraftAction): Flow {
  switch (action.type) {
    case "insert":
      return insert(flow, action.id, action.kind, action.at);
    case "setAction":
      return setKind(flow, action.id, { type: "action", action: action.action });
    case "setCases": {
      const before = ports(flow, action.id).map((p) => p.id);
      const next = setKind(flow, action.id, { type: "branch", cases: action.cases });
      const after = ports(next, action.id).map((p) => p.id);
      const gone = before.filter((p) => !after.includes(p));
      return { ...next, edges: next.edges.filter((e) => e.from !== action.id || !gone.includes(e.port)) };
    }
    case "remove":
      return remove(flow, action.id);
    case "link": {
      const { from, port, to } = action;
      if (target(flow, from, port) === to) return flow;
      if (to !== null && (!nodeOf(flow, to) || wouldLoop(flow, from, to))) return flow;
      return relink(flow, { from, port }, to);
    }
    case "place":
      return place(flow, action.positions);
    case "tidy":
      return { ...flow, triggerPosition: null, nodes: flow.nodes.map((n) => ({ ...n, position: null })) };
    default:
      return flow;
  }
}

/** Pure: never mutates its input. */
export function ruleDraftReducer(rule: Rule, action: RuleDraftAction): Rule {
  switch (action.type) {
    case "setName":
      return { ...rule, name: action.name };
    case "setEnabled":
      return { ...rule, enabled: action.enabled };
    case "setTrigger":
      return { ...rule, trigger: action.trigger };
    default: {
      const flow = step(rule.flow, action);
      return flow === rule.flow ? rule : { ...rule, flow };
    }
  }
}
