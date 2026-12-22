import type { LucideIcon } from "lucide-react";
import type { ActionType } from "../../lib/defaults";
import type { StepKind } from "../../lib/flow";
import { ACTION_KINDS, BRANCH_KIND, TONE_CLASS, type Tone } from "../../lib/kinds";
import { cn } from "@/lib/utils";

/** The steps that can be added. One that cannot be used here stays visible, with the reason. */
export function StepLibrary({
  system,
  hasNext,
  hasPower,
  onPick,
}: {
  /** The rule acts on no file. */
  system: boolean;
  /** Another step follows the place where this one goes. */
  hasNext: boolean;
  hasPower: boolean;
  onPick: (kind: StepKind) => void;
}) {
  const refusal = (kind: StepKind): string | null => {
    if (system && kind !== "power" && kind !== "runScript") return "Demande un dossier";
    if (kind === "power" && hasPower) return "Déjà dans cette règle";
    if (kind === "power" && hasNext) return "Doit être la dernière étape";
    return null;
  };
  const tile = (kind: StepKind, label: string, Icon: LucideIcon, tone: Tone) => {
    const reason = refusal(kind);
    return (
      <button
        key={kind}
        type="button"
        aria-disabled={reason !== null}
        className={cn(
          "flex flex-col items-start gap-2 rounded-lg border p-2.5 text-left text-sm transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
          reason === null ? "hover:border-foreground/40 hover:bg-muted" : "cursor-not-allowed text-muted-foreground",
        )}
        onClick={() => reason === null && onPick(kind)}
      >
        <span className={cn("flex size-8 items-center justify-center rounded-md", reason === null ? TONE_CLASS[tone] : "bg-muted")}>
          <Icon className="size-4" aria-hidden="true" />
        </span>
        <span>{label}</span>
        {reason !== null && <span className="text-xs">{reason}</span>}
      </button>
    );
  };
  return (
    <div className="flex flex-col gap-4">
      <section aria-label="Si" className="flex flex-col gap-2">
        <h3 className="text-sm font-medium text-if">Si</h3>
        <div className="grid grid-cols-2 gap-2">{tile("branch", BRANCH_KIND.label, BRANCH_KIND.icon, "if")}</div>
      </section>
      <section aria-label="Alors" className="flex flex-col gap-2">
        <h3 className="text-sm font-medium text-then">Alors</h3>
        <div className="grid grid-cols-2 gap-2">
          {(Object.keys(ACTION_KINDS) as ActionType[]).map((k) => tile(k, ACTION_KINDS[k].label, ACTION_KINDS[k].icon, "then"))}
        </div>
      </section>
    </div>
  );
}
