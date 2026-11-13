import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { open } from "@tauri-apps/plugin-dialog";
import * as api from "../../api";
import type { Rule } from "../../bindings/Rule";
import type { Simulation } from "../../bindings/Simulation";
import { emptyRule } from "../../lib/rules";
import { SimulationPanel } from "./SimulationPanel";

vi.mock("../../api", () => ({ simulateRule: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const mocked = vi.mocked(api);
const mockedOpen = vi.mocked(open);

const rule: Rule = {
  ...emptyRule(),
  name: "Scans",
  trigger: { type: "fileAppeared", folder: "C:\\Entree", recursive: false },
  actions: [
    { type: "rename", template: "{date}_{name}" },
    { type: "move", destination: "C:\\Classes" },
  ],
};

beforeEach(() => {
  mockedOpen.mockResolvedValue("C:\\Entree\\scan.pdf");
});

afterEach(() => vi.clearAllMocks());

test("affiche les étapes et le pied de page", async () => {
  const sim: Simulation = {
    file: "C:\\Entree\\scan.pdf",
    matched: true,
    steps: [
      {
        action: "rename",
        input: "C:\\Entree\\scan.pdf",
        target: "C:\\Entree\\2026-03-05_scan.pdf",
        next: "C:\\Entree\\2026-03-05_scan.pdf",
        note: null,
      },
      {
        action: "move",
        input: "C:\\Entree\\2026-03-05_scan.pdf",
        target: "C:\\Classes\\2026-03-05_scan.pdf",
        next: "C:\\Classes\\2026-03-05_scan.pdf",
        note: null,
      },
    ],
    finalPath: "C:\\Classes\\2026-03-05_scan.pdf",
    error: null,
  };
  mocked.simulateRule.mockResolvedValue(sim);
  const user = userEvent.setup();
  render(<SimulationPanel rule={rule} />);
  await user.click(screen.getByRole("button", { name: "Tester sur un fichier…" }));
  expect(await screen.findByText("1. Renommer → C:\\Entree\\2026-03-05_scan.pdf")).toBeInTheDocument();
  expect(screen.getByText("2. Déplacer → C:\\Classes\\2026-03-05_scan.pdf")).toBeInTheDocument();
  expect(screen.getByText("Simulation : aucun fichier n'a été modifié.")).toBeInTheDocument();
  expect(mocked.simulateRule).toHaveBeenCalledWith(rule, "C:\\Entree\\scan.pdf");
  expect(mockedOpen).toHaveBeenCalledWith(expect.objectContaining({ directory: false, defaultPath: "C:\\Entree" }));
});

test("fichier non concerné par les conditions", async () => {
  mocked.simulateRule.mockResolvedValue({
    file: "C:\\Entree\\scan.pdf",
    matched: false,
    steps: [],
    finalPath: null,
    error: null,
  });
  const user = userEvent.setup();
  render(<SimulationPanel rule={rule} />);
  await user.click(screen.getByRole("button", { name: "Tester sur un fichier…" }));
  expect(
    await screen.findByText("Ce fichier ne correspond pas aux conditions : rien ne serait fait."),
  ).toBeInTheDocument();
});

test("règle invalide : pas d'appel à l'API", async () => {
  const user = userEvent.setup();
  render(<SimulationPanel rule={{ ...rule, name: "" }} />);
  await user.click(screen.getByRole("button", { name: "Tester sur un fichier…" }));
  expect(screen.getByText("Le nom de la règle est obligatoire.")).toBeInTheDocument();
  expect(mocked.simulateRule).not.toHaveBeenCalled();
  expect(mockedOpen).not.toHaveBeenCalled();
});
