import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { RunRow } from "../../bindings/RunRow";
import { HistoryPage } from "./HistoryPage";

vi.mock("../../api", () => ({ listRuns: vi.fn() }));

const mocked = vi.mocked(api);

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
  status: "failed",
  error: "Aucun convertisseur trouvé : installez Word ou LibreOffice",
  steps: [
    {
      action: "convertToPdf",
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
