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
