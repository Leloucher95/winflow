import { useCallback, useEffect, useRef } from "react";

/**
 * Calls `fn` now and every `ms` milliseconds while the window is visible; stops on unmount.
 * Returns a function that triggers an immediate refresh.
 */
export function usePolling(fn: () => void | Promise<void>, ms: number): () => void {
  const latest = useRef(fn);
  latest.current = fn;

  useEffect(() => {
    const tick = () => {
      if (!document.hidden) void latest.current();
    };
    tick();
    const timer = setInterval(tick, ms);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [ms]);

  return useCallback(() => void latest.current(), []);
}
