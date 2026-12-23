import { useState } from "react";
import { TimerIcon } from "lucide-react";
import { cancelPower } from "../../api";
import type { PendingPower } from "../../bindings/PendingPower";
import { Button } from "@/components/ui/button";
import { POWER_MODE_LABELS } from "../../lib/kinds";

/** The running countdown of a system action, on top of every screen. */
export function PowerBanner({ pending, refresh }: { pending: PendingPower; refresh: () => void }) {
  const [error, setError] = useState<string | null>(null);

  async function cancel() {
    setError(null);
    try {
      await cancelPower();
    } catch (e) {
      setError(String(e));
    }
    refresh();
  }

  return (
    <div role="alert" className="flex items-center gap-3 border-b border-destructive/40 bg-destructive/10 px-4 py-2 text-sm">
      <TimerIcon className="size-4 text-destructive" aria-hidden="true" />
      <span className="font-medium">
        {POWER_MODE_LABELS[pending.mode]} à {new Date(pending.at).toLocaleTimeString("fr-FR", { hourCycle: "h23" })}
      </span>
      {error && <span className="text-destructive">{error}</span>}
      <Button size="sm" variant="outline" className="ml-auto" onClick={cancel}>
        Annuler
      </Button>
    </div>
  );
}
