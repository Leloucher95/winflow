// Client-side mirror of `Rule::validate` (spec §5.2), for instant feedback. The store validates again on save
// (templates and glob patterns are only checked there).
import type { Rule } from "../bindings/Rule";
import type { Trigger } from "../bindings/Trigger";
import { actionKind } from "./kinds";

/** Idle, or AtTime without a folder: the rule acts on no file. */
export function isSystemTrigger(t: Trigger): boolean {
  return t.type === "idle" || (t.type === "atTime" && t.folder === null);
}

function isRealDate(s: string): boolean {
  const d = new Date(`${s}T00:00:00Z`);
  return /^\d{4}-\d{2}-\d{2}$/.test(s) && !Number.isNaN(d.getTime()) && d.toISOString().startsWith(s);
}

const ABSOLUTE_WINDOWS_PATH = /^[A-Za-z]:\\|^\\\\/;

export function isAbsoluteWindowsPath(path: string): boolean {
  return ABSOLUTE_WINDOWS_PATH.test(path);
}

export function validateRule(rule: Rule): string[] {
  const errors: string[] = [];
  if (rule.name.trim() === "") errors.push("Le nom de la règle est obligatoire.");
  const t = rule.trigger;
  if (t.type === "atTime") {
    if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(t.time)) errors.push("Heure invalide : utilisez HH:MM.");
    if (t.date !== null && !isRealDate(t.date)) errors.push("Date invalide : utilisez AAAA-MM-JJ.");
  }
  if (t.type === "idle") {
    if (t.minutes < 5) errors.push("La durée d'inactivité doit être d'au moins 5 minutes.");
    if (t.maxCpuPercent !== null && !(t.maxCpuPercent >= 1 && t.maxCpuPercent <= 100)) {
      errors.push("Le seuil processeur doit être entre 1 et 100 %.");
    }
  }
  const folder = t.type === "fileAppeared" ? t.folder : t.type === "atTime" ? t.folder : null;
  if (folder !== null && !isAbsoluteWindowsPath(folder)) errors.push("Le dossier surveillé doit être un chemin absolu.");
  if (rule.actions.length === 0) errors.push("Ajoutez au moins une action.");
  if (isSystemTrigger(t)) {
    for (const a of rule.actions) {
      if (a.type !== "power" && a.type !== "runScript") {
        errors.push(`Cette règle ne porte sur aucun fichier : l'action « ${actionKind(a).label} » n'est pas possible.`);
      }
    }
  }
  for (const a of rule.actions) {
    if (a.type !== "runScript") continue;
    if (a.script.trim() === "") errors.push("Le script est vide.");
    if (!(a.timeoutSecs >= 1 && a.timeoutSecs <= 3600)) errors.push("Délai du script : entre 1 et 3600 secondes.");
  }
  rule.actions.forEach((a, i) => {
    if (a.type !== "power") return;
    if (!(a.countdownSecs >= 30 && a.countdownSecs <= 600)) {
      errors.push("Le compte à rebours doit être entre 30 et 600 secondes.");
    }
    if (i + 1 !== rule.actions.length) errors.push(`L'action « ${actionKind(a).label} » doit être la dernière.`);
  });
  const relativeDestination = rule.actions.some(
    (a) => (a.type === "move" || a.type === "copy") && !isAbsoluteWindowsPath(a.destination),
  );
  if (relativeDestination) errors.push("La destination doit être un chemin absolu.");
  for (const a of rule.actions) {
    if (a.type !== "changeExtension") continue;
    // Same normalization as the store: leading spaces and dots dropped, so « .cbz » and « . cbz » are accepted.
    const ext = a.extension.replace(/^[\s.]+/, "").trimEnd();
    if (ext === "") errors.push("Indiquez la nouvelle extension.");
    else if (/[<>:"/\\|?* .\p{Cc}]/u.test(ext)) errors.push(`Extension invalide : ${ext}`);
  }
  if (rule.actions.filter((a) => a.type === "convertToPdf").length > 1) {
    errors.push("Une seule conversion PDF par règle.");
  }
  return errors;
}
