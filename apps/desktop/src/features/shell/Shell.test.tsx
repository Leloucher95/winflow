import { act, render, screen, waitFor, within } from "@testing-library/react";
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
  pauseAgent: vi.fn(),
  resumeAgent: vi.fn(),
  decideHeld: vi.fn(),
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
  pause: null,
  heldFiles: 0,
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

// Local time, far enough to never be today.
const until = new Date(2030, 0, 15, 14, 30).toISOString();

test("la mise en pause se choisit dans la barre latérale", async () => {
  mocked.agentStatus.mockResolvedValueOnce(running).mockResolvedValue({ ...running, pause: { until } });
  mocked.pauseAgent.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<App />);
  const toggle = await screen.findByRole("button", { name: "Mettre en pause" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  await user.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  const choices = within(screen.getByRole("group", { name: "Durée de la pause" })).getAllByRole("button");
  expect(choices.map((b) => b.textContent)).toEqual([
    "15 minutes",
    "30 minutes",
    "1 heure",
    "4 heures",
    "Jusqu'à ce que je reprenne",
  ]);
  await user.click(choices[2]);
  expect(mocked.pauseAgent).toHaveBeenCalledWith(60);
  expect(screen.queryByRole("group", { name: "Durée de la pause" })).not.toBeInTheDocument();
  expect(await screen.findByText("En pause jusqu'au mardi 15 janvier à 14:30")).toBeInTheDocument();
  expect(screen.queryByText(/Agent actif/)).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Changer la durée" })).toHaveFocus();
});

test("une pause sans fin envoie null, et une erreur se lit sous le bouton", async () => {
  mocked.agentStatus.mockResolvedValue(running);
  mocked.pauseAgent.mockRejectedValue("L'agent ne répond pas.");
  const user = userEvent.setup();
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Mettre en pause" }));
  await user.click(screen.getByRole("button", { name: "Jusqu'à ce que je reprenne" }));
  expect(mocked.pauseAgent).toHaveBeenCalledWith(null);
  expect(await screen.findByText("L'agent ne répond pas.")).toBeInTheDocument();
});

test("Échap replie les durées et rend le focus au bouton", async () => {
  mocked.agentStatus.mockResolvedValue(running);
  const user = userEvent.setup();
  render(<App />);
  const toggle = await screen.findByRole("button", { name: "Mettre en pause" });
  await user.click(toggle);
  await user.tab();
  expect(screen.getByRole("button", { name: "15 minutes" })).toHaveFocus();
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("button", { name: "15 minutes" })).not.toBeInTheDocument();
  expect(toggle).toHaveFocus();
});

test("le bandeau de pause reste visible dans l'éditeur, et Reprendre relit l'état", async () => {
  mocked.agentStatus.mockResolvedValueOnce({ ...running, pause: { until: null }, heldFiles: 2 }).mockResolvedValue(running);
  mocked.resumeAgent.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Nouvelle règle" }));
  expect(screen.getByText("Winflow est en pause. 2 fichiers arrivés attendent.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Reprendre" }));
  expect(mocked.resumeAgent).toHaveBeenCalled();
  await waitFor(() => expect(screen.queryByText(/en pause/)).not.toBeInTheDocument());
});

test("le bandeau dit la fin de la pause, au singulier pour un seul fichier", async () => {
  mocked.agentStatus.mockResolvedValue({ ...running, pause: { until }, heldFiles: 1 });
  render(<App />);
  expect(
    await screen.findByText("Winflow est en pause jusqu'au mardi 15 janvier à 14:30. 1 fichier arrivé attend."),
  ).toBeInTheDocument();
});

test.each([
  ["Traiter", true],
  ["Ignorer", false],
])("après la pause, %s décide pour les fichiers arrivés", async (name, process) => {
  mocked.agentStatus.mockResolvedValueOnce({ ...running, heldFiles: 3 }).mockResolvedValue(running);
  let resolve!: () => void;
  mocked.decideHeld.mockReturnValue(new Promise<void>((r) => (resolve = r)));
  const user = userEvent.setup();
  render(<App />);
  expect(await screen.findByText("3 fichiers sont arrivés pendant la pause : les traiter ?")).toBeInTheDocument();
  expect(screen.getByText("Ignorés, ils restent où ils sont.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name }));
  expect(mocked.decideHeld).toHaveBeenCalledWith(process);
  expect(screen.getByRole("button", { name: "Traiter" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Ignorer" })).toBeDisabled();
  resolve();
  await waitFor(() => expect(screen.queryByText(/pendant la pause/)).not.toBeInTheDocument());
});

test("l'erreur d'une décision est affichée telle quelle, au singulier pour un seul fichier", async () => {
  mocked.agentStatus.mockResolvedValue({ ...running, heldFiles: 1 });
  mocked.decideHeld.mockRejectedValue("L'agent ne répond pas.");
  const user = userEvent.setup();
  render(<App />);
  expect(await screen.findByText("1 fichier est arrivé pendant la pause : le traiter ?")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Traiter" }));
  expect(await screen.findByText("L'agent ne répond pas.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Traiter" })).toBeEnabled();
});

test("l'erreur de Reprendre ne reste pas une fois la pause finie", async () => {
  mocked.agentStatus.mockResolvedValue({ ...running, pause: { until: null }, heldFiles: 1 });
  mocked.resumeAgent.mockRejectedValue("L'agent ne répond pas.");
  const user = userEvent.setup();
  render(<App />);
  await user.click(await screen.findByRole("button", { name: "Reprendre" }));
  expect(await screen.findByText("L'agent ne répond pas.")).toBeInTheDocument();
  // Resumed from the tray icon.
  mocked.agentStatus.mockResolvedValue({ ...running, heldFiles: 1 });
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  expect(await screen.findByText("1 fichier est arrivé pendant la pause : le traiter ?")).toBeInTheDocument();
  expect(screen.queryByText("L'agent ne répond pas.")).not.toBeInTheDocument();
});
