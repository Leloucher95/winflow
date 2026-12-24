import { expect, test } from "vitest";
import type { Case } from "../bindings/Case";
import type { Condition } from "../bindings/Condition";
import { ext, line, ruleWith, watch } from "../test/flows";
import type { Trigger } from "../bindings/Trigger";
import { caseBrief, lookOf } from "./kinds";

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
  expect(of({ type: "archiveContent", anyOf: ["jpg", "png"], only: true })).toEqual(["que des .jpg, .png", "pas que des .jpg, .png"]);
  expect(of({ type: "archiveContent", anyOf: ["exe"], only: false })).toEqual(["avec un .exe", "sans .exe"]);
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

test("le déclencheur dit où il regarde, et s'il suit aussi les modifications", () => {
  const look = (trigger: Trigger) => {
    const { title, detail } = lookOf(ruleWith(line(), { trigger }), "trigger");
    return [title, detail];
  };
  expect(look(watch(""))).toEqual(["Fichier arrivé", ""]);
  expect(look(watch("C:\\Téléchargements"))).toEqual(["Fichier arrivé", "dans Téléchargements"]);
  expect(look(watch("C:\\Téléchargements", "D:\\a"))[1]).toBe("dans Téléchargements et 1 autre");
  expect(look(watch("C:\\Téléchargements", "D:\\a", "", "D:\\b"))[1]).toBe("dans Téléchargements et 2 autres");
  expect(look({ ...watch("C:\\in"), changes: true } as Trigger)[0]).toBe("Fichier arrivé ou modifié");
});

test("à une heure : la liste des dossiers, s'il y en a", () => {
  const at = (folders: string[]) =>
    lookOf(ruleWith(line(), { trigger: { type: "atTime", time: "23:00", days: [], date: null, folders, recursive: false } }), "trigger").detail;
  expect(at([])).toBe("Chaque jour à 23:00");
  expect(at([""])).toBe("Chaque jour à 23:00");
  expect(at(["C:\\in", "D:\\a"])).toBe("Chaque jour à 23:00 · C:\\in, D:\\a");
});
