// Client-side mirror of `Rule::validate` (spec §5.2), for instant feedback. The store validates again on save
// (templates and glob patterns are only checked there).
import type { Rule } from "../bindings/Rule";

const ABSOLUTE_WINDOWS_PATH = /^[A-Za-z]:\\|^\\\\/;

export function isAbsoluteWindowsPath(path: string): boolean {
  return ABSOLUTE_WINDOWS_PATH.test(path);
}

export function validateRule(rule: Rule): string[] {
  const errors: string[] = [];
  if (rule.name.trim() === "") errors.push("Le nom de la règle est obligatoire.");
  if (rule.trigger.type === "fileAppeared" && !isAbsoluteWindowsPath(rule.trigger.folder)) {
    errors.push("Le dossier surveillé doit être un chemin absolu.");
  }
  if (rule.actions.length === 0) errors.push("Ajoutez au moins une action.");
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
