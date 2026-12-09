// Wholly-in-browser SolidCraft + STEP/STL/GLB WASM CAD loader.
// Uses real OpenCASCADE WASM (`occt-import-js`, dynamically loaded from `/wasm/occt-import-js/`)
// for B-rep `.step`/`.stp` tessellation, plus `bp-wasm-core.wasm` for `.sc` containers and `.glb`,
// plus a built-in zero-dependency `.stl` parser — rendering directly into Backplane's WebGL2 `Solid3DViewer`.

import type { OpfsWorkspace } from "./opfs";
import { base64ToBytes, type BpWasmCore, type RawTriangleMesh, type WasmSolidCraftDoc } from "./wasm-core";

export interface OcctStatus {
  state: "idle" | "loading" | "ready" | "unavailable";
  message: string;
  loadMs?: number;
}

export interface LoadedCadModel {
  path: string;
  kind: "sc" | "step" | "stl" | "glb";
  mesh: RawTriangleMesh | null;
  scDoc?: WasmSolidCraftDoc;
  tessellateMs: number;
  engine: "occt-wasm" | "bp-wasm-core" | "stl-native" | "metadata-only";
  note?: string;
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
    colors[i * 4] = 0.42;
    colors[i * 4 + 1] = 0.48;
    colors[i * 4 + 2] = 0.56;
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
  path: string
): Promise<LoadedCadModel> {
  const t0 = performance.now();
  const bytes = await workspace.readFile(path);
  const lower = path.toLowerCase();

  if (lower.endsWith(".glb")) {
    const mesh = wasmCore.parseGlb(bytes);
    return { path, kind: "glb", mesh, tessellateMs: Math.round(performance.now() - t0), engine: "bp-wasm-core" };
  }

  if (lower.endsWith(".stl")) {
    const mesh = parseStlMesh(bytes);
    return { path, kind: "stl", mesh, tessellateMs: Math.round(performance.now() - t0), engine: "stl-native" };
  }

  if (lower.endsWith(".step") || lower.endsWith(".stp")) {
    try {
      const occt = await loadOcctWasm();
      const res = occt.ReadStepFile(bytes, {
        linearUnit: "millimeter",
        linearDeflectionType: "bounding_box_ratio",
        linearDeflection: 0.002,
        angularDeflection: 0.35,
      });
      const mesh = occtResultToMesh(res);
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

  // SolidCraft `.sc` container
  const scDoc = wasmCore.parseSolidCraft(bytes);
  if (!scDoc.ok) {
    return {
      path,
      kind: "sc",
      mesh: null,
      scDoc,
      tessellateMs: Math.round(performance.now() - t0),
      engine: "metadata-only",
      note: scDoc.error || "Invalid .sc container",
    };
  }

  // 1. Prefer embedded geometry inside the `.sc` container (`blobs/*.glb`, `blobs/*.step`, `blobs/*.stl`)
  for (const asset of scDoc.embeddedAssets || []) {
    const assetBytes = base64ToBytes(asset.dataBase64);
    if (asset.kind === "glb") {
      const mesh = wasmCore.parseGlb(assetBytes);
      return { path, kind: "sc", mesh, scDoc, tessellateMs: Math.round(performance.now() - t0), engine: "bp-wasm-core" };
    }
    if (asset.kind === "stl") {
      const mesh = parseStlMesh(assetBytes);
      return { path, kind: "sc", mesh, scDoc, tessellateMs: Math.round(performance.now() - t0), engine: "stl-native" };
    }
    if (asset.kind === "step") {
      try {
        const occt = await loadOcctWasm();
        const res = occt.ReadStepFile(assetBytes, {
          linearUnit: "millimeter",
          linearDeflectionType: "bounding_box_ratio",
          linearDeflection: 0.002,
          angularDeflection: 0.35,
        });
        const mesh = occtResultToMesh(res);
        return { path, kind: "sc", mesh, scDoc, tessellateMs: Math.round(performance.now() - t0), engine: "occt-wasm" };
      } catch (err) {
        return {
          path,
          kind: "sc",
          mesh: null,
          scDoc,
          tessellateMs: Math.round(performance.now() - t0),
          engine: "metadata-only",
          note: err instanceof Error ? err.message : String(err),
        };
      }
    }
  }

  // 2. Otherwise resolve linked geometry files from the OPFS workspace (e.g. `links: { bracket: { path: "bracket.step" } }`)
  const dir = path.includes("/") ? path.slice(0, path.lastIndexOf("/") + 1) : "";
  for (const link of scDoc.links || []) {
    if (!link.path) continue;
    const candidates = [dir + link.path, link.path];
    for (const cand of candidates) {
      if (await workspace.exists(cand)) {
        const linked = await loadCadFromOpfs(workspace, wasmCore, cand);
        if (linked.mesh) {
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

  return {
    path,
    kind: "sc",
    mesh: null,
    scDoc,
    tessellateMs: Math.round(performance.now() - t0),
    engine: "metadata-only",
    note: "SolidCraft container parsed; no embedded or linked 3D geometry found yet.",
  };
}
