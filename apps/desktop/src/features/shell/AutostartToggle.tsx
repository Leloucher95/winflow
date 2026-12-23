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
    <div className="flex flex-col gap-1 text-xs">
      <div className="flex items-start gap-2">
        <Checkbox id={id} checked={enabled} onCheckedChange={(v) => change(v === true)} />
        <Label htmlFor={id} className="text-xs leading-4 font-normal">
          Lancer au démarrage de Windows
        </Label>
      </div>
      {error && <span className="text-destructive">{error}</span>}
    </div>
  );
}
