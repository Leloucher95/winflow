// What React Flow measures and jsdom lacks (https://reactflow.dev/learn/advanced-use/testing).
class ResizeObserverShim implements ResizeObserver {
  constructor(private callback: ResizeObserverCallback) {}
  observe(target: Element) {
    setTimeout(() => this.callback([{ target } as ResizeObserverEntry], this), 0);
  }
  unobserve() {}
  disconnect() {}
}

class DOMMatrixReadOnlyShim {
  m22: number;
  constructor(transform: string) {
    this.m22 = Number(/scale\(([\d.]+)\)/.exec(transform)?.[1] ?? 1);
  }
}

export function mockReactFlow() {
  globalThis.ResizeObserver = ResizeObserverShim;
  Object.assign(globalThis, { DOMMatrixReadOnly: DOMMatrixReadOnlyShim });
  Object.defineProperties(HTMLElement.prototype, {
    offsetHeight: { configurable: true, get: (): number => 60 },
    offsetWidth: { configurable: true, get: (): number => 200 },
  });
  Object.assign(SVGElement.prototype, { getBBox: () => ({ x: 0, y: 0, width: 0, height: 0 }) });
}
