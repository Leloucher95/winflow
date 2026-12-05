import { expect, test } from "vitest";
import { emptyRule } from "./rules";
import { isAbsoluteWindowsPath, validateRule } from "./validate";

test("règle vide → messages de la spec", () => {
  expect(validateRule(emptyRule())).toEqual([
    "Le nom de la règle est obligatoire.",
    "Le dossier surveillé doit être un chemin absolu.",
    "Ajoutez au moins une action.",
  ]);
});

test("chemins absolus Windows acceptés", () => {
  expect(isAbsoluteWindowsPath("C:\\Users\\x")).toBe(true);
  expect(isAbsoluteWindowsPath("\\\\nas\\partage")).toBe(true);
  expect(isAbsoluteWindowsPath("dossier")).toBe(false);
});

test("destination relative et double conversion signalées", () => {
  const rule = {
    ...emptyRule(),
    name: "R",
    trigger: { type: "fileAppeared" as const, folder: "C:\\in", recursive: false },
    actions: [
      { type: "copy" as const, destination: "drive" },
      { type: "convertToPdf" as const, keepSource: true },
      { type: "convertToPdf" as const, keepSource: true },
    ],
  };
  expect(validateRule(rule)).toEqual([
    "La destination doit être un chemin absolu.",
    "Une seule conversion PDF par règle.",
  ]);
});

test("extension cible vide signalée", () => {
  const rule = {
    ...emptyRule(),
    name: "BD",
    trigger: { type: "fileAppeared" as const, folder: "C:\\in", recursive: false },
    actions: [{ type: "changeExtension" as const, extension: " . " }],
  };
  expect(validateRule(rule)).toEqual(["Indiquez la nouvelle extension."]);
});

test("extension cible : point initial accepté, caractère interdit signalé", () => {
  const base = { ...emptyRule(), name: "BD", trigger: { type: "fileAppeared" as const, folder: "C:\\in", recursive: false } };
  expect(validateRule({ ...base, actions: [{ type: "changeExtension", extension: ".CBZ" }] })).toEqual([]);
  expect(validateRule({ ...base, actions: [{ type: "changeExtension", extension: "c/z" }] })).toEqual([
    "Extension invalide : c/z",
  ]);
});

test("extension cible : espace après le point retiré comme côté store", () => {
  const base = { ...emptyRule(), name: "BD", trigger: { type: "fileAppeared" as const, folder: "C:\\in", recursive: false } };
  expect(validateRule({ ...base, actions: [{ type: "changeExtension", extension: ". cbz" }] })).toEqual([]);
});

test("déclencheurs système : messages de la spec", () => {
  const base = { ...emptyRule(), name: "R" };
  const at = (over: object) => ({
    ...base,
    trigger: { type: "atTime" as const, time: "23:00", days: [], date: null, folder: null, recursive: false, ...over },
  });
  const shutdown = { type: "power" as const, mode: "shutdown" as const, countdownSecs: 60 };
  expect(validateRule({ ...at({}), actions: [shutdown] })).toEqual([]);
  expect(validateRule({ ...at({ time: "25:00", date: "2026-13-01" }), actions: [shutdown] })).toEqual([
    "Heure invalide : utilisez HH:MM.",
    "Date invalide : utilisez AAAA-MM-JJ.",
  ]);
  expect(
    validateRule({
      ...base,
      trigger: { type: "idle", minutes: 4, maxNetworkKibPerS: null, maxCpuPercent: 101 },
      actions: [{ ...shutdown, countdownSecs: 10 }, { type: "notify", title: "a", body: "b" }],
    }),
  ).toEqual([
    "La durée d'inactivité doit être d'au moins 5 minutes.",
    "Le seuil processeur doit être entre 1 et 100 %.",
    "Cette règle ne porte sur aucun fichier : l'action « Notifier » n'est pas possible.",
    "Le compte à rebours doit être entre 30 et 600 secondes.",
    "L'action « Éteindre / redémarrer / veille » doit être la dernière.",
  ]);
  expect(validateRule({ ...at({ folder: "rel" }), actions: [shutdown] })).toEqual([
    "Le dossier surveillé doit être un chemin absolu.",
  ]);
  // With a folder, file actions are fine.
  expect(
    validateRule({ ...at({ folder: "C:\\in" }), actions: [{ type: "convertToPdf", keepSource: true }] }),
  ).toEqual([]);
});

test("script : vide ou délai hors bornes, et permis sans fichier", () => {
  const base = { ...emptyRule(), name: "R", trigger: { type: "idle" as const, minutes: 10, maxNetworkKibPerS: null, maxCpuPercent: null } };
  const script = (s: string, t: number) => ({ type: "runScript" as const, script: s, timeoutSecs: t });
  expect(validateRule({ ...base, actions: [script("Get-Date", 300)] })).toEqual([]);
  expect(validateRule({ ...base, actions: [script("  ", 0)] })).toEqual([
    "Le script est vide.",
    "Délai du script : entre 1 et 3600 secondes.",
  ]);
  expect(validateRule({ ...base, actions: [script("x", 3601)] })).toEqual(["Délai du script : entre 1 et 3600 secondes."]);
});
