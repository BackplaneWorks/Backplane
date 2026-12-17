// Loader & typed bridge for `bp-wasm-core.wasm` (Rust `wasm32-unknown-unknown` core).
// Parses real `.kicad_pcb`, `.kicad_sch`, `.sc` (SolidCraft containers), and `.glb` files
// directly in the browser with zero native hub required.

import { decodePlotChunk, type Plot2DFrame, type PlotChunk } from "../viewers/cbor";

export interface WasmLayerInfo {
  id: number;
  name: string;
  color: string;
  alpha: number;
}

export interface WasmPlotResult {
  frame: Plot2DFrame;
  infos: string[];
  layers: WasmLayerInfo[];
  pieceCount: number;
  parseMs: number;
}

export interface WasmBoardSummary {
  ok: boolean;
  error?: string;
  widthMm: number;
  heightMm: number;
  thicknessMm: number;
  copperLayers: number;
  finish: string;
  footprintCount: number;
  netCount: number;
  segmentCount: number;
  viaCount: number;
  zoneCount: number;
  holeCount: number;
  nets: string[];
  bom: { value: string; footprint: string; qty: number; refs: string[] }[];
  footprints: { ref: string; value: string; footprint: string; layer: string; x: number; y: number; rot: number }[];
  stackup: { name: string; kind: string; thicknessMm: number; material: string; color: string }[];
}

export interface WasmSolidCraftDoc {
  ok: boolean;
  error?: string;
  format?: string;
  role: "assembly" | "part" | "broken";
  title?: string;
  units?: string;
  links?: { component: string; path: string; sha256: string }[];
  occurrences?: number;
  features?: { id: string; type: string; name: string; params: unknown }[];
  parameters?: Record<string, unknown>;
  files?: { name: string; bytes: number }[];
  embeddedAssets?: { name: string; kind: "glb" | "step" | "stl"; bytes: number; dataBase64: string }[];
  documentJson?: string;
}

export interface RawTriangleMesh {
  triCount: number;
  positions: Float32Array;
  normals: Float32Array;
  colors: Float32Array;
  center: [number, number, number];
  radius: number;
}

interface BpWasmExports {
  memory: WebAssembly.Memory;
  bp_version: () => number;
  bp_alloc: (len: number) => number;
  bp_free: (ptr: number, len: number) => void;
  bp_result_ptr: () => number;
  bp_result_len: () => number;
  bp_parse_pcb: (ptr: number, len: number, light: number) => number;
  bp_parse_sch: (ptr: number, len: number, light: number) => number;
  bp_parse_sch_project: (ptr: number, len: number, light: number, pro: number, proLen: number) => number;
  bp_board_summary: (ptr: number, len: number) => number;
  bp_parse_sc: (ptr: number, len: number) => number;
  bp_parse_glb: (ptr: number, len: number) => number;
}

export function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** Same-stem project first, then an unambiguous project beside or above a sub-sheet. */
export function schematicProject(path: string, files: string[]): string | undefined {
  const own = path.replace(/\.kicad_sch$/i, ".kicad_pro");
  if (files.includes(own)) return own;
  const projects = files.filter((file) => file.endsWith(".kicad_pro"));
  const parent = (file: string) => file.slice(0, file.lastIndexOf("/") + 1);
  for (let dir = parent(path); ; dir = parent(dir.slice(0, -1))) {
    const matches = projects.filter((file) => parent(file) === dir);
    if (matches.length === 1) return matches[0];
    if (matches.length > 1 || !dir) return undefined;
  }
}

export class BpWasmCore {
  private exports: BpWasmExports | null = null;
  private versionStr = "";
  private loadMs = 0;
  private wasmUrl = "/assets/bp-wasm-core.wasm";

  isLoaded(): boolean {
    return this.exports !== null;
  }

  getVersion(): string {
    return this.versionStr;
  }

  getLoadMs(): number {
    return this.loadMs;
  }

  async load(url = "/assets/bp-wasm-core.wasm"): Promise<void> {
    if (this.exports) return;
    this.wasmUrl = url;
    const t0 = performance.now();
    const resp = await fetch(this.wasmUrl);
    if (!resp.ok) {
      throw new Error(`Failed to fetch ${this.wasmUrl} (${resp.status})`);
    }
    const bytes = await resp.arrayBuffer();
    const inst = await WebAssembly.instantiate(bytes, {});
    const exp = inst.instance.exports as unknown as BpWasmExports;
    this.exports = exp;
    const v = exp.bp_version();
    const maj = (v >>> 16) & 0xff;
    const min = (v >>> 8) & 0xff;
    const pat = v & 0xff;
    this.versionStr = `${maj}.${min}.${pat}`;
    this.loadMs = Math.round(performance.now() - t0);
  }

  async loadFromBytes(bytes: ArrayBuffer | Uint8Array): Promise<void> {
    const t0 = performance.now();
    const buf = bytes instanceof Uint8Array ? bytes.slice().buffer : bytes;
    const inst = await WebAssembly.instantiate(buf, {});
    const exp = inst.instance.exports as unknown as BpWasmExports;
    this.exports = exp;
    const v = exp.bp_version();
    this.versionStr = `${(v >>> 16) & 0xff}.${(v >>> 8) & 0xff}.${v & 0xff}`;
    this.loadMs = Math.round(performance.now() - t0);
  }

  private callWithBytes(input: Uint8Array, fn: (exp: BpWasmExports, ptr: number, len: number) => number): { status: number; result: Uint8Array } {
    if (!this.exports) throw new Error("bp-wasm-core.wasm not loaded");
    const exp = this.exports;
    const ptr = exp.bp_alloc(input.byteLength);
    try {
      new Uint8Array(exp.memory.buffer, ptr, input.byteLength).set(input);
      const status = fn(exp, ptr, input.byteLength);
      const rPtr = exp.bp_result_ptr();
      const rLen = exp.bp_result_len();
      const copy = new Uint8Array(rLen);
      copy.set(new Uint8Array(exp.memory.buffer, rPtr, rLen));
      return { status, result: copy };
    } finally {
      exp.bp_free(ptr, input.byteLength);
    }
  }

  parsePcb(bytes: Uint8Array, key: string, light = false): WasmPlotResult {
    const t0 = performance.now();
    const { result } = this.callWithBytes(bytes, (e, p, l) => e.bp_parse_pcb(p, l, light ? 1 : 0));
    const json = JSON.parse(new TextDecoder().decode(result));
    if (!json.ok) throw new Error(json.error || "Failed to parse .kicad_pcb");
    return this.buildPlotResult(json, key, performance.now() - t0);
  }

  parseSch(bytes: Uint8Array, key: string, light = false, project?: Uint8Array): WasmPlotResult {
    const t0 = performance.now();
    const { result } = this.callWithBytes(bytes, (e, p, l) => {
      if (!project?.length) return e.bp_parse_sch(p, l, light ? 1 : 0);
      const pro = e.bp_alloc(project.length);
      try {
        new Uint8Array(e.memory.buffer, pro, project.length).set(project);
        return e.bp_parse_sch_project(p, l, light ? 1 : 0, pro, project.length);
      } finally {
        e.bp_free(pro, project.length);
      }
    });
    const json = JSON.parse(new TextDecoder().decode(result));
    if (!json.ok) throw new Error(json.error || "Failed to parse .kicad_sch");
    return this.buildPlotResult(json, key, performance.now() - t0);
  }

  boardSummary(bytes: Uint8Array): WasmBoardSummary {
    const { result } = this.callWithBytes(bytes, (e, p, l) => e.bp_board_summary(p, l));
    return JSON.parse(new TextDecoder().decode(result)) as WasmBoardSummary;
  }

  parseSolidCraft(bytes: Uint8Array): WasmSolidCraftDoc {
    const { result } = this.callWithBytes(bytes, (e, p, l) => e.bp_parse_sc(p, l));
    return JSON.parse(new TextDecoder().decode(result)) as WasmSolidCraftDoc;
  }

  parseGlb(bytes: Uint8Array): RawTriangleMesh {
    const { status, result } = this.callWithBytes(bytes, (e, p, l) => e.bp_parse_glb(p, l));
    if (status < 0) {
      throw new Error(new TextDecoder().decode(result) || "GLB decode failed");
    }
    const dv = new DataView(result.buffer, result.byteOffset, result.byteLength);
    const triCount = dv.getUint32(0, true);
    const cx = dv.getFloat32(4, true);
    const cy = dv.getFloat32(8, true);
    const cz = dv.getFloat32(12, true);
    const radius = dv.getFloat32(16, true);
    const vertCount = triCount * 3;
    const positions = new Float32Array(vertCount * 3);
    const normals = new Float32Array(vertCount * 3);
    const colors = new Float32Array(vertCount * 4);
    let off = 20;
    for (let v = 0; v < vertCount; v++) {
      positions[v * 3] = dv.getFloat32(off, true);
      positions[v * 3 + 1] = dv.getFloat32(off + 4, true);
      positions[v * 3 + 2] = dv.getFloat32(off + 8, true);
      normals[v * 3] = dv.getFloat32(off + 12, true);
      normals[v * 3 + 1] = dv.getFloat32(off + 16, true);
      normals[v * 3 + 2] = dv.getFloat32(off + 20, true);
      colors[v * 4] = dv.getFloat32(off + 24, true);
      colors[v * 4 + 1] = dv.getFloat32(off + 28, true);
      colors[v * 4 + 2] = dv.getFloat32(off + 32, true);
      colors[v * 4 + 3] = dv.getFloat32(off + 36, true);
      off += 40;
    }
    return { triCount, positions, normals, colors, center: [cx, cy, cz], radius };
  }

  private buildPlotResult(json: any, key: string, parseMs: number): WasmPlotResult {
    const chunks: PlotChunk[] = [];
    for (const c of json.chunks || []) {
      const ch = decodePlotChunk({
        l: c.l,
        c: c.c,
        a: c.a,
        m: c.m,
        w: c.w,
        d: base64ToBytes(c.d),
      });
      chunks.push(ch);
    }
    const frame: Plot2DFrame = {
      key,
      fam: json.fam || "pcb",
      base: key,
      box: json.box || [0, 0, 0, 0],
      edge: json.edge || [0, 0, 0, 0],
      thick: json.thick || 1600,
      note: "",
      warn: false,
      chunks,
    };
    return {
      frame,
      infos: Array.isArray(json.infos) ? json.infos : [""],
      layers: Array.isArray(json.layers) ? json.layers : [],
      pieceCount: typeof json.pieceCount === "number" ? json.pieceCount : 0,
      parseMs: Math.round(parseMs * 10) / 10,
    };
  }
}
