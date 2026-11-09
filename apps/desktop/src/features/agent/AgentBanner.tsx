import { useState } from "react";
import { agentStatus, startAgent } from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import { Button } from "@/components/ui/button";
import { usePolling } from "../../lib/usePolling";

const POLL_MS = 5000;

/** Agent state, polled every 5 s. `undefined` = not known yet, `null` = not answering. */
export function AgentBanner() {
  const [status, setStatus] = useState<AgentStatus | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const refresh = usePolling(async () => {
    setStatus(await agentStatus().catch(() => null));
  }, POLL_MS);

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
      <div role="status" className="flex items-center justify-between rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-2">
        <span className="font-medium">Agent arrêté</span>
        <div className="flex items-center gap-3">
          {error && <span className="text-sm text-destructive">{error}</span>}
          <Button size="sm" onClick={start}>
            Démarrer
          </Button>
        </div>
      </div>
    );
  }
  return (
    <div role="status" className="rounded-lg border px-4 py-2 text-sm text-muted-foreground">
      Agent actif · {status.activeRules} règle(s) · {status.watchedFolders.length} dossier(s) surveillé(s)
    </div>
  );
}
