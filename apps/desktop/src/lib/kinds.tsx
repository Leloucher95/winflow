// Registry of action and condition types: label, default value, one-line summary and configuration form.
// The ONLY place that switches on `type` for the UI (spec §14.3). The mapped types below make `tsc` fail if a
// variant added on the Rust side is not described here.
import { useEffect, useId, useState, type ComponentType } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { Action } from "../bindings/Action";
import type { Condition } from "../bindings/Condition";
import type { PowerMode } from "../bindings/PowerMode";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect } from "@/components/ui/native-select";
import { Textarea } from "@/components/ui/textarea";
import { TemplatePreview } from "@/features/rules/TemplatePreview";
import { ACTION_DEFAULTS, CONDITION_DEFAULTS, type ActionType, type ConditionType } from "./defaults";

export type FormProps<T> = { value: T; onChange: (value: T) => void };

export type ActionKindDef<K extends ActionType> = {
  label: string;
  /** Verb used in the simulation and the history (« Déplacer », not « Déplacer vers »). */
  stepLabel: string;
  create: () => Extract<Action, { type: K }>;
  summary: (value: Extract<Action, { type: K }>) => string;
  Form: ComponentType<FormProps<Extract<Action, { type: K }>>>;
};

export type ConditionKindDef<K extends ConditionType> = {
  label: string;
  create: () => Extract<Condition, { type: K }>;
  summary: (value: Extract<Condition, { type: K }>) => string;
  Form: ComponentType<FormProps<Extract<Condition, { type: K }>>>;
};

const KIB = 1024;

/** A labelled path field with a « Choisir… » button that opens the folder picker. */
export function FolderField({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (path: string) => void;
}) {
  const id = useId();
  async function choose() {
    const picked = await open({ directory: true, multiple: false, defaultPath: value || undefined });
    if (typeof picked === "string") onChange(picked);
  }
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>{label}</Label>
      <div className="flex gap-2">
        <Input id={id} value={value} onChange={(e) => onChange(e.target.value)} placeholder="C:\…" />
        <Button type="button" variant="outline" onClick={choose}>
          Choisir…
        </Button>
      </div>
    </div>
  );
}

function TextField({ label, value, onChange }: { label: string; value: string; onChange: (v: string) => void }) {
  const id = useId();
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>{label}</Label>
      <Input id={id} value={value} onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}

function CheckField({ label, checked, onChange }: { label: string; checked: boolean; onChange: (v: boolean) => void }) {
  const id = useId();
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}

/** Kilobytes in the UI, bytes in the rule. Local text state so that typing is never fought by re-renders. */
function KibField({ label, bytes, onChange }: { label: string; bytes: number; onChange: (bytes: number) => void }) {
  const id = useId();
  const [text, setText] = useState(bytes ? String(bytes / KIB) : "");
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        inputMode="numeric"
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          const kib = Number(e.target.value.replace(",", "."));
          if (Number.isFinite(kib) && kib >= 0) onChange(Math.round(kib * KIB));
        }}
      />
    </div>
  );
}

function ExtensionsField({ value, onChange }: FormProps<Extract<Condition, { type: "extension" }>>) {
  const id = useId();
  const [text, setText] = useState(value.anyOf.join(", "));
  useEffect(() => {
    // Keep the field in sync if the draft is replaced from outside.
    if (value.anyOf.join(", ") !== parseList(text).join(", ")) setText(value.anyOf.join(", "));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value.anyOf]);
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>L'extension est</Label>
      <Input
        id={id}
        value={text}
        placeholder="pdf, docx"
        onChange={(e) => {
          setText(e.target.value);
          onChange({ ...value, anyOf: parseList(e.target.value) });
        }}
      />
    </div>
  );
}

function parseList(text: string): string[] {
  return text
    .split(",")
    .map((s) => s.trim().replace(/^\.+/, "").toLowerCase())
    .filter((s) => s !== "");
}

const sizeText = (bytes: number) => `${Math.round(bytes / KIB)} Ko`;

export const POWER_MODE_LABELS: Record<PowerMode, string> = {
  shutdown: "Éteindre le PC",
  restart: "Redémarrer le PC",
  sleep: "Mettre en veille",
  hibernate: "Mettre en veille prolongée",
};

function PowerForm({ value, onChange }: FormProps<Extract<Action, { type: "power" }>>) {
  const modeId = useId();
  const secsId = useId();
  return (
    <div className="grid grid-cols-2 gap-2">
      <div className="flex flex-col gap-1">
        <Label htmlFor={modeId}>Action</Label>
        <NativeSelect
          id={modeId}
          value={value.mode}
          onChange={(e) => onChange({ ...value, mode: e.target.value as PowerMode })}
        >
          {(Object.keys(POWER_MODE_LABELS) as PowerMode[]).map((m) => (
            <option key={m} value={m}>
              {POWER_MODE_LABELS[m]}
            </option>
          ))}
        </NativeSelect>
      </div>
      <div className="flex flex-col gap-1">
        <Label htmlFor={secsId}>Compte à rebours (secondes)</Label>
        <Input
          id={secsId}
          type="number"
          min={30}
          max={600}
          value={value.countdownSecs}
          onChange={(e) => onChange({ ...value, countdownSecs: Number(e.target.value) })}
        />
      </div>
    </div>
  );
}

export const SCRIPT_WARNING =
  "Un script s'exécute avec vos droits et peut tout faire sur ce PC. N'ajoutez que des scripts que vous comprenez. Une règle qui contient un script ne pourra pas être partagée.";

function ScriptForm({ value, onChange }: FormProps<Extract<Action, { type: "runScript" }>>) {
  const scriptId = useId();
  const secsId = useId();
  return (
    <div className="flex flex-col gap-2">
      <p role="note" className="rounded-lg border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-sm">
        {SCRIPT_WARNING}
      </p>
      <div className="flex flex-col gap-1">
        <Label htmlFor={scriptId}>Script PowerShell</Label>
        <Textarea
          id={scriptId}
          className="font-mono"
          rows={8}
          spellCheck={false}
          value={value.script}
          onChange={(e) => onChange({ ...value, script: e.target.value })}
        />
      </div>
      <div className="flex flex-col gap-1">
        <Label htmlFor={secsId}>Délai maximal (s)</Label>
        <Input
          id={secsId}
          type="number"
          min={1}
          max={3600}
          value={value.timeoutSecs}
          onChange={(e) => onChange({ ...value, timeoutSecs: Number(e.target.value) })}
        />
      </div>
    </div>
  );
}

export const ACTION_KINDS: { [K in ActionType]: ActionKindDef<K> } = {
  rename: {
    stepLabel: "Renommer",
    label: "Renommer",
    create: ACTION_DEFAULTS.rename,
    summary: (a) => `Renommer en « ${a.template} »`,
    Form: ({ value, onChange }) => (
      <div className="flex flex-col gap-1">
        <TextField label="Gabarit" value={value.template} onChange={(template) => onChange({ ...value, template })} />
        <TemplatePreview template={value.template} />
      </div>
    ),
  },
  move: {
    stepLabel: "Déplacer",
    label: "Déplacer vers",
    create: ACTION_DEFAULTS.move,
    summary: (a) => `Déplacer vers ${a.destination}`,
    Form: ({ value, onChange }) => (
      <FolderField label="Destination" value={value.destination} onChange={(destination) => onChange({ ...value, destination })} />
    ),
  },
  copy: {
    stepLabel: "Copier",
    label: "Copier vers",
    create: ACTION_DEFAULTS.copy,
    summary: (a) => `Copier vers ${a.destination}`,
    Form: ({ value, onChange }) => (
      <FolderField label="Destination" value={value.destination} onChange={(destination) => onChange({ ...value, destination })} />
    ),
  },
  convertToPdf: {
    stepLabel: "Convertir en PDF",
    label: "Convertir en PDF",
    create: ACTION_DEFAULTS.convertToPdf,
    summary: (a) => (a.keepSource ? "Convertir en PDF" : "Convertir en PDF (sans conserver l'original)"),
    Form: ({ value, onChange }) => (
      <CheckField label="Conserver l'original" checked={value.keepSource} onChange={(keepSource) => onChange({ ...value, keepSource })} />
    ),
  },
  changeExtension: {
    stepLabel: "Changer l'extension",
    label: "Changer l'extension",
    create: ACTION_DEFAULTS.changeExtension,
    summary: (a) => `Changer l'extension en .${a.extension}`,
    Form: ({ value, onChange }) => (
      <TextField label="Nouvelle extension" value={value.extension} onChange={(extension) => onChange({ ...value, extension })} />
    ),
  },
  notify: {
    stepLabel: "Notifier",
    label: "Notifier",
    create: ACTION_DEFAULTS.notify,
    summary: (a) => `Notifier « ${a.title} »`,
    Form: ({ value, onChange }) => (
      <div className="grid grid-cols-2 gap-2">
        <TextField label="Titre" value={value.title} onChange={(title) => onChange({ ...value, title })} />
        <TextField label="Message" value={value.body} onChange={(body) => onChange({ ...value, body })} />
      </div>
    ),
  },
  power: {
    stepLabel: "Éteindre / redémarrer / veille",
    label: "Éteindre / redémarrer / veille",
    create: ACTION_DEFAULTS.power,
    summary: (a) => `${POWER_MODE_LABELS[a.mode]} (après ${a.countdownSecs} s)`,
    Form: PowerForm,
  },
  runScript: {
    stepLabel: "Exécuter un script",
    label: "Exécuter un script",
    create: ACTION_DEFAULTS.runScript,
    summary: (a) => `Exécuter un script (${a.script.split(/\r?\n/).length} ligne(s))`,
    Form: ScriptForm,
  },
};

export const CONDITION_KINDS: { [K in ConditionType]: ConditionKindDef<K> } = {
  extension: {
    label: "L'extension est",
    create: CONDITION_DEFAULTS.extension,
    summary: (c) => `extension ${c.anyOf.join(", ")}`,
    Form: ExtensionsField,
  },
  nameContains: {
    label: "Le nom contient",
    create: CONDITION_DEFAULTS.nameContains,
    summary: (c) => `nom contenant « ${c.text} »`,
    Form: ({ value, onChange }) => (
      <div className="flex flex-col gap-2">
        <TextField label="Le nom contient" value={value.text} onChange={(text) => onChange({ ...value, text })} />
        <CheckField
          label="Respecter la casse"
          checked={value.caseSensitive}
          onChange={(caseSensitive) => onChange({ ...value, caseSensitive })}
        />
      </div>
    ),
  },
  nameGlob: {
    label: "Le nom correspond au motif",
    create: CONDITION_DEFAULTS.nameGlob,
    summary: (c) => `nom correspondant à « ${c.pattern} »`,
    Form: ({ value, onChange }) => (
      <TextField label="Le nom correspond au motif" value={value.pattern} onChange={(pattern) => onChange({ ...value, pattern })} />
    ),
  },
  sizeAtLeast: {
    label: "Taille minimale (Ko)",
    create: CONDITION_DEFAULTS.sizeAtLeast,
    summary: (c) => `au moins ${sizeText(c.bytes)}`,
    Form: ({ value, onChange }) => (
      <KibField label="Taille minimale (Ko)" bytes={value.bytes} onChange={(bytes) => onChange({ ...value, bytes })} />
    ),
  },
  sizeAtMost: {
    label: "Taille maximale (Ko)",
    create: CONDITION_DEFAULTS.sizeAtMost,
    summary: (c) => `au plus ${sizeText(c.bytes)}`,
    Form: ({ value, onChange }) => (
      <KibField label="Taille maximale (Ko)" bytes={value.bytes} onChange={(bytes) => onChange({ ...value, bytes })} />
    ),
  },
};

/** Type-safe lookups for a value of unknown variant. */
export function actionKind(action: Action): ActionKindDef<ActionType> {
  return ACTION_KINDS[action.type] as unknown as ActionKindDef<ActionType>;
}

export function conditionKind(condition: Condition): ConditionKindDef<ConditionType> {
  return CONDITION_KINDS[condition.type] as unknown as ConditionKindDef<ConditionType>;
}

/** Step verb for an action kind coming from the backend as a plain string (history, simulation). */
export function stepLabel(kind: string): string {
  return kind in ACTION_KINDS ? ACTION_KINDS[kind as ActionType].stepLabel : kind;
}
