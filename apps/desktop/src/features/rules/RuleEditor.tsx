import { useEffect, useId, useReducer, useState } from "react";
import { converterName, saveRule } from "../../api";
import type { Rule } from "../../bindings/Rule";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ruleDraftReducer } from "../../lib/ruleDraft";
import { emptyRule } from "../../lib/rules";
import { isSystemTrigger, validateRule } from "../../lib/validate";
import { ActionsSection } from "./ActionsSection";
import { ConditionsSection } from "./ConditionsSection";
import { SimulationPanel } from "./SimulationPanel";
import { TriggerSection } from "./TriggerSection";

/** Shell: draft state, save and errors. The three sections below are the form view of the draft. */
export function RuleEditor({
  initial,
  onDone,
  onCancel,
}: {
  initial?: Rule;
  onDone: (saved: Rule) => void;
  onCancel: () => void;
}) {
  const [rule, dispatch] = useReducer(ruleDraftReducer, initial ?? emptyRule());
  const [errors, setErrors] = useState<string[]>([]);
  const [saving, setSaving] = useState(false);
  const [hasConverter, setHasConverter] = useState<boolean | null>(null);
  const nameId = useId();

  useEffect(() => {
    converterName()
      .then((name) => setHasConverter(name !== null))
      .catch(() => setHasConverter(false));
  }, []);

  async function save() {
    const problems = validateRule(rule);
    setErrors(problems);
    if (problems.length > 0) return;
    setSaving(true);
    try {
      // A system rule has no file to match: its hidden conditions are not saved.
      onDone(await saveRule(isSystemTrigger(rule.trigger) ? { ...rule, conditions: [] } : rule));
    } catch (e) {
      setErrors(String(e).split("\n"));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1">
        <Label htmlFor={nameId}>Nom de la règle</Label>
        <Input id={nameId} value={rule.name} onChange={(e) => dispatch({ type: "setName", name: e.target.value })} />
      </div>
      <TriggerSection trigger={rule.trigger} dispatch={dispatch} />
      {!isSystemTrigger(rule.trigger) && (
        <ConditionsSection matchMode={rule.matchMode} conditions={rule.conditions} dispatch={dispatch} />
      )}
      <ActionsSection actions={rule.actions} dispatch={dispatch} hasConverter={hasConverter} />
      <SimulationPanel rule={rule} />

      {errors.length > 0 && (
        <ul role="alert" className="list-disc pl-5 text-sm text-destructive">
          {errors.map((e) => (
            <li key={e}>{e}</li>
          ))}
        </ul>
      )}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" onClick={onCancel}>
          Annuler
        </Button>
        <Button type="button" onClick={save} disabled={saving}>
          Enregistrer
        </Button>
      </div>
    </div>
  );
}
