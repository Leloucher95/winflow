import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import { emptyRule } from "../../lib/rules";
import type { Rule } from "../../bindings/Rule";
import { RuleEditor } from "./RuleEditor";

vi.mock("../../api", () => ({
  saveRule: vi.fn(),
  previewTemplate: vi.fn(),
  converterName: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const mocked = vi.mocked(api);

beforeEach(() => {
  mocked.converterName.mockResolvedValue("Word");
  mocked.previewTemplate.mockResolvedValue("2026-03-05_scan.pdf");
  mocked.saveRule.mockImplementation(async (rule: Rule) => ({ ...rule, id: 1 }));
});

afterEach(() => {
  vi.clearAllMocks();
  vi.useRealTimers();
});

function validBase(): Rule {
  return {
    ...emptyRule(),
    name: "Factures",
    trigger: { type: "fileAppeared", folder: "C:\\Entree", recursive: false },
    actions: [{ type: "move", destination: "C:\\Classes" }],
  };
}

test("Enregistrer sans nom affiche l'erreur et n'appelle pas l'API", async () => {
  const user = userEvent.setup();
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  await user.click(screen.getByRole("button", { name: "Enregistrer" }));
  expect(screen.getByText("Le nom de la règle est obligatoire.")).toBeInTheDocument();
  expect(mocked.saveRule).not.toHaveBeenCalled();
});

test("ajouter « Déplacer vers » affiche un champ destination", async () => {
  const user = userEvent.setup();
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  await user.selectOptions(screen.getByLabelText("Ajouter une action"), "Déplacer vers");
  expect(screen.getByLabelText("Destination")).toBeInTheDocument();
});

test("l'aperçu affiche le nom rendu", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  await user.selectOptions(screen.getByLabelText("Ajouter une action"), "Renommer");
  const template = screen.getByLabelText("Gabarit");
  await user.clear(template);
  // user-event: "{{" types a literal "{"; "}" needs no escaping.
  await user.type(template, "{{date}_{{name}");
  await act(async () => {
    vi.advanceTimersByTime(300);
  });
  expect(await screen.findByText("Aperçu : 2026-03-05_scan.pdf")).toBeInTheDocument();
  expect(mocked.previewTemplate).toHaveBeenLastCalledWith("{date}_{name}", "scan.pdf");
});

test("Ko convertis en octets à l'enregistrement", async () => {
  const user = userEvent.setup();
  const onDone = vi.fn();
  render(<RuleEditor initial={validBase()} onDone={onDone} onCancel={() => {}} />);
  await user.selectOptions(screen.getByLabelText("Ajouter une condition"), "Taille minimale (Ko)");
  const size = screen.getByLabelText("Taille minimale (Ko)");
  await user.clear(size);
  await user.type(size, "2");
  await user.click(screen.getByRole("button", { name: "Enregistrer" }));
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalled());
  expect(mocked.saveRule.mock.calls[0][0].conditions).toEqual([{ type: "sizeAtLeast", bytes: 2048 }]);
  await waitFor(() => expect(onDone).toHaveBeenCalled());
});

test("avertissement si aucun convertisseur", async () => {
  mocked.converterName.mockResolvedValue(null);
  const user = userEvent.setup();
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  await user.selectOptions(screen.getByLabelText("Ajouter une action"), "Convertir en PDF");
  expect(
    await screen.findByText("Aucun convertisseur trouvé : installez Word ou LibreOffice"),
  ).toBeInTheDocument();
});

test("les erreurs renvoyées par l'enregistrement s'affichent", async () => {
  mocked.saveRule.mockRejectedValue("Gabarit invalide : jeton inconnu « x »");
  const user = userEvent.setup();
  render(<RuleEditor initial={validBase()} onDone={() => {}} onCancel={() => {}} />);
  await user.click(screen.getByRole("button", { name: "Enregistrer" }));
  expect(await screen.findByText("Gabarit invalide : jeton inconnu « x »")).toBeInTheDocument();
});

test("ajouter « Changer l'extension » affiche le champ Nouvelle extension", async () => {
  const user = userEvent.setup();
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  await user.selectOptions(screen.getByLabelText("Ajouter une action"), "Changer l'extension");
  expect(screen.getByLabelText("Nouvelle extension")).toHaveValue("cbz");
});

test("heure invalide : message de la spec et pas d'enregistrement", async () => {
  const user = userEvent.setup();
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  await user.type(screen.getByLabelText("Nom de la règle"), "Nuit");
  await user.selectOptions(screen.getByLabelText("Déclencheur"), "À une heure");
  await user.selectOptions(screen.getByLabelText("Ajouter une action"), "Éteindre / redémarrer / veille");
  const time = screen.getByLabelText("Heure");
  await user.clear(time);
  await user.type(time, "25:99");
  await user.click(screen.getByRole("button", { name: "Enregistrer" }));
  expect(screen.getByText("Heure invalide : utilisez HH:MM.")).toBeInTheDocument();
  expect(mocked.saveRule).not.toHaveBeenCalled();
});

test("déclencheur système : la section conditions est absente", async () => {
  const user = userEvent.setup();
  render(<RuleEditor onDone={() => {}} onCancel={() => {}} />);
  expect(screen.getByLabelText("Ajouter une condition")).toBeInTheDocument();
  await user.selectOptions(screen.getByLabelText("Déclencheur"), "Quand le PC est inactif");
  expect(screen.queryByLabelText("Ajouter une condition")).not.toBeInTheDocument();
});

test("ajouter « Exécuter un script » affiche l'avertissement et la zone de script ; un script vide est refusé", async () => {
  const user = userEvent.setup();
  render(<RuleEditor initial={validBase()} onDone={() => {}} onCancel={() => {}} />);
  await user.selectOptions(screen.getByLabelText("Ajouter une action"), "Exécuter un script");
  expect(
    screen.getByText(
      "Un script s'exécute avec vos droits et peut tout faire sur ce PC. N'ajoutez que des scripts que vous comprenez. Une règle qui contient un script ne pourra pas être partagée.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByLabelText("Script PowerShell").tagName).toBe("TEXTAREA");
  expect(screen.getByLabelText("Délai maximal (s)")).toHaveValue(300);
  await user.click(screen.getByRole("button", { name: "Enregistrer" }));
  expect(await screen.findByText("Le script est vide.")).toBeInTheDocument();
  expect(mocked.saveRule).not.toHaveBeenCalled();
});

test("règle système : les conditions masquées ne sont pas enregistrées", async () => {
  const user = userEvent.setup();
  const initial: Rule = {
    ...validBase(),
    trigger: { type: "idle", minutes: 30, maxNetworkKibPerS: null, maxCpuPercent: null },
    conditions: [{ type: "nameGlob", pattern: "[" }],
    actions: [{ type: "power", mode: "shutdown", countdownSecs: 60 }],
  };
  render(<RuleEditor initial={initial} onDone={() => {}} onCancel={() => {}} />);
  await user.click(screen.getByRole("button", { name: "Enregistrer" }));
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalled());
  expect(mocked.saveRule.mock.calls[0][0].conditions).toEqual([]);
});
