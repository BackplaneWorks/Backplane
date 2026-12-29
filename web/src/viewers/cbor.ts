// Minimal CBOR subset + LEB128/zigzag varint decoder for Backplane data/1 binary plot frames.
// Mirrors native/gpui/src/screens/plot.rs and native/host/src/kicad/plot.rs.

export interface CborObject {
  [key: string]: CborValue;
}

export type CborValue =
  | number
  | boolean
  | string
  | Uint8Array
  | CborValue[]
  | CborObject;

const MAX_NODES = 400_000;
const textDecoder = new TextDecoder();

/** Fast check: is this binary WebSocket frame a CBOR plot frame ({1:"plot", 31:key, ...})? */
export function isPlotFrame(b: Uint8Array): boolean {
  return (
    b.length > 7 &&
    b[0] >= 0xa0 &&
    b[0] <= 0xb7 &&
    b[1] === 1 &&
    b[2] === 0x64 &&
    b[3] === 0x70 && // 'p'
    b[4] === 0x6c && // 'l'
    b[5] === 0x6f && // 'o'
    b[6] === 0x74 // 't'
  );
}

/** Decode one CBOR item in the hub's plot dialect (major 0..5, map keys 1=>"t", 31=>"key"). */
export function decodeCbor(b: Uint8Array): CborValue | null {
  let i = 0;
  let nodes = 0;

  function readArg(ai: number): number | null {
    if (ai <= 23) return ai;
    if (ai === 24) {
      if (i >= b.length) return null;
      return b[i++];
    }
    if (ai === 25) {
      if (i + 2 > b.length) return null;
      const v = (b[i] << 8) | b[i + 1];
      i += 2;
      return v;
    }
    if (ai === 26) {
      if (i + 4 > b.length) return null;
      const v =
        ((b[i] << 24) | (b[i + 1] << 16) | (b[i + 2] << 8) | b[i + 3]) >>> 0;
      i += 4;
      return v;
    }
    return null;
  }

  function readItem(depth: number): CborValue | null {
    nodes++;
    if (depth > 32 || nodes > MAX_NODES || i >= b.length) return null;
    const h = b[i++];
    const major = h >> 5;
    const n = readArg(h & 31);
    if (n === null) return null;

    switch (major) {
      case 0:
        return n;
      case 1:
        return -1 - n;
      case 2: {
        if (i + n > b.length) return null;
        const slice = b.subarray(i, i + n);
        i += n;
        return slice;
      }
      case 3: {
        if (i + n > b.length) return null;
        const s = textDecoder.decode(b.subarray(i, i + n));
        i += n;
        return s;
      }
      case 4: {
        if (n > b.length) return null;
        const arr: CborValue[] = new Array(n);
        for (let k = 0; k < n; k++) {
          const item = readItem(depth + 1);
          if (item === null) return null;
          arr[k] = item;
        }
        return arr;
      }
      case 5: {
        const map: Record<string, CborValue> = Object.create(null);
        for (let k = 0; k < n; k++) {
          const rawKey = readItem(depth + 1);
          if (rawKey === null) return null;
          let key: string;
          if (typeof rawKey === "string") key = rawKey;
          else if (typeof rawKey === "number") {
            key = rawKey === 1 ? "t" : rawKey === 31 ? "key" : String(rawKey);
          } else {
            return null;
          }
          const val = readItem(depth + 1);
          if (val === null) return null;
          map[key] = val;
        }
        return map;
      }
      case 7:
        if (n === 20) return false;
        if (n === 21) return true;
        return null;
      default:
        return null;
    }
  }

  const v = readItem(0);
  return v !== null && i === b.length ? v : null;
}

export class VarintReader {
  i = 0;
  ok = true;
  constructor(private readonly b: Uint8Array) {}
  more(): boolean {
    return this.ok && this.i < this.b.length;
  }
  nextU32(): number {
    let acc = 0;
    for (let k = 0; k < 5; k++) {
      if (this.i >= this.b.length) {
        this.ok = false;
        return 0;
      }
      const v = this.b[this.i++];
      const shift = 7 * k;
      if (shift >= 28 && (v & 0xf0) !== 0) {
        this.ok = false;
        return 0;
      }
      acc = (acc | ((v & 0x7f) << shift)) >>> 0;
      if (v < 128) return acc;
    }
    this.ok = false;
    return 0;
  }
  nextI32(): number {
    const z = this.nextU32();
    return (z >>> 1) ^ -(z & 1);
  }
}

/** FNV-1a 64-bit hex digest matching native/host/crates/bp-kicad-core/src/plot.rs `mesh_id`. */
export function fnv1a64Hex(b: Uint8Array): string {
  // Two unsigned 32-bit halves avoid per-byte BigInt allocations on multi-MB meshes.
  // Prime 0x100000001b3 = 2^40 + 0x1b3:
  // (hi*2^32 + lo) * (2^40 + 0x1b3) mod 2^64 = lo*0x1b3 + ((hi*0x1b3 + (lo << 8)) << 32).
  let lo = 0x84222325;
  let hi = 0xcbf29ce4;
  for (let i = 0; i < b.length; i++) {
    lo = (lo ^ b[i]) >>> 0;
    const lo0 = (lo & 0xffff) * 0x1b3;
    const lo1 = (lo >>> 16) * 0x1b3 + (lo0 >>> 16);
    hi = (Math.imul(hi, 0x1b3) + (lo << 8) + (lo1 >>> 16)) >>> 0;
    lo = (((lo1 & 0xffff) << 16) | (lo0 & 0xffff)) >>> 0;
  }
  return hi.toString(16).padStart(8, "0") + lo.toString(16).padStart(8, "0");
}

export interface PlotPiece {
  info: number;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  /** Offset into chunk.pts (in floats, x/y pairs). */
  at: number;
  /** Point count. */
  n: number;
  /** 0 = fill polygon, 1 = stroke polyline, 2 = dot */
  kind: 0 | 1 | 2;
}

export interface PlotChunk {
  layer: number;
  color: number;
  alpha: number;
  mode: number;
  /** Radius in micrometres (width / 2). */
  r: number;
  /** File-authored color or a tint (a fill with a width). */
  own: boolean;
  /** Flat x, y pairs in micrometres. */
  pts: Float32Array;
  pieces: PlotPiece[];
}

export interface PlotTextLabel {
  /** World coordinates in micrometres. */
  x: number;
  y: number;
  /** Font height in micrometres. */
  size: number;
  /** Rotation in degrees (CCW). */
  angleDeg: number;
  layer: number;
  color: number;
  alpha: number;
  text: string;
  flags: number;
}

export interface Plot2DFrame {
  key: string;
  fam: string;
  base: string;
  box: [number, number, number, number];
  edge: [number, number, number, number];
  thick: number;
  note: string;
  warn: boolean;
  chunks: PlotChunk[];
  texts?: PlotTextLabel[];
}

export function decodePlotChunk(o: Record<string, CborValue>): PlotChunk {
  const num = (k: string, d: number): number =>
    typeof o[k] === "number" ? (o[k] as number) : d;
  const layer = num("l", 0);
  const color = num("c", 0);
  const alpha = num("a", 255) / 255;
  const mode = num("m", 1);
  const w = num("w", 0);
  const r = w / 2;
  const own = num("own", 0) === 1 || (mode === 0 && w !== 0);
  const data = o.d instanceof Uint8Array ? o.d : new Uint8Array(0);

  const vr = new VarintReader(data);
  const ptsBuf: number[] = [];
  const pieces: PlotPiece[] = [];
  let px = 0;
  let py = 0;

  while (vr.more()) {
    const info = vr.nextU32();
    const startAt = ptsBuf.length;
    let x0 = Infinity;
    let y0 = Infinity;
    let x1 = -Infinity;
    let y1 = -Infinity;

    if (mode === 2) {
      px = (px + vr.nextI32()) | 0;
      py = (py + vr.nextI32()) | 0;
      ptsBuf.push(px, py);
      x0 = x1 = px;
      y0 = y1 = py;
    } else {
      const n = Math.min(vr.nextU32(), 1 << 20);
      for (let k = 0; k < n && vr.more(); k++) {
        px = (px + vr.nextI32()) | 0;
        py = (py + vr.nextI32()) | 0;
        ptsBuf.push(px, py);
        if (px < x0) x0 = px;
        if (px > x1) x1 = px;
        if (py < y0) y0 = py;
        if (py > y1) y1 = py;
      }
    }

    const ptCount = (ptsBuf.length - startAt) / 2;
    if (ptCount > 0) {
      const kind: 0 | 1 | 2 =
        mode === 2 || ptCount === 1 ? 2 : mode === 0 ? 0 : 1;
      // A fill's bbox is never padded by `w` (for comparison tints, `w` encodes colour).
      const pad = mode === 0 ? 0 : r;
      pieces.push({
        info,
        x0: x0 - pad,
        y0: y0 - pad,
        x1: x1 + pad,
        y1: y1 + pad,
        at: startAt,
        n: ptCount,
        kind,
      });
    }
  }

  return {
    layer,
    color,
    alpha,
    mode,
    r,
    own,
    pts: new Float32Array(ptsBuf),
    pieces,
  };
}

export function decodePlot2DFrame(
  map: Record<string, CborValue>,
  held: PlotChunk[],
  chunkCache?: Map<string, PlotChunk>,
  heldId?: string
): Plot2DFrame | null {
  const rect = (v: CborValue | undefined): [number, number, number, number] =>
    Array.isArray(v) && v.length >= 4
      ? [
          Number(v[0]) || 0,
          Number(v[1]) || 0,
          Number(v[2]) || 0,
          Number(v[3]) || 0,
        ]
      : [0, 0, 0, 0];

  const cs = Array.isArray(map.cs) ? map.cs : [];
  const chunks: PlotChunk[] = [];
  const fresh = new Map<string, PlotChunk>();
  for (const entry of cs) {
    if (typeof entry === "number") {
      if (typeof map.baseId === "string" && map.baseId !== heldId) return null;
      if (!Number.isSafeInteger(entry) || entry < 0 || entry >= held.length) return null;
      chunks.push(held[entry]);
    } else if (typeof entry === "string") {
      const cached = chunkCache?.get(entry);
      if (!cached) return null;
      chunks.push(cached);
    } else if (entry && typeof entry === "object" && !Array.isArray(entry) && !(entry instanceof Uint8Array)) {
      const ch = decodePlotChunk(entry);
      chunks.push(ch);
      if (typeof entry.h === "string" && entry.h) fresh.set(entry.h, ch);
    } else return null;
  }
  // Resolve the entire picture against the cache at entry. Never commit
  // a partial result or evict a hash needed later in the same picture.
  if (chunkCache) {
    for (const [hash, chunk] of fresh) {
      chunkCache.delete(hash);
      chunkCache.set(hash, chunk);
    }
    while (chunkCache.size > 1024) chunkCache.delete(chunkCache.keys().next().value!);
  }

  return {
    key: typeof map.key === "string" ? map.key : "",
    fam: typeof map.fam === "string" ? map.fam : "",
    base: typeof map.base === "string" ? map.base : "",
    box: rect(map.box),
    edge: rect(map.edge),
    thick: typeof map.thick === "number" ? map.thick : 1600,
    note: typeof map.note === "string" ? map.note : "",
    warn: typeof map.warn === "number" ? map.warn !== 0 : false,
    chunks,
  };
}

export interface BloodScenePrim {
  kind: "line" | "polyline" | "poly" | "circle";
  layer: number;
  color: number;
  alpha?: number;
  widthMm?: number;
  ptsMm: number[];
  info?: number;
  filled?: boolean;
  own?: boolean;
}

export interface BloodSceneSnapshot {
  key?: string;
  fam?: string;
  base?: string;
  boxMm?: [number, number, number, number];
  edgeMm?: [number, number, number, number];
  thickMm?: number;
  note?: string;
  warn?: boolean;
  prims?: BloodScenePrim[];
}

/**
 * Convert a `kicad-blood` vector scene snapshot (in millimetres) into a `Plot2DFrame`
 * (in micrometres) so `Plot2DViewer` renders Blood live scenes and CBOR plots identically.
 */
export function decodeBloodSceneFrame(scene: BloodSceneSnapshot): Plot2DFrame {
  const toUm = (mm: number) => Math.round(mm * 1000);
  const prims = Array.isArray(scene.prims) ? scene.prims : [];
  const groups = new Map<string, {
    layer: number;
    color: number;
    alpha: number;
    mode: number;
    r: number;
    own: boolean;
    pts: number[];
    pieces: PlotPiece[];
  }>();

  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;

  for (let i = 0; i < prims.length; i++) {
    const p = prims[i];
    if (!p || !Array.isArray(p.ptsMm) || p.ptsMm.length < 2) continue;
    const mode = p.kind === "circle" && p.filled ? 2 : p.kind === "poly" && p.filled ? 0 : 1;
    const r = Math.max(0, toUm((p.widthMm ?? 0.15) * 0.5));
    const alpha = p.alpha !== undefined ? Math.max(0, Math.min(1, p.alpha)) : 1;
    const own = Boolean(p.own);
    const gKey = `${p.layer}|${p.color}|${Math.round(alpha * 255)}|${mode}|${r}|${own ? 1 : 0}`;
    let g = groups.get(gKey);
    if (!g) {
      g = { layer: p.layer, color: p.color >>> 0, alpha, mode, r, own, pts: [], pieces: [] };
      groups.set(gKey, g);
    }

    const startAt = g.pts.length;
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    const pairCount = Math.floor(p.ptsMm.length / 2);
    for (let k = 0; k < pairCount; k++) {
      const x = toUm(p.ptsMm[k * 2]);
      const y = toUm(p.ptsMm[k * 2 + 1]);
      g.pts.push(x, y);
      if (x < x0) x0 = x;
      if (x > x1) x1 = x;
      if (y < y0) y0 = y;
      if (y > y1) y1 = y;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    const pad = mode === 0 ? 0 : r;
    const kind: 0 | 1 | 2 = mode === 2 || pairCount === 1 ? 2 : mode === 0 ? 0 : 1;
    g.pieces.push({
      info: p.info ?? i,
      x0: x0 - pad,
      y0: y0 - pad,
      x1: x1 + pad,
      y1: y1 + pad,
      at: startAt,
      n: pairCount,
      kind,
    });
  }

  const chunks: PlotChunk[] = [];
  for (const g of groups.values()) {
    chunks.push({
      layer: g.layer,
      color: g.color,
      alpha: g.alpha,
      mode: g.mode,
      r: g.r,
      own: g.own,
      pts: new Float32Array(g.pts),
      pieces: g.pieces,
    });
  }

  const box: [number, number, number, number] = scene.boxMm
    ? [toUm(scene.boxMm[0]), toUm(scene.boxMm[1]), toUm(scene.boxMm[2]), toUm(scene.boxMm[3])]
    : Number.isFinite(minX)
      ? [minX, minY, maxX, maxY]
      : [0, 0, 100_000, 100_000];
  const edge: [number, number, number, number] = scene.edgeMm
    ? [toUm(scene.edgeMm[0]), toUm(scene.edgeMm[1]), toUm(scene.edgeMm[2]), toUm(scene.edgeMm[3])]
    : box;

  return {
    key: scene.key ?? "blood:live",
    fam: scene.fam ?? "pcb",
    base: scene.base ?? "",
    box,
    edge,
    thick: toUm(scene.thickMm ?? 1.6),
    note: scene.note ?? "",
    warn: Boolean(scene.warn),
    chunks,
  };
}

export interface BloodFfiSceneInfo {
  kind: number;
  revision?: number;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export interface BloodFfiScenePrim {
  kind: number;
  layer: number;
  item: number;
  flags: number;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  width: number;
  first: number;
  count: number;
  text?: string;
}

export interface BloodFfiSceneLayer {
  id: number;
  kind?: number;
  name?: string;
}

export interface BloodFfiScenePayload {
  info?: BloodFfiSceneInfo;
  points?: Array<{ x: number; y: number }>;
  layers?: BloodFfiSceneLayer[];
  primitives?: BloodFfiScenePrim[];
}

// Legacy ID, plot index, colour and canonical names. KiCad 10 reuses
// earlier numeric IDs for unrelated layers, so names always take precedence.
const boardLayers: [number, number, number, ...string[]][] = [
  [48, 0, 0x585d84, "b.fab"],
  [46, 1, 0x26e9ff, "b.crtyd", "b.courtyard"],
  [34, 2, 0x00c2c2, "b.paste"],
  [36, 3, 0xe8b2a7, "b.silks", "b.silkscreen"],
  [38, 4, 0x02ffee, "b.mask"],
  [31, 5, 0x4d7fc4, "b.cu"],
  [6, 6, 0x7f9660, "in6.cu"],
  [5, 7, 0xd864ff, "in5.cu"],
  [4, 8, 0x59d459, "in4.cu"],
  [3, 9, 0x00c2c2, "in3.cu"],
  [2, 10, 0xc200c2, "in2.cu"],
  [1, 11, 0xc2c200, "in1.cu"],
  [0, 12, 0xc83434, "f.cu"],
  [-1, 13, 0xd8a840, "*.cu"],
  [39, 14, 0xd864ff, "f.mask"],
  [35, 15, 0xb4a09a, "f.paste"],
  [37, 16, 0xf2eda1, "f.silks", "f.silkscreen"],
  [47, 17, 0xff26e2, "f.crtyd", "f.courtyard"],
  [49, 18, 0xafafaf, "f.fab"],
  [40, 19, 0xc2c2c2, "dwgs.user", "user.drawings"],
  [41, 20, 0x4a7fc4, "cmts.user", "user.comments"],
  [45, 21, 0xff26e2, "margin"],
  [44, 22, 0xd0d2cd, "edge.cuts"],
  [1001, 23, 0xe0e0e0, "via"],
  [1000, 24, 0x111111, "hole"],
  [42, 25, 0x4dc46a, "eco1.user", "user.eco1"],
  [43, 26, 0xc4b04d, "eco2.user", "user.eco2"],
  [32, 27, 0x585d84, "b.adhes", "b.adhesive"],
  [33, 28, 0xafafaf, "f.adhes", "f.adhesive"],
];
const boardStyles = new Map<string | number, [number, number]>();
for (const [id, index, color, ...names] of boardLayers) {
  if (id >= 0) boardStyles.set(id, [index, color]);
  for (const name of names) boardStyles.set(name, [index, color]);
}

export function bloodLayerIndexAndColor(layerId: number, layerName?: string): [number, number] {
  const n = layerName?.trim().toLowerCase();
  const style = boardStyles.get(n || layerId);
  if (style) return style;
  const inner = /^in(\d+)\.cu$/.exec(n || "");
  if (inner) return [25 + Number(inner[1]), 0xc2c200];
  const user = /^user\.(\d+)$/.exec(n || "");
  if (user) return [64 + Number(user[1]), 0x94a3b8];
  // Schematic layers (KB_LAYER_WIRE=2000 .. KB_LAYER_NOTES=2015)
  if (layerId === 2000) return [14, 0x22c55e]; // KB_LAYER_WIRE
  if (layerId === 2001) return [13, 0x3b82f6]; // KB_LAYER_BUS
  if (layerId === 2002) return [15, 0x22c55e]; // KB_LAYER_JUNCTION
  if (layerId === 2003) return [12, 0x64748b]; // KB_LAYER_NO_CONNECT
  if (layerId >= 2004 && layerId <= 2006) return [11, 0xf59e0b]; // local/global/hier labels
  if (layerId === 2007 || layerId === 2008) return [6, 0xd946ef]; // symbol / pin
  if (layerId >= 2009 && layerId <= 2015) return [8, 0xe2e8f0]; // pin names/numbers/ref/val/sheet/notes
  // Unknown board layers draw with Dwgs.User (19), never F.Cu (12)
  return [19, 0x94a3b8];
}

/**
 * Decode the host `kicad.blood.scene` FFI JSON response (nanometre integer coords)
 * into a `Plot2DFrame` (micrometre coords) for `Plot2DViewer`.
 */
export function decodeBloodFfiSceneFrame(
  raw: BloodFfiScenePayload,
  key = "blood:ffi"
): Plot2DFrame {
  const nmToMm = (nm: number) => nm / 1_000_000;
  const nmToUm = (nm: number) => Math.round(nm / 1_000);
  const layerNames = new Map<number, string>();
  for (const l of raw.layers ?? []) {
    if (typeof l.id === "number" && typeof l.name === "string") {
      layerNames.set(l.id, l.name);
    }
  }
  const pts = raw.points ?? [];
  const prims: BloodScenePrim[] = [];
  const texts: PlotTextLabel[] = [];

  for (const p of raw.primitives ?? []) {
    const [layer, color] = bloodLayerIndexAndColor(p.layer, layerNames.get(p.layer));
    const widthMm = Math.max(0.05, nmToMm(p.width || 150_000));
    const filled = (p.flags & 1) !== 0;

    if (p.kind === 5) {
      // KB_PRIM_TEXT
      const label = typeof p.text === "string" ? p.text.replace(/[\u0000-\u001f\u007f\uFFFD]/g, "").trim() : "";
      if (label.length > 0) {
        const sizeNm = p.x1 > 0 ? p.x1 : p.y1 > 0 ? p.y1 : p.width > 0 ? p.width : 1_270_000;
        const angleDeg = typeof p.x2 === "number" ? p.x2 / 10 : 0;
        texts.push({
          x: nmToUm(p.x0),
          y: nmToUm(p.y0),
          size: Math.max(250, nmToUm(sizeNm)),
          angleDeg,
          layer,
          color,
          alpha: 1,
          text: label,
          flags: p.flags || 0,
        });
      }
      continue;
    }

    if (p.kind === 1) {
      // KB_PRIM_LINE
      prims.push({
        kind: "line",
        layer,
        color,
        widthMm,
        ptsMm: [nmToMm(p.x0), nmToMm(p.y0), nmToMm(p.x1), nmToMm(p.y1)],
        info: p.item,
      });
    } else if (p.kind === 2) {
      // KB_PRIM_ARC (start, mid, end -> 3-point polyline fallback)
      prims.push({
        kind: "polyline",
        layer,
        color,
        widthMm,
        ptsMm: [
          nmToMm(p.x0), nmToMm(p.y0),
          nmToMm(p.x1), nmToMm(p.y1),
          nmToMm(p.x2), nmToMm(p.y2),
        ],
        info: p.item,
      });
    } else if (p.kind === 3) {
      // KB_PRIM_CIRCLE (x0,y0 center; x1 radius in nm or x1,y1 point)
      const cx = nmToMm(p.x0);
      const cy = nmToMm(p.y0);
      const rMm = Math.max(0.05, nmToMm(Math.abs(p.x1 || p.width || 250_000)));
      if (filled) {
        prims.push({
          kind: "circle",
          layer,
          color,
          widthMm: rMm * 2,
          ptsMm: [cx, cy],
          filled: true,
          info: p.item,
        });
      } else {
        const ring: number[] = [];
        const segs = 24;
        for (let s = 0; s <= segs; s++) {
          const a = (s / segs) * Math.PI * 2;
          ring.push(cx + Math.cos(a) * rMm, cy + Math.sin(a) * rMm);
        }
        prims.push({ kind: "polyline", layer, color, widthMm, ptsMm: ring, info: p.item });
      }
    } else if (p.kind === 4 || p.kind === 6 || p.kind === 7) {
      // KB_PRIM_POLYGON (4), KB_PRIM_BEZIER (6), KB_PRIM_POLYLINE (7)
      const poly: number[] = [];
      const end = Math.min(pts.length, (p.first || 0) + (p.count || 0));
      for (let i = p.first || 0; i < end; i++) {
        poly.push(nmToMm(pts[i].x), nmToMm(pts[i].y));
      }
      if (poly.length >= 4) {
        prims.push({
          kind: p.kind === 4 ? "poly" : "polyline",
          layer,
          color,
          widthMm,
          ptsMm: poly,
          filled: p.kind === 4 && filled,
          info: p.item,
        });
      }
    }
  }

  const info = raw.info;
  const fam = info?.kind === 3 ? "sch" : "pcb";
  const boxMm: [number, number, number, number] | undefined = info
    ? [nmToMm(info.x0), nmToMm(info.y0), nmToMm(info.x1), nmToMm(info.y1)]
    : undefined;

  const frame = decodeBloodSceneFrame({
    key,
    fam,
    boxMm,
    prims,
  });
  if (texts.length > 0) frame.texts = texts;
  return frame;
}
