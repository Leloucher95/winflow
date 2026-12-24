import { act as wait, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { open } from "@tauri-apps/plugin-dialog";
import * as api from "../../api";
import type { PlannedStep } from "../../bindings/PlannedStep";
import type { Rule } from "../../bindings/Rule";
import type { Simulation } from "../../bindings/Simulation";
import { line, ruleWith, tri } from "../../test/flows";
import { RuleEditor } from "./RuleEditor";

vi.mock("../../api", () => ({
  saveRule: vi.fn(),
  previewTemplate: vi.fn(),
  converterName: vi.fn(),
  onWindowClose: vi.fn(async () => () => {}),
  simulateRule: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const mocked = vi.mocked(api);
const FILE = "C:\\in\\facture.pdf";

const step = (action: string, nodeId: string, input: string, next: string, over: Partial<PlannedStep> = {}): PlannedStep => ({
  action,
  input,
  target: next,
  next,
  note: null,
  nodeId,
  port: null,
  label: null,
  ...over,
});

const bill: Simulation = {
  file: FILE,
  matched: true,
  steps: [
    step("branch", "n1", FILE, FILE, { port: "c2", label: "Factures" }),
    step("rename", "n3", FILE, "C:\\in\\F_facture.pdf"),
    step("notify", "n4", "C:\\in\\F_facture.pdf", "C:\\in\\F_facture.pdf", { note: "Rangé — F_facture" }),
  ],
  finalPath: "C:\\in\\F_facture.pdf",
  error: null,
};

beforeEach(() => {
  mocked.converterName.mockResolvedValue("Word");
  mocked.simulateRule.mockResolvedValue(bill);
  vi.mocked(open).mockResolvedValue(FILE);
});
afterEach(() => {
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

async function setup(rule: Rule = ruleWith(tri())) {
  render(<RuleEditor initial={rule} onDone={() => {}} onCancel={() => {}} />);
  await wait(() => new Promise((done) => setTimeout(done, 20)));
}

const canvas = () => within(screen.getByTestId("canvas"));
const lit = (name: RegExp) => canvas().getByRole("group", { name }).querySelector("[data-lit]")?.getAttribute("data-lit");
const run = () => userEvent.click(screen.getByRole("button", { name: "Tester" }));

test("règle invalide : pas de choix de fichier, les problèmes s'affichent", async () => {
  await setup(ruleWith(tri(), { name: "" }));
  await run();
  expect(screen.getByText("Le nom de la règle est obligatoire.")).toBeInTheDocument();
  expect(open).not.toHaveBeenCalled();
  expect(mocked.simulateRule).not.toHaveBeenCalled();
});

test("le chemin du fichier s'allume, avec son nom sur chaque lien", async () => {
  await setup();
  await run();
  expect(await screen.findByText("Simulation : aucun fichier n'a été modifié.")).toBeInTheDocument();
  expect(open).toHaveBeenCalledWith(expect.objectContaining({ directory: false, defaultPath: "C:\\in" }));
  expect(mocked.simulateRule).toHaveBeenCalledWith(ruleWith(tri()), FILE);
  expect([/^Fichier arrivé/, /^Embranchement/, /^Renommer/, /^Notifier/].map(lit)).toEqual(["on", "on", "on", "on"]);
  expect(lit(/^Déplacer/)).toBe("off");
  expect(canvas().getAllByText("facture.pdf")).toHaveLength(2);
  expect(canvas().getByText("F_facture.pdf")).toBeInTheDocument();
  // What each step would do stays readable, target and note included.
  expect(screen.getByText("Embranchement → Factures")).toBeInTheDocument();
  expect(screen.getByText("Renommer → C:\\in\\F_facture.pdf")).toBeInTheDocument();
  expect(screen.getByText("Rangé — F_facture")).toBeInTheDocument();
});

test("un fichier dont le chemin finit avant toute action", async () => {
  mocked.simulateRule.mockResolvedValue({
    file: "C:\\in\\notes.txt",
    matched: false,
    steps: [step("branch", "n1", "C:\\in\\notes.txt", "C:\\in\\notes.txt", { port: "else", label: "Sinon" })],
    finalPath: null,
    error: null,
  });
  await setup();
  await run();
  expect(await screen.findByText("Ce fichier ne correspond pas aux conditions : rien ne serait fait.")).toBeInTheDocument();
  expect(lit(/^Embranchement/)).toBe("on");
  expect(lit(/^Renommer/)).toBe("off");
});

test("une étape qui échouerait est signalée à sa place", async () => {
  mocked.simulateRule.mockResolvedValue({ ...bill, steps: bill.steps.slice(0, 1), finalPath: null, error: "Gabarit invalide : jeton inconnu « x »" });
  await setup();
  await run();
  expect(await screen.findByText("Gabarit invalide : jeton inconnu « x »")).toBeInTheDocument();
  expect(canvas().getByRole("group", { name: /^Renommer.*à corriger/ })).toBeInTheDocument();
});

test.each(["convertToPdf", "compress"] as const)("après %s, la taille et le contenu sont inconnus", async (type) => {
  mocked.simulateRule.mockResolvedValue({ ...bill, steps: [step(type, "n1", "C:\\in\\a.docx", "C:\\in\\a.x")] });
  await setup(ruleWith(line({ type, keepSource: true })));
  await run();
  expect(await screen.findByText("Taille et contenu inconnus après cette étape.")).toBeInTheDocument();
});

test("un fichier déjà au bon format garde sa taille et son contenu", async () => {
  const [pdf, zip] = ["C:\\in\\a.pdf", "C:\\in\\a.zip"];
  mocked.simulateRule.mockResolvedValue({ ...bill, steps: [step("convertToPdf", "n1", pdf, pdf), step("compress", "n2", zip, zip)] });
  await setup(ruleWith(line({ type: "compress", keepSource: true })));
  await run();
  await screen.findByText("Simulation : aucun fichier n'a été modifié.");
  expect(screen.queryByText("Taille et contenu inconnus après cette étape.")).not.toBeInTheDocument();
});

test("modifier la règle efface le chemin, le fermer aussi", async () => {
  await setup();
  await run();
  await screen.findByText("Simulation : aucun fichier n'a été modifié.");
  await userEvent.type(screen.getByLabelText("Nom de la règle"), "!");
  expect(screen.queryByText("Simulation : aucun fichier n'a été modifié.")).not.toBeInTheDocument();
  expect(lit(/^Déplacer/)).toBeUndefined();
  await run();
  await userEvent.click(await screen.findByRole("button", { name: "Fermer le test" }));
  expect(lit(/^Déplacer/)).toBeUndefined();
});

test("renoncer au choix du fichier ne lance rien ; une erreur du test s'affiche", async () => {
  vi.mocked(open).mockResolvedValueOnce(null);
  await setup();
  await run();
  expect(mocked.simulateRule).not.toHaveBeenCalled();
  mocked.simulateRule.mockRejectedValue("Fichier introuvable.");
  await run();
  expect(await screen.findByText("Fichier introuvable.")).toBeInTheDocument();
});

test("le chemin avance étape par étape, sauf si les animations sont réduites", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  await setup();
  await run();
  await screen.findByText("Simulation : aucun fichier n'a été modifié.");
  expect(lit(/^Notifier/)).toBe("off");
  await waitFor(() => expect(lit(/^Notifier/)).toBe("on"), { timeout: 3000 });
});
