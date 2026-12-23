import { useRef, useState } from "react";
import { agentStatus, notifyAgentStopped } from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import { usePolling } from "../../lib/usePolling";

const POLL_MS = 5000;

/** Agent state, polled every 5 s: call it once for the whole app. `undefined`: not known yet, `null`: not answering. */
export function useAgentStatus() {
  const [status, setStatus] = useState<AgentStatus | null | undefined>(undefined);
  // Last status seen, to detect the running → stopped transition (one toast per stop).
  const wasRunning = useRef(false);
  const refresh = usePolling(async () => {
    const next = await agentStatus().catch(() => null);
    if (next === null && wasRunning.current) {
      notifyAgentStopped().catch(() => {});
    }
    wasRunning.current = next !== null;
    setStatus(next);
  }, POLL_MS);
  return { status, refresh };
}
