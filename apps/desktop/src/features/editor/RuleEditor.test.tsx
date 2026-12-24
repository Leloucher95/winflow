import { act as wait, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { Rule } from "../../bindings/Rule";
import { line, move, notify, ruleWith, tri, watch } from "../../test/flows";
import { RuleEditor } from "./RuleEditor";

vi.mock("../../api", () => ({
  saveRule: vi.fn(),
  previewTemplate: vi.fn(),
  converterName: vi.fn(),
  simulateRule: vi.fn(),
  onWindowClose: vi.fn(async () => () => {}),
  closeWindow: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const mocked = vi.mocked(api);
const onDone = vi.fn();
const onCancel = vi.fn();

beforeEach(() => {
  mocked.converterName.mockResolvedValue("Word");
  mocked.previewTemplate.mockResolvedValue("x.pdf");
  mocked.saveRule.mockImplementation(async (rule: Rule) => ({ ...rule, id: 1 }));
});
afterEach(() => vi.clearAllMocks());

async function setup(initial?: Rule) {
  render(<RuleEditor initial={initial} onDone={onDone} onCancel={onCancel} />);
  // React Flow draws the links once it has measured the steps.
  await wait(() => new Promise((done) => setTimeout(done, 20)));
}

const click = (name: string | RegExp) => userEvent.click(screen.getByRole("button", { name }));
const saved = () => mocked.saveRule.mock.calls[0][0];
/** A step on the canvas. */
const step = (name: RegExp) => within(screen.getByTestId("canvas")).getByRole("group", { name });
const steps = () => within(screen.getByTestId("canvas")).getAllByRole("group").length;

test("une nouvelle règle commence par le choix du déclencheur", async () => {
  await setup();
  expect(steps()).toBe(1);
  expect(screen.getByRole("radio", { name: "Quand un fichier apparaît" })).toBeChecked();
});

test("créer une règle simple sans tirer un seul lien", async () => {
  await setup();
  await userEvent.type(screen.getByLabelText("Nom de la règle"), "Factures");
  await userEvent.type(screen.getByLabelText("Quand un fichier apparaît dans"), "C:\\Entree");
  await click("Ajouter une étape après « Fichier arrivé »");
  await click("Déplacer vers");
  await userEvent.type(screen.getByLabelText("Destination"), "C:\\Classes");
  await click("Enregistrer");
  await waitFor(() => expect(onDone).toHaveBeenCalled());
  expect(saved()).toEqual(
    ruleWith(line(move("C:\\Classes")), {
      name: "Factures",
      trigger: watch("C:\\Entree"),
    }),
  );
});

test("« + » sur un lien insère l'étape entre les deux", async () => {
  await setup(ruleWith(line(move("C:\\a"), notify)));
  await click("Insérer une étape entre « Déplacer » et « Notifier »");
  await click("Convertir en PDF");
  await click("Enregistrer");
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalled());
  const { edges } = saved().flow;
  expect(edges).toContainEqual({ from: "n1", port: "out", to: "n3" });
  expect(edges).toContainEqual({ from: "n3", port: "out", to: "n2" });
});

test("« + » sur la sortie d'un cas", async () => {
  await setup(ruleWith(tri()));
  await click("Ajouter une étape pour « Sinon »");
  await click("Déplacer vers");
  await userEvent.type(screen.getByLabelText("Destination"), "C:\\Reste");
  await click("Enregistrer");
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalled());
  expect(saved().flow.edges).toContainEqual({ from: "n1", port: "else", to: "n5" });
});

test("une règle rouverte et enregistrée sans rien toucher est la même", async () => {
  const rule = ruleWith(tri(), { id: 7 });
  await setup(rule);
  await click("Enregistrer");
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalledWith(rule));
});

test("sans nom : message, champ ciblé, et rien d'enregistré", async () => {
  await setup(ruleWith(line(move("C:\\a")), { name: "" }));
  await click("Enregistrer");
  expect(screen.getByText("Le nom de la règle est obligatoire.")).toBeInTheDocument();
  expect(screen.getByLabelText("Nom de la règle")).toHaveFocus();
  expect(mocked.saveRule).not.toHaveBeenCalled();
});

test("une étape fautive porte une pastille, et son message y mène", async () => {
  await setup(ruleWith(line(move("relatif"), notify)));
  expect(step(/^Déplacer/)).not.toHaveAccessibleName(/à corriger/);
  await click("Enregistrer");
  expect(step(/^Déplacer/)).toHaveAccessibleName(/à corriger/);
  await click("La destination doit être un chemin absolu.");
  const field = screen.getByLabelText("Destination");
  await userEvent.clear(field);
  await userEvent.type(field, "C:\\a");
  // Fixed: the badge goes without saving again.
  expect(step(/^Déplacer/)).not.toHaveAccessibleName(/à corriger/);
});

test("Suppr retire l'étape choisie, Ctrl+Z la rend, Ctrl+Y la retire", async () => {
  await setup(ruleWith(line(move("C:\\a"), notify)));
  fireEvent.click(step(/^Notifier/));
  await userEvent.keyboard("{Delete}");
  expect(steps()).toBe(2);
  await userEvent.keyboard("{Control>}z{/Control}");
  expect(steps()).toBe(3);
  await userEvent.keyboard("{Control>}y{/Control}");
  expect(steps()).toBe(2);
});

test("Suppr et Ctrl+Z dans un champ ne touchent jamais au flux", async () => {
  await setup(ruleWith(line(move("C:\\a"), notify)));
  await click("Insérer une étape entre « Déplacer » et « Notifier »");
  await click("Déplacer vers");
  // One key at a time: an undo would hide what a deletion did.
  await userEvent.type(screen.getByLabelText("Destination"), "C:\\b{Delete}");
  expect(steps()).toBe(4);
  await userEvent.type(screen.getByLabelText("Destination"), "{Control>}z{/Control}");
  expect(step(/vers b/)).toBeInTheDocument();
});

test("le déclencheur ne se supprime pas", async () => {
  await setup(ruleWith(line(notify)));
  fireEvent.click(step(/^Fichier arrivé/));
  await userEvent.keyboard("{Delete}");
  expect(steps()).toBe(2);
});

test("Suppr sur un bouton du panneau ne supprime pas l'étape", async () => {
  await setup(ruleWith(tri()));
  fireEvent.click(step(/^Embranchement/));
  screen.getByRole("button", { name: "Retirer jpg" }).focus();
  await userEvent.keyboard("{Delete}");
  expect(steps()).toBe(5);
});

test("fermer la fenêtre avec des changements demande confirmation", async () => {
  await setup(ruleWith(line(notify)));
  expect(mocked.onWindowClose).not.toHaveBeenCalled(); // nothing to lose: the window just closes
  await userEvent.type(screen.getByLabelText("Nom de la règle"), "!");
  const reload = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(reload);
  expect(reload.defaultPrevented).toBe(true);
  await wait(async () => mocked.onWindowClose.mock.lastCall![0]());
  expect(await screen.findByText("Quitter sans enregistrer ?")).toBeInTheDocument();
  await click("Quitter");
  expect(mocked.closeWindow).toHaveBeenCalledOnce();
  expect(onCancel).not.toHaveBeenCalled();
});

test("quitter avec des changements demande confirmation", async () => {
  await setup(ruleWith(line(notify)));
  await userEvent.type(screen.getByLabelText("Nom de la règle"), "!");
  await click("Retour aux règles");
  expect(await screen.findByText("Quitter sans enregistrer ?")).toBeInTheDocument();
  expect(onCancel).not.toHaveBeenCalled();
  await click("Continuer l'édition");
  await waitFor(() => expect(screen.queryByText("Quitter sans enregistrer ?")).not.toBeInTheDocument());
  await click("Retour aux règles");
  await userEvent.click(await screen.findByRole("button", { name: "Quitter" }));
  expect(onCancel).toHaveBeenCalledOnce();
});

test("quitter sans changement est immédiat", async () => {
  await setup(ruleWith(line(notify)));
  fireEvent.click(step(/^Notifier/)); // looking is not changing
  await click("Retour aux règles");
  expect(onCancel).toHaveBeenCalledOnce();
});

test("un refus de l'enregistrement laisse l'éditeur ouvert, avec chaque message", async () => {
  mocked.saveRule.mockRejectedValue("Gabarit invalide : jeton inconnu « x »\nMotif invalide : [");
  await setup(ruleWith(line(notify)));
  await click("Enregistrer");
  expect(await screen.findByText("Gabarit invalide : jeton inconnu « x »")).toBeInTheDocument();
  expect(screen.getByText("Motif invalide : [")).toBeInTheDocument();
  expect(onDone).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Enregistrer" })).toBeEnabled();
});

test("déplacer enregistre toutes les positions, « Ranger » les oublie", async () => {
  await setup(ruleWith(line(notify)));
  const node = step(/^Notifier/);
  fireEvent.click(node);
  node.focus();
  await userEvent.keyboard("{ArrowDown}");
  await click("Enregistrer");
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalledTimes(1));
  expect(saved().flow.nodes[0].position).not.toBeNull();
  expect(saved().flow.triggerPosition).not.toBeNull();
  await click("Ranger");
  await click("Enregistrer");
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalledTimes(2));
  const { flow } = mocked.saveRule.mock.calls[1][0];
  expect([flow.triggerPosition, flow.nodes[0].position]).toEqual([null, null]);
});

test("règle sans dossier : l'embranchement est refusé dans la bibliothèque", async () => {
  await setup();
  await userEvent.click(screen.getByRole("radio", { name: "Quand le PC est inactif" }));
  await click("Ajouter une étape après « PC inactif »");
  expect(screen.getByRole("button", { name: /^Embranchement/ })).toHaveAttribute("aria-disabled", "true");
});

test("un embranchement dit ce que chaque cas attend, sans l'ouvrir", async () => {
  await setup(ruleWith(tri()));
  const node = within(step(/^Embranchement/));
  expect(node.getByText(".jpg")).toBeInTheDocument();
  expect(node.getByText("contient « facture »")).toBeInTheDocument();
  expect(node.getByText("tout le reste")).toBeInTheDocument();
});

test("ajouter un dossier et le remplir s'annulent l'un après l'autre", async () => {
  await setup(ruleWith(line(notify)));
  fireEvent.click(step(/^Fichier arrivé/));
  await click("Ajouter un dossier");
  await userEvent.type(screen.getByLabelText("Dossier 2"), "D:\\b");
  await click("Retirer « C:\\in »");
  await userEvent.type(screen.getByLabelText("Quand un fichier apparaît dans"), "c");
  (document.activeElement as HTMLElement).blur();
  const folders = () => screen.getAllByPlaceholderText("C:\\…").map((f) => (f as HTMLInputElement).value);
  const seen = [folders()];
  for (let i = 0; i < 4; i++) {
    await userEvent.keyboard("{Control>}z{/Control}");
    seen.push(folders());
  }
  expect(seen).toEqual([["D:\\bc"], ["D:\\b"], ["C:\\in", "D:\\b"], ["C:\\in", ""], ["C:\\in"]]);
});

test("une copie non enregistrée : la quitter ne demande rien, l'enregistrer crée une règle", async () => {
  const copy = ruleWith(tri(), { id: null, name: "Tri (copie)" });
  await setup(copy);
  await click("Retour aux règles");
  expect(onCancel).toHaveBeenCalledOnce();
  await click("Enregistrer");
  await waitFor(() => expect(mocked.saveRule).toHaveBeenCalledWith(copy));
});
