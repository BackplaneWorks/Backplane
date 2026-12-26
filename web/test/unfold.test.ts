import { expect, test } from "bun:test";
import { unfold } from "../src/viewers/mesh-worker";

// The same case, with the same numbers, as native/host/crates/bp-kicad-core/src/unfold.rs `equal_parts_unfold_to_the_model_written_one_by_one`.
type Tri = [number, number[]];
function mesh(ts: Tri[]): Uint8Array {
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
function same(ts: Tri[], runs: number[], at: number[][]): Uint8Array {
  const d = mesh(ts);
  const b = new Uint8Array(16 + at.length * 48 + d.length + runs.length);
  const v = new DataView(b.buffer);
  [ts.length, at.length, d.length, runs.length].forEach((w, i) => v.setUint32(i * 4, w, true));
  at.flat().forEach((x, i) => v.setFloat32(16 + i * 4, x, true));
  b.set(d, 16 + at.length * 48);
  b.set(runs, 16 + at.length * 48 + d.length);
  return b;
}
const T: Tri[] = [[0xff0000, [0, 0, 0, 100, 0, 0, 0, 100, 0]], [0x00ff00, [0, 0, 0, 0, 100, 0, 0, 0, 100]]];
const places = [
  [0.1, 0, 0, 1000, 0, 0.1, 0, -2000, 0, 0, 0.1, 30],
  [0, -0.1, 0, 5.4, 0.1, 0, 0, 0.5, 0, 0, 0.1, -0.5],
  [-0.1, 0, 0, 0, 0, 0.1, 0, 0, 0, 0, 0.1, 0],
];
const none = new Uint8Array(0);

test("equal parts unfold to the model written one by one", () => {
  const lone: Tri[] = [[7, [5, 5, 5, 6, 5, 5, 5, 6, 5]]];
  const got = unfold(1, mesh(lone), new Uint8Array([1]), same(T, [1, 1], places));
  expect(got.n).toBe(7);
  expect([...got.faces]).toEqual([1, 1, 1, 1, 1, 1, 1]);
  expect([...got.mesh]).toEqual([
    ...mesh([
      ...lone,
      [0xff0000, [1000, -2000, 30, 1010, -2000, 30, 1000, -1990, 30]],
      [0x00ff00, [1000, -2000, 30, 1000, -1990, 30, 1000, -2000, 40]],
      [0xff0000, [5, 1, 0, 5, 11, 0, -5, 1, 0]],
      [0x00ff00, [5, 1, 0, -5, 1, 0, 5, 1, 10]],
      [0xff0000, [0, 0, 0, -10, 0, 0, 0, 10, 0]],
      [0x00ff00, [0, 0, 0, 0, 10, 0, 0, 0, 10]],
    ]),
  ]);
  const two = new Uint8Array([...same(T, [2], places.slice(0, 2)), ...same(T.slice(0, 1), [1], places.slice(0, 2))]);
  const all = unfold(0, none, none, two);
  expect([all.n, ...all.faces]).toEqual([6, 2, 2, 1, 1]);
});

test("a short form that is cut makes nothing", () => {
  const s = same(T, [1, 1], places);
  for (let cut = 1; cut < s.length; cut++) expect(() => unfold(0, none, none, s.subarray(0, cut).slice())).toThrow();
  const wild = same(T, [1, 1], [places[0], [NaN, ...places[1].slice(1)]]);
  expect(() => unfold(0, none, none, wild)).toThrow();
});
