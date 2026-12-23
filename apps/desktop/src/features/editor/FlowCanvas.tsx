import { useEffect, useMemo, useRef, useState, type Dispatch } from "react";
import {
  Background,
  Controls,
  Panel,
  ReactFlow,
  type NodeChange,
  type ReactFlowInstance,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { LayoutGridIcon, Redo2Icon, Undo2Icon } from "lucide-react";
import type { Position } from "../../bindings/Position";
import type { Rule } from "../../bindings/Rule";
import { Button } from "@/components/ui/button";
import { linkKey, nodeOf, ports, target, TRIGGER, wouldLoop, type Walk } from "../../lib/flow";
import { caseBrief, lookOf } from "../../lib/kinds";
import { layout, NODE_WIDTH, nodeHeight } from "../../lib/layout";
import type { PortRef, RuleDraftAction } from "../../lib/ruleDraft";
import { FlowEdge, type LinkEdge } from "./FlowEdge";
import { InsertContext, StepNodeView, type StepNode } from "./nodes";

const NODE_TYPES = { step: StepNodeView };
const EDGE_TYPES = { link: FlowEdge };
/** In a narrow window the panel lies over the canvas (see the editor's `max-[1000px]`): what it hides, in px. */
const NARROW = 1000;
const PANEL_WIDTH = 336;
const MARGIN = 56;

const fit = (hidden: number) =>
  ({ padding: { left: `${MARGIN}px`, right: `${MARGIN + hidden}px`, y: "64px" }, maxZoom: 1 }) as const;

const ARIA = {
  "node.a11yDescription.default": "Entrée ouvre le réglage de l'étape, Suppr la retire.",
  "node.a11yDescription.keyboardDisabled": "Entrée ouvre le réglage de l'étape, les flèches la déplacent, Suppr la retire.",
  "node.a11yDescription.ariaLiveMessage": ({ x, y }: { x: number; y: number }) => `Étape déplacée en ${x}, ${y}.`,
  "controls.ariaLabel": "Zoom",
  "controls.zoomIn.ariaLabel": "Agrandir",
  "controls.zoomOut.ariaLabel": "Réduire",
  "controls.fitView.ariaLabel": "Tout voir",
  "handle.ariaLabel": "Point de liaison",
};

/** Draws the rule. The rule stays the only source of truth: this only keeps the position being dragged. */
export function FlowCanvas({
  rule,
  selected,
  panelOpen,
  problemIds,
  walk,
  onSelect,
  onInsert,
  onUndo,
  onRedo,
  dispatch,
}: {
  rule: Rule;
  selected: string | null;
  panelOpen: boolean;
  problemIds: Set<string>;
  /** The tested file's path. */
  walk: Walk | null;
  onSelect: (id: string | null) => void;
  onInsert: (at: PortRef) => void;
  onUndo: () => void;
  onRedo: () => void;
  dispatch: Dispatch<RuleDraftAction>;
}) {
  const { flow } = rule;
  const [drag, setDrag] = useState<Record<string, Position>>({});
  const [canvas, setCanvas] = useState<ReactFlowInstance<StepNode, LinkEdge> | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const hidden = panelOpen && window.innerWidth <= NARROW ? PANEL_WIDTH : 0;
  const places = useMemo(() => layout(flow), [flow]);

  const nodes = useMemo(
    () =>
      [TRIGGER, ...flow.nodes.map((n) => n.id)].map((id): StepNode => {
        const look = lookOf(rule, id);
        const problem = problemIds.has(id);
        const kind = nodeOf(flow, id)?.kind;
        const cases = kind?.type === "branch" ? kind.cases : [];
        return {
          id,
          type: "step",
          position: drag[id] ?? places[id],
          width: NODE_WIDTH,
          height: nodeHeight(flow, id),
          selected: id === selected,
          ariaLabel: [look.title, look.detail, problem && "à corriger"].filter(Boolean).join(", "),
          data: {
            look,
            problem,
            isTrigger: id === TRIGGER,
            ports: ports(flow, id).map((p) => {
              const own = cases.find((c) => c.id === p.id);
              return { ...p, free: target(flow, id, p.id) === null, brief: own ? caseBrief(own) : "tout le reste" };
            }),
            lit: walk ? (walk.nodes.has(id) ? "on" : "off") : undefined,
          },
        };
      }),
    [rule, flow, places, drag, selected, problemIds, walk],
  );

  const edges = useMemo(
    () =>
      flow.edges.map((e): LinkEdge => {
        const key = linkKey(e.from, e.port);
        return {
          id: key,
          type: "link",
          source: e.from,
          sourceHandle: e.port,
          target: e.to,
          focusable: false,
          selectable: false,
          data: {
            at: { from: e.from, port: e.port },
            label: `Insérer une étape entre « ${lookOf(rule, e.from).title} » et « ${lookOf(rule, e.to).title} »`,
            lit: walk ? (walk.links.has(key) ? "on" : "off") : undefined,
            file: walk?.links.get(key) ?? null,
          },
        };
      }),
    [rule, flow, walk],
  );

  // Everything stays in sight when a step comes or goes, and after « Ranger ».
  const tidy = flow.triggerPosition === null;
  useEffect(() => {
    if (!canvas) return;
    const frame = requestAnimationFrame(() => void canvas.fitView(fit(hidden)));
    return () => cancelAnimationFrame(frame);
    // Not on `hidden`: opening the panel must not move everything.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canvas, flow.nodes.length, tidy]);

  // The panel opens on the right: slide just enough to keep the step it is about in sight.
  useEffect(() => {
    if (!canvas || !box.current || selected === null) return;
    const right = box.current.getBoundingClientRect().right - hidden - MARGIN / 2;
    const view = canvas.getViewport();
    const over = canvas.flowToScreenPosition(places[selected]).x + NODE_WIDTH * view.zoom - right;
    if (over > 0) void canvas.setViewport({ ...view, x: view.x - over }, { duration: 200 });
    // Only when another step is chosen, not while it is edited or moved.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canvas, selected]);

  function onNodesChange(changes: Iterable<NodeChange<StepNode>>) {
    for (const change of changes) {
      if (change.type === "select" && change.selected) onSelect(change.id);
      if (change.type !== "position") continue;
      const at = change.position ?? drag[change.id];
      if (change.dragging) {
        if (at) setDrag({ [change.id]: at });
        continue;
      }
      // End of a drag, or an arrow key. A mere click ends a drag too, without having moved anything.
      setDrag({});
      const from = places[change.id];
      if (at && (at.x !== from.x || at.y !== from.y)) {
        dispatch({ type: "place", positions: { ...places, [change.id]: at } });
      }
    }
  }

  return (
    <InsertContext.Provider value={onInsert}>
      <div ref={box} className="h-full w-full" data-testid="canvas">
        <ReactFlow
          nodes={nodes}
          edges={edges}
          nodeTypes={NODE_TYPES}
          edgeTypes={EDGE_TYPES}
          onInit={setCanvas}
          onNodesChange={onNodesChange}
          onNodeClick={(_, node) => onSelect(node.id)}
          onPaneClick={() => onSelect(null)}
          onConnect={(c) => dispatch({ type: "link", from: c.source, port: c.sourceHandle ?? "", to: c.target })}
          isValidConnection={(c) => c.target !== TRIGGER && !wouldLoop(flow, c.source, c.target)}
          deleteKeyCode={null} // the editor handles it, so that it can be undone and never fires while typing
          selectionKeyCode={null}
          multiSelectionKeyCode={null}
          forceColorMode="light" // like the rest of the app
          elevateNodesOnSelect={false}
          elevateEdgesOnSelect={false}
          minZoom={0.2}
          maxZoom={1.5}
          fitView
          fitViewOptions={fit(0)}
          ariaLabelConfig={ARIA}
        >
          <Background gap={20} bgColor="var(--canvas)" />
          <Controls showInteractive={false} fitViewOptions={fit(hidden)} className="m-3 overflow-hidden rounded-lg border shadow-none" />
          <Panel position="top-left" className="m-3 flex gap-1">
            <Button type="button" size="icon" variant="outline" aria-label="Annuler la dernière modification" title="Annuler (Ctrl+Z)" onClick={onUndo}>
              <Undo2Icon aria-hidden="true" />
            </Button>
            <Button type="button" size="icon" variant="outline" aria-label="Rétablir" title="Rétablir (Ctrl+Y)" onClick={onRedo}>
              <Redo2Icon aria-hidden="true" />
            </Button>
            <Button type="button" variant="outline" onClick={() => dispatch({ type: "tidy" })}>
              <LayoutGridIcon aria-hidden="true" />
              Ranger
            </Button>
          </Panel>
        </ReactFlow>
      </div>
    </InsertContext.Provider>
  );
}
