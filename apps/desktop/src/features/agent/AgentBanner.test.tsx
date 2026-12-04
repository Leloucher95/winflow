import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { AgentStatus } from "../../bindings/AgentStatus";
import { AgentBanner } from "./AgentBanner";
import { AutostartToggle } from "./AutostartToggle";

vi.mock("../../api", () => ({
  agentStatus: vi.fn(),
  startAgent: vi.fn(),
  notifyAgentStopped: vi.fn(),
  getAutostart: vi.fn(),
  setAutostart: vi.fn(),
  cancelPower: vi.fn(),
}));

const mocked = vi.mocked(api);

afterEach(() => vi.clearAllMocks());

const running: AgentStatus = {
  version: "0.1.0",
  pid: 42,
  startedAt: "2026-03-05T10:00:00Z",
  activeRules: 2,
  watchedFolders: ["C:\\in"],
  pendingPower: null,
};

test("banner_shows_stopped_agent_and_starts_it", async () => {
  mocked.agentStatus.mockResolvedValueOnce(null).mockResolvedValue(running);
  mocked.startAgent.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<AgentBanner />);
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
  render(<AgentBanner />);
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
  render(<AgentBanner />);
  expect(await screen.findByText("Agent arrêté")).toBeInTheDocument();
  expect(mocked.notifyAgentStopped).not.toHaveBeenCalled();
});

test("la case démarrage automatique appelle setAutostart", async () => {
  mocked.getAutostart.mockResolvedValue(true);
  mocked.setAutostart.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<AutostartToggle />);
  const box = await screen.findByRole("checkbox", { name: "Lancer l'agent au démarrage de Windows" });
  await waitFor(() => expect(box).toBeChecked());
  await user.click(box);
  await waitFor(() => expect(mocked.setAutostart).toHaveBeenCalledWith(false));
});

test("le bandeau affiche l'action programmée et Annuler appelle cancelPower", async () => {
  const at = "2026-03-05T22:30:15Z";
  mocked.agentStatus.mockResolvedValue({ ...running, pendingPower: { mode: "shutdown", at, ruleName: "Nuit" } });
  mocked.cancelPower.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<AgentBanner />);
  expect(await screen.findByText(/^Éteindre le PC à \d\d:\d\d:\d\d$/)).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Annuler" }));
  expect(mocked.cancelPower).toHaveBeenCalled();
});

test("l'erreur d'annulation est affichée telle quelle", async () => {
  const at = "2026-03-05T22:30:15Z";
  mocked.agentStatus.mockResolvedValue({ ...running, pendingPower: { mode: "sleep", at, ruleName: "Nuit" } });
  mocked.cancelPower.mockRejectedValue("Aucune action système en attente.");
  const user = userEvent.setup();
  render(<AgentBanner />);
  await user.click(await screen.findByRole("button", { name: "Annuler" }));
  expect(await screen.findByText("Aucune action système en attente.")).toBeInTheDocument();
});

test("pas d'action programmée : ni libellé ni bouton Annuler", async () => {
  mocked.agentStatus.mockResolvedValue(running);
  render(<AgentBanner />);
  await screen.findByText(/Agent actif/);
  expect(screen.queryByRole("button", { name: "Annuler" })).not.toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});
