import { useCallback, useReducer, type Dispatch } from "react";

type History<S> = { past: S[]; present: S; future: S[]; key: string | null };
type Step<A> = { type: "do"; action: A } | { type: "undo" } | { type: "redo" };

/**
 * `reducer` with undo and redo. Consecutive actions with the same non-null `mergeKey` (typing in one field) are
 * undone together. `initial` is only read on the first render.
 */
export function useUndoable<S, A>(reducer: (state: S, action: A) => S, initial: S, mergeKey: (action: A) => string | null) {
  const [history, send] = useReducer(
    (h: History<S>, step: Step<A>): History<S> => {
      if (step.type === "undo") {
        if (h.past.length === 0) return h;
        return { past: h.past.slice(0, -1), present: h.past[h.past.length - 1], future: [h.present, ...h.future], key: null };
      }
      if (step.type === "redo") {
        if (h.future.length === 0) return h;
        return { past: [...h.past, h.present], present: h.future[0], future: h.future.slice(1), key: null };
      }
      const present = reducer(h.present, step.action);
      if (present === h.present) return h;
      const key = mergeKey(step.action);
      const merged = key !== null && key === h.key;
      return { past: merged ? h.past : [...h.past, h.present], present, future: [], key };
    },
    { past: [], present: initial, future: [], key: null },
  );
  const dispatch: Dispatch<A> = useCallback((action) => send({ type: "do", action }), []);
  return {
    state: history.present,
    dispatch,
    undo: useCallback(() => send({ type: "undo" }), []),
    redo: useCallback(() => send({ type: "redo" }), []),
    /** Something would be lost by leaving. */
    dirty: history.past.length > 0,
  };
}
