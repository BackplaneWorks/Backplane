// Wholly-in-browser SolidCraft + STEP/STL/GLB WASM CAD loader.
// Uses real OpenCASCADE WASM (`occt-import-js`, dynamically loaded from `/wasm/occt-import-js/`)
// for B-rep `.step`/`.stp` tessellation, plus `bp-wasm-core.wasm` for `.sc` containers and `.glb`,
// plus a built-in zero-dependency `.stl` parser — rendering directly into Backplane's WebGL2 `Solid3DViewer`.

import { stageStepXml } from "./step-xml.js";
import { crc32, type OpfsWorkspace } from "./opfs";
import { base64ToBytes, type BpWasmCore, type RawTriangleMesh, type WasmSolidCraftDoc } from "./wasm-core";

export interface OcctStatus {
  state: "idle" | "loading" | "ready" | "unavailable";
  message: string;
  loadMs?: number;
}

export interface LoadedCadModel {
  path: string;
  kind: "osd" | "sc" | "step" | "stl" | "glb";
  mesh: RawTriangleMesh | null;
  scDoc?: WasmSolidCraftDoc;
  tessellateMs: number;
  engine: "solidcraft-wasm" | "occt-wasm" | "bp-wasm-core" | "stl-native" | "metadata-only";
  cached?: boolean;
  note?: string;
}

export interface SolidCraftRuntimeStatus {
  state: "idle" | "loading" | "ready" | "unavailable";
  message: string;
  loadMs?: number;
}

let scWebStatus: SolidCraftRuntimeStatus = { state: "idle", message: "SolidCraft Web WASM not loaded yet" };
const meshCache = new Map<string, { mesh: RawTriangleMesh; engine: LoadedCadModel["engine"] }>();

function meshCacheKey(path: string, bytes: Uint8Array): string {
  return `${path}::${bytes.byteLength}::${crc32(bytes)}`;
}

export function getSolidCraftWebStatus(): SolidCraftRuntimeStatus {
  return { ...scWebStatus };
}

function encodeLocalStorageBytes(bytes: Uint8Array): string {
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    return "t" + text;
  } catch {
    const hex = new Array(bytes.length);
    for (let i = 0; i < bytes.length; i++) hex[i] = bytes[i].toString(16).padStart(2, "0");
    return "x" + hex.join("");
  }
}

function decodeLocalStorageBytes(raw: string | null): Uint8Array | null {
  if (!raw) return null;
  if (raw[0] === "t") return new TextEncoder().encode(raw.slice(1));
  if (raw[0] === "x") {
    const hex = raw.slice(1);
    const out = new Uint8Array(Math.floor(hex.length / 2));
    for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16) || 0;
    return out;
  }
  return null;
}

/** Write a bridge file to BOTH OPFS root and SolidCraft's localStorage fallback so stock Chrome & Playwright both succeed. */
async function stageSolidCraftBridgeFile(name: string, bytes: Uint8Array): Promise<void> {
  try {
    if (navigator.storage && typeof navigator.storage.getDirectory === "function") {
      const root = await navigator.storage.getDirectory();
      const fh = await root.getFileHandle(name, { create: true });
      const w = await fh.createWritable();
      const copy = new Uint8Array(bytes.byteLength);
      copy.set(bytes);
      await w.write(copy.buffer);
      await w.close();
    }
  } catch {
    // OPFS root optional if localStorage fallback succeeds
  }
  try {
    if (bytes.byteLength <= 4 * 1024 * 1024) {
      localStorage.setItem("solidcraft.file." + name, encodeLocalStorageBytes(bytes));
    }
  } catch {
    // localStorage quota exceeded; OPFS root already written
  }
}

async function readSolidCraftBridgeFile(name: string): Promise<Uint8Array | null> {
  try {
    if (navigator.storage && typeof navigator.storage.getDirectory === "function") {
      const root = await navigator.storage.getDirectory();
      const fh = await root.getFileHandle(name, { create: false });
      const f = await fh.getFile();
      if (f.size > 0) return new Uint8Array(await f.arrayBuffer());
    }
  } catch {
    // fallback to localStorage
  }
  try {
    return decodeLocalStorageBytes(localStorage.getItem("solidcraft.file." + name));
  } catch {
    return null;
  }
}

async function cleanupSolidCraftBridgeFile(name: string): Promise<void> {
  try {
    if (navigator.storage && typeof navigator.storage.getDirectory === "function") {
      const root = await navigator.storage.getDirectory();
      await root.removeEntry(name).catch(() => {});
    }
  } catch {
    // ignore
  }
  try {
    localStorage.removeItem("solidcraft.file." + name);
  } catch {
    // ignore
  }
}

/**
 * Tessellate any real `.sc` file (JSON v15 or ZIP container) using official pinned SolidCraft Web WASM v0.76.0.
 * Stages the input file into BOTH OPFS root and `localStorage` BEFORE booting a clean engine iframe so
 * SolidCraft's startup `files::start` VFS scan always discovers the file deterministically on every open.
 */
export async function tessellateScWithSolidCraftWeb(
  bytes: Uint8Array,
  path: string,
  onProgress?: (msg: string) => void,
  baseUrl = "/wasm/solidcraft-web",
  workspace?: OpfsWorkspace,
  onWarning?: (message: string) => void
): Promise<RawTriangleMesh> {
  const t0 = performance.now();
  scWebStatus = { state: "loading", message: "Checking SolidCraft Web WASM v0.76.0…" };
  onProgress?.("Checking SolidCraft Web WASM v0.76.0…");

  const probe = await fetch(`${baseUrl}/index.html`, { method: "HEAD" });
  if (!probe.ok) {
    const msg = `SolidCraft Web WASM not staged at ${baseUrl}/ (run scripts/fetch-wasm-runtimes.sh)`;
    scWebStatus = { state: "unavailable", message: msg };
    throw new Error(msg);
  }

  const baseName = path.split("/").pop()?.replace(/[^a-zA-Z0-9._-]/g, "_") || "design.sc";
  const nonce = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
  const inName = `bp-in-${nonce}-${baseName}`;
  const outName = `bp-out-${nonce}.stl`;

  // Stage file BEFORE creating the iframe so SolidCraft's startup VFS import sees it immediately.
  onProgress?.(`Staging ${baseName} into OPFS…`);
  const parts: string[] = [];
  try {
    if (workspace && /\.stpx$/i.test(path)) {
      bytes = await stageStepXml(bytes, path, `bp-in-${nonce}-`, async (temp, file) => {
        await stageSolidCraftBridgeFile(temp, await workspace.readFile(file));
        parts.push(temp);
      }, onWarning);
    }
    await stageSolidCraftBridgeFile(inName, bytes);
  } catch (err) {
    await Promise.all(parts.map(cleanupSolidCraftBridgeFile));
    throw err;
  }

  const iframe = document.createElement("iframe");
  iframe.style.cssText = "position:fixed;left:-9999px;top:-9999px;width:640px;height:480px;border:0;opacity:0;pointer-events:none;";
  iframe.setAttribute("data-testid", "solidcraft-wasm-engine-frame");
  iframe.src = `${baseUrl}/index.html?webgl=1`;
  document.body.appendChild(iframe);

  try {
    onProgress?.(`Booting SolidCraft Web WASM v0.76.0 for ${baseName}…`);
    let api: any = null;
    const apiDeadline = performance.now() + 45_000;
    while (performance.now() < apiDeadline) {
      const win = iframe.contentWindow as any;
      if (win?.solidcraft && typeof win.solidcraft.execute === "function") {
        api = win.solidcraft;
        break;
      }
      await new Promise((r) => setTimeout(r, 100));
    }
    if (!api) {
      throw new Error("Timed out waiting for SolidCraft Web WASM API");
    }

    onProgress?.(`Opening ${baseName} in SolidCraft kernel…`);
    let opened = false;
    let lastErr: unknown = null;
    const openDeadline = performance.now() + 20_000;
    while (performance.now() < openDeadline) {
      try {
        await api.execute("doc.open", { path: `/opfs/${inName}` });
        opened = true;
        break;
      } catch (err) {
        lastErr = err;
        await new Promise((r) => setTimeout(r, 150));
      }
    }
    if (!opened) {
      throw lastErr instanceof Error ? lastErr : new Error(String(lastErr || "SolidCraft doc.open failed"));
    }

    onProgress?.(`Tessellating B-rep geometry for ${baseName}…`);
    await api.execute("file.export", { path: `/opfs/${outName}` });

    let lastLen = 0;
    let stlBytes: Uint8Array | null = null;
    const expDeadline = performance.now() + 20_000;
    while (performance.now() < expDeadline) {
      const got = await readSolidCraftBridgeFile(outName);
      if (got && got.byteLength > 84) {
        if (got.byteLength === lastLen) {
          stlBytes = got;
          break;
        }
        lastLen = got.byteLength;
      }
      await new Promise((r) => setTimeout(r, 100));
    }
    if (!stlBytes) {
      throw new Error("SolidCraft Web WASM exported empty STL");
    }

    scWebStatus = {
      state: "ready",
      message: "SolidCraft Web WASM v0.76.0 ready",
      loadMs: Math.round(performance.now() - t0),
    };
    return parseStlMesh(stlBytes);
  } catch (err) {
    scWebStatus = { state: "unavailable", message: err instanceof Error ? err.message : String(err) };
    throw err;
  } finally {
    iframe.src = "about:blank";
    iframe.remove();
    await Promise.all(parts.map(cleanupSolidCraftBridgeFile));
    await cleanupSolidCraftBridgeFile(inName);
    await cleanupSolidCraftBridgeFile(outName);
  }
}

interface OcctMesh {
  name?: string;
  color?: [number, number, number];
  attributes: {
    position: { array: number[] | Float32Array };
    normal?: { array: number[] | Float32Array };
  };
  index?: { array: number[] | Uint32Array };
}

interface OcctResult {
  success: boolean;
  meshes: OcctMesh[];
}

interface OcctInstance {
  ReadStepFile: (data: Uint8Array, params?: Record<string, unknown> | null) => OcctResult;
}

let occtPromise: Promise<OcctInstance> | null = null;
let occtStatus: OcctStatus = { state: "idle", message: "OpenCASCADE WASM not loaded yet" };

export function getOcctStatus(): OcctStatus {
  return { ...occtStatus };
}

function srgbToLinear(c: number): number {
  return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

/** Dynamically load `occt-import-js` (LGPL-2.1 OpenCASCADE WASM) from self-hosted `/wasm/occt-import-js/`. */
export async function loadOcctWasm(baseUrl = "/wasm/occt-import-js"): Promise<OcctInstance> {
  if (occtPromise) return occtPromise;
  occtStatus = { state: "loading", message: "Loading OpenCASCADE WASM…" };
  const t0 = performance.now();

  occtPromise = (async () => {
    try {
      const jsUrl = `${baseUrl}/occt-import-js.js`;
      const probe = await fetch(jsUrl, { method: "HEAD" });
      if (!probe.ok) {
        throw new Error(`OpenCASCADE WASM runtime not fetched at ${jsUrl} (run scripts/fetch-wasm-runtimes.sh)`);
      }

      // Load UMD script cleanly into globalThis.occtimportjs
      if (typeof (globalThis as any).occtimportjs !== "function") {
        await new Promise<void>((resolve, reject) => {
          const script = document.createElement("script");
          script.src = jsUrl;
          script.async = true;
          script.onload = () => resolve();
          script.onerror = () => reject(new Error(`Failed to load ${jsUrl}`));
          document.head.appendChild(script);
        });
      }

      const factory = (globalThis as any).occtimportjs;
      if (typeof factory !== "function") {
        throw new Error("occtimportjs factory missing after script load");
      }

      const instance: OcctInstance = await factory({
        locateFile: (file: string) => `${baseUrl}/${file}`,
      });
      occtStatus = {
        state: "ready",
        message: "OpenCASCADE WASM ready",
        loadMs: Math.round(performance.now() - t0),
      };
      return instance;
    } catch (err) {
      occtPromise = null;
      const msg = err instanceof Error ? err.message : String(err);
      occtStatus = { state: "unavailable", message: msg };
      throw err;
    }
  })();

  return occtPromise;
}

/** Convert `occt-import-js` triangulated B-rep meshes into flat buffers for `Solid3DViewer`. */
export function occtResultToMesh(res: OcctResult): RawTriangleMesh {
  if (!res.success || !res.meshes || res.meshes.length === 0) {
    throw new Error("OpenCASCADE produced no triangles for this STEP model");
  }

  let totalTris = 0;
  for (const m of res.meshes) {
    if (m.index?.array) {
      totalTris += Math.floor(m.index.array.length / 3);
    } else if (m.attributes?.position?.array) {
      totalTris += Math.floor(m.attributes.position.array.length / 9);
    }
  }
  if (totalTris === 0) {
    throw new Error("Empty triangle set from OpenCASCADE");
  }

  const positions = new Float32Array(totalTris * 9);
  const normals = new Float32Array(totalTris * 9);
  const colors = new Float32Array(totalTris * 12);

  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  let vOut = 0;

  for (let mi = 0; mi < res.meshes.length; mi++) {
    const m = res.meshes[mi];
    const pos = m.attributes.position.array;
    const nrm = m.attributes.normal?.array;
    const idx = m.index?.array;

    // Default machined aluminum / anodized steel palette if STEP face has no explicit color
    const rawCol = m.color ?? [0.68, 0.72, 0.77];
    const lr = srgbToLinear(rawCol[0] > 1 ? rawCol[0] / 255 : rawCol[0]);
    const lg = srgbToLinear(rawCol[1] > 1 ? rawCol[1] / 255 : rawCol[1]);
    const lb = srgbToLinear(rawCol[2] > 1 ? rawCol[2] / 255 : rawCol[2]);

    const triCount = idx ? Math.floor(idx.length / 3) : Math.floor(pos.length / 9);
    for (let t = 0; t < triCount; t++) {
      const i0 = idx ? idx[t * 3] : t * 3;
      const i1 = idx ? idx[t * 3 + 1] : t * 3 + 1;
      const i2 = idx ? idx[t * 3 + 2] : t * 3 + 2;

      const ax = pos[i0 * 3], ay = pos[i0 * 3 + 1], az = pos[i0 * 3 + 2];
      const bx = pos[i1 * 3], by = pos[i1 * 3 + 1], bz = pos[i1 * 3 + 2];
      const cx = pos[i2 * 3], cy = pos[i2 * 3 + 1], cz = pos[i2 * 3 + 2];

      // Flat fallback normal when OCCT omits vertex normals
      let fnx = 0, fny = 0, fnz = 1;
      if (!nrm) {
        const e1x = bx - ax, e1y = by - ay, e1z = bz - az;
        const e2x = cx - ax, e2y = cy - ay, e2z = cz - az;
        fnx = e1y * e2z - e1z * e2y;
        fny = e1z * e2x - e1x * e2z;
        fnz = e1x * e2y - e1y * e2x;
        const nl = Math.hypot(fnx, fny, fnz) || 1;
        fnx /= nl; fny /= nl; fnz /= nl;
      }

      const verts = [i0, i1, i2];
      for (let k = 0; k < 3; k++) {
        const vi = verts[k];
        const px = pos[vi * 3], py = pos[vi * 3 + 1], pz = pos[vi * 3 + 2];
        // Rotate STEP Z-up into Backplane Solid3DViewer Y-up (x, z, -y)
        const rx = px, ry = pz, rz = -py;
        positions[vOut * 3] = rx;
        positions[vOut * 3 + 1] = ry;
        positions[vOut * 3 + 2] = rz;

        if (rx < minX) minX = rx; if (rx > maxX) maxX = rx;
        if (ry < minY) minY = ry; if (ry > maxY) maxY = ry;
        if (rz < minZ) minZ = rz; if (rz > maxZ) maxZ = rz;

        if (nrm) {
          const nx = nrm[vi * 3], ny = nrm[vi * 3 + 1], nz = nrm[vi * 3 + 2];
          normals[vOut * 3] = nx;
          normals[vOut * 3 + 1] = nz;
          normals[vOut * 3 + 2] = -ny;
        } else {
          normals[vOut * 3] = fnx;
          normals[vOut * 3 + 1] = fnz;
          normals[vOut * 3 + 2] = -fny;
        }

        colors[vOut * 4] = lr;
        colors[vOut * 4 + 1] = lg;
        colors[vOut * 4 + 2] = lb;
        colors[vOut * 4 + 3] = 1.0;
        vOut++;
      }
    }
  }

  const cx = 0.5 * (minX + maxX);
  const cy = 0.5 * (minY + maxY);
  const cz = 0.5 * (minZ + maxZ);
  const radius = Math.max(0.001, Math.hypot(maxX - cx, maxY - cy, maxZ - cz));

  return {
    triCount: totalTris,
    positions,
    normals,
    colors,
    center: [cx, cy, cz],
    radius,
  };
}

/** Pure-TS Binary & ASCII STL parser (instant fallback / direct STL support). */
export function parseStlMesh(bytes: Uint8Array): RawTriangleMesh {
  const isBinary =
    bytes.byteLength >= 84 &&
    84 + new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(80, true) * 50 === bytes.byteLength;

  const verts: number[] = [];
  const norms: number[] = [];

  if (isBinary) {
    const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const n = dv.getUint32(80, true);
    let off = 84;
    for (let i = 0; i < n; i++) {
      const nx = dv.getFloat32(off, true);
      const ny = dv.getFloat32(off + 4, true);
      const nz = dv.getFloat32(off + 8, true);
      off += 12;
      for (let k = 0; k < 3; k++) {
        const x = dv.getFloat32(off, true);
        const y = dv.getFloat32(off + 4, true);
        const z = dv.getFloat32(off + 8, true);
        off += 12;
        verts.push(x, z, -y);
        norms.push(nx, nz, -ny);
      }
      off += 2;
    }
  } else {
    const text = new TextDecoder().decode(bytes);
    const re = /vertex\s+([-+]?\d*\.?\d+(?:[eE][-+]?\d+)?)\s+([-+]?\d*\.?\d+(?:[eE][-+]?\d+)?)\s+([-+]?\d*\.?\d+(?:[eE][-+]?\d+)?)/g;
    let m: RegExpExecArray | null;
    while ((m = re.exec(text)) !== null) {
      const x = parseFloat(m[1]), y = parseFloat(m[2]), z = parseFloat(m[3]);
      verts.push(x, z, -y);
      norms.push(0, 1, 0);
    }
  }

  const triCount = Math.floor(verts.length / 9);
  if (triCount === 0) throw new Error("STL contains no triangles");
  const positions = new Float32Array(verts);
  const normals = new Float32Array(norms);
  const colors = new Float32Array(triCount * 12);

  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  for (let i = 0; i < triCount * 3; i++) {
    const x = positions[i * 3], y = positions[i * 3 + 1], z = positions[i * 3 + 2];
    if (x < minX) minX = x; if (x > maxX) maxX = x;
    if (y < minY) minY = y; if (y > maxY) maxY = y;
    if (z < minZ) minZ = z; if (z > maxZ) maxZ = z;
    // Crisp CAD studio aluminum tone with subtle normal-elevation contrast so faces & bevels stay distinct
    const ny = normals[i * 3 + 1] || 0;
    const shade = 0.90 + 0.14 * Math.max(-1, Math.min(1, ny));
    colors[i * 4] = Math.min(1, 0.44 * shade);
    colors[i * 4 + 1] = Math.min(1, 0.51 * shade);
    colors[i * 4 + 2] = Math.min(1, 0.59 * shade);
    colors[i * 4 + 3] = 1.0;
  }

  // Recompute flat normals if ASCII
  if (!isBinary) {
    for (let t = 0; t < triCount; t++) {
      const b = t * 9;
      const e1x = positions[b + 3] - positions[b], e1y = positions[b + 4] - positions[b + 1], e1z = positions[b + 5] - positions[b + 2];
      const e2x = positions[b + 6] - positions[b], e2y = positions[b + 7] - positions[b + 1], e2z = positions[b + 8] - positions[b + 2];
      let nx = e1y * e2z - e1z * e2y, ny = e1z * e2x - e1x * e2z, nz = e1x * e2y - e1y * e2x;
      const nl = Math.hypot(nx, ny, nz) || 1;
      nx /= nl; ny /= nl; nz /= nl;
      for (let k = 0; k < 3; k++) {
        normals[b + k * 3] = nx; normals[b + k * 3 + 1] = ny; normals[b + k * 3 + 2] = nz;
      }
    }
  }

  const cx = 0.5 * (minX + maxX), cy = 0.5 * (minY + maxY), cz = 0.5 * (minZ + maxZ);
  return {
    triCount,
    positions,
    normals,
    colors,
    center: [cx, cy, cz],
    radius: Math.max(0.001, Math.hypot(maxX - cx, maxY - cy, maxZ - cz)),
  };
}

/** Load any CAD file (`.sc`, `.step`, `.stp`, `.stl`, `.glb`) directly from OPFS into a 3D mesh. */
export async function loadCadFromOpfs(
  workspace: OpfsWorkspace,
  wasmCore: BpWasmCore,
  path: string,
  onProgress?: (msg: string) => void
): Promise<LoadedCadModel> {
  const t0 = performance.now();
  const bytes = await workspace.readFile(path);
  const lower = path.toLowerCase();
  const cacheKey = meshCacheKey(path, bytes);

  if (lower.endsWith(".glb")) {
    const cached = meshCache.get(cacheKey);
    if (cached) return { path, kind: "glb", mesh: cached.mesh, tessellateMs: 0, engine: cached.engine, cached: true };
    const mesh = wasmCore.parseGlb(bytes);
    meshCache.set(cacheKey, { mesh, engine: "bp-wasm-core" });
    return { path, kind: "glb", mesh, tessellateMs: Math.round(performance.now() - t0), engine: "bp-wasm-core" };
  }

  if (lower.endsWith(".stl")) {
    const cached = meshCache.get(cacheKey);
    if (cached) return { path, kind: "stl", mesh: cached.mesh, tessellateMs: 0, engine: cached.engine, cached: true };
    const mesh = parseStlMesh(bytes);
    meshCache.set(cacheKey, { mesh, engine: "stl-native" });
    return { path, kind: "stl", mesh, tessellateMs: Math.round(performance.now() - t0), engine: "stl-native" };
  }

  // Sibling parts can change independently of the assembly, so the XML alone is no cache key.
  if (lower.endsWith(".stpx")) {
    let note: string | undefined;
    const mesh = await tessellateScWithSolidCraftWeb(bytes, path, onProgress, undefined, workspace, message => { note = message; });
    return { path, kind: "step", mesh, note, tessellateMs: Math.round(performance.now() - t0), engine: "solidcraft-wasm" };
  }

  if (/\.(?:osd|ste?pz|ste?p\.gz)$/.test(lower)) {
    const kind = lower.endsWith(".osd") ? "osd" : "step";
    const cached = meshCache.get(cacheKey);
    if (cached) return { path, kind, mesh: cached.mesh, tessellateMs: 0, engine: cached.engine, cached: true };
    const mesh = await tessellateScWithSolidCraftWeb(bytes, path, onProgress);
    meshCache.set(cacheKey, { mesh, engine: "solidcraft-wasm" });
    return { path, kind, mesh, tessellateMs: Math.round(performance.now() - t0), engine: "solidcraft-wasm" };
  }

  if (lower.endsWith(".step") || lower.endsWith(".stp")) {
    const cached = meshCache.get(cacheKey);
    if (cached) return { path, kind: "step", mesh: cached.mesh, tessellateMs: 0, engine: cached.engine, cached: true };
    try {
      onProgress?.(`Tessellating ${path} via OpenCASCADE WASM…`);
      const occt = await loadOcctWasm();
      const res = occt.ReadStepFile(bytes, {
        linearUnit: "millimeter",
        linearDeflectionType: "bounding_box_ratio",
        linearDeflection: 0.002,
        angularDeflection: 0.35,
      });
      const mesh = occtResultToMesh(res);
      meshCache.set(cacheKey, { mesh, engine: "occt-wasm" });
      return { path, kind: "step", mesh, tessellateMs: Math.round(performance.now() - t0), engine: "occt-wasm" };
    } catch (err) {
      return {
        path,
        kind: "step",
        mesh: null,
        tessellateMs: Math.round(performance.now() - t0),
        engine: "metadata-only",
        note: err instanceof Error ? err.message : String(err),
      };
    }
  }

  // SolidCraft `.sc` container or JSON v15
  const scDoc = wasmCore.parseSolidCraft(bytes);
  if (!scDoc.ok) {
    return {
      path,
      kind: "sc",
      mesh: null,
      scDoc,
      tessellateMs: Math.round(performance.now() - t0),
      engine: "metadata-only",
      note: scDoc.error || "Invalid .sc file",
    };
  }

  const cached = meshCache.get(cacheKey);
  if (cached) {
    return { path, kind: "sc", mesh: cached.mesh, scDoc, tessellateMs: 0, engine: cached.engine, cached: true };
  }

  // 1. Prefer embedded geometry inside `.sc` containers (`.glb`, `.stl`, `.step`) for instant OCCT/WASM rendering
  for (const asset of scDoc.embeddedAssets || []) {
    const assetBytes = base64ToBytes(asset.dataBase64);
    if (asset.kind === "glb") {
      const mesh = wasmCore.parseGlb(assetBytes);
      meshCache.set(cacheKey, { mesh, engine: "bp-wasm-core" });
      return { path, kind: "sc", mesh, scDoc, tessellateMs: Math.round(performance.now() - t0), engine: "bp-wasm-core" };
    }
    if (asset.kind === "stl") {
      const mesh = parseStlMesh(assetBytes);
      meshCache.set(cacheKey, { mesh, engine: "stl-native" });
      return { path, kind: "sc", mesh, scDoc, tessellateMs: Math.round(performance.now() - t0), engine: "stl-native" };
    }
    if (asset.kind === "step") {
      try {
        onProgress?.(`Tessellating embedded ${asset.name} via OpenCASCADE WASM…`);
        const occt = await loadOcctWasm();
        const res = occt.ReadStepFile(assetBytes, {
          linearUnit: "millimeter",
          linearDeflectionType: "bounding_box_ratio",
          linearDeflection: 0.002,
          angularDeflection: 0.35,
        });
        const mesh = occtResultToMesh(res);
        meshCache.set(cacheKey, { mesh, engine: "occt-wasm" });
        return { path, kind: "sc", mesh, scDoc, tessellateMs: Math.round(performance.now() - t0), engine: "occt-wasm" };
      } catch {
        // fall through to SolidCraft Web WASM
      }
    }
  }

  // 2. Real SolidCraft Web WASM v0.76.0 kernel (handles any real `.sc`: JSON v15 `pi-case.sc` & ZIP `key_switch.sc`)
  let scError = "";
  if (typeof window !== "undefined") {
    try {
      const mesh = await tessellateScWithSolidCraftWeb(bytes, path, onProgress);
      meshCache.set(cacheKey, { mesh, engine: "solidcraft-wasm" });
      return {
        path,
        kind: "sc",
        mesh,
        scDoc,
        tessellateMs: Math.round(performance.now() - t0),
        engine: "solidcraft-wasm",
      };
    } catch (err) {
      scError = err instanceof Error ? err.message : String(err);
    }
  }

  // 3. Resolve linked geometry files from the OPFS workspace (e.g. `links: { bracket: { path: "bracket.step" } }`)
  const dir = path.includes("/") ? path.slice(0, path.lastIndexOf("/") + 1) : "";
  for (const link of scDoc.links || []) {
    if (!link.path) continue;
    const candidates = [dir + link.path, link.path];
    for (const cand of candidates) {
      if (await workspace.exists(cand)) {
        const linked = await loadCadFromOpfs(workspace, wasmCore, cand, onProgress);
        if (linked.mesh) {
          meshCache.set(cacheKey, { mesh: linked.mesh, engine: linked.engine });
          return {
            path,
            kind: "sc",
            mesh: linked.mesh,
            scDoc,
            tessellateMs: Math.round(performance.now() - t0),
            engine: linked.engine,
            note: `Resolved linked geometry: ${cand}`,
          };
        }
      }
    }
  }

  // Never fabricate fake geometry: report honest error + engine state so user can Retry or stage SolidCraft Web WASM.
  return {
    path,
    kind: "sc",
    mesh: null,
    scDoc,
    tessellateMs: Math.round(performance.now() - t0),
    engine: "metadata-only",
    note: scError || "SolidCraft Web WASM could not tessellate this .sc file.",
  };
}
