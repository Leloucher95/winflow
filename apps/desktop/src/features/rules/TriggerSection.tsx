import { useId, useState } from "react";
import type { Dispatch } from "react";
import type { Trigger } from "../../bindings/Trigger";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect } from "@/components/ui/native-select";
import { TRIGGER_DEFAULTS, type TriggerType } from "../../lib/defaults";
import { FolderField } from "../../lib/kinds";
import type { RuleDraftAction } from "../../lib/ruleDraft";
import { DAYS, DAY_LETTERS, DAY_NAMES } from "../../lib/triggerSummary";

const TRIGGER_LABELS: Record<TriggerType, string> = {
  fileAppeared: "Quand un fichier apparaît",
  atTime: "À une heure",
  idle: "Quand le PC est inactif",
};

/** Optional number: an empty field means « no limit » (null). Local text so that typing is never fought. */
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
  const [text, setText] = useState(value === null ? "" : String(value));
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        type="number"
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          onChange(e.target.value.trim() === "" ? null : Number(e.target.value));
        }}
      />
    </div>
  );
}

export function TriggerSection({ trigger, dispatch }: { trigger: Trigger; dispatch: Dispatch<RuleDraftAction> }) {
  const kindId = useId();
  const recursiveId = useId();
  const timeId = useId();
  const dateId = useId();
  const minutesId = useId();
  const set = (t: Trigger) => dispatch({ type: "setTrigger", trigger: t });
  return (
    <Card>
      <CardHeader>
        <CardTitle>Quand</CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        <div className="flex flex-col gap-1">
          <Label htmlFor={kindId}>Déclencheur</Label>
          <NativeSelect
            id={kindId}
            value={trigger.type}
            onChange={(e) => {
              const kind = e.target.value as TriggerType;
              if (kind !== trigger.type) set(TRIGGER_DEFAULTS[kind]());
            }}
          >
            {(Object.keys(TRIGGER_LABELS) as TriggerType[]).map((k) => (
              <option key={k} value={k}>
                {TRIGGER_LABELS[k]}
              </option>
            ))}
          </NativeSelect>
        </div>

        {trigger.type === "fileAppeared" && (
          <FolderField
            label="Quand un fichier apparaît dans"
            value={trigger.folder}
            onChange={(folder) => set({ ...trigger, folder })}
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
                onChange={(e) => set({ ...trigger, time: e.target.value })}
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
                        set({ ...trigger, days: DAYS.filter((x) => (x === d ? !on : trigger.days.includes(x))) })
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
                onChange={(e) => set({ ...trigger, date: e.target.value.trim() === "" ? null : e.target.value })}
              />
            </div>
            <FolderField
              label="Dossier (facultatif)"
              value={trigger.folder ?? ""}
              onChange={(folder) => set({ ...trigger, folder: folder === "" ? null : folder })}
            />
            {trigger.folder !== null && (
              <div className="flex items-center gap-2">
                <Checkbox
                  id={recursiveId}
                  checked={trigger.recursive}
                  onCheckedChange={(v) => set({ ...trigger, recursive: v === true })}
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
                onChange={(e) => set({ ...trigger, minutes: Number(e.target.value) })}
              />
            </div>
            <OptionalNumber
              label="Réseau maximal (Kio/s)"
              value={trigger.maxNetworkKibPerS}
              onChange={(maxNetworkKibPerS) => set({ ...trigger, maxNetworkKibPerS })}
            />
            <OptionalNumber
              label="Processeur maximal (%)"
              value={trigger.maxCpuPercent}
              onChange={(maxCpuPercent) => set({ ...trigger, maxCpuPercent })}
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
              onCheckedChange={(v) => set({ ...trigger, recursive: v === true })}
            />
            <Label htmlFor={recursiveId}>Inclure les sous-dossiers</Label>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
