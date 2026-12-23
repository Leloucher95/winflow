import { expect, test } from "vitest";
import type { Case } from "../bindings/Case";
import type { Condition } from "../bindings/Condition";
import { ext } from "../test/flows";
import { caseBrief } from "./kinds";

const brief = (conditions: Condition[], over: { negate?: boolean; matchMode?: Case["matchMode"] } = {}) =>
  caseBrief({
    id: "c1",
    label: "Cas",
    matchMode: over.matchMode ?? "all",
    conditions: conditions.map((condition) => ({ negate: over.negate ?? false, condition })),
  });
const named: Condition = { type: "nameContains", text: "facture", caseSensitive: false };

test("chaque condition en quelques mots, et son contraire", () => {
  const of = (c: Condition) => [brief([c]), brief([c], { negate: true })];
  expect(of(ext("zip"))).toEqual([".zip", "sauf .zip"]);
  expect(of(ext("jpg", "png"))).toEqual([".jpg, .png", "sauf .jpg, .png"]);
  expect(of(named)).toEqual(["contient « facture »", "sans « facture »"]);
  expect(of({ type: "nameGlob", pattern: "IMG_*" })).toEqual(["IMG_*", "sauf IMG_*"]);
  expect(of({ type: "sizeAtLeast", bytes: 10 * 1024 * 1024 })).toEqual(["≥ 10 Mo", "< 10 Mo"]);
  expect(of({ type: "sizeAtMost", bytes: 1536 })).toEqual(["≤ 1,5 Ko", "> 1,5 Ko"]);
});

test("plusieurs conditions", () => {
  expect(brief([ext("pdf"), named])).toBe(".pdf et contient « facture »");
  expect(brief([ext("pdf"), named], { matchMode: "any" })).toBe(".pdf ou contient « facture »");
});

test("rien de réglé, ou pas tout", () => {
  expect(brief([ext()])).toBe("à régler");
  expect(brief([])).toBe("à régler");
  expect(brief([ext("pdf"), { ...named, text: "" }])).toBe(".pdf et à régler");
});
