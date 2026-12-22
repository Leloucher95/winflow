import { render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { line, move, notify, ruleWith, tri } from "../../test/flows";
import { MiniFlow } from "./MiniFlow";

const name = () => screen.getByRole("img").getAttribute("aria-label");
const icons = () => screen.getByRole("img").querySelectorAll("svg").length;

test("une ligne", () => {
  render(<MiniFlow rule={ruleWith(line(move("C:\\a"), notify))} />);
  expect(name()).toBe("Fichier arrivé, déplacer, notifier");
  expect(icons()).toBe(3);
});

test("un embranchement montre ses chemins et suit le premier relié", () => {
  render(<MiniFlow rule={ruleWith(tri())} />);
  expect(name()).toBe("Fichier arrivé, embranchement à 3 chemins, déplacer, notifier");
  expect(screen.getByText("3 chemins")).toBeInTheDocument();
});

test("un long flux est coupé, en disant combien il en reste", () => {
  render(<MiniFlow rule={ruleWith(line(...Array.from({ length: 10 }, () => notify)))} />);
  expect(icons()).toBe(7);
  expect(screen.getByText("+4")).toBeInTheDocument();
});

test("un déclencheur seul", () => {
  render(<MiniFlow rule={ruleWith(line())} />);
  expect(name()).toBe("Fichier arrivé");
});
