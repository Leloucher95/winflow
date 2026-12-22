import { act, renderHook } from "@testing-library/react";
import { expect, test } from "vitest";
import { useUndoable } from "./undoable";

type A = { type: "set"; field: "a" | "b"; value: number } | { type: "noop" };
type S = { a: number; b: number };
const reducer = (s: S, x: A): S => (x.type === "noop" ? s : { ...s, [x.field]: x.value });
const key = (x: A) => (x.type === "set" ? x.field : null);

function setup() {
  const { result } = renderHook(() => useUndoable(reducer, { a: 0, b: 0 }, key));
  return { get: () => result.current, set: (field: "a" | "b", value: number) => act(() => result.current.dispatch({ type: "set", field, value })), result };
}

test("des réglages consécutifs du même champ s'annulent en une fois", () => {
  const h = setup();
  h.set("a", 1);
  h.set("a", 12);
  h.set("b", 5);
  act(() => h.get().undo());
  expect(h.get().state).toEqual({ a: 12, b: 0 });
  act(() => h.get().undo());
  expect(h.get().state).toEqual({ a: 0, b: 0 });
  act(() => h.get().undo());
  expect(h.get().state).toEqual({ a: 0, b: 0 });
  act(() => h.get().redo());
  act(() => h.get().redo());
  expect(h.get().state).toEqual({ a: 12, b: 5 });
});

test("un nouveau changement efface ce qui pouvait être rétabli, et ne se mélange pas au précédent", () => {
  const h = setup();
  h.set("a", 1);
  h.set("b", 1);
  act(() => h.get().undo());
  h.set("a", 2);
  act(() => h.get().redo());
  expect(h.get().state).toEqual({ a: 2, b: 0 });
  act(() => h.get().undo());
  expect(h.get().state).toEqual({ a: 1, b: 0 });
});

test("modifié : non au départ, ni après avoir tout annulé, ni pour une action sans effet", () => {
  const h = setup();
  expect(h.get().dirty).toBe(false);
  act(() => h.get().dispatch({ type: "noop" }));
  expect(h.get().dirty).toBe(false);
  h.set("a", 1);
  expect(h.get().dirty).toBe(true);
  act(() => h.get().undo());
  expect(h.get().dirty).toBe(false);
});
