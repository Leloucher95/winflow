import { FlaskConicalIcon, XIcon } from "lucide-react";
import type { PlannedStep } from "../../bindings/PlannedStep";
import type { Simulation } from "../../bindings/Simulation";
import type { Trigger } from "../../bindings/Trigger";
import { Button } from "@/components/ui/button";
import { replaceNote } from "../../lib/defaults";
import { baseName } from "../../lib/flow";
import { stepLabel } from "../../lib/kinds";

/** After this step the simulation no longer knows the file's size or content. */
const isOpaque = ({ action, input, target }: PlannedStep) =>
  action === "runScript" || ((action === "convertToPdf" || action === "compress") && target !== input);

/** What the tested file would go through, in words: the canvas shows the same path. */
export function TestResult({ result, trigger, onClose }: { result: Simulation; trigger: Trigger; onClose: () => void }) {
  return (
    <section aria-label="Test" className="relative max-h-44 overflow-auto border-t bg-background px-4 py-3 text-sm">
      <Button type="button" variant="ghost" size="icon-sm" className="absolute top-2 right-2" aria-label="Fermer le test" onClick={onClose}>
        <XIcon aria-hidden="true" />
      </Button>
      <h2 className="flex items-center gap-2 font-medium">
        <FlaskConicalIcon className="size-4 text-walk" aria-hidden="true" />
        {baseName(result.file)}
      </h2>
      {!result.matched && !result.error && <p>Ce fichier ne correspond pas aux conditions : rien ne serait fait.</p>}
      <ol className="mt-1 list-decimal pl-5">
        {result.steps.map((s, i) => (
          <li key={i}>
            <span className="break-all">{`${stepLabel(s.action)} → ${s.label ?? s.target}`}</span>
            {s.note && <span className="block text-muted-foreground">{s.note}</span>}
            {isOpaque(s) && <span className="block text-muted-foreground">Taille et contenu inconnus après cette étape.</span>}
          </li>
        ))}
      </ol>
      {result.error && <p className="text-destructive">{result.error}</p>}
      {result.matched && replaceNote(trigger) && <p className="mt-1 text-muted-foreground">{replaceNote(trigger)}</p>}
      <p className="mt-1 text-muted-foreground">Simulation : aucun fichier n'a été modifié.</p>
    </section>
  );
}
