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
  expect(last.trigger).toEqual({ type: "atTime", time: "23:00", days: [], date: null, folder: null, recursive: false });
  expect(screen.getByLabelText("Heure")).toHaveValue("23:00");
  await choose("Quand le PC est inactif");
  expect(last.trigger).toEqual({ type: "idle", minutes: 15, maxNetworkKibPerS: 50, maxCpuPercent: 10 });
  expect(
    screen.getByText("Tant que cette règle est active, Winflow empêche la mise en veille automatique."),
  ).toBeInTheDocument();
  await choose("Quand un fichier apparaît");
  expect(last.trigger).toEqual({ type: "fileAppeared", folder: "", recursive: false });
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
