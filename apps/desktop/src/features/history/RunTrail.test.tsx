import { render, screen, within } from "@testing-library/react";
import { expect, test } from "vitest";
import type { RunRow } from "../../bindings/RunRow";
import type { StepRecord } from "../../bindings/StepRecord";
import { RunTrail } from "./RunTrail";

const step = (action: string, input: string, output: string | null, over: Partial<StepRecord> = {}): StepRecord => ({
  action,
  input,
  output,
  error: null,
  nodeId: "n1",
  port: null,
  label: null,
  ...over,
});

const run = (steps: StepRecord[], over: Partial<RunRow> = {}): RunRow => ({
  id: 1,
  ruleId: 3,
  ruleName: "Tri",
  sourcePath: "C:\\in\\a.jpg",
  finalPath: null,
  jobId: null,
  canRetry: false,
  canUndo: false,
  undoneAt: null,
  status: "success",
  error: null,
  steps,
  startedAt: "2026-03-05T10:00:00.000Z",
  finishedAt: "2026-03-05T10:00:01.000Z",
  ...over,
});

const items = () => screen.getAllByRole("listitem").map((li) => li.textContent);

test("les étapes dans l'ordre, le cas suivi, et le fichier là où il change", () => {
  const a = "C:\\in\\a.jpg";
  const b = "C:\\in\\2026_a.jpg";
  const c = "C:\\Photos\\2026_a.jpg";
  render(
    <RunTrail
      run={run([step("branch", a, a, { port: "c1", label: "Images" }), step("rename", a, b), step("move", b, c), step("notify", c, c)], {
        finalPath: c,
      })}
    />,
  );
  expect(items()).toEqual([
    "Fichier arrivé : a.jpg dans C:\\in",
    "Embranchement · Cas : Images",
    "Renommer : 2026_a.jpg dans C:\\in",
    "Déplacer : 2026_a.jpg dans C:\\Photos",
    "Notifier",
  ]);
  expect(screen.getByText("Fichier final : C:\\Photos\\2026_a.jpg")).toBeInTheDocument();
});

test("l'étape en échec porte son erreur, une icône et le mot Échec", () => {
  render(
    <RunTrail
      run={run([step("rename", "C:\\in\\a.jpg", "C:\\in\\b.jpg"), step("move", "C:\\in\\b.jpg", null, { error: "Accès refusé." })], {
        status: "failed",
        error: "Accès refusé.",
      })}
    />,
  );
  const last = screen.getAllByRole("listitem")[2];
  expect(last).toHaveTextContent("Déplacer Échec : Accès refusé.");
  expect(within(last).getByTestId("failed")).toBeInTheDocument();
  expect(screen.getAllByText("Accès refusé.")).toHaveLength(1);
});

test("une exécution de la v0.3 et un script sans fichier s'affichent", () => {
  const { unmount } = render(<RunTrail run={run([step("changeExtension", "C:\\in\\a.zip", "C:\\in\\a.cbz", { nodeId: null })], { sourcePath: "C:\\in\\a.zip" })} />);
  expect(items()).toEqual(["Fichier arrivé : a.zip dans C:\\in", "Changer l'extension : a.cbz dans C:\\in"]);
  unmount();
  render(<RunTrail run={run([step("runScript", "", "")], { sourcePath: "" })} />);
  expect(items()).toEqual(["Exécuter un script"]);
});

test("sans aucune étape, l'erreur de l'exécution", () => {
  render(<RunTrail run={run([], { status: "failed", error: "Fichier disparu." })} />);
  expect(screen.getByText("Fichier disparu.")).toBeInTheDocument();
});
