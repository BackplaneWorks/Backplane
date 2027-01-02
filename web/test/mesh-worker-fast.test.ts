import { describe, expect, test } from "bun:test";
import { gzipSync } from "node:zlib";
import {
  decodeSolid,
  decodeSolidWithSame,
  maybeDecompress,
  packGpuBatch,
  unfold,
} from "../src/viewers/mesh-worker";
import { Solid3DViewer } from "../src/viewers/solid3d";

type Tri = [number, number[]];

function encodeMesh(ts: Tri[]): Uint8Array {
  const o: number[] = [];
  let c = 0;
  const p = [0, 0, 0];
  const put = (z: number) => {
    while (z >= 128) {
      o.push((z & 127) | 128);
      z >>>= 7;
    }
    o.push(z);
  };
  for (const [col, t] of ts) {
    put((col ^ c) >>> 0);
    c = col;
    t.forEach((v, k) => {
      const s = (v - p[k % 3]) | 0;
      p[k % 3] = v;
      put(((s << 1) ^ (s >> 31)) >>> 0);
    });
  }
  return new Uint8Array(o);
}

function encodeSame(ts: Tri[], runs: number[], at: number[][]): Uint8Array {
  const d = encodeMesh(ts);
  const b = new Uint8Array(16 + at.length * 48 + d.length + runs.length);
  const v = new DataView(b.buffer);
  [ts.length, at.length, d.length, runs.length].forEach((w, i) => v.setUint32(i * 4, w, true));
  at.flat().forEach((x, i) => v.setFloat32(16 + i * 4, x, true));
  b.set(d, 16 + at.length * 48);
  b.set(runs, 16 + at.length * 48 + d.length);
  return b;
}

describe("mesh-worker fast instanced decode, snorm16 GPU packing, and wire decompression", () => {
  const template: Tri[] = [
    [0xff0000, [0, 0, 0, 100, 0, 0, 0, 100, 0]],
    [0x4000ff00, [0, 0, 0, 0, 100, 0, 0, 0, 100]],
  ];
  const places = [
    [1, 0, 0, 1000, 0, 1, 0, -2000, 0, 0, 1, 30],
    [0, -1, 0, 50, 1, 0, 0, 20, 0, 0, 1, -10],
    [-1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0], // reflection (det < 0)
  ];

  test("decodeSolidWithSame matches unfold + decodeSolid on positions, normals, colors, and bounds", () => {
    const lone: Tri[] = [[0x112233, [5, 5, 5, 105, 5, 5, 5, 105, 5]]];
    const loneBytes = encodeMesh(lone);
    const loneFaces = new Uint8Array([1]);
    const sameBytes = encodeSame(template, [1, 1], places);

    const unfolded = unfold(1, loneBytes, loneFaces, sameBytes);
    const ref = decodeSolid(unfolded.n, unfolded.mesh, unfolded.faces);
    const fast = decodeSolidWithSame(1, loneBytes, loneFaces, sameBytes);

    expect(fast.triCount).toBe(ref.triCount);
    expect([...fast.colors]).toEqual([...ref.colors]);
    for (let i = 0; i < ref.positions.length; i++) {
      expect(Math.abs(fast.positions[i] - ref.positions[i])).toBeLessThan(1e-4);
      expect(Math.abs(fast.normals[i] - ref.normals[i])).toBeLessThan(1e-4);
    }
    for (let a = 0; a < 3; a++) {
      expect(Math.abs(fast.center[a] - ref.center[a])).toBeLessThan(1e-4);
    }
    expect(Math.abs(fast.radius - ref.radius)).toBeLessThan(1e-4);
  });

  test("decodeSolidWithSame rejects truncated or NaN same buffers", () => {
    const s = encodeSame(template, [1, 1], places);
    for (let cut = 1; cut < s.length; cut++) {
      expect(() => decodeSolidWithSame(0, new Uint8Array(0), undefined, s.subarray(0, cut).slice())).toThrow();
    }
    const badMat = encodeSame(template, [1, 1], [places[0], [NaN, ...places[1].slice(1)]]);
    expect(() => decodeSolidWithSame(0, new Uint8Array(0), undefined, badMat)).toThrow();
  });

  test("packGpuBatch splits opaque/translucent and quantizes normals to snorm16 accurately", () => {
    const sameBytes = encodeSame(template, [1, 1], places);
    const decoded = decodeSolidWithSame(0, new Uint8Array(0), undefined, sameBytes);
    const packed = packGpuBatch(decoded.positions, decoded.normals, decoded.colors);

    expect(packed.opaque).not.toBeNull();
    expect(packed.translucent).not.toBeNull();
    expect(packed.opaque!.vertCount).toBe(9);
    expect(packed.translucent!.vertCount).toBe(9);
    expect(packed.opaque!.normals).toBeInstanceOf(Int16Array);
    expect(packed.opaque!.colors).toBeInstanceOf(Uint8Array);
    // Opaque alpha == 255, translucent alpha == 255 - 0x40 = 191
    expect(packed.opaque!.colors[3]).toBe(255);
    expect(packed.translucent!.colors[3]).toBe(255 - 0x40);
    // snorm16 normals reconstruct within 1/32767
    for (let i = 0; i < packed.opaque!.normals.length; i++) {
      expect(Math.abs(packed.opaque!.normals[i])).toBeLessThanOrEqual(32767);
    }
  });

  test("single-pass models keep their position buffer and expand RGBA per vertex", () => {
    const positions = new Float32Array(9);
    for (const color of [0x00123456, 0x40123456]) {
      const batch = packGpuBatch(positions, new Float32Array(9), new Uint32Array([color]));
      const pass = color >>> 24 ? batch.translucent : batch.opaque;
      expect(pass!.positions).toBe(positions);
      const rgba = [0x12, 0x34, 0x56, 255 - (color >>> 24)];
      expect([...pass!.colors]).toEqual([...rgba, ...rgba, ...rgba]);
    }
  });

  test("maybeDecompress transparently inflates gzip wire payloads", async () => {
    const raw = encodeMesh(template);
    const gz = new Uint8Array(gzipSync(raw));
    const inflated = await maybeDecompress(gz, "gzip");
    expect(inflated).toEqual(raw);
    const auto = await maybeDecompress(gz, "auto");
    expect(auto).toEqual(raw);
    const passthrough = await maybeDecompress(raw, undefined);
    expect(passthrough).toBe(raw);
  });

  test("Solid3DViewer reuses VAO/VBOs on same-key packed reload and drops stale worker jobs", () => {
    let vaosCreated = 0;
    let bufsCreated = 0;
    let bufsDeleted = 0;
    let shortNormalUploads = 0;
    let workerInstance: { onmessage: ((ev: { data: any }) => void) | null; posted: any[] } | null = null;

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
        ARRAY_BUFFER: 8,
        STATIC_DRAW: 9,
        FLOAT: 10,
        SHORT: 11,
        UNSIGNED_BYTE: 12,
        createShader: () => ({}),
        shaderSource: () => {},
        compileShader: () => {},
        getShaderParameter: () => true,
        createProgram: () => ({}),
        attachShader: () => {},
        linkProgram: () => {},
        getProgramParameter: () => true,
        deleteShader: () => {},
        createVertexArray: () => ({ id: ++vaosCreated }),
        createBuffer: () => ({ id: ++bufsCreated }),
        bindVertexArray: () => {},
        bindBuffer: () => {},
        bufferData: () => {},
        enableVertexAttribArray: () => {},
        vertexAttribPointer: (_idx: number, _size: number, type: number) => {
          if (type === 11) shortNormalUploads++;
        },
        getUniformLocation: () => ({}),
        enable: () => {},
        blendFunc: () => {},
        deleteVertexArray: () => {},
        deleteProgram: () => {},
        deleteBuffer: () => { bufsDeleted++; },
        getExtension: () => null,
      });

      const makeEl = (tag: string) => ({
        tagName: tag.toUpperCase(),
        style: {},
        width: 300,
        height: 150,
        appendChild: (c: any) => c,
        addEventListener: () => {},
        removeEventListener: () => {},
        getBoundingClientRect: () => ({ width: 640, height: 480 }),
        remove: () => {},
        getContext: (type: string) => (type === "webgl2" ? makeGl() : null),
      });

      (globalThis as any).document = { createElement: makeEl };
      (globalThis as any).window = { devicePixelRatio: 1 };
      (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
      (globalThis as any).requestAnimationFrame = () => 1;
      (globalThis as any).cancelAnimationFrame = () => {};
      (globalThis as any).Worker = class {
        onmessage: ((ev: { data: any }) => void) | null = null;
        posted: any[] = [];
        constructor() { workerInstance = this; }
        postMessage(msg: any) { this.posted.push(msg); }
        terminate() {}
      };

      const v = new Solid3DViewer(makeEl("div") as unknown as HTMLElement, {});
      const baseVaos = vaosCreated; // bgVao
      const raw = encodeMesh(template.slice(0, 1));
      v.handleFrame({ key: "mech:part.sc", n: 1, mesh: raw });
      v.handleFrame({ key: "mech:part.sc", n: 1, mesh: raw });
      expect(workerInstance!.posted.length).toBe(2);

      const [job1, job2] = workerInstance!.posted;
      const packed = packGpuBatch(
        new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0]),
        new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1]),
        new Uint32Array([0x00ff0000])
      );

      // Stale job1 arriving after job2 was dispatched must be dropped without allocating GPU buffers
      workerInstance!.onmessage!({
        data: { id: job1.id, kind: "solid", key: "mech:part.sc", packed, center: [0, 0, 0], radius: 1, triCount: 1 },
      });
      expect(vaosCreated).toBe(baseVaos);

      // Latest job2 uploads with snorm16 normals
      workerInstance!.onmessage!({
        data: { id: job2.id, kind: "solid", key: "mech:part.sc", packed, center: [0, 0, 0], radius: 1, triCount: 1 },
      });
      expect(vaosCreated).toBe(baseVaos + 1);
      expect(bufsCreated).toBe(3);
      expect(shortNormalUploads).toBe(1);

      // Subsequent edit reload for the same key reuses the existing VAO and 3 VBOs (zero new allocations/deletes)
      v.handleFrame({ key: "mech:part.sc", n: 1, mesh: raw, packed: 1, meshEnc: "gzip" });
      const job3 = workerInstance!.posted[2];
      expect(job3.packed).toBe(true);
      expect(job3.enc).toBe("gzip");
      expect(job2.packed).toBe(false);
      workerInstance!.onmessage!({
        data: { id: job3.id, kind: "solid", key: "mech:part.sc", packed, center: [0, 0, 0], radius: 1, triCount: 1 },
      });
      expect(vaosCreated).toBe(baseVaos + 1);
      expect(bufsCreated).toBe(3);
      expect(bufsDeleted).toBe(0);
      expect(shortNormalUploads).toBe(2);

      // Phone marks must still hit both passes after a parts reset, without stale part geometry.
      const phone = v as any;
      phone.hand = { destroy() {} };
      const mixed = packGpuBatch(
        new Float32Array(18), new Float32Array(18), new Uint32Array([0x00ff0000, 0x80334455])
      );
      const frame = { key: "mech:part.sc", packed: mixed, center: [0, 0, 0], radius: 1 };
      workerInstance!.onmessage!({ data: { ...frame, kind: "solid" } });
      expect(phone.corners[0]).toBe(mixed.opaque!.positions);
      expect(phone.corners[1]).toBe(mixed.translucent!.positions);
      workerInstance!.onmessage!({ data: { ...frame, kind: "part" } });
      expect(phone.corners).toHaveLength(4);
      v.handleFrame({ key: frame.key, parts: { of: 0 } });
      expect(phone.corners).toHaveLength(2);
      expect(phone.corners[1]).toBe(mixed.translucent!.positions);
      v.destroy();
    } finally {
      for (const [k, val] of Object.entries(prev)) {
        if (val === undefined) delete (globalThis as any)[k];
        else (globalThis as any)[k] = val;
      }
    }
  });
});
