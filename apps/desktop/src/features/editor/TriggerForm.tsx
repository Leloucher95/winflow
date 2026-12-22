import { useId, useState } from "react";
import type { Trigger } from "../../bindings/Trigger";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Segmented } from "@/components/ui/segmented";
import { TRIGGER_DEFAULTS, type TriggerType } from "../../lib/defaults";
import { FolderField, TRIGGER_KINDS } from "../../lib/kinds";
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

export function TriggerForm({ trigger, onChange }: { trigger: Trigger; onChange: (trigger: Trigger) => void }) {
  const recursiveId = useId();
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

      {trigger.type === "fileAppeared" && (
        <FolderField
          label="Quand un fichier apparaît dans"
          value={trigger.folder}
          onChange={(folder) => onChange({ ...trigger, folder })}
        />
      )}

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
          <FolderField
            label="Dossier (facultatif)"
            value={trigger.folder ?? ""}
            onChange={(folder) => onChange({ ...trigger, folder: folder === "" ? null : folder })}
          />
          {trigger.folder !== null && (
            <div className="flex items-center gap-2">
              <Checkbox
                id={recursiveId}
                checked={trigger.recursive}
                onCheckedChange={(v) => onChange({ ...trigger, recursive: v === true })}
              />
              <Label htmlFor={recursiveId}>Inclure les sous-dossiers</Label>
            </div>
          )}
        </>
      )}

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
        <div className="flex items-center gap-2">
          <Checkbox
            id={recursiveId}
            checked={trigger.recursive}
            onCheckedChange={(v) => onChange({ ...trigger, recursive: v === true })}
          />
          <Label htmlFor={recursiveId}>Inclure les sous-dossiers</Label>
        </div>
      )}
    </div>
  );
}
