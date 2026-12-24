import { useState } from "react";
import { PauseIcon } from "lucide-react";
import { decideHeld, resumeAgent } from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import { Button } from "@/components/ui/button";
import { untilText } from "./pause";

/** The pause, then the files that arrived during it and wait for a decision, on top of every screen. */
export function PauseBanner({ status, refresh }: { status: AgentStatus; refresh: () => void }) {
  const { pause, heldFiles } = status;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const one = heldFiles === 1;

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(String(e));
    }
    setBusy(false);
    refresh();
  }

  let text: string;
  if (pause) {
    text = `Winflow est en pause${untilText(pause.until)}`;
    if (heldFiles > 0) text += one ? ". 1 fichier arrivé attend." : `. ${heldFiles} fichiers arrivés attendent.`;
  } else {
    text = one
      ? "1 fichier est arrivé pendant la pause : le traiter ?"
      : `${heldFiles} fichiers sont arrivés pendant la pause : les traiter ?`;
  }

  return (
    <div role="status" className="flex items-center gap-3 border-b bg-muted px-4 py-2 text-sm">
      <PauseIcon className="size-4 shrink-0" aria-hidden="true" />
      <span className="font-medium">{text}</span>
      {error && <span className="text-destructive">{error}</span>}
      <div className="ml-auto flex shrink-0 items-center gap-2">
        {pause ? (
          <Button size="sm" variant="outline" disabled={busy} onClick={() => run(resumeAgent)}>
            Reprendre
          </Button>
        ) : (
          <>
            <Button size="sm" disabled={busy} onClick={() => run(() => decideHeld(true))}>
              Traiter
            </Button>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => run(() => decideHeld(false))}>
              Ignorer
            </Button>
            {/* Last, so that a double click on « Reprendre » does not land on « Ignorer ». */}
            <span className="text-xs text-muted-foreground">
              {one ? "Ignoré, il reste où il est." : "Ignorés, ils restent où ils sont."}
            </span>
          </>
        )}
      </div>
    </div>
  );
}
