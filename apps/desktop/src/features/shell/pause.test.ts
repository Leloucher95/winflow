import { expect, test } from "vitest";
import { untilText } from "./pause";

const now = new Date(2026, 11, 24, 23, 40);

test("fin aujourd'hui : l'heure seule, sur 24 heures", () => {
  expect(untilText(new Date(2026, 11, 24, 23, 55).toISOString(), now)).toBe(" jusqu'à 23:55");
});

test("fin un autre jour : le jour aussi", () => {
  expect(untilText(new Date(2026, 11, 25, 0, 10).toISOString(), now)).toBe(" jusqu'au vendredi 25 décembre à 00:10");
});

test("sans fin prévue : rien", () => {
  expect(untilText(null, now)).toBe("");
});
