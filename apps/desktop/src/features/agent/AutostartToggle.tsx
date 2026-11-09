import { useEffect, useId, useState } from "react";
import { getAutostart, setAutostart } from "../../api";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";

export function AutostartToggle() {
  const id = useId();
  const [enabled, setEnabled] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    getAutostart()
      .then(setEnabled)
      .catch((e) => setError(String(e)));
  }, []);

  async function change(value: boolean) {
    setError(null);
    try {
      await setAutostart(value);
      setEnabled(value);
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="flex items-center gap-2 text-sm">
      <Checkbox id={id} checked={enabled} onCheckedChange={(v) => change(v === true)} />
      <Label htmlFor={id}>Lancer l'agent au démarrage de Windows</Label>
      {error && <span className="text-destructive">{error}</span>}
    </div>
  );
}
