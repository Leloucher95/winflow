import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { simulateRule } from "../../api";
import type { Rule } from "../../bindings/Rule";
import type { Simulation } from "../../bindings/Simulation";
import { Button } from "@/components/ui/button";
import { stepLabel } from "../../lib/kinds";
import { validateRule } from "../../lib/validate";

/** « Tester sur un fichier… » (spec §6.5): shows what the draft rule would do, without changing anything. */
export function SimulationPanel({ rule }: { rule: Rule }) {
  const [errors, setErrors] = useState<string[]>([]);
  const [result, setResult] = useState<Simulation | null>(null);

  async function test() {
    setResult(null);
    const problems = validateRule(rule);
    setErrors(problems);
    if (problems.length > 0) return;
    const file = await open({ directory: false, multiple: false, defaultPath: (rule.trigger.type === "fileAppeared" && rule.trigger.folder) || undefined });
    if (typeof file !== "string") return;
    try {
      setResult(await simulateRule(rule, file));
    } catch (e) {
      setErrors(String(e).split("\n"));
    }
  }

  return (
    <section className="flex flex-col gap-2 rounded-lg border p-3" aria-label="Simulation">
      <div className="flex items-center justify-between">
        <h3 className="font-medium">Simulation</h3>
        <Button type="button" variant="outline" onClick={test}>
          Tester sur un fichier…
        </Button>
      </div>
      {errors.map((e) => (
        <p key={e} className="text-sm text-destructive">
          {e}
        </p>
      ))}
      {result && (
        <div className="flex flex-col gap-1 text-sm">
          {!result.matched && !result.error && (
            <p>Ce fichier ne correspond pas aux conditions : rien ne serait fait.</p>
          )}
          <ol className="flex flex-col gap-1">
            {result.steps.map((step, i) => (
              <li key={i}>
                <div>
                  {i + 1}. {stepLabel(step.action)} → {step.target}
                </div>
                {step.note && <div className="text-muted-foreground">{step.note}</div>}
              </li>
            ))}
          </ol>
          {result.error && <p className="text-destructive">{result.error}</p>}
          <p className="text-muted-foreground">Simulation : aucun fichier n'a été modifié.</p>
        </div>
      )}
    </section>
  );
}
