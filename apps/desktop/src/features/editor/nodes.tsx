import { createContext, useContext } from "react";
import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { AlertCircleIcon, PlusIcon } from "lucide-react";
import type { Port } from "../../lib/flow";
import { TONE_CLASS, type StepLook } from "../../lib/kinds";
import { PORT_ROW } from "../../lib/layout";
import type { PortRef } from "../../lib/ruleDraft";
import { cn } from "@/lib/utils";

/** The « + » buttons live inside React Flow's nodes and links: they reach the editor through here. */
export const InsertContext = createContext<(at: PortRef) => void>(() => {});

/** On the tested file's path, off it, or no test shown. */
export type Lit = "on" | "off" | undefined;

export type StepNodeData = {
  look: StepLook;
  /** `brief`: what a case expects; only shown on a branch. */
  ports: (Port & { free: boolean; brief: string })[];
  isTrigger: boolean;
  problem: boolean;
  lit: Lit;
};
export type StepNode = Node<StepNodeData, "step">;

const HANDLE = "!size-3 !border-2 !border-background !bg-muted-foreground";

export function PlusButton({ label, at, className }: { label: string; at: PortRef; className?: string }) {
  const insert = useContext(InsertContext);
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={cn(
        "nodrag nopan flex size-6 cursor-pointer items-center justify-center rounded-full border bg-background text-muted-foreground transition-colors outline-none hover:border-foreground hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50",
        className,
      )}
      onClick={(e) => {
        e.stopPropagation();
        insert(at);
      }}
    >
      <PlusIcon className="size-3.5" aria-hidden="true" />
    </button>
  );
}

/** A step, or the trigger. Its height is `nodeHeight`: a card, then one row per case for a branch. */
export function StepNodeView({ id, data, selected }: NodeProps<StepNode>) {
  const { look, ports, isTrigger, problem, lit } = data;
  const branch = look.tone === "if";
  return (
    <div
      data-lit={lit}
      className={cn(
        "relative h-full rounded-xl border bg-card transition-opacity",
        selected && "border-foreground ring-1 ring-foreground",
        problem && "border-destructive",
        lit === "off" && "opacity-35",
      )}
    >
      {!isTrigger && <Handle type="target" position={Position.Left} className={HANDLE} style={{ top: 30 }} />}
      <div className="flex h-[58px] items-center gap-2.5 px-3">
        <span className={cn("flex size-9 shrink-0 items-center justify-center rounded-lg", TONE_CLASS[look.tone])}>
          <look.icon className="size-4.5" aria-hidden="true" />
        </span>
        <span className="min-w-0 flex-1">
          <span className="block truncate text-sm font-medium" title={look.title}>
            {look.title}
          </span>
          <span className="block truncate text-xs text-muted-foreground" title={look.detail}>
            {look.detail || "À régler"}
          </span>
        </span>
        {problem && <AlertCircleIcon className="size-4 shrink-0 text-destructive" aria-hidden="true" />}
      </div>
      {ports.map((port, i) => {
        const top = branch ? 58 + (i + 0.5) * PORT_ROW : 30;
        return (
          <div key={port.id}>
            {branch && (
              <span
                className="absolute right-4 left-3 flex items-center gap-2 text-xs"
                style={{ top: top - PORT_ROW / 2, height: PORT_ROW }}
                title={`${port.label} : ${port.brief}`}
              >
                <span className="min-w-0 flex-1 truncate text-if">{port.brief}</span>
                <span className="max-w-1/2 truncate text-muted-foreground">{port.label}</span>
              </span>
            )}
            <Handle type="source" id={port.id} position={Position.Right} className={HANDLE} style={{ top }} />
            {port.free && lit === undefined && (
              <span className="absolute left-full ml-3 -translate-y-1/2" style={{ top }}>
                <PlusButton
                  at={{ from: id, port: port.id }}
                  label={branch ? `Ajouter une étape pour « ${port.label} »` : `Ajouter une étape après « ${look.title} »`}
                />
              </span>
            )}
          </div>
        );
      })}
    </div>
  );
}
