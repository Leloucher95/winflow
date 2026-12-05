import { useRef, useState } from "react";
import { agentStatus, cancelPower, notifyAgentStopped, startAgent } from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import { Button } from "@/components/ui/button";
import { POWER_MODE_LABELS } from "../../lib/kinds";
import { usePolling } from "../../lib/usePolling";

const POLL_MS = 5000;

/** Agent state, polled every 5 s. `undefined` = not known yet, `null` = not answering. */
export function AgentBanner() {
  const [status, setStatus] = useState<AgentStatus | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [cancelError, setCancelError] = useState<string | null>(null);
  // Last status seen, to detect the running → stopped transition (one toast per stop).
  const wasRunning = useRef(false);
  const refresh = usePolling(async () => {
    const next = await agentStatus().catch(() => null);
    if (next === null && wasRunning.current) {
      notifyAgentStopped().catch(() => {});
    }
    wasRunning.current = next !== null;
    if (!next?.pendingPower) setCancelError(null);
    setStatus(next);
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

  async function cancel() {
    setCancelError(null);
    try {
      await cancelPower();
    } catch (e) {
      setCancelError(String(e));
    }
    refresh();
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
  const pending = status.pendingPower;
  return (
    <div className="flex flex-col gap-2">
      <div role="status" className="rounded-lg border px-4 py-2 text-sm text-muted-foreground">
        Agent actif · {status.activeRules} règle(s) · {status.watchedFolders.length} dossier(s) surveillé(s)
      </div>
      {pending && (
        <div role="alert" className="flex items-center justify-between rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-2">
          <span className="font-medium">
            {POWER_MODE_LABELS[pending.mode]} à {new Date(pending.at).toLocaleTimeString("fr-FR", { hourCycle: "h23" })}
          </span>
          <Button size="sm" variant="outline" onClick={cancel}>
            Annuler
          </Button>
        </div>
      )}
      {cancelError && <p className="text-sm text-destructive">{cancelError}</p>}
    </div>
  );
}
