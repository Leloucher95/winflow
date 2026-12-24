import { useId, useState } from "react";
import { PlusIcon } from "lucide-react";
import type { Trigger } from "../../bindings/Trigger";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Segmented } from "@/components/ui/segmented";
import { TRIGGER_DEFAULTS, type TriggerType } from "../../lib/defaults";
import { CheckField, FolderField, TRIGGER_KINDS } from "../../lib/kinds";
import { DAYS, DAY_LETTERS, DAY_NAMES } from "../../lib/triggerSummary";

/** Optional number: an empty field means « no limit » (null). The typed text is kept while it says the same. */
function OptionalNumber({
  label,
  value,
  onChange,
}: {
  label: string;
  value: number | null;
  onChange: (v: number | null) => void;
}) {
  const id = useId();
  const [text, setText] = useState("");
  const parse = (t: string) => (t.trim() === "" ? null : Number(t));
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        type="number"
        value={parse(text) === value ? text : String(value ?? "")}
        onChange={(e) => {
          setText(e.target.value);
          onChange(parse(e.target.value));
        }}
      />
    </div>
  );
}

/** The folders of the rule, one row each. A rule at a fixed time can do without; the other kind keeps at least one. */
function Folders({
  trigger,
  onChange,
}: {
  trigger: Extract<Trigger, { folders: string[] }>;
  onChange: (trigger: Trigger, ownStep?: boolean) => void;
}) {
  const { folders } = trigger;
  const optional = trigger.type === "atTime";
  const first = optional ? "Dossier" : "Quand un fichier apparaît dans";
  const set = (next: string[], ownStep?: boolean) => onChange({ ...trigger, folders: next }, ownStep);
  return (
    <>
      {folders.map((folder, i) => (
        <FolderField
          key={i}
          label={i === 0 ? first : `Dossier ${i + 1}`}
          value={folder}
          onChange={(path) => set(folders.map((f, j) => (j === i ? path : f)))}
          onRemove={optional || folders.length > 1 ? () => set(folders.filter((_, j) => j !== i), true) : undefined}
        />
      ))}
      <Button type="button" variant="outline" size="sm" className="self-start" onClick={() => set([...folders, ""], true)}>
        <PlusIcon aria-hidden="true" />
        Ajouter un dossier
      </Button>
      {folders.length > 0 && (
        <CheckField label="Inclure les sous-dossiers" checked={trigger.recursive} onChange={(recursive) => onChange({ ...trigger, recursive })} />
      )}
    </>
  );
}

/** `ownStep`: a change to undo alone, unlike typing. */
export function TriggerForm({
  trigger,
  onChange,
}: {
  trigger: Trigger;
  onChange: (trigger: Trigger, ownStep?: boolean) => void;
}) {
  const timeId = useId();
  const dateId = useId();
  const minutesId = useId();
  return (
    <div className="flex flex-col gap-3">
      <Segmented
        label="Déclencheur"
        columns={1}
        options={(Object.keys(TRIGGER_KINDS) as TriggerType[]).map((k) => ({ value: k, ...TRIGGER_KINDS[k] }))}
        value={trigger.type}
        onChange={(kind) => onChange(TRIGGER_DEFAULTS[kind]())}
      />

      {trigger.type === "atTime" && (
        <>
          <div className="flex flex-col gap-1">
            <Label htmlFor={timeId}>Heure</Label>
            <Input
              id={timeId}
              className="w-28"
              placeholder="HH:MM"
              value={trigger.time}
              onChange={(e) => onChange({ ...trigger, time: e.target.value })}
            />
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-sm font-medium">Jours (aucun = chaque jour)</span>
            <div className="flex gap-1">
              {DAYS.map((d) => {
                const on = trigger.days.includes(d);
                return (
                  <Button
                    key={d}
                    type="button"
                    size="sm"
                    variant={on ? "default" : "outline"}
                    aria-label={DAY_NAMES[d]}
                    aria-pressed={on}
                    onClick={() =>
                      onChange({ ...trigger, days: DAYS.filter((x) => (x === d ? !on : trigger.days.includes(x))) })
                    }
                  >
                    {DAY_LETTERS[d]}
                  </Button>
                );
              })}
            </div>
          </div>
          <div className="flex flex-col gap-1">
            <Label htmlFor={dateId}>Date (facultatif, une seule fois)</Label>
            <Input
              id={dateId}
              className="w-40"
              placeholder="AAAA-MM-JJ"
              value={trigger.date ?? ""}
              onChange={(e) => onChange({ ...trigger, date: e.target.value.trim() === "" ? null : e.target.value })}
            />
          </div>
        </>
      )}

      {trigger.type !== "idle" && <Folders trigger={trigger} onChange={onChange} />}

      {trigger.type === "idle" && (
        <>
          <div className="flex flex-col gap-1">
            <Label htmlFor={minutesId}>Inactif depuis (minutes)</Label>
            <Input
              id={minutesId}
              type="number"
              min={5}
              className="w-28"
              value={trigger.minutes}
              onChange={(e) => onChange({ ...trigger, minutes: Number(e.target.value) })}
            />
          </div>
          <OptionalNumber
            label="Réseau maximal (Kio/s)"
            value={trigger.maxNetworkKibPerS}
            onChange={(maxNetworkKibPerS) => onChange({ ...trigger, maxNetworkKibPerS })}
          />
          <OptionalNumber
            label="Processeur maximal (%)"
            value={trigger.maxCpuPercent}
            onChange={(maxCpuPercent) => onChange({ ...trigger, maxCpuPercent })}
          />
          <p className="text-sm text-muted-foreground">
            Tant que cette règle est active, Winflow empêche la mise en veille automatique.
          </p>
        </>
      )}

      {trigger.type === "fileAppeared" && (
        <CheckField
          label="Aussi quand un fichier déjà là est modifié"
          checked={trigger.changes}
          onChange={(changes) => onChange({ ...trigger, changes, replace: changes })}
        />
      )}
      {trigger.type === "fileAppeared" && trigger.changes && (
        <div className="flex flex-col gap-2 pl-6">
          <CheckField
            label="Remplacer ce que la règle avait produit la fois d'avant"
            checked={trigger.replace}
            onChange={(replace) => onChange({ ...trigger, replace })}
          />
          <p className="text-sm text-muted-foreground">
            Coché : le nouveau résultat prend la place du précédent s'il porte le même nom. L'ancien va à la Corbeille,
            si personne n'y a touché. Décoché, ou sur un disque sans Corbeille (réseau, clé USB) : chaque enregistrement
            ajoute un fichier de plus, car Winflow n'écrase jamais rien.
          </p>
        </div>
      )}
    </div>
  );
}
