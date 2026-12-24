import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { Rule } from "../../bindings/Rule";
import { RulesPage } from "./RulesPage";
import { line, move, watch } from "../../test/flows";

vi.mock("../../api", () => ({
  listRules: vi.fn(),
  lastRuns: vi.fn(),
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

const onEdit = vi.fn();
beforeEach(() => void mocked.lastRuns.mockResolvedValue([]));
afterEach(() => vi.clearAllMocks());

const rule: Rule = {
  id: 1,
  name: "Factures",
  enabled: true,
  trigger: watch("C:\\Entree"),
  flow: line(move("C:\\Classes")),
};

test("désactiver une règle appelle setRuleEnabled", async () => {
  mocked.listRules.mockResolvedValue([rule]);
  mocked.setRuleEnabled.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<RulesPage onEdit={onEdit} />);
  await user.click(await screen.findByRole("switch", { name: "Activer « Factures »" }));
  await waitFor(() => expect(mocked.setRuleEnabled).toHaveBeenCalledWith(1, false));
});

test("liste vide affiche le message d'accueil", async () => {
  mocked.listRules.mockResolvedValue([]);
  render(<RulesPage onEdit={onEdit} />);
  expect(
    await screen.findByText("Aucune règle pour l'instant. Créez-en une pour commencer."),
  ).toBeInTheDocument();
});

test("supprimer demande confirmation", async () => {
  mocked.listRules.mockResolvedValue([rule]);
  mocked.deleteRule.mockResolvedValue(undefined);
  const user = userEvent.setup();
  render(<RulesPage onEdit={onEdit} />);
  await user.click(await screen.findByRole("button", { name: "Supprimer" }));
  expect(await screen.findByText("Supprimer la règle « Factures » ?")).toBeInTheDocument();
  expect(mocked.deleteRule).not.toHaveBeenCalled();
  const buttons = screen.getAllByRole("button", { name: "Supprimer" });
  await user.click(buttons[buttons.length - 1]);
  await waitFor(() => expect(mocked.deleteRule).toHaveBeenCalledWith(1));
});

test("« Exécuter maintenant » seulement sur les règles activées", async () => {
  mocked.listRules.mockResolvedValue([rule, { ...rule, id: 2, name: "Off", enabled: false }]);
  render(<RulesPage onEdit={onEdit} />);
  await screen.findByText("Factures");
  expect(screen.getAllByRole("button", { name: "Exécuter maintenant" })).toHaveLength(1);
});

test("cliquer sur une règle l'ouvre ; ses boutons, non", async () => {
  mocked.listRules.mockResolvedValue([rule]);
  mocked.setRuleEnabled.mockResolvedValue(undefined);
  mocked.previewRunNow.mockResolvedValue({ matched: [], unmatched: 0, unreadable: [] });
  const user = userEvent.setup();
  render(<RulesPage onEdit={onEdit} />);
  await user.click(await screen.findByRole("switch"));
  await user.click(screen.getByRole("button", { name: "Exécuter maintenant" }));
  await user.click(await screen.findByRole("button", { name: "Fermer" }));
  expect(onEdit).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: /^Factures/ }));
  expect(onEdit).toHaveBeenLastCalledWith(rule);
  await user.click(screen.getByRole("button", { name: "Nouvelle règle" }));
  expect(onEdit).toHaveBeenLastCalledWith(undefined);
});

test("dernière exécution de chaque règle", async () => {
  mocked.listRules.mockResolvedValue([rule, { ...rule, id: 2, name: "Neuve" }, { ...rule, id: 3, name: "Cassée" }]);
  mocked.lastRuns.mockResolvedValue([
    { ruleId: 1, status: "success", startedAt: "2026-12-23T08:10:00.000Z" },
    { ruleId: 3, status: "failed", startedAt: "2026-12-20T08:10:00.000Z" },
  ]);
  render(<RulesPage onEdit={onEdit} />);
  expect(await screen.findByText(/^Réussi · 23\/12\/2026/)).toBeInTheDocument();
  expect(screen.getByText(/^Échec · 20\/12\/2026/)).toBeInTheDocument();
  expect(screen.getByText("Jamais exécutée")).toBeInTheDocument();
});

test("sans réponse sur les exécutions, la liste s'affiche quand même", async () => {
  mocked.listRules.mockResolvedValue([rule]);
  mocked.lastRuns.mockRejectedValue("base occupée");
  render(<RulesPage onEdit={onEdit} />);
  expect(await screen.findByText("Factures")).toBeInTheDocument();
  expect(screen.queryByText("Jamais exécutée")).not.toBeInTheDocument();
  expect(screen.queryByText("base occupée")).not.toBeInTheDocument();
});

test("la dernière exécution suit ce qui se passe pendant qu'on regarde la liste", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    mocked.listRules.mockResolvedValue([rule]);
    render(<RulesPage onEdit={onEdit} />);
    expect(await screen.findByText("Jamais exécutée")).toBeInTheDocument();
    mocked.lastRuns.mockResolvedValue([{ ruleId: 1, status: "success", startedAt: "2026-12-23T08:10:00.000Z" }]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(screen.getByText(/^Réussi/)).toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

test("« Dupliquer » ouvre une copie, sans rien enregistrer", async () => {
  mocked.listRules.mockResolvedValue([rule, { ...rule, id: 2, name: "Factures (copie)" }]);
  render(<RulesPage onEdit={onEdit} />);
  await userEvent.click((await screen.findAllByRole("button", { name: "Dupliquer" }))[0]);
  expect(onEdit).toHaveBeenCalledWith({ ...rule, id: null, name: "Factures (copie 2)" });
  expect(mocked.saveRule).not.toHaveBeenCalled();
});
