import { expect, test } from "vitest";
import { line, notify, ruleWith } from "../test/flows";
import { duplicateRule } from "./rules";

const named = (name: string) => ruleWith(line(notify), { id: 1, name, enabled: false });

test("la copie a tout de la règle, sauf son identité et son nom", () => {
  const rule = named("Photos");
  expect(duplicateRule(rule, [rule])).toEqual({ ...rule, id: null, name: "Photos (copie)" });
});

test.each([
  ["Photos", ["Photos", "Photos (copie)"], "Photos (copie 2)"],
  ["Photos", ["Photos", "Photos (copie)", "Photos (copie 2)"], "Photos (copie 3)"],
  ["Photos (copie)", ["Photos", "Photos (copie)"], "Photos (copie 2)"],
  ["Photos (copie 2)", ["Photos (copie)", "Photos (copie 2)"], "Photos (copie 3)"],
  ["Photos (2025)", ["Photos (2025)"], "Photos (2025) (copie)"],
])("dupliquer « %s » parmi %j donne « %s »", (name, names, expected) => {
  expect(duplicateRule(named(name), names.map(named)).name).toBe(expected);
});
