import { useState, type Dispatch } from "react";
import { Trash2Icon } from "lucide-react";
import type { Rule } from "../../bindings/Rule";
import { Button } from "@/components/ui/button";
import { nodeOf, ports, target, TRIGGER, wouldLoop, type Port } from "../../lib/flow";
import { actionKind, lookOf, TONE_CLASS } from "../../lib/kinds";
import type { RuleDraftAction } from "../../lib/ruleDraft";
import type { Problem } from "../../lib/validate";
import { cn } from "@/lib/utils";
import { BranchForm } from "./BranchForm";
import { TriggerForm } from "./TriggerForm";

export const NO_CONVERTER = "Aucun convertisseur trouvé : installez Word ou LibreOffice";

/** Settings of the selected step: its form, its problems, and where each of its outputs leads. */
export function StepPanel({
  rule,
  selected,
  problems,
  hasConverter,
  dispatch,
  onSelect,
  onDelete,
}: {
  rule: Rule;
  /** A node id, or the trigger. */
  selected: string;
  /** Those of the selected step. */
  problems: Problem[];
  /** `null` while unknown. */
  hasConverter: boolean | null;
  dispatch: Dispatch<RuleDraftAction>;
  onSelect: (id: string) => void;
  onDelete: () => void;
}) {
  const kind = nodeOf(rule.flow, selected)?.kind;
  const look = lookOf(rule, selected);
  const outputs = ports(rule.flow, selected);
  const action = kind?.type === "action" ? kind.action : null;
  const Form = action && actionKind(action).Form;
  return (
    <div className="flex flex-col gap-4">
      <h2 className="flex items-center gap-2.5 font-medium">
        <span className={cn("flex size-8 items-center justify-center rounded-md", TONE_CLASS[look.tone])}>
          <look.icon className="size-4" aria-hidden="true" />
        </span>
        {look.title}
      </h2>
      {problems.length > 0 && (
        <ul role="alert" className="flex flex-col gap-1 rounded-lg bg-destructive/10 px-2.5 py-2 text-sm text-destructive">
          {problems.map((p) => (
            <li key={p.message}>{p.message}</li>
          ))}
        </ul>
      )}

      {selected === TRIGGER && (
        <TriggerForm trigger={rule.trigger} onChange={(trigger, ownStep) => dispatch({ type: "setTrigger", trigger, ownStep })} />
      )}
      {kind?.type === "branch" && (
        <BranchForm cases={kind.cases} onChange={(cases) => dispatch({ type: "setCases", id: selected, cases })} />
      )}
      {action && Form && <Form value={action} onChange={(next) => dispatch({ type: "setAction", id: selected, action: next })} />}
      {action?.type === "convertToPdf" && hasConverter === false && (
        <p className="text-sm text-destructive">{NO_CONVERTER}</p>
      )}

      {outputs.length > 0 && (
        <section aria-label="Sorties" className="flex flex-col gap-2 border-t pt-4">
          <h3 className="text-sm font-medium">Ensuite</h3>
          {outputs.map((port) => (
            <Output key={port.id} rule={rule} from={selected} port={port} dispatch={dispatch} onSelect={onSelect} />
          ))}
        </section>
      )}
      {selected !== TRIGGER && (
        <Button type="button" variant="destructive" className="self-start" onClick={onDelete}>
          <Trash2Icon aria-hidden="true" />
          Supprimer l'étape
        </Button>
      )}
    </div>
  );
}

/** One output and the step it leads to: the way to link steps without the mouse. */
function Output({
  rule,
  from,
  port,
  dispatch,
  onSelect,
}: {
  rule: Rule;
  from: string;
  port: Port;
  dispatch: Dispatch<RuleDraftAction>;
  onSelect: (id: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const to = target(rule.flow, from, port.id);
  const name = (id: string) => {
    const { title, detail } = lookOf(rule, id);
    return detail ? `${title} · ${detail}` : title;
  };
  const link = (next: string | null) => {
    dispatch({ type: "link", from, port: port.id, to: next });
    setOpen(false);
  };
  const choices = rule.flow.nodes.filter((n) => n.id !== to && !wouldLoop(rule.flow, from, n.id));
  return (
    <div className="flex flex-col gap-1 text-sm">
      {port.label && <span className="text-xs text-muted-foreground">{port.label}</span>}
      <div className="flex items-center gap-2">
        {to === null ? (
          <span className="min-w-0 flex-1 text-muted-foreground">Rien : le chemin s'arrête là</span>
        ) : (
          <button
            type="button"
            className="min-w-0 flex-1 truncate rounded-md text-left underline-offset-2 outline-none hover:underline focus-visible:ring-3 focus-visible:ring-ring/50"
            onClick={() => onSelect(to)}
          >
            {name(to)}
          </button>
        )}
        <Button
          type="button"
          size="sm"
          variant="outline"
          aria-expanded={open}
          aria-label={port.label ? `Changer la suite de « ${port.label} »` : "Changer la suite"}
          onClick={() => setOpen(!open)}
        >
          Changer
        </Button>
      </div>
      {open && (
        <div className="flex flex-col items-stretch gap-0.5 rounded-lg border p-1">
          {choices.map((n) => (
            <Button key={n.id} type="button" size="sm" variant="ghost" className="justify-start truncate" onClick={() => link(n.id)}>
              {name(n.id)}
            </Button>
          ))}
          <Button type="button" size="sm" variant="ghost" className="justify-start" onClick={() => link(null)}>
            Rien
          </Button>
        </div>
      )}
    </div>
  );
}
