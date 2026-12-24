import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { JobRow } from "../../bindings/JobRow";
import type { RunRow } from "../../bindings/RunRow";
import { HistoryPage } from "./HistoryPage";

vi.mock("../../api", () => ({ listRuns: vi.fn(), listJobs: vi.fn(), retryJob: vi.fn(), undoRun: vi.fn() }));

const mocked = vi.mocked(api);

beforeEach(() => {
  mocked.listJobs.mockResolvedValue([]);
});

afterEach(() => {
  vi.clearAllMocks();
  vi.useRealTimers();
});

const failed: RunRow = {
  id: 1,
  ruleId: 3,
  ruleName: "Factures",
  sourcePath: "C:\\in\\a.png",
  finalPath: null,
  jobId: null,
  canRetry: false,
  canUndo: false,
  undoneAt: null,
  status: "failed",
  error: "Aucun convertisseur trouvé : installez Word ou LibreOffice",
  steps: [
    {
      action: "convertToPdf",
      nodeId: null,
      port: null,
      label: null,
      input: "C:\\in\\a.png",
      output: null,
      error: "Aucun convertisseur trouvé : installez Word ou LibreOffice",
    },
  ],
  startedAt: "2026-03-05T10:00:00.000Z",
  finishedAt: "2026-03-05T10:00:01.000Z",
};

test("l'historique affiche l'échec et son erreur", async () => {
  mocked.listRuns.mockResolvedValue([failed]);
  const user = userEvent.setup();
  render(<HistoryPage />);
  expect(await screen.findByText("Échec")).toBeInTheDocument();
  expect(screen.getByText("Factures")).toBeInTheDocument();
  expect(screen.queryByText(/Aucun convertisseur/)).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: /a\.png/ }));
  expect(screen.getAllByText(/Aucun convertisseur trouvé/).length).toBeGreaterThan(0);
  expect(mocked.listRuns).toHaveBeenCalledWith(200);
});

test("liste vide", async () => {
  mocked.listRuns.mockResolvedValue([]);
  render(<HistoryPage />);
  expect(await screen.findByText("Aucune exécution pour l'instant.")).toBeInTheDocument();
});

test("l'historique se rafraîchit toutes les 2 s", async () => {
  vi.useFakeTimers();
  mocked.listRuns.mockResolvedValue([]);
  render(<HistoryPage />);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(mocked.listRuns).toHaveBeenCalledTimes(1);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2000);
  });
  expect(mocked.listRuns).toHaveBeenCalledTimes(2);
});

const running: JobRow = {
  id: 7,
  sourcePath: "C:\\in\\scan.pdf",
  currentPath: "C:\\in\\scan.pdf",
  ruleName: "Factures",
  state: "running",
  attempts: 0,
  maxAttempts: 5,
  nextAttemptAt: "2026-11-09T13:30:00.000Z",
  lastError: null,
  stepIndex: 1,
  stepCount: 3,
  frozen: true,
  held: false,
};

test("shows queue section when jobs are pending", async () => {
  mocked.listRuns.mockResolvedValue([]);
  mocked.listJobs.mockResolvedValue([running]);
  render(<HistoryPage />);
  expect(await screen.findByText("En file d'attente")).toBeInTheDocument();
  expect(screen.getByText("scan.pdf")).toBeInTheDocument();
  expect(screen.getByText("En cours (étape 2/3)")).toBeInTheDocument();
  expect(screen.queryByText("Aucune exécution pour l'instant.")).not.toBeInTheDocument();
});

test("hides queue section when empty", async () => {
  mocked.listRuns.mockResolvedValue([failed]);
  render(<HistoryPage />);
  await screen.findByText("Échec");
  expect(screen.queryByText("En file d'attente")).not.toBeInTheDocument();
});

test("retry button calls retryJob and refreshes", async () => {
  mocked.listRuns.mockResolvedValue([{ ...failed, jobId: 4, canRetry: true }]);
  mocked.retryJob.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<HistoryPage />);
  await user.click(await screen.findByRole("button", { name: "Réessayer" }));
  expect(mocked.retryJob).toHaveBeenCalledWith(4);
  await waitFor(() => expect(mocked.listRuns).toHaveBeenCalledTimes(2));
});

test("retry error is shown", async () => {
  mocked.listRuns.mockResolvedValue([{ ...failed, jobId: 4, canRetry: true }]);
  mocked.retryJob.mockRejectedValue("Ce fichier est déjà en file d'attente.");
  const user = userEvent.setup();
  render(<HistoryPage />);
  await user.click(await screen.findByRole("button", { name: "Réessayer" }));
  expect(await screen.findByText("Ce fichier est déjà en file d'attente.")).toBeInTheDocument();
});

test("retry button is disabled while retrying", async () => {
  mocked.listRuns.mockResolvedValue([{ ...failed, jobId: 4, canRetry: true }]);
  let resolve!: () => void;
  mocked.retryJob.mockReturnValue(new Promise<void>((r) => (resolve = r)));
  const user = userEvent.setup();
  render(<HistoryPage />);
  const button = await screen.findByRole("button", { name: "Réessayer" });
  await user.click(button);
  expect(button).toBeDisabled();
  await user.click(button);
  expect(mocked.retryJob).toHaveBeenCalledTimes(1);
  const before = mocked.listRuns.mock.calls.length;
  resolve();
  await waitFor(() => expect(mocked.listRuns.mock.calls.length).toBeGreaterThan(before));
  await waitFor(() => expect(screen.getByRole("button", { name: "Réessayer" })).toBeEnabled());
});

test("no retry button when canRetry is false", async () => {
  mocked.listRuns.mockResolvedValue([failed]);
  render(<HistoryPage />);
  await screen.findByText("Échec");
  expect(screen.queryByRole("button", { name: "Réessayer" })).not.toBeInTheDocument();
});

const undoable: RunRow = { ...failed, status: "success", canUndo: true, sourcePath: "C:\\in\\Tome 1.zip" };

test("undo button only when canUndo", async () => {
  mocked.listRuns.mockResolvedValue([failed]);
  render(<HistoryPage />);
  await screen.findByText("Échec");
  expect(screen.queryByRole("button", { name: "Annuler" })).not.toBeInTheDocument();
});

test("undo asks for confirmation then calls undoRun and refreshes", async () => {
  mocked.listRuns.mockResolvedValue([undoable]);
  mocked.undoRun.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<HistoryPage />);
  await user.click(await screen.findByRole("button", { name: "Annuler" }));
  expect(await screen.findByText("Annuler l'exécution de « Tome 1.zip » ?")).toBeInTheDocument();
  expect(
    screen.getByText("Les fichiers déplacés ou renommés reprennent leur place ; les copies, PDF, archives et dossiers créés partent à la Corbeille."),
  ).toBeInTheDocument();
  expect(mocked.undoRun).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Annuler l'exécution" }));
  expect(mocked.undoRun).toHaveBeenCalledWith(1);
  await waitFor(() => expect(mocked.listRuns).toHaveBeenCalledTimes(2));
});

test("declining the undo confirmation does nothing", async () => {
  mocked.listRuns.mockResolvedValue([undoable]);
  const user = userEvent.setup();
  render(<HistoryPage />);
  await user.click(await screen.findByRole("button", { name: "Annuler" }));
  await user.click(await screen.findByRole("button", { name: "Ne rien faire" }));
  expect(mocked.undoRun).not.toHaveBeenCalled();
});

test("undo error is shown", async () => {
  mocked.listRuns.mockResolvedValue([undoable]);
  mocked.undoRun.mockRejectedValue("Démarrez l'agent pour annuler.");
  const user = userEvent.setup();
  render(<HistoryPage />);
  await user.click(await screen.findByRole("button", { name: "Annuler" }));
  await user.click(await screen.findByRole("button", { name: "Annuler l'exécution" }));
  expect(await screen.findByText("Démarrez l'agent pour annuler.")).toBeInTheDocument();
});

test("undone run shows the badge and no button", async () => {
  mocked.listRuns.mockResolvedValue([{ ...undoable, canUndo: false, undoneAt: "2026-03-05T11:00:00.000Z" }]);
  render(<HistoryPage />);
  expect(await screen.findByText("Annulée")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Annuler" })).not.toBeInTheDocument();
});

test("the undo dialog stays open, locked, while undoRun runs", async () => {
  mocked.listRuns.mockResolvedValue([undoable]);
  let resolve!: () => void;
  mocked.undoRun.mockReturnValue(new Promise<void>((r) => (resolve = r)));
  const user = userEvent.setup();
  render(<HistoryPage />);
  await user.click(await screen.findByRole("button", { name: "Annuler" }));
  const confirm = await screen.findByRole("button", { name: "Annuler l'exécution" });
  await user.click(confirm);
  expect(mocked.undoRun).toHaveBeenCalledTimes(1);
  expect(screen.getByText("Annuler l'exécution de « Tome 1.zip » ?")).toBeInTheDocument();
  expect(confirm).toBeDisabled();
  expect(screen.getByRole("button", { name: "Ne rien faire" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Annuler", hidden: true })).toBeDisabled();
  const before = mocked.listRuns.mock.calls.length;
  resolve();
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  await waitFor(() => expect(mocked.listRuns.mock.calls.length).toBeGreaterThan(before));
});

test("une exécution système affiche — comme source", async () => {
  mocked.listRuns.mockResolvedValue([{ ...failed, sourcePath: "", status: "success", error: null }]);
  render(<HistoryPage />);
  expect(await screen.findByRole("button", { name: "—" })).toBeInTheDocument();
});
