// Registry of step types: label, icon, default value, short detail and configuration form.
// The ONLY place that switches on `type` for the UI (spec §14.3). The mapped types below make `tsc` fail if a
// variant added on the Rust side is not described here.
import { useId, useState, type ComponentType } from "react";
import {
  BellIcon,
  CaseSensitiveIcon,
  ClockIcon,
  CopyIcon,
  FileArchiveIcon,
  FileBadgeIcon,
  FileTypeIcon,
  FolderDownIcon,
  FolderInputIcon,
  Maximize2Icon,
  Minimize2Icon,
  MonitorOffIcon,
  MoonIcon,
  PackageOpenIcon,
  PackageSearchIcon,
  PowerIcon,
  RegexIcon,
  ReplaceIcon,
  RotateCcwIcon,
  SnowflakeIcon,
  SplitIcon,
  TerminalIcon,
  TextCursorInputIcon,
  XIcon,
  type LucideIcon,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import type { Action } from "../bindings/Action";
import type { Case } from "../bindings/Case";
import type { Condition } from "../bindings/Condition";
import type { PowerMode } from "../bindings/PowerMode";
import type { Rule } from "../bindings/Rule";
import type { Trigger } from "../bindings/Trigger";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Segmented } from "@/components/ui/segmented";
import { TagInput } from "@/components/ui/tag-input";
import { Textarea } from "@/components/ui/textarea";
import { TemplatePreview } from "@/features/rules/TemplatePreview";
import { ACTION_DEFAULTS, CONDITION_DEFAULTS, type ActionType, type ConditionType, type TriggerType } from "./defaults";
import { baseName, nodeOf, TRIGGER } from "./flow";
import { formatSize } from "./format";
import { triggerSummary } from "./triggerSummary";

export type FormProps<T> = { value: T; onChange: (value: T) => void };

export type ActionKindDef<K extends ActionType> = {
  label: string;
  /** Verb used in the simulation and the history (« Déplacer », not « Déplacer vers »). */
  stepLabel: string;
  icon: LucideIcon;
  create: () => Extract<Action, { type: K }>;
  /** What tells this step from another of its kind, in a few words; empty while it is not set. */
  detail: (value: Extract<Action, { type: K }>) => string;
  Form: ComponentType<FormProps<Extract<Action, { type: K }>>>;
};

export type ConditionKindDef<K extends ConditionType> = {
  label: string;
  negatedLabel: string;
  /** « est » / « n'est pas ». */
  verbs: [string, string];
  /** On the button that adds it. */
  short: string;
  icon: LucideIcon;
  create: () => Extract<Condition, { type: K }>;
  /** In a few words, as it holds then negated; empty while it is not filled in. */
  brief: (value: Extract<Condition, { type: K }>) => [string, string] | null;
  /** `label`: the label, or its negation. */
  Form: ComponentType<FormProps<Extract<Condition, { type: K }>> & { label: string }>;
};

const KIB = 1024;

/** A labelled path field with a « Choisir… » button that opens the folder picker, and one to remove it if it can go. */
export function FolderField({
  label,
  value,
  onChange,
  onRemove,
}: {
  label: string;
  value: string;
  onChange: (path: string) => void;
  onRemove?: () => void;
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
        <Button type="button" variant="outline" aria-label={`Choisir… (${label})`} onClick={choose}>
          Choisir…
        </Button>
        {onRemove && (
          <Button type="button" variant="ghost" size="icon" aria-label={`Retirer « ${value || label} »`} title="Retirer" onClick={onRemove}>
            <XIcon aria-hidden="true" />
          </Button>
        )}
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

export function CheckField({ label, checked, onChange }: { label: string; checked: boolean; onChange: (v: boolean) => void }) {
  const id = useId();
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}

/** Kilobytes in the UI, bytes in the rule. The typed text is kept as long as it says the same number. */
function KibField({ label, bytes, onChange }: { label: string; bytes: number; onChange: (bytes: number) => void }) {
  const id = useId();
  const [text, setText] = useState("");
  const toBytes = (t: string) => Math.round(Number(t.replace(",", ".")) * KIB);
  return (
    <div className="flex flex-col gap-1">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        inputMode="numeric"
        value={toBytes(text) === bytes ? text : String(bytes / KIB)}
        onChange={(e) => {
          const next = toBytes(e.target.value);
          if (!Number.isFinite(next) || next < 0) return;
          setText(e.target.value);
          onChange(next);
        }}
      />
    </div>
  );
}

export const EXTENSION_SETS: Record<string, string[]> = {
  Images: ["jpg", "jpeg", "png", "gif", "webp", "heic"],
  Documents: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "txt"],
  Vidéos: ["mp4", "mkv", "avi", "mov", "webm"],
  Archives: ["zip", "rar", "7z", "tar", "gz"],
};

function ExtensionsField<T extends { anyOf: string[] }>({ label, value, onChange }: FormProps<T> & { label: string }) {
  const set = (anyOf: string[]) => onChange({ ...value, anyOf });
  return (
    <div className="flex flex-col gap-1.5">
      <TagInput label={label} value={value.anyOf} onChange={set} parse={parseList} placeholder="pdf, docx" />
      <div className="flex flex-wrap gap-1">
        {Object.entries(EXTENSION_SETS).map(([name, extensions]) => (
          <Button
            key={name}
            type="button"
            size="xs"
            variant="secondary"
            onClick={() => set([...new Set([...value.anyOf, ...extensions])])}
          >
            {name}
          </Button>
        ))}
      </div>
    </div>
  );
}

function parseList(text: string): string[] {
  return text
    .split(",")
    .map((s) => s.trim().replace(/^\.+/, "").toLowerCase())
    .filter((s) => s !== "");
}

export const POWER_MODE_LABELS: Record<PowerMode, string> = {
  shutdown: "Éteindre le PC",
  restart: "Redémarrer le PC",
  sleep: "Mettre en veille",
  hibernate: "Mettre en veille prolongée",
};

const POWER_MODE_ICONS: Record<PowerMode, LucideIcon> = {
  shutdown: PowerIcon,
  restart: RotateCcwIcon,
  sleep: MoonIcon,
  hibernate: SnowflakeIcon,
};

function PowerForm({ value, onChange }: FormProps<Extract<Action, { type: "power" }>>) {
  const secsId = useId();
  return (
    <div className="flex flex-col gap-3">
      <Segmented
        label="Action"
        columns={1}
        options={(Object.keys(POWER_MODE_LABELS) as PowerMode[]).map((m) => ({
          value: m,
          label: POWER_MODE_LABELS[m],
          icon: POWER_MODE_ICONS[m],
        }))}
        value={value.mode}
        onChange={(mode) => onChange({ ...value, mode })}
      />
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
    icon: TextCursorInputIcon,
    create: ACTION_DEFAULTS.rename,
    detail: (a) => `en ${a.template}`,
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
    icon: FolderInputIcon,
    create: ACTION_DEFAULTS.move,
    detail: (a) => a.destination && `vers ${baseName(a.destination)}`,
    Form: ({ value, onChange }) => (
      <FolderField label="Destination" value={value.destination} onChange={(destination) => onChange({ ...value, destination })} />
    ),
  },
  copy: {
    stepLabel: "Copier",
    label: "Copier vers",
    icon: CopyIcon,
    create: ACTION_DEFAULTS.copy,
    detail: (a) => a.destination && `vers ${baseName(a.destination)}`,
    Form: ({ value, onChange }) => (
      <FolderField label="Destination" value={value.destination} onChange={(destination) => onChange({ ...value, destination })} />
    ),
  },
  convertToPdf: {
    stepLabel: "Convertir en PDF",
    label: "Convertir en PDF",
    icon: FileBadgeIcon,
    create: ACTION_DEFAULTS.convertToPdf,
    detail: (a) => (a.keepSource ? "original conservé" : "sans conserver l'original"),
    Form: ({ value, onChange }) => (
      <CheckField label="Conserver l'original" checked={value.keepSource} onChange={(keepSource) => onChange({ ...value, keepSource })} />
    ),
  },
  changeExtension: {
    stepLabel: "Changer l'extension",
    label: "Changer l'extension",
    icon: ReplaceIcon,
    create: ACTION_DEFAULTS.changeExtension,
    detail: (a) => a.extension && `en .${a.extension.replace(/^[\s.]+/, "").toLowerCase()}`,
    Form: ({ value, onChange }) => (
      <TextField label="Nouvelle extension" value={value.extension} onChange={(extension) => onChange({ ...value, extension })} />
    ),
  },
  extract: {
    stepLabel: "Décompresser",
    label: "Décompresser",
    icon: PackageOpenIcon,
    create: ACTION_DEFAULTS.extract,
    detail: () => "dans un dossier du même nom",
    Form: () => (
      <p className="text-sm text-muted-foreground">
        Extrait une archive .zip ou .cbz dans un dossier du même nom, à côté d'elle. Le chemin continue avec l'archive.
      </p>
    ),
  },
  compress: {
    stepLabel: "Compresser en .zip",
    label: "Compresser en .zip",
    icon: FileArchiveIcon,
    create: ACTION_DEFAULTS.compress,
    detail: (a) => (a.keepSource ? "original conservé" : "sans conserver l'original"),
    Form: ({ value, onChange }) => (
      <div className="flex flex-col gap-2">
        <CheckField label="Conserver l'original" checked={value.keepSource} onChange={(keepSource) => onChange({ ...value, keepSource })} />
        <p className="text-sm text-muted-foreground">Le chemin continue avec le .zip.</p>
      </div>
    ),
  },
  notify: {
    stepLabel: "Notifier",
    label: "Notifier",
    icon: BellIcon,
    create: ACTION_DEFAULTS.notify,
    detail: (a) => a.title,
    Form: ({ value, onChange }) => (
      <div className="flex flex-col gap-3">
        <TextField label="Titre" value={value.title} onChange={(title) => onChange({ ...value, title })} />
        <TextField label="Message" value={value.body} onChange={(body) => onChange({ ...value, body })} />
      </div>
    ),
  },
  power: {
    stepLabel: "Éteindre / redémarrer / veille",
    label: "Éteindre / redémarrer / veille",
    icon: PowerIcon,
    create: ACTION_DEFAULTS.power,
    detail: (a) => `après ${a.countdownSecs} s`,
    Form: PowerForm,
  },
  runScript: {
    stepLabel: "Exécuter un script",
    label: "Exécuter un script",
    icon: TerminalIcon,
    create: ACTION_DEFAULTS.runScript,
    detail: (a) => a.script.trim() && `${a.script.trim().split(/\r?\n/).length} ligne(s)`,
    Form: ScriptForm,
  },
};

const dotted = (extensions: string[]) => extensions.map((e) => `.${e}`).join(", ");
const orExcept = (what: string): [string, string] => [what, `sauf ${what}`];

export const CONDITION_KINDS: { [K in ConditionType]: ConditionKindDef<K> } = {
  extension: {
    label: "L'extension est",
    negatedLabel: "L'extension n'est pas",
    verbs: ["est", "n'est pas"],
    short: "Extension",
    icon: FileTypeIcon,
    create: CONDITION_DEFAULTS.extension,
    brief: ({ anyOf }) => (anyOf.length > 0 ? orExcept(dotted(anyOf)) : null),
    Form: ExtensionsField,
  },
  nameContains: {
    label: "Le nom contient",
    negatedLabel: "Le nom ne contient pas",
    verbs: ["contient", "ne contient pas"],
    short: "Nom contient",
    icon: CaseSensitiveIcon,
    create: CONDITION_DEFAULTS.nameContains,
    brief: ({ text }) => (text ? [`contient « ${text} »`, `sans « ${text} »`] : null),
    Form: ({ label, value, onChange }) => (
      <div className="flex flex-col gap-2">
        <TextField label={label} value={value.text} onChange={(text) => onChange({ ...value, text })} />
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
    negatedLabel: "Le nom ne correspond pas au motif",
    verbs: ["correspond", "ne correspond pas"],
    short: "Motif de nom",
    icon: RegexIcon,
    create: CONDITION_DEFAULTS.nameGlob,
    brief: ({ pattern }) => (pattern ? orExcept(pattern) : null),
    Form: ({ label, value, onChange }) => (
      <TextField label={label} value={value.pattern} onChange={(pattern) => onChange({ ...value, pattern })} />
    ),
  },
  sizeAtLeast: {
    label: "Taille minimale (Ko)",
    negatedLabel: "Plus petit que (Ko)",
    verbs: ["au moins", "moins de"],
    short: "Taille minimale",
    icon: Maximize2Icon,
    create: CONDITION_DEFAULTS.sizeAtLeast,
    brief: ({ bytes }) => [`≥ ${formatSize(bytes)}`, `< ${formatSize(bytes)}`],
    Form: ({ label, value, onChange }) => (
      <KibField label={label} bytes={value.bytes} onChange={(bytes) => onChange({ ...value, bytes })} />
    ),
  },
  sizeAtMost: {
    label: "Taille maximale (Ko)",
    negatedLabel: "Plus grand que (Ko)",
    verbs: ["au plus", "plus de"],
    short: "Taille maximale",
    icon: Minimize2Icon,
    create: CONDITION_DEFAULTS.sizeAtMost,
    brief: ({ bytes }) => [`≤ ${formatSize(bytes)}`, `> ${formatSize(bytes)}`],
    Form: ({ label, value, onChange }) => (
      <KibField label={label} bytes={value.bytes} onChange={(bytes) => onChange({ ...value, bytes })} />
    ),
  },
  archiveContent: {
    label: "L'archive contient",
    negatedLabel: "L'archive ne contient pas",
    verbs: ["contient", "ne contient pas"],
    short: "Contenu d'archive",
    icon: PackageSearchIcon,
    create: CONDITION_DEFAULTS.archiveContent,
    brief: ({ anyOf, only }) => {
      if (anyOf.length === 0) return null;
      const types = dotted(anyOf);
      return only ? [`que des ${types}`, `pas que des ${types}`] : [`avec un ${types}`, `sans ${types}`];
    },
    Form: ({ label, value, onChange }) => (
      <div className="flex flex-col gap-3">
        <Segmented
          label={label}
          columns={1}
          options={[
            { value: "only", label: "Seulement ces types" },
            { value: "any", label: "Au moins un de ces types" },
          ]}
          value={value.only ? "only" : "any"}
          onChange={(v) => onChange({ ...value, only: v === "only" })}
        />
        <ExtensionsField label="Types de fichiers" value={value} onChange={onChange} />
        <p className="text-sm text-muted-foreground">Lit les .zip et .cbz. Toute autre archive compte comme « non ».</p>
      </div>
    ),
  },
};

export const TRIGGER_KINDS: Record<TriggerType, { label: string; title: string; icon: LucideIcon }> = {
  fileAppeared: { label: "Quand un fichier apparaît", title: "Fichier arrivé", icon: FolderDownIcon },
  atTime: { label: "À une heure", title: "À une heure", icon: ClockIcon },
  idle: { label: "Quand le PC est inactif", title: "PC inactif", icon: MonitorOffIcon },
};

export const BRANCH_KIND = { label: "Embranchement", icon: SplitIcon };

/** Type-safe lookups for a value of unknown variant. */
export function actionKind(action: Action): ActionKindDef<ActionType> {
  return ACTION_KINDS[action.type] as unknown as ActionKindDef<ActionType>;
}

export function conditionKind(condition: Condition): ConditionKindDef<ConditionType> {
  return CONDITION_KINDS[condition.type] as unknown as ConditionKindDef<ConditionType>;
}

/** Step verb for an action kind coming from the backend as a plain string (history, simulation). */
export function stepLabel(kind: string): string {
  if (kind === "branch") return BRANCH_KIND.label;
  return kind in ACTION_KINDS ? ACTION_KINDS[kind as ActionType].stepLabel : kind;
}

/** Its icon; an action this version does not know gets the script's. */
export function stepIcon(kind: string): LucideIcon {
  if (kind === "branch") return BRANCH_KIND.icon;
  return kind in ACTION_KINDS ? ACTION_KINDS[kind as ActionType].icon : TerminalIcon;
}

/** What a case expects, short enough for its node. */
export function caseBrief({ conditions, matchMode }: Case): string {
  const parts = conditions.map(({ condition, negate }) => conditionKind(condition).brief(condition)?.[negate ? 1 : 0] ?? "à régler");
  return parts.join(matchMode === "all" ? " et " : " ou ") || "à régler";
}

/** « Quand », « Si » or « Alors »: the color a step has everywhere. */
export type Tone = "when" | "if" | "then";

export const TONE_CLASS: Record<Tone, string> = {
  when: "bg-when-soft text-when",
  if: "bg-if-soft text-if",
  then: "bg-then-soft text-then",
};

export type StepLook = { title: string; detail: string; icon: LucideIcon; tone: Tone };

function triggerDetail(t: Trigger): string {
  if (t.type !== "fileAppeared") return triggerSummary(t);
  const [first, ...others] = t.folders.filter(Boolean);
  if (!first) return "";
  return `dans ${baseName(first)}` + (others.length > 0 ? ` et ${others.length} autre${others.length > 1 ? "s" : ""}` : "");
}

/** How a step (or the trigger) shows on the canvas, in the panel and in the lists. */
export function lookOf(rule: Rule, id: string): StepLook {
  if (id === TRIGGER) {
    const { trigger } = rule;
    const { title, icon } = TRIGGER_KINDS[trigger.type];
    const changes = trigger.type === "fileAppeared" && trigger.changes;
    return { title: changes ? `${title} ou modifié` : title, icon, detail: triggerDetail(trigger), tone: "when" };
  }
  const kind = nodeOf(rule.flow, id)?.kind;
  if (kind?.type === "action") {
    const { stepLabel: title, icon, detail } = actionKind(kind.action);
    const power = kind.action.type === "power" ? POWER_MODE_LABELS[kind.action.mode] : null;
    return { title: power ?? title, icon, detail: detail(kind.action), tone: "then" };
  }
  return { title: BRANCH_KIND.label, icon: BRANCH_KIND.icon, detail: `${(kind?.cases.length ?? 0) + 1} chemins`, tone: "if" };
}
