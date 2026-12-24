import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useReducer } from "react";
import { expect, test, vi } from "vitest";
import type { Rule } from "../../bindings/Rule";
import { emptyRule } from "../../lib/rules";
import { ruleDraftReducer } from "../../lib/ruleDraft";
import { TriggerForm } from "./TriggerForm";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

let last: Rule;
function Harness() {
  const [rule, dispatch] = useReducer(ruleDraftReducer, emptyRule());
  last = rule;
  return <TriggerForm trigger={rule.trigger} onChange={(trigger) => dispatch({ type: "setTrigger", trigger })} />;
}

const choose = (name: string) => userEvent.click(screen.getByRole("radio", { name }));

test("les tuiles changent de formulaire avec les valeurs par défaut", async () => {
  render(<Harness />);
  expect(screen.getByRole("radio", { name: "Quand un fichier apparaît" })).toBeChecked();
  await choose("À une heure");
  expect(last.trigger).toEqual({ type: "atTime", time: "23:00", days: [], date: null, folders: [], recursive: false });
  expect(screen.getByLabelText("Heure")).toHaveValue("23:00");
  await choose("Quand le PC est inactif");
  expect(last.trigger).toEqual({ type: "idle", minutes: 15, maxNetworkKibPerS: 50, maxCpuPercent: 10 });
  expect(
    screen.getByText("Tant que cette règle est active, Winflow empêche la mise en veille automatique."),
  ).toBeInTheDocument();
  await choose("Quand un fichier apparaît");
  expect(last.trigger).toEqual({ type: "fileAppeared", folders: [""], recursive: false, changes: false, replace: false });
});

test("les jours se cochent dans l'ordre de la semaine", async () => {
  render(<Harness />);
  await choose("À une heure");
  await userEvent.click(screen.getByRole("button", { name: "Mercredi" }));
  await userEvent.click(screen.getByRole("button", { name: "Lundi" }));
  expect(last.trigger).toMatchObject({ days: ["mon", "wed"] });
  await userEvent.click(screen.getByRole("button", { name: "Lundi" }));
  expect(last.trigger).toMatchObject({ days: ["wed"] });
});

test("champs optionnels vides → null", async () => {
  render(<Harness />);
  await choose("Quand le PC est inactif");
  await userEvent.clear(screen.getByLabelText("Réseau maximal (Kio/s)"));
  await userEvent.clear(screen.getByLabelText("Processeur maximal (%)"));
  expect(last.trigger).toMatchObject({ maxNetworkKibPerS: null, maxCpuPercent: null });
});

test("plusieurs dossiers : ajouter, remplir, retirer ; le dernier ne se retire pas", async () => {
  render(<Harness />);
  await userEvent.type(screen.getByLabelText("Quand un fichier apparaît dans"), "C:\\a");
  expect(screen.queryByRole("button", { name: /^Retirer/ })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Ajouter un dossier" }));
  await userEvent.type(screen.getByLabelText("Dossier 2"), "D:\\b");
  expect(last.trigger).toMatchObject({ folders: ["C:\\a", "D:\\b"] });
  await userEvent.click(screen.getByRole("button", { name: "Retirer « C:\\a »" }));
  expect(last.trigger).toMatchObject({ folders: ["D:\\b"] });
  expect(screen.getByLabelText("Quand un fichier apparaît dans")).toHaveValue("D:\\b");
  expect(screen.queryByRole("button", { name: /^Retirer/ })).not.toBeInTheDocument();
});

test("à une heure, le dossier est facultatif : il s'ajoute et se retire", async () => {
  render(<Harness />);
  await choose("À une heure");
  expect(screen.queryByRole("checkbox", { name: "Inclure les sous-dossiers" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Ajouter un dossier" }));
  await userEvent.type(screen.getByLabelText("Dossier"), "C:\\a");
  await userEvent.click(screen.getByRole("checkbox", { name: "Inclure les sous-dossiers" }));
  expect(last.trigger).toMatchObject({ folders: ["C:\\a"], recursive: true });
  await userEvent.click(screen.getByRole("button", { name: "Retirer « C:\\a »" }));
  expect(last.trigger).toMatchObject({ folders: [] });
});

test("fichier modifié : remplacer est coché d'office, et ne survit pas sans lui", async () => {
  render(<Harness />);
  const changes = screen.getByRole("checkbox", { name: "Aussi quand un fichier déjà là est modifié" });
  const replace = () => screen.queryByRole("checkbox", { name: "Remplacer ce que la règle avait produit la fois d'avant" });
  expect(replace()).not.toBeInTheDocument();
  await userEvent.click(changes);
  expect(last.trigger).toMatchObject({ changes: true, replace: true });
  await userEvent.click(replace()!);
  expect(last.trigger).toMatchObject({ changes: true, replace: false });
  await userEvent.click(replace()!);
  await userEvent.click(changes);
  expect(last.trigger).toMatchObject({ changes: false, replace: false });
  expect(replace()).not.toBeInTheDocument();
});
