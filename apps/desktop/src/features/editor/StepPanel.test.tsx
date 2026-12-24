import { act as wait, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useReducer, useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as api from "../../api";
import type { Action } from "../../bindings/Action";
import type { Rule } from "../../bindings/Rule";
import { target } from "../../lib/flow";
import { ACTION_KINDS, SCRIPT_WARNING } from "../../lib/kinds";
import { ruleDraftReducer } from "../../lib/ruleDraft";
import { validateRule } from "../../lib/validate";
import { line, ruleWith, tri } from "../../test/flows";
import { NO_CONVERTER, StepPanel } from "./StepPanel";

vi.mock("../../api", () => ({ previewTemplate: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

beforeEach(() => void vi.mocked(api.previewTemplate).mockResolvedValue("2026-03-05_scan.pdf"));
afterEach(() => void vi.useRealTimers());

let last: Rule;
function Harness({ rule: initial, id, hasConverter = true }: { rule: Rule; id: string; hasConverter?: boolean | null }) {
  const [rule, dispatch] = useReducer(ruleDraftReducer, initial);
  const [selected, setSelected] = useState(id);
  last = rule;
  return (
    <StepPanel
      rule={rule}
      selected={selected}
      problems={validateRule(rule).filter((p) => p.nodeId === selected)}
      hasConverter={hasConverter}
      dispatch={dispatch}
      onSelect={setSelected}
      onDelete={() => dispatch({ type: "remove", id: selected })}
    />
  );
}

const one = (action: Action) => ruleWith(line(action));

test("le panneau règle l'étape choisie et montre ses problèmes", async () => {
  render(<Harness rule={one({ type: "move", destination: "" })} id="n1" />);
  expect(screen.getByRole("alert")).toHaveTextContent("La destination doit être un chemin absolu.");
  await userEvent.type(screen.getByLabelText("Destination"), "C:\\Classes");
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  expect(last.flow.nodes[0].kind).toEqual({ type: "action", action: { type: "move", destination: "C:\\Classes" } });
});

test("avertissement du script, convertisseur absent, aperçu du renommage", async () => {
  const { unmount } = render(<Harness rule={one({ type: "runScript", script: "x", timeoutSecs: 60 })} id="n1" />);
  expect(screen.getByRole("note")).toHaveTextContent(SCRIPT_WARNING);
  unmount();

  const pdf = one({ type: "convertToPdf", keepSource: true });
  const second = render(<Harness rule={pdf} id="n1" hasConverter={false} />);
  expect(screen.getByText(NO_CONVERTER)).toBeInTheDocument();
  second.unmount();
  const unknown = render(<Harness rule={pdf} id="n1" hasConverter={null} />);
  expect(screen.queryByText(NO_CONVERTER)).not.toBeInTheDocument();
  unknown.unmount();

  vi.useFakeTimers({ shouldAdvanceTime: true });
  render(<Harness rule={one({ type: "rename", template: "{date}_{name}" })} id="n1" />);
  await wait(async () => void vi.advanceTimersByTime(300));
  expect(await screen.findByText("Aperçu : 2026-03-05_scan.pdf")).toBeInTheDocument();
});

test("changer la destination d'une sortie, au clavier", async () => {
  render(<Harness rule={ruleWith(tri())} id="n1" />);
  const outputs = within(screen.getByRole("region", { name: "Sorties" }));
  outputs.getByRole("button", { name: "Changer la suite de « Sinon »" }).focus();
  await userEvent.keyboard("{Enter}");
  outputs.getByRole("button", { name: /^Notifier/ }).focus();
  await userEvent.keyboard("{Enter}");
  expect(target(last.flow, "n1", "else")).toBe("n4");
  await userEvent.click(outputs.getByRole("button", { name: "Changer la suite de « Sinon »" }));
  await userEvent.click(outputs.getByRole("button", { name: "Rien" }));
  expect(target(last.flow, "n1", "else")).toBeNull();
});

test("une destination qui ferait une boucle n'est pas proposée", async () => {
  render(<Harness rule={ruleWith(tri())} id="n4" />);
  await userEvent.click(screen.getByRole("button", { name: "Changer la suite" }));
  const outputs = within(screen.getByRole("region", { name: "Sorties" }));
  expect(outputs.getAllByRole("button").map((b) => b.textContent)).toEqual(["Changer", "Rien"]);
});

test("cliquer sur la suite l'ouvre, le déclencheur ne se supprime pas", async () => {
  render(<Harness rule={ruleWith(tri())} id="trigger" />);
  expect(screen.queryByRole("button", { name: "Supprimer l'étape" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: /^Embranchement/ }));
  expect(screen.getAllByLabelText("Nom du cas")).toHaveLength(2);
  expect(screen.getByRole("button", { name: "Supprimer l'étape" })).toBeInTheDocument();
});

test("décompresser et compresser disent comment le chemin continue", async () => {
  const { unmount } = render(<Harness rule={one({ type: "extract" })} id="n1" />);
  expect(screen.getByText(/Le chemin continue avec l'archive\.$/)).toBeInTheDocument();
  unmount();
  render(<Harness rule={one(ACTION_KINDS.compress.create())} id="n1" />);
  expect(screen.getByText(/Le chemin continue avec le \.zip\.$/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("checkbox", { name: "Conserver l'original" }));
  expect(last.flow.nodes[0].kind).toEqual({ type: "action", action: { type: "compress", keepSource: false } });
});

test("aucun menu déroulant dans les formulaires", () => {
  for (const kind of Object.values(ACTION_KINDS)) {
    const { unmount } = render(<Harness rule={one(kind.create())} id="n1" />);
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
    unmount();
  }
});
