import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useReducer } from "react";
import { expect, test, vi } from "vitest";
import type { Rule } from "../../bindings/Rule";
import { emptyRule } from "../../lib/rules";
import { ruleDraftReducer } from "../../lib/ruleDraft";
import { TriggerSection } from "./TriggerSection";

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

let last: Rule;
function Harness() {
  const [rule, dispatch] = useReducer(ruleDraftReducer, emptyRule());
  last = rule;
  return <TriggerSection trigger={rule.trigger} dispatch={dispatch} />;
}

test("le sélecteur change de formulaire avec les valeurs par défaut", async () => {
  const user = userEvent.setup();
  render(<Harness />);
  const select = screen.getByLabelText("Déclencheur");
  await user.selectOptions(select, "À une heure");
  expect(last.trigger).toEqual({ type: "atTime", time: "23:00", days: [], date: null, folder: null, recursive: false });
  expect(screen.getByLabelText("Heure")).toHaveValue("23:00");
  await user.selectOptions(select, "Quand le PC est inactif");
  expect(last.trigger).toEqual({ type: "idle", minutes: 15, maxNetworkKibPerS: 50, maxCpuPercent: 10 });
  expect(
    screen.getByText("Tant que cette règle est active, Winflow empêche la mise en veille automatique."),
  ).toBeInTheDocument();
  await user.selectOptions(select, "Quand un fichier apparaît");
  expect(last.trigger.type).toBe("fileAppeared");
});

test("les jours se cochent dans l'ordre de la semaine", async () => {
  const user = userEvent.setup();
  render(<Harness />);
  await user.selectOptions(screen.getByLabelText("Déclencheur"), "À une heure");
  await user.click(screen.getByRole("button", { name: "Mercredi" }));
  await user.click(screen.getByRole("button", { name: "Lundi" }));
  expect(last.trigger).toMatchObject({ days: ["mon", "wed"] });
  await user.click(screen.getByRole("button", { name: "Lundi" }));
  expect(last.trigger).toMatchObject({ days: ["wed"] });
});

test("champs optionnels vides → null", async () => {
  const user = userEvent.setup();
  render(<Harness />);
  await user.selectOptions(screen.getByLabelText("Déclencheur"), "Quand le PC est inactif");
  await user.clear(screen.getByLabelText("Réseau maximal (Kio/s)"));
  await user.clear(screen.getByLabelText("Processeur maximal (%)"));
  expect(last.trigger).toMatchObject({ maxNetworkKibPerS: null, maxCpuPercent: null });
});
