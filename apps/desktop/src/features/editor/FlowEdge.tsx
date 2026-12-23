import { BaseEdge, EdgeLabelRenderer, getBezierPath, type Edge, type EdgeProps } from "@xyflow/react";
import type { PortRef } from "../../lib/ruleDraft";
import { PlusButton, type Lit } from "./nodes";

export type LinkData = {
  at: PortRef;
  /** What the « + » does here, in words. */
  label: string;
  lit: Lit;
  /** Name of the tested file on this link. */
  file: string | null;
};
export type LinkEdge = Edge<LinkData, "link">;

/** A link: its « + » inserts a step; during a test it shows the file's name at that point instead. */
export function FlowEdge({ data, ...props }: EdgeProps<LinkEdge>) {
  const [path, x, y] = getBezierPath(props);
  const lit = data?.lit;
  return (
    <>
      <BaseEdge
        path={path}
        style={{
          stroke: lit === "on" ? "var(--walk)" : "var(--muted-foreground)",
          strokeWidth: lit === "on" ? 3 : 1.5,
          opacity: lit === "off" ? 0.35 : 1,
        }}
      />
      {data && (
        <EdgeLabelRenderer>
          <div
            className="nodrag nopan absolute"
            style={{ transform: `translate(-50%, -50%) translate(${x}px, ${y}px)`, pointerEvents: "all" }}
          >
            {lit === undefined ? (
              <PlusButton at={data.at} label={data.label} />
            ) : (
              data.file && (
                <span
                  className="block max-w-32 truncate rounded-md border border-walk bg-walk-soft px-1.5 py-0.5 font-mono text-[11px] text-walk"
                  title={data.file}
                >
                  {data.file}
                </span>
              )
            )}
          </div>
        </EdgeLabelRenderer>
      )}
    </>
  );
}
