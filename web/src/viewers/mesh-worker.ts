// Web Worker for decoding Backplane 3D solid & streaming part frames off the main thread.
// Mirrors native/gpui/src/viewers/solid.rs (decode_mesh_faces, decode_part_faces)
// and native/gpui/src/viewers/raster.rs (smooth_normals_in).

const MAX_TRIANGLES = Math.floor((64 << 20) / 84);
const CREASE_COS = 0.574;

class Varints {
  at = 0;
  valid = true;
  constructor(private readonly b: Uint8Array) {}
  more(): boolean {
    return this.at < this.b.length;
  }
  next(): number {
    let v = 0;
    let shift = 0;
    while (true) {
      if (this.at >= this.b.length) {
        this.valid = false;
        return 0;
      }
      const byte = this.b[this.at++];
      if (shift < 32) {
        v = (v | ((byte & 0x7f) << shift)) >>> 0;
      }
      if ((byte & 0x80) === 0) return v;
      shift += 7;
      if (shift > 35) {
        this.valid = false;
        return 0;
      }
    }
  }
  signed(): number {
    const u = this.next();
    return (u >>> 1) ^ -(u & 1);
  }
}

function decodeFaceIds(runs: Uint8Array | undefined, n: number): Int32Array | null {
  if (!runs || runs.length === 0) return null;
  const v = new Varints(runs);
  const out = new Int32Array(n);
  let pos = 0;
  let face = 0;
  while (v.more()) {
    const k = v.next();
    if (!v.valid || k === 0 || pos + k > n) return null;
    out.fill(face, pos, pos + k);
    pos += k;
    face++;
  }
  return pos === n ? out : null;
}

function isUniformRigid(
  a0: number, a1: number, a2: number,
  a4: number, a5: number, a6: number,
  a8: number, a9: number, a10: number
): boolean {
  const n0 = a0 * a0 + a1 * a1 + a2 * a2;
  const n1 = a4 * a4 + a5 * a5 + a6 * a6;
  const n2 = a8 * a8 + a9 * a9 + a10 * a10;
  if (!(n0 > 1e-12) || !Number.isFinite(n0 + n1 + n2)) return false;
  const epsLen = n0 * 1e-3;
  if (Math.abs(n1 - n0) > epsLen || Math.abs(n2 - n0) > epsLen) return false;
  const epsDot = n0 * 1e-4;
  return (
    Math.abs(a0 * a4 + a1 * a5 + a2 * a6) <= epsDot &&
    Math.abs(a0 * a8 + a1 * a9 + a2 * a10) <= epsDot &&
    Math.abs(a4 * a8 + a5 * a9 + a6 * a10) <= epsDot
  );
}

export function computeSmoothNormals(
  positions: Float32Array,
  keys: Int32Array,
  n: number,
  faces: Int32Array | null
): Float32Array {
  const nCorners = n * 3;
  const faceN = new Float32Array(nCorners);
  const ang = new Float32Array(nCorners);
  const vid = new Int32Array(nCorners);

  // Open-addressed integer spatial hash table (<= 0.5 load factor, zero string allocations)
  let cap = 16;
  const minCap = nCorners * 2;
  while (cap < minCap) cap <<= 1;
  const mask = cap - 1;
  const slots = new Int32Array(cap);
  slots.fill(-1);
  const uniqCorner = new Int32Array(nCorners);
  let nv = 0;

  for (let t = 0; t < n; t++) {
    const base = t * 9;
    const ax = positions[base], ay = positions[base + 1], az = positions[base + 2];
    const bx = positions[base + 3], by = positions[base + 4], bz = positions[base + 5];
    const cx = positions[base + 6], cy = positions[base + 7], cz = positions[base + 8];

    const e1x = bx - ax, e1y = by - ay, e1z = bz - az;
    const e2x = cx - ax, e2y = cy - ay, e2z = cz - az;
    const nx = e1y * e2z - e1z * e2y;
    const ny = e1z * e2x - e1x * e2z;
    const nz = e1x * e2y - e1y * e2x;
    const lenSq = nx * nx + ny * ny + nz * nz;
    const c0 = t * 3;
    if (lenSq > 1e-24) {
      const area2 = Math.sqrt(lenSq);
      const inv = 1 / area2;
      faceN[c0] = nx * inv;
      faceN[c0 + 1] = ny * inv;
      faceN[c0 + 2] = nz * inv;
      // Reuse |e1 x e2| = area2 for all 3 corners: zero extra cross products, zero extra sqrt, and ang2 = PI - ang0 - ang1
      const a0 = Math.atan2(area2, e1x * e2x + e1y * e2y + e1z * e2z);
      const a1 = Math.atan2(area2, -(e1x * (cx - bx) + e1y * (cy - by) + e1z * (cz - bz)));
      ang[c0] = a0;
      ang[c0 + 1] = a1;
      const a2 = Math.PI - a0 - a1;
      ang[c0 + 2] = a2 > 0 ? a2 : 0;
    }

    for (let k = 0; k < 3; k++) {
      const c = c0 + k;
      const ki = c * 3;
      const kx = keys[ki], ky = keys[ki + 1], kz = keys[ki + 2];
      let h = (Math.imul(kx, 73856093) ^ Math.imul(ky, 19349663) ^ Math.imul(kz, 83492791)) & mask;
      let id = -1;
      while (true) {
        const slot = slots[h];
        if (slot === -1) {
          id = nv++;
          slots[h] = id;
          uniqCorner[id] = ki;
          break;
        }
        const ui = uniqCorner[slot];
        if (keys[ui] === kx && keys[ui + 1] === ky && keys[ui + 2] === kz) {
          id = slot;
          break;
        }
        h = (h + 1) & mask;
      }
      vid[c] = id;
    }
  }

  const start = new Uint32Array(nv + 1);
  for (let c = 0; c < nCorners; c++) start[vid[c] + 1]++;
  for (let i = 0; i < nv; i++) start[i + 1] += start[i];
  const fill = new Uint32Array(start);
  const around = new Uint32Array(nCorners);
  for (let c = 0; c < nCorners; c++) {
    const v = vid[c];
    around[fill[v]++] = c;
  }

  const out = new Float32Array(n * 9);
  for (let c = 0; c < nCorners; c++) {
    const t = (c / 3) | 0;
    const k = c - t * 3;
    const fBase = t * 3;
    const ownX = faceN[fBase], ownY = faceN[fBase + 1], ownZ = faceN[fBase + 2];
    const o = t * 9 + k * 3;
    const v = vid[c];
    const lo = start[v];
    const hi = start[v + 1];
    const deg = hi - lo;
    if (deg <= 1 || deg > 64 || ownX * ownX + ownY * ownY + ownZ * ownZ <= 0) {
      out[o] = ownX;
      out[o + 1] = ownY;
      out[o + 2] = ownZ;
      continue;
    }
    let ax = 0, ay = 0, az = 0;
    if (faces) {
      const ownFace = faces[t];
      for (let j = lo; j < hi; j++) {
        const d = around[j];
        const dt = (d / 3) | 0;
        if (faces[dt] === ownFace) {
          const dfBase = dt * 3;
          const w = ang[d];
          ax += faceN[dfBase] * w;
          ay += faceN[dfBase + 1] * w;
          az += faceN[dfBase + 2] * w;
        }
      }
    } else {
      for (let j = lo; j < hi; j++) {
        const d = around[j];
        const dt = (d / 3) | 0;
        const dfBase = dt * 3;
        const fx = faceN[dfBase], fy = faceN[dfBase + 1], fz = faceN[dfBase + 2];
        if (fx * ownX + fy * ownY + fz * ownZ >= CREASE_COS) {
          const w = ang[d];
          ax += fx * w;
          ay += fy * w;
          az += fz * w;
        }
      }
    }
    const accSq = ax * ax + ay * ay + az * az;
    if (accSq > 1e-20) {
      const inv = 1 / Math.sqrt(accSq);
      out[o] = ax * inv;
      out[o + 1] = ay * inv;
      out[o + 2] = az * inv;
    } else {
      out[o] = ownX;
      out[o + 1] = ownY;
      out[o + 2] = ownZ;
    }
  }
  return out;
}

/**
 * The whole model of a frame whose equal parts are written once (`same`): the mesh and faces the hub sends a client that does not ask
 * for `places`, byte for byte (native/host/crates/bp-kicad-core/src/unfold.rs says the layout and the sum).
 */
export function unfold(n: number, lone: Uint8Array, runs: Uint8Array, same: Uint8Array): { n: number; mesh: Uint8Array; faces: Uint8Array } {
  const bad = () => new Error("Invalid or oversized model");
  const out = { b: new Uint8Array(lone.length + same.length * 4 + 64), at: lone.length };
  out.b.set(lone);
  const room = (k: number) => {
    if (out.at + k <= out.b.length) return;
    const b = new Uint8Array(Math.max(out.b.length * 2, out.at + k));
    b.set(out.b.subarray(0, out.at));
    out.b = b;
  };
  const put = (z: number) => {
    while (z >= 128) {
      out.b[out.at++] = (z & 127) | 128;
      z >>>= 7;
    }
    out.b[out.at++] = z;
  };
  const ints = (count: number, bytes: Uint8Array) => {
    if (count > MAX_TRIANGLES || bytes.length < count * 10) throw bad();
    const v = new Varints(bytes);
    const cols = new Uint32Array(count);
    const at = new Int32Array(count * 9);
    let c = 0;
    const p = [0, 0, 0];
    for (let t = 0; t < count; t++) {
      cols[t] = c = (c ^ v.next()) >>> 0;
      for (let k = 0; k < 9; k++) at[t * 9 + k] = p[k % 3] = (p[k % 3] + v.signed()) | 0;
    }
    if (!v.valid || v.more()) throw bad();
    return { cols, at, c, p };
  };
  let { c, p } = ints(n, lone);
  const faces: Uint8Array[] = [runs];
  let said = n === 0 || runs.length > 0;
  const dv = new DataView(same.buffer, same.byteOffset, same.byteLength);
  let at = 0;
  while (at < same.length) {
    if (at + 16 > same.length) throw bad();
    const [tn, places, meshLen, faceLen] = [0, 4, 8, 12].map((o) => dv.getUint32(at + o, true));
    at += 16;
    n += tn * places;
    if (tn === 0 || places === 0 || n > MAX_TRIANGLES || at + places * 48 + meshLen + faceLen > same.length) throw bad();
    const mats = at;
    at += places * 48;
    const m = ints(tn, same.subarray(at, at + meshLen));
    at += meshLen;
    const own = same.subarray(at, at + faceLen);
    at += faceLen;
    said &&= faceLen > 0;
    const a = new Float64Array(12);
    for (let k = 0; k < places; k++) {
      for (let i = 0; i < 12; i++) {
        a[i] = dv.getFloat32(mats + k * 48 + i * 4, true);
        if (!Number.isFinite(a[i])) throw bad();
      }
      room(tn * 50);
      for (let t = 0; t < tn; t++) {
        put((m.cols[t] ^ c) >>> 0);
        c = m.cols[t];
        for (let v = t * 9; v < t * 9 + 9; v += 3) {
          for (let r = 0; r < 3; r++) {
            const w = Math.floor(a[4 * r] * m.at[v] + a[4 * r + 1] * m.at[v + 1] + a[4 * r + 2] * m.at[v + 2] + a[4 * r + 3] + 0.5) | 0;
            const step = (w - p[r]) | 0;
            p[r] = w;
            put(((step << 1) ^ (step >> 31)) >>> 0);
          }
        }
      }
      faces.push(own);
    }
  }
  const all = new Uint8Array(said ? faces.reduce((s, f) => s + f.length, 0) : 0);
  if (said) faces.reduce((o, f) => (all.set(f, o), o + f.length), 0);
  return { n, mesh: out.b.subarray(0, out.at), faces: all };
}

export function decodeSolid(n: number, bytes: Uint8Array, runs?: Uint8Array) {
  if (n === 0 || n > MAX_TRIANGLES || bytes.length < n * 10) {
    throw new Error("Invalid or oversized model");
  }
  const v = new Varints(bytes);
  let color = 0;
  let px = 0, py = 0, pz = 0;
  const positions = new Float32Array(n * 9);
  const colors = new Uint32Array(n);
  const keys = new Int32Array(n * 9);
  let loX = Infinity, loY = Infinity, loZ = Infinity;
  let hiX = -Infinity, hiY = -Infinity, hiZ = -Infinity;

  for (let t = 0; t < n; t++) {
    color = (color ^ v.next()) >>> 0;
    colors[t] = color;
    const base = t * 9;
    for (let k = 0; k < 3; k++) {
      px = (px + v.signed()) | 0;
      py = (py + v.signed()) | 0;
      pz = (pz + v.signed()) | 0;
      // 10 µm -> mm, right-handed (x, -y, z) matching solid.rs
      const x = px * 0.01;
      const y = -py * 0.01;
      const z = pz * 0.01;
      const o = base + k * 3;
      positions[o] = x;
      positions[o + 1] = y;
      positions[o + 2] = z;
      keys[o] = px;
      keys[o + 1] = py;
      keys[o + 2] = pz;
      if (x < loX) loX = x;
      if (y < loY) loY = y;
      if (z < loZ) loZ = z;
      if (x > hiX) hiX = x;
      if (y > hiY) hiY = y;
      if (z > hiZ) hiZ = z;
    }
    if (!v.valid) throw new Error("Incomplete model");
  }
  if (v.more() || !v.valid) throw new Error("Unexpected model bytes");

  const center: [number, number, number] = [
    (loX + hiX) * 0.5,
    (loY + hiY) * 0.5,
    (loZ + hiZ) * 0.5,
  ];
  const dx = hiX - loX, dy = hiY - loY, dz = hiZ - loZ;
  const radius = Math.max(Math.sqrt(dx * dx + dy * dy + dz * dz) * 0.5, 1e-3);
  const normals = computeSmoothNormals(positions, keys, n, decodeFaceIds(runs, n));
  return { positions, normals, colors, center, radius, triCount: n };
}

export function decodePart(n: number, bytes: Uint8Array, atBytes: Uint8Array, runs?: Uint8Array) {
  if (n === 0 || n > MAX_TRIANGLES || bytes.length < n * 10) {
    throw new Error("Invalid or oversized part");
  }
  if (atBytes.length === 0 || atBytes.length % 48 !== 0) {
    throw new Error("Invalid part placement");
  }
  const instCount = atBytes.length / 48;
  if (n * instCount > MAX_TRIANGLES) throw new Error("Too many part triangles");

  const v = new Varints(bytes);
  let color = 0;
  let px = 0, py = 0, pz = 0;
  const raw = new Int32Array(n * 9);
  const rawCols = new Uint32Array(n);
  for (let t = 0; t < n; t++) {
    color = (color ^ v.next()) >>> 0;
    rawCols[t] = color;
    const base = t * 9;
    for (let k = 0; k < 3; k++) {
      px = (px + v.signed()) | 0;
      py = (py + v.signed()) | 0;
      pz = (pz + v.signed()) | 0;
      raw[base + k * 3] = px;
      raw[base + k * 3 + 1] = py;
      raw[base + k * 3 + 2] = pz;
    }
    if (!v.valid) throw new Error("Incomplete part");
  }
  if (v.more() || !v.valid) throw new Error("Unexpected part bytes");

  const total = n * instCount;
  const positions = new Float32Array(total * 9);
  const colors = new Uint32Array(total);
  const dv = new DataView(atBytes.buffer, atBytes.byteOffset, atBytes.byteLength);
  const singleFaces = decodeFaceIds(runs, n);

  // Fast path: when >= 2 instances are all uniform-scale rigid/reflected transforms,
  // compute smooth normals once on the base part and transform via cofactor(S * M * S).
  let allRigid = instCount >= 2;
  if (allRigid) {
    for (let inst = 0; inst < instCount; inst++) {
      const off = inst * 48;
      if (
        !isUniformRigid(
          dv.getFloat32(off, true), dv.getFloat32(off + 4, true), dv.getFloat32(off + 8, true),
          dv.getFloat32(off + 16, true), dv.getFloat32(off + 20, true), dv.getFloat32(off + 24, true),
          dv.getFloat32(off + 32, true), dv.getFloat32(off + 36, true), dv.getFloat32(off + 40, true)
        )
      ) {
        allRigid = false;
        break;
      }
    }
  }

  if (allRigid) {
    const baseLen = n * 9;
    const basePositions = new Float32Array(baseLen);
    for (let i = 0; i < baseLen; i += 3) {
      basePositions[i] = raw[i] * 0.01;
      basePositions[i + 1] = -raw[i + 1] * 0.01;
      basePositions[i + 2] = raw[i + 2] * 0.01;
    }
    const baseNormals = computeSmoothNormals(basePositions, raw, n, singleFaces);
    const normals = new Float32Array(total * 9);

    for (let inst = 0; inst < instCount; inst++) {
      const off = inst * 48;
      const a0 = dv.getFloat32(off, true);
      const a1 = dv.getFloat32(off + 4, true);
      const a2 = dv.getFloat32(off + 8, true);
      const a3 = dv.getFloat32(off + 12, true);
      const a4 = dv.getFloat32(off + 16, true);
      const a5 = dv.getFloat32(off + 20, true);
      const a6 = dv.getFloat32(off + 24, true);
      const a7 = dv.getFloat32(off + 28, true);
      const a8 = dv.getFloat32(off + 32, true);
      const a9 = dv.getFloat32(off + 36, true);
      const a10 = dv.getFloat32(off + 40, true);
      const a11 = dv.getFloat32(off + 44, true);

      // L = S * M * S with S = diag(1, -1, 1); cofactor(L) preserves sign on reflections (det < 0)
      const l00 = a0, l01 = -a1, l02 = a2;
      const l10 = -a4, l11 = a5, l12 = -a6;
      const l20 = a8, l21 = -a9, l22 = a10;
      const c00 = l11 * l22 - l12 * l21;
      const c01 = l12 * l20 - l10 * l22;
      const c02 = l10 * l21 - l11 * l20;
      const c10 = l02 * l21 - l01 * l22;
      const c11 = l00 * l22 - l02 * l20;
      const c12 = l01 * l20 - l00 * l21;
      const c20 = l01 * l12 - l02 * l11;
      const c21 = l02 * l10 - l00 * l12;
      const c22 = l00 * l11 - l01 * l10;
      const invS = 1 / (Math.hypot(c00, c01, c02) || 1);
      const n00 = c00 * invS, n01 = c01 * invS, n02 = c02 * invS;
      const n10 = c10 * invS, n11 = c11 * invS, n12 = c12 * invS;
      const n20 = c20 * invS, n21 = c21 * invS, n22 = c22 * invS;

      // Pre-scale translation/linear rows by 0.01 (and negate Y row) once per instance
      const p0 = a0 * 0.01, p1 = a1 * 0.01, p2 = a2 * 0.01, p3 = a3 * 0.01;
      const p4 = -a4 * 0.01, p5 = -a5 * 0.01, p6 = -a6 * 0.01, p7 = -a7 * 0.01;
      const p8 = a8 * 0.01, p9 = a9 * 0.01, p10 = a10 * 0.01, p11 = a11 * 0.01;

      colors.set(rawCols, inst * n);
      const dstBase = inst * baseLen;
      for (let i = 0; i < baseLen; i += 3) {
        const x = raw[i], y = raw[i + 1], z = raw[i + 2];
        const o = dstBase + i;
        positions[o] = p0 * x + p1 * y + p2 * z + p3;
        positions[o + 1] = p4 * x + p5 * y + p6 * z + p7;
        positions[o + 2] = p8 * x + p9 * y + p10 * z + p11;

        const bnx = baseNormals[i], bny = baseNormals[i + 1], bnz = baseNormals[i + 2];
        normals[o] = n00 * bnx + n01 * bny + n02 * bnz;
        normals[o + 1] = n10 * bnx + n11 * bny + n12 * bnz;
        normals[o + 2] = n20 * bnx + n21 * bny + n22 * bnz;
      }
    }
    return { positions, normals, colors, triCount: total };
  }

  const keys = new Int32Array(total * 9);
  let outT = 0;

  for (let inst = 0; inst < instCount; inst++) {
    const off = inst * 48;
    const a0 = dv.getFloat32(off, true);
    const a1 = dv.getFloat32(off + 4, true);
    const a2 = dv.getFloat32(off + 8, true);
    const a3 = dv.getFloat32(off + 12, true);
    const a4 = dv.getFloat32(off + 16, true);
    const a5 = dv.getFloat32(off + 20, true);
    const a6 = dv.getFloat32(off + 24, true);
    const a7 = dv.getFloat32(off + 28, true);
    const a8 = dv.getFloat32(off + 32, true);
    const a9 = dv.getFloat32(off + 36, true);
    const a10 = dv.getFloat32(off + 40, true);
    const a11 = dv.getFloat32(off + 44, true);

    for (let t = 0; t < n; t++) {
      colors[outT] = rawCols[t];
      const rb = t * 9;
      const ob = outT * 9;
      for (let k = 0; k < 3; k++) {
        const x = raw[rb + k * 3];
        const y = raw[rb + k * 3 + 1];
        const z = raw[rb + k * 3 + 2];
        const wx = a0 * x + a1 * y + a2 * z + a3;
        const wy = a4 * x + a5 * y + a6 * z + a7;
        const wz = a8 * x + a9 * y + a10 * z + a11;
        keys[ob + k * 3] = Math.round(wx);
        keys[ob + k * 3 + 1] = Math.round(wy);
        keys[ob + k * 3 + 2] = Math.round(wz);
        positions[ob + k * 3] = wx * 0.01;
        positions[ob + k * 3 + 1] = -wy * 0.01;
        positions[ob + k * 3 + 2] = wz * 0.01;
      }
      outT++;
    }
  }

  let allFaces: Int32Array | null = null;
  if (singleFaces) {
    allFaces = new Int32Array(total);
    let maxFace = 0;
    for (let i = 0; i < n; i++) if (singleFaces[i] > maxFace) maxFace = singleFaces[i];
    const stride = maxFace + 1;
    for (let inst = 0; inst < instCount; inst++) {
      const fBase = inst * stride;
      const tBase = inst * n;
      for (let t = 0; t < n; t++) allFaces[tBase + t] = fBase + singleFaces[t];
    }
  }

  const normals = computeSmoothNormals(positions, keys, total, allFaces);
  return { positions, normals, colors, triCount: total };
}

export interface PackedSubBatch {
  positions: Float32Array;
  normals: Int16Array;
  colors: Uint8Array;
  vertCount: number;
}

export interface PackedBatch {
  opaque: PackedSubBatch | null;
  translucent: PackedSubBatch | null;
}

function packSnorm16(v: number): number {
  const q = Math.round(v * 32767);
  return q > 32767 ? 32767 : q < -32767 ? -32767 : q;
}

/**
 * Split decoded triangles into opaque (TT == 0) and translucent (TT > 0) GPU-ready sub-batches
 * off the main thread, quantizing normals to snorm16 (Int16Array, 50% smaller VRAM/upload) and
 * expanding per-triangle colors to per-vertex RGBA Uint8Array.
 */
export function packGpuBatch(
  positions: Float32Array,
  normals: Float32Array,
  triColors: Uint32Array
): PackedBatch {
  const triCount = triColors.length;
  let opqTris = 0;
  let trnTris = 0;
  for (let t = 0; t < triCount; t++) {
    if ((triColors[t] >>> 24) === 0) opqTris++;
    else trnTris++;
  }

  // Zero-copy positions fast path when all triangles share one pass (typical for STEP/CAD models & parts)
  if (trnTris === 0 || opqTris === 0) {
    const nLen = triCount * 9;
    const nrm16 = new Int16Array(nLen);
    for (let i = 0; i < nLen; i++) nrm16[i] = packSnorm16(normals[i]);
    const colBytes = new Uint8Array(triCount * 12);
    for (let t = 0; t < triCount; t++) {
      const c = triColors[t];
      const a = 255 - ((c >>> 24) & 0xff);
      const r = (c >>> 16) & 0xff;
      const g = (c >>> 8) & 0xff;
      const b = c & 0xff;
      const d = t * 12;
      colBytes[d] = r; colBytes[d + 1] = g; colBytes[d + 2] = b; colBytes[d + 3] = a;
      colBytes[d + 4] = r; colBytes[d + 5] = g; colBytes[d + 6] = b; colBytes[d + 7] = a;
      colBytes[d + 8] = r; colBytes[d + 9] = g; colBytes[d + 10] = b; colBytes[d + 11] = a;
    }
    const sub: PackedSubBatch = { positions, normals: nrm16, colors: colBytes, vertCount: triCount * 3 };
    return trnTris === 0 ? { opaque: sub, translucent: null } : { opaque: null, translucent: sub };
  }

  const opqPos = new Float32Array(opqTris * 9);
  const opqNrm = new Int16Array(opqTris * 9);
  const opqCol = new Uint8Array(opqTris * 12);

  const trnPos = new Float32Array(trnTris * 9);
  const trnNrm = new Int16Array(trnTris * 9);
  const trnCol = new Uint8Array(trnTris * 12);

  let oi = 0;
  let ti = 0;
  for (let t = 0; t < triCount; t++) {
    const c = triColors[t];
    const clear = (c >>> 24) & 0xff;
    const a = 255 - clear;
    const r = (c >>> 16) & 0xff;
    const g = (c >>> 8) & 0xff;
    const b = c & 0xff;
    const src9 = t * 9;

    if (clear === 0) {
      const dst9 = oi * 9;
      for (let j = 0; j < 9; j++) {
        opqPos[dst9 + j] = positions[src9 + j];
        opqNrm[dst9 + j] = packSnorm16(normals[src9 + j]);
      }
      const d = oi * 12;
      opqCol[d] = r; opqCol[d + 1] = g; opqCol[d + 2] = b; opqCol[d + 3] = 255;
      opqCol[d + 4] = r; opqCol[d + 5] = g; opqCol[d + 6] = b; opqCol[d + 7] = 255;
      opqCol[d + 8] = r; opqCol[d + 9] = g; opqCol[d + 10] = b; opqCol[d + 11] = 255;
      oi++;
    } else {
      const dst9 = ti * 9;
      for (let j = 0; j < 9; j++) {
        trnPos[dst9 + j] = positions[src9 + j];
        trnNrm[dst9 + j] = packSnorm16(normals[src9 + j]);
      }
      const d = ti * 12;
      trnCol[d] = r; trnCol[d + 1] = g; trnCol[d + 2] = b; trnCol[d + 3] = a;
      trnCol[d + 4] = r; trnCol[d + 5] = g; trnCol[d + 6] = b; trnCol[d + 7] = a;
      trnCol[d + 8] = r; trnCol[d + 9] = g; trnCol[d + 10] = b; trnCol[d + 11] = a;
      ti++;
    }
  }

  return {
    opaque: { positions: opqPos, normals: opqNrm, colors: opqCol, vertCount: opqTris * 3 },
    translucent: { positions: trnPos, normals: trnNrm, colors: trnCol, vertCount: trnTris * 3 },
  };
}

/**
 * Direct instanced decoder for solid frames carrying `same` (equal parts written once):
 * skips unfold()'s varint re-encode/re-decode completely and computes smooth normals ONCE per
 * template (when placements are uniform-scale rigid/reflected), stamping instances directly into
 * the final output buffers.
 */
export function decodeSolidWithSame(
  nLone: number,
  lone: Uint8Array,
  runs: Uint8Array | undefined,
  same: Uint8Array
) {
  const bad = () => new Error("Invalid or oversized model");
  if (nLone > MAX_TRIANGLES || lone.length < nLone * 10) throw bad();

  const dv = new DataView(same.buffer, same.byteOffset, same.byteLength);
  interface SameEntry {
    tn: number;
    places: number;
    matsOff: number;
    meshOff: number;
    meshLen: number;
    faceOff: number;
    faceLen: number;
  }
  const entries: SameEntry[] = [];
  let totalTris = nLone;
  let at = 0;
  while (at < same.length) {
    if (at + 16 > same.length) throw bad();
    const tn = dv.getUint32(at, true);
    const places = dv.getUint32(at + 4, true);
    const meshLen = dv.getUint32(at + 8, true);
    const faceLen = dv.getUint32(at + 12, true);
    at += 16;
    if (tn === 0 || places === 0) throw bad();
    totalTris += tn * places;
    if (totalTris > MAX_TRIANGLES || at + places * 48 + meshLen + faceLen > same.length) throw bad();
    const matsOff = at;
    const meshOff = matsOff + places * 48;
    const faceOff = meshOff + meshLen;
    at = faceOff + faceLen;
    for (let k = 0; k < places; k++) {
      const mOff = matsOff + k * 48;
      for (let i = 0; i < 12; i++) {
        if (!Number.isFinite(dv.getFloat32(mOff + i * 4, true))) throw bad();
      }
    }
    entries.push({ tn, places, matsOff, meshOff, meshLen, faceOff, faceLen });
  }
  if (totalTris === 0) throw bad();

  const positions = new Float32Array(totalTris * 9);
  const normals = new Float32Array(totalTris * 9);
  const colors = new Uint32Array(totalTris);
  let loX = Infinity, loY = Infinity, loZ = Infinity;
  let hiX = -Infinity, hiY = -Infinity, hiZ = -Infinity;

  let outTri = 0;
  if (nLone > 0) {
    const loneRes = decodeSolid(nLone, lone, runs);
    positions.set(loneRes.positions, 0);
    normals.set(loneRes.normals, 0);
    colors.set(loneRes.colors, 0);
    const loneLen = nLone * 9;
    for (let i = 0; i < loneLen; i += 3) {
      const x = loneRes.positions[i], y = loneRes.positions[i + 1], z = loneRes.positions[i + 2];
      if (x < loX) loX = x;
      if (y < loY) loY = y;
      if (z < loZ) loZ = z;
      if (x > hiX) hiX = x;
      if (y > hiY) hiY = y;
      if (z > hiZ) hiZ = z;
    }
    outTri = nLone;
  } else if (lone.length > 0) {
    throw bad();
  }

  for (const e of entries) {
    const partMesh = same.subarray(e.meshOff, e.meshOff + e.meshLen);
    const partAt = same.subarray(e.matsOff, e.matsOff + e.places * 48);
    const partFaces = e.faceLen > 0 ? same.subarray(e.faceOff, e.faceOff + e.faceLen) : undefined;
    const partRes = decodePart(e.tn, partMesh, partAt, partFaces);
    const pOff = outTri * 9;
    positions.set(partRes.positions, pOff);
    normals.set(partRes.normals, pOff);
    colors.set(partRes.colors, outTri);
    const pLen = partRes.positions.length;
    for (let i = 0; i < pLen; i += 3) {
      const x = partRes.positions[i], y = partRes.positions[i + 1], z = partRes.positions[i + 2];
      if (x < loX) loX = x;
      if (y < loY) loY = y;
      if (z < loZ) loZ = z;
      if (x > hiX) hiX = x;
      if (y > hiY) hiY = y;
      if (z > hiZ) hiZ = z;
    }
    outTri += partRes.triCount;
  }

  const center: [number, number, number] = [
    (loX + hiX) * 0.5,
    (loY + hiY) * 0.5,
    (loZ + hiZ) * 0.5,
  ];
  const dx = hiX - loX, dy = hiY - loY, dz = hiZ - loZ;
  const radius = Math.max(Math.sqrt(dx * dx + dy * dy + dz * dz) * 0.5, 1e-3);
  return { positions, normals, colors, center, radius, triCount: totalTris };
}

/** Decompress gzip/deflate/deflate-raw wire payloads off-thread via native DecompressionStream. */
export async function maybeDecompress(bytes: Uint8Array | undefined, enc?: string): Promise<Uint8Array | undefined> {
  if (!bytes || !enc) return bytes;
  const fmt =
    enc === "gzip" || enc === "deflate" || enc === "deflate-raw"
      ? enc
      : enc === "auto" && bytes.length >= 2 && bytes[0] === 0x1f && bytes[1] === 0x8b
        ? "gzip"
        : null;
  if (!fmt) return bytes;
  if (typeof DecompressionStream === "undefined") {
    throw new Error(`Compressed mesh (${fmt}) requires DecompressionStream`);
  }
  const ds = new DecompressionStream(fmt);
  const writer = ds.writable.getWriter();
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  void writer.write(copy).then(() => writer.close());
  const buf = await new Response(ds.readable).arrayBuffer();
  return new Uint8Array(buf);
}

function collectTransfers(packed: PackedBatch): Transferable[] {
  const transfers: Transferable[] = [];
  if (packed.opaque) {
    transfers.push(
      packed.opaque.positions.buffer,
      packed.opaque.normals.buffer,
      packed.opaque.colors.buffer
    );
  }
  if (packed.translucent) {
    transfers.push(
      packed.translucent.positions.buffer,
      packed.translucent.normals.buffer,
      packed.translucent.colors.buffer
    );
  }
  return transfers;
}

if (typeof self !== "undefined") {
  self.onmessage = async (ev: MessageEvent) => {
    const msg = ev.data;
    try {
      const enc: string | undefined = typeof msg.enc === "string" ? msg.enc : undefined;
      if (msg.kind === "solid") {
        const mesh = enc ? ((await maybeDecompress(msg.mesh, enc)) ?? msg.mesh) : msg.mesh;
        const faces = enc && msg.faces ? await maybeDecompress(msg.faces, enc) : msg.faces;
        const same = enc && msg.same ? await maybeDecompress(msg.same, enc) : msg.same;
        const res = same
          ? decodeSolidWithSame(msg.n, mesh, faces, same)
          : decodeSolid(msg.n, mesh, faces);
        const packed = packGpuBatch(res.positions, res.normals, res.colors);
        (self as unknown as Worker).postMessage(
          {
            id: msg.id,
            kind: "solid",
            key: msg.key,
            packed,
            center: res.center,
            radius: res.radius,
            triCount: res.triCount,
          },
          collectTransfers(packed)
        );
      } else if (msg.kind === "part") {
        const mesh = enc ? ((await maybeDecompress(msg.mesh, enc)) ?? msg.mesh) : msg.mesh;
        const faces = enc && msg.faces ? await maybeDecompress(msg.faces, enc) : msg.faces;
        const res = decodePart(msg.n, mesh, msg.at, faces);
        const packed = packGpuBatch(res.positions, res.normals, res.colors);
        (self as unknown as Worker).postMessage(
          {
            id: msg.id,
            kind: "part",
            key: msg.key,
            partId: msg.partId,
            refs: msg.refs,
            done: msg.done,
            packed,
            triCount: res.triCount,
          },
          collectTransfers(packed)
        );
      }
    } catch (err) {
      (self as unknown as Worker).postMessage({
        id: msg.id,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  };
}
