import { expect, test } from "vitest";
import type { JobRow } from "../bindings/JobRow";
import { jobStatusLabel } from "./jobs";

const base: JobRow = {
  id: 1,
  sourcePath: "C:\\in\\a.pdf",
  currentPath: "C:\\in\\a.pdf",
  ruleName: null,
  state: "queued",
  attempts: 0,
  maxAttempts: 5,
  nextAttemptAt: "2026-11-09T13:30:00.000Z",
  lastError: null,
  stepIndex: 0,
  stepCount: null,
  frozen: false,
  held: false,
};

test("queued sans tentative", () => {
  expect(jobStatusLabel(base)).toBe("En attente");
});

test("queued avec tentatives : nouvel essai à l'heure locale fr-FR", () => {
  const job = { ...base, attempts: 1, nextAttemptAt: "2026-11-09T13:32:00.000Z" };
  expect(jobStatusLabel(job)).toMatch(/^Nouvel essai à \d{2}:\d{2} \(2\/5\)$/);
});

test("arrivé pendant une pause : une décision est attendue, quel que soit le reste", () => {
  const label = "Arrivé pendant la pause : à décider";
  expect(jobStatusLabel({ ...base, held: true })).toBe(label);
  expect(jobStatusLabel({ ...base, held: true, attempts: 2 })).toBe(label);
  expect(jobStatusLabel({ ...base, held: true, state: "running", frozen: true })).toBe(label);
});

test("running sans règle figée", () => {
  expect(jobStatusLabel({ ...base, state: "running" })).toBe("Attente de fin d'écriture");
});

test("running avec règle figée", () => {
  const job = { ...base, state: "running", frozen: true, stepIndex: 1, stepCount: 3 };
  expect(jobStatusLabel(job)).toBe("En cours (étape 2/3)");
});

test("running dont le nombre d'étapes dépend du chemin", () => {
  expect(jobStatusLabel({ ...base, state: "running", frozen: true, stepIndex: 1 })).toBe("En cours (étape 2)");
});
