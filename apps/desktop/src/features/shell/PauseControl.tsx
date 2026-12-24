import { useRef, useState } from "react";
import { PauseIcon } from "lucide-react";
import { pauseAgent } from "../../api";
import { Button } from "@/components/ui/button";

const DURATIONS: { label: string; minutes: number | null }[] = [
  { label: "15 minutes", minutes: 15 },
  { label: "30 minutes", minutes: 30 },
  { label: "1 heure", minutes: 60 },
  { label: "4 heures", minutes: 240 },
  { label: "Jusqu'à ce que je reprenne", minutes: null },
];

/** The button that unfolds the pause durations in place. */
export function PauseControl({ paused, refresh }: { paused: boolean; refresh: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function fold() {
    setOpen(false);
    // The focused choice disappears: back to the button that opened the list.
    box.current?.querySelector("button")?.focus();
  }

  async function choose(minutes: number | null) {
    fold();
    setError(null);
    try {
      await pauseAgent(minutes);
    } catch (e) {
      setError(String(e));
    }
    refresh();
  }

  return (
    <div
      ref={box}
      className="flex flex-col gap-1"
      onKeyDown={(e) => {
        if (open && e.key === "Escape") fold();
      }}
    >
      <Button size="sm" variant="outline" aria-expanded={open} onClick={() => setOpen(!open)}>
        <PauseIcon aria-hidden="true" />
        {paused ? "Changer la durée" : "Mettre en pause"}
      </Button>
      {open && (
        <div role="group" aria-label="Durée de la pause" className="flex flex-col">
          {DURATIONS.map(({ label, minutes }) => (
            <Button key={label} size="xs" variant="ghost" className="justify-start" onClick={() => choose(minutes)}>
              {label}
            </Button>
          ))}
        </div>
      )}
      {error && <span className="text-xs text-destructive">{error}</span>}
    </div>
  );
}
