import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { expect, test } from "vitest";
import type { Case } from "../../bindings/Case";
import { newCase } from "../../lib/defaults";
import { BranchForm } from "./BranchForm";

let last: Case[];
function Harness({ initial = [newCase("c1", "Cas 1")] }: { initial?: Case[] }) {
  const [cases, setCases] = useState(initial);
  last = cases;
  return <BranchForm cases={cases} onChange={setCases} />;
}

const group = (name: string) => within(screen.getByRole("group", { name }));

test("ajouter, nommer, réordonner et retirer un cas", async () => {
  render(<Harness />);
  // The only case cannot go: without it there is no branch.
  expect(screen.queryByRole("button", { name: "Retirer le cas « Cas 1 »" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Ajouter un cas" }));
  const name = group("Cas 2").getByLabelText("Nom du cas");
  await userEvent.clear(name);
  await userEvent.type(name, "Factures");
  expect(last.map((c) => [c.id, c.label])).toEqual([["c1", "Cas 1"], ["c2", "Factures"]]);

  await userEvent.click(screen.getByRole("button", { name: "Monter « Factures »" }));
  expect(last.map((c) => c.id)).toEqual(["c2", "c1"]);
  expect(screen.getByRole("button", { name: "Monter « Factures »" })).toBeDisabled();

  await userEvent.click(screen.getByRole("button", { name: "Retirer le cas « Factures »" }));
  await userEvent.click(screen.getByRole("button", { name: "Ajouter un cas" }));
  // An id in use is never given again.
  expect(last.map((c) => c.id)).toEqual(["c1", "c2"]);
});

test("« n'est pas » inverse la condition", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("radio", { name: "n'est pas" }));
  expect(last[0].conditions[0].negate).toBe(true);
  expect(screen.getByLabelText("L'extension n'est pas")).toBeInTheDocument();
});

test("les extensions se tapent en étiquettes, ou d'un clic", async () => {
  render(<Harness />);
  const field = screen.getByLabelText("L'extension est");
  await userEvent.type(field, ".PDF,docx{Enter}txt");
  await userEvent.tab();
  expect(last[0].conditions[0].condition).toEqual({ type: "extension", anyOf: ["pdf", "docx", "txt"] });
  await userEvent.click(screen.getByRole("button", { name: "Retirer docx" }));
  await userEvent.click(screen.getByRole("button", { name: "Images" }));
  expect(last[0].conditions[0].condition).toEqual({
    type: "extension",
    anyOf: ["pdf", "txt", "jpg", "jpeg", "png", "gif", "webp", "heic"],
  });
  await userEvent.type(field, "{Backspace}");
  expect(last[0].conditions[0].condition).toMatchObject({ anyOf: expect.not.arrayContaining(["heic"]) });
});

test("plusieurs conditions : toutes ou au moins une ; Ko convertis en octets", async () => {
  render(<Harness />);
  expect(screen.queryByRole("radio", { name: "Au moins une" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Taille minimale" }));
  await userEvent.type(screen.getByLabelText("Taille minimale (Ko)"), "2");
  await userEvent.click(screen.getByRole("radio", { name: "Au moins une" }));
  expect(last[0].matchMode).toBe("any");
  expect(last[0].conditions[1]).toEqual({ negate: false, condition: { type: "sizeAtLeast", bytes: 2048 } });
  await userEvent.click(screen.getAllByRole("button", { name: "Retirer la condition" })[0]);
  expect(last[0].conditions).toHaveLength(1);
  // The remaining field keeps its own text.
  expect(screen.getByLabelText("Taille minimale (Ko)")).toHaveValue("2");
});

test("contenu d'une archive : que ces types, ou au moins un", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Contenu d'archive" }));
  await userEvent.type(screen.getByLabelText("Types de fichiers"), "JPG{Enter}");
  expect(last[0].conditions[1]).toEqual({ negate: false, condition: { type: "archiveContent", anyOf: ["jpg"], only: true } });
  expect(screen.getByText("Lit les .zip et .cbz. Toute autre archive compte comme « non ».")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("radio", { name: "Au moins un de ces types" }));
  await userEvent.click(screen.getByRole("radio", { name: "ne contient pas" }));
  expect(last[0].conditions[1]).toEqual({ negate: true, condition: { type: "archiveContent", anyOf: ["jpg"], only: false } });
  expect(screen.getByRole("group", { name: "L'archive ne contient pas" })).toBeInTheDocument();
});
