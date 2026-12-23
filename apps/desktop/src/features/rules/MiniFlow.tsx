import { Fragment } from "react";
import type { Rule } from "../../bindings/Rule";
import { nodeOf, ports, target, TRIGGER } from "../../lib/flow";
import { lookOf, TONE_CLASS } from "../../lib/kinds";
import { cn } from "@/lib/utils";

const MAX = 7;

/** The trigger and the steps of the first linked path. */
function firstPath(rule: Rule): string[] {
  const path = [TRIGGER];
  for (let id: string | undefined = TRIGGER; id !== undefined && path.length <= rule.flow.nodes.length; ) {
    const from: string = id;
    const next = ports(rule.flow, from)
      .map((p) => target(rule.flow, from, p.id))
      .find((to) => to !== null);
    if (next) path.push(next);
    id = next ?? undefined;
  }
  return path;
}

/** A rule at a glance: its steps as icons, in order. */
export function MiniFlow({ rule }: { rule: Rule }) {
  const path = firstPath(rule).map((id) => {
    const kind = nodeOf(rule.flow, id)?.kind;
    return { id, look: lookOf(rule, id), ways: kind?.type === "branch" ? kind.cases.length + 1 : null };
  });
  const label = path
    .map(({ look, ways }, i) => {
      const title = ways === null ? look.title : `${look.title} à ${ways} chemins`;
      return i === 0 ? title : title.charAt(0).toLowerCase() + title.slice(1);
    })
    .join(", ");
  return (
    <span role="img" aria-label={label} className="flex items-center">
      {path.slice(0, MAX).map(({ id, look, ways }, i) => (
        <Fragment key={id}>
          {i > 0 && <span className="h-0.5 w-3 shrink-0 bg-border" />}
          <span title={look.title} className={cn("flex h-7 min-w-7 shrink-0 items-center justify-center gap-1 rounded-md", TONE_CLASS[look.tone], ways !== null && "px-1.5")}>
            <look.icon className="size-4" aria-hidden="true" />
            {ways !== null && <span className="text-xs">{ways} chemins</span>}
          </span>
        </Fragment>
      ))}
      {path.length > MAX && <span className="ml-1.5 text-xs text-muted-foreground">+{path.length - MAX}</span>}
    </span>
  );
}
