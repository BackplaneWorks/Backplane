// A 3D model's mesh in which every corner is written once, read back to the hub's plain mesh bytes. The same sum as
// native/host/crates/bp-kicad-core/src/meshpack.rs, which says the layout; held to the same bytes by web/test/mesh-pack.test.ts.

const EDGES = 15;
const NONE = -1;

/** Varints of one stream. */
class Stream {
  at = 0;
  constructor(private readonly b: Uint8Array) {}
  next(): number {
    let v = 0;
    let shift = 0;
    for (;;) {
      if (this.at >= this.b.length) throw new Error("Invalid packed model");
      const x = this.b[this.at++];
      if (shift < 32) v |= (x & 127) << shift;
      if (x < 128) return v >>> 0;
      shift += 7;
      if (shift > 35) throw new Error("Invalid packed model");
    }
  }
  signed(): number {
    const z = this.next();
    return (z >>> 1) ^ -(z & 1);
  }
  get done(): boolean {
    return this.at === this.b.length;
  }
}

/** The plain mesh (a colour XOR and nine zigzag deltas a triangle, varints) of a packed one of `n` triangles. */
export function unpackMesh(n: number, b: Uint8Array): Uint8Array {
  const bad = () => new Error("Invalid packed model");
  if (b[0] !== 1) throw bad();
  const head = new Stream(b.subarray(1));
  const [colourLen, refLen, xLen, yLen] = [head.next(), head.next(), head.next(), head.next()];
  let from = 1 + head.at;
  if (from + colourLen + n + refLen + xLen + yLen > b.length) throw bad();
  const take = (k: number) => b.subarray(from, (from += k));
  const colours = new Stream(take(colourLen));
  const codes = take(n);
  const refs = new Stream(take(refLen));
  const xs = new Stream(take(xLen));
  const ys = new Stream(take(yLen));
  const zs = new Stream(b.subarray(from));

  // the corners, in the order they were new (at most one a byte of x)
  const ps = new Int32Array(Math.min(n * 3, xLen) * 3);
  let count = 0;
  const fresh = (x: number, y: number, z: number): number => {
    if (count * 3 >= ps.length) throw bad();
    const o = count * 3;
    ps[o] = x + xs.signed();
    ps[o + 1] = y + ys.signed();
    ps[o + 2] = z + zs.signed();
    return count++;
  };
  let last = 0;
  const named = (): number => {
    const r = refs.next();
    if (r === 0) return NONE;
    const z = r - 1;
    last = (last + ((z >>> 1) ^ -(z & 1))) >>> 0;
    if (last >= count) throw bad();
    return last;
  };
  // the last edges (as the next triangle walks them, with the corner across) and the last corners
  const edges = new Int32Array(48).fill(NONE);
  const corners = new Int32Array(16).fill(NONE);
  let e = 0;
  let c = 0;
  const push = (a: number, b2: number, o: number) => {
    const at = (e++ & 15) * 3;
    edges[at] = a;
    edges[at + 1] = b2;
    edges[at + 2] = o;
  };

  let out = new Uint8Array(n * 14 + 64);
  let to = 0;
  const put = (z: number) => {
    while (z >= 128) {
      out[to++] = (z & 127) | 128;
      z >>>= 7;
    }
    out[to++] = z;
  };
  let px = 0;
  let py = 0;
  let pz = 0;
  const corner = (v: number) => {
    const o = v * 3;
    const dx = (ps[o] - px) | 0;
    const dy = (ps[o + 1] - py) | 0;
    const dz = (ps[o + 2] - pz) | 0;
    put(((dx << 1) ^ (dx >> 31)) >>> 0);
    put(((dy << 1) ^ (dy >> 31)) >>> 0);
    put(((dz << 1) ^ (dz >> 31)) >>> 0);
    px = ps[o];
    py = ps[o + 1];
    pz = ps[o + 2];
  };

  let run = 0;
  for (let i = 0; i < n; i++) {
    let xor = 0;
    if (run === 0) {
      xor = colours.next();
      run = colours.next();
      if (run === 0 || run > n - i) throw bad();
    }
    run--;
    if (to + 50 > out.length) {
      const more = new Uint8Array(out.length * 2);
      more.set(out);
      out = more;
    }
    put(xor);
    const way = codes[i] >> 4;
    const low = codes[i] & 15;
    let t0: number, t1: number, t2: number;
    if (way < EDGES) {
      const at = ((e - 1 - way) & 15) * 3;
      t0 = edges[at];
      t1 = edges[at + 1];
      if (t0 === NONE) throw bad();
      if (low === 0) {
        const [a, b2, o] = [t0 * 3, t1 * 3, edges[at + 2] * 3];
        t2 = fresh(ps[a] + ps[b2] - ps[o], ps[a + 1] + ps[b2 + 1] - ps[o + 1], ps[a + 2] + ps[b2 + 2] - ps[o + 2]);
      } else t2 = low === 15 ? named() : corners[(c - low) & 15];
      if (t2 === NONE) throw bad();
      if (low === 0 || low === 15) corners[c++ & 15] = t2;
    } else {
      if (low !== 0) throw bad();
      const t = [0, 0, 0];
      let before = count - 1;
      for (let k = 0; k < 3; k++) {
        let v = named();
        if (v === NONE) v = before < 0 ? fresh(0, 0, 0) : fresh(ps[before * 3], ps[before * 3 + 1], ps[before * 3 + 2]);
        before = t[k] = v;
        corners[c++ & 15] = v;
      }
      [t0, t1, t2] = t;
      push(t1, t0, t2);
    }
    push(t2, t1, t0);
    push(t0, t2, t1);
    corner(t0);
    corner(t1);
    corner(t2);
  }
  if (run !== 0 || !colours.done || !refs.done || !xs.done || !ys.done || !zs.done) throw bad();
  return out.subarray(0, to);
}

/** A frame's `same` (unfold.rs says the layout) with each packed mesh as it was. */
export function unpackSame(same: Uint8Array): Uint8Array {
  const bad = () => new Error("Invalid packed model");
  const dv = new DataView(same.buffer, same.byteOffset, same.byteLength);
  const parts: Uint8Array[] = [];
  let at = 0;
  let size = 0;
  const add = (p: Uint8Array) => {
    parts.push(p);
    size += p.length;
  };
  while (at < same.length) {
    if (at + 16 > same.length) throw bad();
    const [n, places, meshLen, faceLen] = [0, 4, 8, 12].map((o) => dv.getUint32(at + o, true));
    const [mesh, faces] = [at + 16 + places * 48, at + 16 + places * 48 + meshLen];
    if (faces + faceLen > same.length) throw bad();
    const plain = unpackMesh(n, same.subarray(mesh, faces));
    const head = same.slice(at, at + 16);
    new DataView(head.buffer).setUint32(8, plain.length, true);
    add(head);
    add(same.subarray(at + 16, mesh));
    add(plain);
    add(same.subarray(faces, (at = faces + faceLen)));
  }
  const out = new Uint8Array(size);
  let to = 0;
  for (const p of parts) {
    out.set(p, to);
    to += p.length;
  }
  return out;
}
