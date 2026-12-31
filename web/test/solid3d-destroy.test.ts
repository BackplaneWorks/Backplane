import { describe, expect, test } from "bun:test";
import { Solid3DViewer } from "../src/viewers/solid3d";

describe("Solid3DViewer releases its WebGL2 context on destroy", () => {
  test("50 create/destroy cycles release all 50 WebGL2 contexts and zero canvas backing dimensions", () => {
    let created = 0;
    let lost = 0;
    const canvases: Array<{ width: number; height: number }> = [];

    const prev = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      ResizeObserver: (globalThis as any).ResizeObserver,
      requestAnimationFrame: (globalThis as any).requestAnimationFrame,
      cancelAnimationFrame: (globalThis as any).cancelAnimationFrame,
      Worker: (globalThis as any).Worker,
    };

    try {
      const makeGl = () => ({
        VERTEX_SHADER: 1,
        FRAGMENT_SHADER: 2,
        COMPILE_STATUS: 3,
        LINK_STATUS: 4,
        DEPTH_TEST: 5,
        SRC_ALPHA: 6,
        ONE_MINUS_SRC_ALPHA: 7,
        createShader: () => ({}),
        shaderSource: () => {},
        compileShader: () => {},
        getShaderParameter: () => true,
        createProgram: () => ({}),
        attachShader: () => {},
        linkProgram: () => {},
        getProgramParameter: () => true,
        deleteShader: () => {},
        createVertexArray: () => ({}),
        getUniformLocation: () => ({}),
        enable: () => {},
        blendFunc: () => {},
        deleteVertexArray: () => {},
        deleteProgram: () => {},
        deleteBuffer: () => {},
        getExtension: (name: string) =>
          name === "WEBGL_lose_context" ? { loseContext: () => { lost++; } } : null,
      });

      const makeEl = (tag: string) => {
        const el: any = {
          tagName: tag.toUpperCase(),
          style: {},
          width: 300,
          height: 150,
          children: [] as any[],
          appendChild(c: any) { this.children.push(c); return c; },
          addEventListener() {},
          removeEventListener() {},
          remove() {},
          getContext(type: string) {
            if (type === "webgl2") { created++; return makeGl(); }
            return null;
          },
        };
        if (tag === "canvas") canvases.push(el);
        return el;
      };

      (globalThis as any).document = { createElement: makeEl };
      (globalThis as any).window = { devicePixelRatio: 1 };
      (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
      (globalThis as any).requestAnimationFrame = () => 1;
      (globalThis as any).cancelAnimationFrame = () => {};
      (globalThis as any).Worker = class { onmessage = null; terminate() {} postMessage() {} };

      const container = makeEl("div");
      for (let i = 0; i < 50; i++) {
        const v = new Solid3DViewer(container as unknown as HTMLElement, {});
        v.destroy();
      }

      expect(created).toBe(50);
      expect(lost).toBe(50);
      expect(created - lost).toBe(0);
      expect(canvases.every((c) => c.width === 0 && c.height === 0)).toBe(true);
    } finally {
      for (const [k, v] of Object.entries(prev)) {
        if (v === undefined) delete (globalThis as any)[k];
        else (globalThis as any)[k] = v;
      }
    }
  });
});
