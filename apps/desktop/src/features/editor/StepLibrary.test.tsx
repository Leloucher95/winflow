import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test, vi } from "vitest";
import { StepLibrary } from "./StepLibrary";

function setup(over: Partial<Parameters<typeof StepLibrary>[0]> = {}) {
  const onPick = vi.fn();
  render(<StepLibrary system={false} hasNext={false} hasPower={false} onPick={onPick} {...over} />);
  return onPick;
}

const power = /^Éteindre \/ redémarrer \/ veille/;

test("choisir une tuile donne son type", async () => {
  const onPick = setup();
  await userEvent.click(screen.getByRole("button", { name: "Déplacer vers" }));
  await userEvent.click(screen.getByRole("button", { name: "Embranchement" }));
  expect(onPick.mock.calls).toEqual([["move"], ["branch"]]);
});

test.each([
  ["règle sans dossier", { system: true }, /^Déplacer vers/, "Demande un dossier"],
  ["règle sans dossier", { system: true }, /^Embranchement/, "Demande un dossier"],
  ["devant une étape", { hasNext: true }, power, "Doit être la dernière étape"],
  ["déjà présente", { hasPower: true }, power, "Déjà dans cette règle"],
])("%s : la tuile reste visible, avec sa raison, et ne fait rien", async (_, over, name, reason) => {
  const onPick = setup(over);
  const tile = screen.getByRole("button", { name });
  expect(tile).toHaveAttribute("aria-disabled", "true");
  expect(tile).toHaveTextContent(reason);
  await userEvent.click(tile);
  expect(onPick).not.toHaveBeenCalled();
});

test("une règle sans dossier peut lancer un script ou éteindre", async () => {
  const onPick = setup({ system: true });
  await userEvent.click(screen.getByRole("button", { name: "Exécuter un script" }));
  await userEvent.click(screen.getByRole("button", { name: power }));
  expect(onPick).toHaveBeenCalledTimes(2);
});
