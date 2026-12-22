import { ArrowDownIcon, ArrowUpIcon, PlusIcon, Trash2Icon, XIcon } from "lucide-react";
import type { Case } from "../../bindings/Case";
import type { Check } from "../../bindings/Check";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { newCase, type ConditionType } from "../../lib/defaults";
import { CONDITION_KINDS, conditionKind } from "../../lib/kinds";

const replaceAt = <T,>(items: T[], index: number, value: T) => items.map((item, i) => (i === index ? value : item));
const removeAt = <T,>(items: T[], index: number) => items.filter((_, i) => i !== index);

/** The cases of a branch, tried top to bottom: the first one that holds is taken. */
export function BranchForm({ cases, onChange }: { cases: Case[]; onChange: (cases: Case[]) => void }) {
  const add = () => {
    const n = Math.max(0, ...cases.map((c) => Number(/^c(\d+)$/.exec(c.id)?.[1] ?? 0))) + 1;
    onChange([...cases, newCase(`c${n}`, `Cas ${n}`)]);
  };
  const swap = (i: number, j: number) => {
    const next = [...cases];
    [next[i], next[j]] = [next[j], next[i]];
    onChange(next);
  };
  return (
    <div className="flex flex-col gap-3">
      <p className="text-sm text-muted-foreground">Le premier cas vrai est suivi, de haut en bas. Si aucun ne l'est, le fichier suit « Sinon ».</p>
      {cases.map((c, i) => (
        <CaseForm
          key={c.id}
          value={c}
          onChange={(next) => onChange(replaceAt(cases, i, next))}
          onUp={i > 0 ? () => swap(i, i - 1) : undefined}
          onDown={i < cases.length - 1 ? () => swap(i, i + 1) : undefined}
          onRemove={cases.length > 1 ? () => onChange(removeAt(cases, i)) : undefined}
        />
      ))}
      <Button type="button" variant="outline" className="self-start" onClick={add}>
        <PlusIcon aria-hidden="true" />
        Ajouter un cas
      </Button>
    </div>
  );
}

function CaseForm({
  value,
  onChange,
  onUp,
  onDown,
  onRemove,
}: {
  value: Case;
  onChange: (value: Case) => void;
  onUp?: () => void;
  onDown?: () => void;
  onRemove?: () => void;
}) {
  const setChecks = (conditions: Check[]) => onChange({ ...value, conditions });
  return (
    <div role="group" aria-label={value.label} className="flex flex-col gap-3 rounded-lg border p-3">
      <div className="flex items-center gap-1">
        <Input
          aria-label="Nom du cas"
          className="font-medium"
          value={value.label}
          onChange={(e) => onChange({ ...value, label: e.target.value })}
        />
        <Button type="button" variant="ghost" size="icon-sm" aria-label={`Monter « ${value.label} »`} disabled={!onUp} onClick={onUp}>
          <ArrowUpIcon aria-hidden="true" />
        </Button>
        <Button type="button" variant="ghost" size="icon-sm" aria-label={`Descendre « ${value.label} »`} disabled={!onDown} onClick={onDown}>
          <ArrowDownIcon aria-hidden="true" />
        </Button>
        {onRemove && (
          <Button type="button" variant="ghost" size="icon-sm" aria-label={`Retirer le cas « ${value.label} »`} onClick={onRemove}>
            <Trash2Icon aria-hidden="true" />
          </Button>
        )}
      </div>

      {value.conditions.length > 1 && (
        <Segmented
          label="Le fichier doit remplir"
          options={[
            { value: "all", label: "Toutes" },
            { value: "any", label: "Au moins une" },
          ]}
          value={value.matchMode}
          onChange={(matchMode) => onChange({ ...value, matchMode })}
        />
      )}

      {value.conditions.map((check, i) => {
        const kind = conditionKind(check.condition);
        const label = check.negate ? kind.negatedLabel : kind.label;
        return (
          <div key={i} className="flex flex-col gap-2 border-t pt-3">
            <div className="flex items-center justify-between gap-2">
              <Segmented
                label={kind.short}
                hideLabel
                options={[
                  { value: "is", label: kind.verbs[0] },
                  { value: "not", label: kind.verbs[1] },
                ]}
                value={check.negate ? "not" : "is"}
                onChange={(v) => setChecks(replaceAt(value.conditions, i, { ...check, negate: v === "not" }))}
              />
              <Button type="button" variant="ghost" size="icon-sm" aria-label="Retirer la condition" onClick={() => setChecks(removeAt(value.conditions, i))}>
                <XIcon aria-hidden="true" />
              </Button>
            </div>
            <kind.Form
              label={label}
              value={check.condition}
              onChange={(condition) => setChecks(replaceAt(value.conditions, i, { ...check, condition }))}
            />
          </div>
        );
      })}

      <div className="flex flex-wrap gap-1 border-t pt-3" role="group" aria-label="Ajouter une condition">
        <span className="w-full text-xs text-muted-foreground" aria-hidden="true">
          Ajouter une condition
        </span>
        {(Object.keys(CONDITION_KINDS) as ConditionType[]).map((type) => {
          const { short, icon: Icon, create } = CONDITION_KINDS[type];
          return (
            <Button key={type} type="button" size="sm" variant="secondary" onClick={() => setChecks([...value.conditions, { negate: false, condition: create() }])}>
              <Icon aria-hidden="true" />
              {short}
            </Button>
          );
        })}
      </div>
    </div>
  );
}
