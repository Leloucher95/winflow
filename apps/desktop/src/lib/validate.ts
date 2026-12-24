// Client-side mirror of `Rule::validate` (spec §5.2), for instant feedback. The store validates again on save
// (templates and glob patterns are only checked there).
import type { Condition } from "../bindings/Condition";
import type { Flow } from "../bindings/Flow";
import type { Rule } from "../bindings/Rule";
import { isSystemTrigger } from "./defaults";
import { OUT, target, TRIGGER, unlinked } from "./flow";
import { actionKind } from "./kinds";

export { isSystemTrigger };

function isRealDate(s: string): boolean {
  const d = new Date(`${s}T00:00:00Z`);
  return /^\d{4}-\d{2}-\d{2}$/.test(s) && !Number.isNaN(d.getTime()) && d.toISOString().startsWith(s);
}

const ABSOLUTE_WINDOWS_PATH = /^[A-Za-z]:\\|^\\\\/;

export function isAbsoluteWindowsPath(path: string): boolean {
  return ABSOLUTE_WINDOWS_PATH.test(path);
}

/** `nodeId`: the step to look at (the trigger included), `null` for the rule itself. */
export type Problem = { nodeId: string | null; message: string };

/** The first step that makes a second PDF conversion on some path. The editor never lets a loop in. */
function secondConversion(flow: Flow): string | undefined {
  const own = (id: string) => {
    const kind = flow.nodes.find((n) => n.id === id)?.kind;
    return kind?.type === "action" && kind.action.type === "convertToPdf" ? 1 : 0;
  };
  const known = new Map<string, number>();
  const upTo = (id: string): number => {
    const sources = flow.edges.filter((e) => e.to === id && e.from !== TRIGGER);
    const count = known.get(id) ?? own(id) + Math.max(0, ...sources.map((e) => upTo(e.from)));
    known.set(id, count);
    return count;
  };
  return flow.nodes.find((n) => own(n.id) === 1 && upTo(n.id) > 1)?.id;
}

/** Not filled in: always false, or always true once negated. */
function isBlank(c: Condition): boolean {
  if (c.type === "extension" || c.type === "archiveContent") return c.anyOf.length === 0;
  if (c.type === "nameContains") return c.text === "";
  return c.type === "nameGlob" && c.pattern === "";
}

export function validateRule(rule: Rule): Problem[] {
  const problems: Problem[] = [];
  const add = (nodeId: string | null, message: string) => problems.push({ nodeId, message });
  const { flow } = rule;
  if (rule.name.trim() === "") add(null, "Le nom de la règle est obligatoire.");
  const t = rule.trigger;
  if (t.type === "atTime") {
    if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(t.time)) add(TRIGGER, "Heure invalide : utilisez HH:MM.");
    if (t.date !== null && !isRealDate(t.date)) add(TRIGGER, "Date invalide : utilisez AAAA-MM-JJ.");
  }
  if (t.type === "idle") {
    if (t.minutes < 5) add(TRIGGER, "La durée d'inactivité doit être d'au moins 5 minutes.");
    if (t.maxCpuPercent !== null && !(t.maxCpuPercent >= 1 && t.maxCpuPercent <= 100)) {
      add(TRIGGER, "Le seuil processeur doit être entre 1 et 100 %.");
    }
  }
  const folders = t.type === "idle" ? [] : t.folders;
  if (!folders.every(isAbsoluteWindowsPath) || (t.type === "fileAppeared" && folders.length === 0)) {
    add(TRIGGER, "Le dossier surveillé doit être un chemin absolu.");
  }

  const actions = flow.nodes.flatMap((n) => (n.kind.type === "action" ? [{ id: n.id, action: n.kind.action }] : []));
  const branches = flow.nodes.flatMap((n) => (n.kind.type === "branch" ? [{ id: n.id, cases: n.kind.cases }] : []));
  if (actions.length === 0) add(null, "Ajoutez au moins une action.");
  const lost = unlinked(flow);
  for (const node of flow.nodes.filter((n) => lost.has(n.id))) {
    const label = node.kind.type === "branch" ? "Embranchement" : actionKind(node.kind.action).label;
    add(node.id, `L'étape « ${label} » n'est reliée à rien.`);
  }
  const system = isSystemTrigger(t);
  if (system && branches.length > 0) {
    add(branches[0].id, "Cette règle ne porte sur aucun fichier : l'embranchement n'est pas possible.");
  }
  for (const { id, cases } of branches) {
    if (cases.some((c) => c.label.trim() === "")) add(id, "Donnez un nom à chaque cas.");
    for (const c of cases) if (c.conditions.length === 0) add(id, `Le cas « ${c.label} » n'a aucune condition.`);
    for (const c of cases) {
      if (c.conditions.some(({ condition }) => isBlank(condition))) add(id, `Le cas « ${c.label} » a une condition vide.`);
    }
  }

  if (system) {
    for (const { id, action } of actions) {
      if (action.type !== "power" && action.type !== "runScript") {
        const label = actionKind(action).label;
        add(id, `Cette règle ne porte sur aucun fichier : l'action « ${label} » n'est pas possible.`);
      }
    }
  }
  for (const { id, action: a } of actions) {
    if (a.type !== "runScript") continue;
    if (a.script.trim() === "") add(id, "Le script est vide.");
    if (!(a.timeoutSecs >= 1 && a.timeoutSecs <= 3600)) add(id, "Délai du script : entre 1 et 3600 secondes.");
  }
  const powers = actions.filter(({ action }) => action.type === "power");
  for (const { id, action: a } of powers) {
    if (a.type === "power" && !(a.countdownSecs >= 30 && a.countdownSecs <= 600)) {
      add(id, "Le compte à rebours doit être entre 30 et 600 secondes.");
    }
    if (target(flow, id, OUT) !== null) add(id, `L'action « ${actionKind(a).label} » doit être la dernière.`);
  }
  if (powers.length > 1) add(powers[1].id, "Une seule action « Éteindre / redémarrer / veille » par règle.");
  for (const { id, action: a } of actions) {
    if ((a.type === "move" || a.type === "copy") && !isAbsoluteWindowsPath(a.destination)) {
      add(id, "La destination doit être un chemin absolu.");
    }
  }
  for (const { id, action: a } of actions) {
    if (a.type !== "changeExtension") continue;
    // Same normalization as the store: leading spaces and dots dropped, so « .cbz » and « . cbz » are accepted.
    const ext = a.extension.replace(/^[\s.]+/, "").trimEnd();
    if (ext === "") add(id, "Indiquez la nouvelle extension.");
    else if (/[<>:"/\\|?* .\p{Cc}]/u.test(ext)) add(id, `Extension invalide : ${ext}`);
  }
  const second = secondConversion(flow);
  if (second) add(second, "Une seule conversion PDF par chemin.");
  return problems;
}
