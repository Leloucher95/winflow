import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { Rule } from "../../bindings/Rule";
import { RulesPage } from "./RulesPage";

vi.mock("../../api", () => ({
  listRules: vi.fn(),
  setRuleEnabled: vi.fn(),
  deleteRule: vi.fn(),
  saveRule: vi.fn(),
  previewTemplate: vi.fn(),
  converterName: vi.fn(),
  previewRunNow: vi.fn(),
  runNow: vi.fn(),
  agentStatus: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const mocked = vi.mocked(api);

afterEach(() => vi.clearAllMocks());

const rule: Rule = {
  id: 1,
  name: "Factures",
  enabled: true,
  trigger: { type: "fileAppeared", folder: "C:\\Entree", recursive: false },
  matchMode: "all",
  conditions: [],
  actions: [{ type: "move", destination: "C:\\Classes" }],
};

test("désactiver une règle appelle setRuleEnabled", async () => {
  mocked.listRules.mockResolvedValue([rule]);
  mocked.setRuleEnabled.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<RulesPage />);
  await user.click(await screen.findByRole("switch", { name: "Activer « Factures »" }));
  await waitFor(() => expect(mocked.setRuleEnabled).toHaveBeenCalledWith(1, false));
});

test("liste vide affiche le message d'accueil", async () => {
  mocked.listRules.mockResolvedValue([]);
  render(<RulesPage />);
  expect(
    await screen.findByText("Aucune règle pour l'instant. Créez-en une pour commencer."),
  ).toBeInTheDocument();
});

test("supprimer demande confirmation", async () => {
  mocked.listRules.mockResolvedValue([rule]);
  mocked.deleteRule.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<RulesPage />);
  await user.click(await screen.findByRole("button", { name: "Supprimer" }));
  expect(await screen.findByText("Supprimer la règle « Factures » ?")).toBeInTheDocument();
  expect(mocked.deleteRule).not.toHaveBeenCalled();
  const buttons = screen.getAllByRole("button", { name: "Supprimer" });
  await user.click(buttons[buttons.length - 1]);
  await waitFor(() => expect(mocked.deleteRule).toHaveBeenCalledWith(1));
});

test("« Exécuter maintenant » seulement sur les règles activées", async () => {
  mocked.listRules.mockResolvedValue([rule, { ...rule, id: 2, name: "Off", enabled: false }]);
  render(<RulesPage />);
  await screen.findByText("Factures");
  expect(screen.getAllByRole("button", { name: "Exécuter maintenant" })).toHaveLength(1);
});
