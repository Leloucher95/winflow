// Reading a rule's flow (no React). A file always walks a single path: a branch picks exactly one port.
import type { Flow } from "../bindings/Flow";
import type { Node } from "../bindings/Node";
import type { PlannedStep } from "../bindings/PlannedStep";
import type { ActionType } from "./defaults";

/** Id of the trigger in the links. */
export const TRIGGER = "trigger";
/** The only port of the trigger and of an action. */
export const OUT = "out";
/** The port of a branch taken when no case holds. */
export const ELSE = "else";

export type StepKind = ActionType | "branch";
export type Port = { id: string; label: string };

export function nodeOf(flow: Flow, id: string): Node | undefined {
  return flow.nodes.find((n) => n.id === id);
}

/** Nothing follows a system action: it has no port. */
export function ports(flow: Flow, id: string): Port[] {
  const kind = nodeOf(flow, id)?.kind;
  if (kind?.type === "branch") {
    return [...kind.cases.map((c) => ({ id: c.id, label: c.label })), { id: ELSE, label: "Sinon" }];
  }
  return kind?.action.type === "power" ? [] : [{ id: OUT, label: "" }];
}

export function target(flow: Flow, from: string, port: string): string | null {
  return flow.edges.find((e) => e.from === from && e.port === port)?.to ?? null;
}

/** `from` and every node some path leads to from there. */
export function reachable(flow: Flow, from: string): Set<string> {
  const seen = new Set([from]);
  for (const id of seen) for (const e of flow.edges) if (e.from === id) seen.add(e.to);
  return seen;
}

export function wouldLoop(flow: Flow, from: string, to: string): boolean {
  return reachable(flow, to).has(from);
}

export function unlinked(flow: Flow): Set<string> {
  const linked = reachable(flow, TRIGGER);
  return new Set(flow.nodes.map((n) => n.id).filter((id) => !linked.has(id)));
}

export function freshId(flow: Flow): string {
  const used = flow.nodes.map((n) => Number(/^n(\d+)$/.exec(n.id)?.[1] ?? 0));
  return `n${Math.max(0, ...used) + 1}`;
}

export const linkKey = (from: string, port: string) => `${from}:${port}`;

export const baseName = (path: string) => path.split(/[\\/]/).pop() || path;

export type Walk = { nodes: Set<string>; links: Map<string, string> };

/** The path of a simulated file: the nodes it goes through, and its name on each link it follows. */
export function mapWalk(steps: PlannedStep[]): Walk {
  const walk: Walk = { nodes: new Set([TRIGGER]), links: new Map() };
  if (steps.length > 0) walk.links.set(linkKey(TRIGGER, OUT), baseName(steps[0].input));
  for (const step of steps) {
    if (step.nodeId === null) continue;
    walk.nodes.add(step.nodeId);
    walk.links.set(linkKey(step.nodeId, step.port ?? OUT), baseName(step.next));
  }
  return walk;
}
