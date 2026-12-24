import { useState } from "react";
import { HistoryIcon, PauseIcon, WorkflowIcon, type LucideIcon } from "lucide-react";
import { startAgent } from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { AutostartToggle } from "./AutostartToggle";
import { untilText } from "./pause";
import { PauseControl } from "./PauseControl";

export type Page = "rules" | "history";

const PAGES: { id: Page; label: string; icon: LucideIcon }[] = [
  { id: "rules", label: "Règles", icon: WorkflowIcon },
  { id: "history", label: "Historique", icon: HistoryIcon },
];

export function Sidebar({
  page,
  onPage,
  status,
  refresh,
}: {
  page: Page;
  onPage: (page: Page) => void;
  status: AgentStatus | null | undefined;
  refresh: () => void;
}) {
  return (
    <aside className="flex w-52 shrink-0 flex-col gap-1 border-r bg-sidebar p-3">
      <h1 className="px-2 pt-1 pb-3 text-lg font-semibold">Winflow</h1>
      <nav aria-label="Sections" className="flex flex-col gap-1">
        {PAGES.map(({ id, label, icon: Icon }) => (
          <Button
            key={id}
            variant="ghost"
            aria-current={page === id ? "page" : undefined}
            className={cn("justify-start", page === id && "bg-foreground/8")}
            onClick={() => onPage(id)}
          >
            <Icon aria-hidden="true" />
            {label}
          </Button>
        ))}
      </nav>
      <div className="mt-auto flex flex-col gap-3 border-t pt-3">
        <AgentState status={status} refresh={refresh} />
        <AutostartToggle />
      </div>
    </aside>
  );
}

function AgentState({ status, refresh }: { status: AgentStatus | null | undefined; refresh: () => void }) {
  const [error, setError] = useState<string | null>(null);

  async function start() {
    setError(null);
    try {
      await startAgent();
    } catch (e) {
      setError(String(e));
    }
    // Give the agent a moment to open its socket, then ask again.
    setTimeout(refresh, 500);
  }

  if (status === undefined) return null;
  if (status === null) {
    return (
      <div className="flex flex-col gap-2 rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-sm">
        <span role="status" className="font-medium">
          Agent arrêté
        </span>
        {error && <span className="text-destructive">{error}</span>}
        <Button size="sm" onClick={start}>
          Démarrer
        </Button>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2">
      <p role="status" className="flex gap-2 text-xs text-muted-foreground">
        {status.pause ? (
          <PauseIcon className="mt-0.5 size-3 shrink-0" aria-hidden="true" />
        ) : (
          <span className="mt-1 size-2 shrink-0 rounded-full bg-walk" aria-hidden="true" />
        )}
        {status.pause
          ? `En pause${untilText(status.pause.until)}`
          : `Agent actif · ${status.activeRules} règle(s) · ${status.watchedFolders.length} dossier(s) surveillé(s)`}
      </p>
      <PauseControl paused={status.pause !== null} refresh={refresh} />
    </div>
  );
}
