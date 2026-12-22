import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import App from "../../App";
import { line, notify, ruleWith } from "../../test/flows";

vi.mock("../../api", () => ({
  agentStatus: vi.fn(),
  startAgent: vi.fn(),
  notifyAgentStopped: vi.fn(),
  getAutostart: vi.fn(),
  setAutostart: vi.fn(),
  cancelPower: vi.fn(),
  listRules: vi.fn(),
  lastRuns: vi.fn(),
  listRuns: vi.fn(),
  listJobs: vi.fn(),
  converterName: vi.fn(),
  onWindowClose: vi.fn(async () => () => {}),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const mocked = vi.mocked(api);

beforeEach(() => {
  mocked.getAutostart.mockResolvedValue(true);
  mocked.listRules.mockResolvedValue([ruleWith(line(notify), { id: 1, name: "Factures" })]);
  mocked.lastRuns.mockResolvedValue([]);
  mocked.listRuns.mockResolvedValue([]);
  mocked.listJobs.mockResolvedValue([]);
  mocked.converterName.mockResolvedValue("Word");
});
afterEach(() => vi.clearAllMocks());

const running: AgentStatus = {
  version: "0.1.0",
  pid: 42,
  startedAt: "2026-03-05T10:00:00Z",
  activeRules: 2,
  watchedFolders: ["C:\\in"],
  pendingPower: null,
};

test("un agent arrêté se voit et se démarre", async () => {
  mocked.agentStatus.mockResolvedValueOnce(null).mockResolvedValue(running);
  mocked.startAgent.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<App />);
  expect(await screen.findByText("Agent arrêté")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Démarrer" }));
  expect(mocked.startAgent).toHaveBeenCalled();
  expect(
    await screen.findByText("Agent actif · 2 règle(s) · 1 dossier(s) surveillé(s)"),
  ).toBeInTheDocument();
});

test("un agent qui s'arrête déclenche une notification Windows, une seule fois", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  mocked.agentStatus.mockResolvedValueOnce(running).mockResolvedValue(null);
  mocked.notifyAgentStopped.mockResolvedValue(undefined);
  render(<App />);
  expect(await screen.findByText(/Agent actif/)).toBeInTheDocument();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5000);
  });
  expect(await screen.findByText("Agent arrêté")).toBeInTheDocument();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5000);
  });
  expect(mocked.notifyAgentStopped).toHaveBeenCalledTimes(1);
  vi.useRealTimers();
});

test("pas de notification si l'agent était déjà arrêté à l'ouverture", async () => {
  mocked.agentStatus.mockResolvedValue(null);
  render(<App />);
  expect(await screen.findByText("Agent arrêté")).toBeInTheDocument();
  expect(mocked.notifyAgentStopped).not.toHaveBeenCalled();
});

test("la case démarrage automatique appelle setAutostart", async () => {
  mocked.setAutostart.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<App />);
  const box = await screen.findByRole("checkbox", { name: "Lancer au démarrage de Windows" });
  await waitFor(() => expect(box).toBeChecked());
  await user.click(box);
  await waitFor(() => expect(mocked.setAutostart).toHaveBeenCalledWith(false));
});

test("le bandeau affiche l'action programmée et Annuler appelle cancelPower", async () => {
  const at = "2026-03-05T22:30:15Z";
  mocked.agentStatus.mockResolvedValue({ ...running, pendingPower: { mode: "shutdown", at, ruleName: "Nuit" } });
  mocked.cancelPower.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<App />);
  expect(await screen.findByText(/^Éteindre le PC à \d\d:\d\d:\d\d$/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Annuler" }));
  expect(mocked.cancelPower).toHaveBeenCalled();
});

test("l'erreur d'annulation est affichée telle quelle", async () => {
  const at = "2026-03-05T22:30:15Z";
  mocked.agentStatus.mockResolvedValue({ ...running, pendingPower: { mode: "sleep", at, ruleName: "Nuit" } });
  mocked.cancelPower.mockRejectedValue("Aucune action système en attente.");
  const user = userEvent.setup();
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Annuler" }));
  expect(await screen.findByText("Aucune action système en attente.")).toBeInTheDocument();
});

test("pas d'action programmée : ni libellé ni bouton Annuler", async () => {
  mocked.agentStatus.mockResolvedValue(running);
  render(<App />);
  await screen.findByText(/Agent actif/);
  expect(screen.queryByRole("button", { name: "Annuler" })).not.toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

test("le compte à rebours reste visible dans l'historique et dans l'éditeur, avec une seule demande à l'agent", async () => {
  const at = "2026-03-05T22:30:15Z";
  mocked.agentStatus.mockResolvedValue({ ...running, pendingPower: { mode: "shutdown", at, ruleName: "Nuit" } });
  const user = userEvent.setup();
  render(<App />);
  const countdown = () => screen.getByText(/^Éteindre le PC à/);
  await screen.findByText(/^Éteindre le PC à/);
  await user.click(screen.getByRole("button", { name: "Historique" }));
  expect(countdown()).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Règles" }));
  await user.click(await screen.findByRole("button", { name: /^Factures/ }));
  expect(screen.getByLabelText("Nom de la règle")).toHaveValue("Factures");
  expect(countdown()).toBeInTheDocument();
  expect(mocked.agentStatus).toHaveBeenCalledTimes(1);
});

test("l'éditeur prend toute la place, et rend la liste relue en sortant", async () => {
  mocked.agentStatus.mockResolvedValue(running);
  const user = userEvent.setup();
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Nouvelle règle" }));
  // Nothing behind it can be reached with Tab.
  expect(screen.queryByRole("button", { name: "Historique" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Retour aux règles" }));
  expect(await screen.findByRole("button", { name: /^Factures/ })).toBeInTheDocument();
  expect(mocked.listRules).toHaveBeenCalledTimes(2);
});
