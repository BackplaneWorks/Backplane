import { expect, test } from "bun:test";
import { unpackMesh, unpackSame } from "../src/viewers/mesh-pack";

// The same bytes as native/host/crates/bp-kicad-core/src/meshpack.rs `the_form_is_these_bytes`.
const PACKED = new Uint8Array([1, 4, 3, 10, 10, 7, 6, 14, 2, 240, 0, 16, 0, 112, 16, 32, 5, 0, 0, 0, 0, 200, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200, 1, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0]);
const PLAIN = [7, 0, 0, 4, 200, 1, 0, 0, 0, 200, 1, 0, 0, 199, 1, 199, 1, 0, 200, 1, 200, 1, 0, 199, 1, 0, 0, 0, 0, 0, 0, 200, 1, 0, 0, 0, 200, 1, 0, 0, 199, 1, 199, 1, 0, 200, 1, 200, 1, 0, 199, 1, 0, 0, 0, 200, 1, 199, 1, 0, 0, 199, 1, 0, 200, 1, 200, 1, 0, 0, 0, 0, 0, 199, 1, 199, 1, 0, 200, 1, 0, 0, 14, 199, 1, 200, 1, 0, 200, 1, 0, 0, 0, 200, 1, 0, 0, 199, 1, 199, 1, 0, 200, 1, 200, 1, 0, 199, 1, 0, 0];

test("a packed mesh reads as the hub's own reader reads it", () => {
  expect([...unpackMesh(8, PACKED)]).toEqual(PLAIN);
});

test("a packed mesh that is cut, or not of so many triangles, is refused", () => {
  for (let cut = 0; cut < PACKED.length; cut++) expect(() => unpackMesh(8, PACKED.subarray(0, cut))).toThrow();
  for (const n of [0, 7, 9, 0xffffffff]) expect(() => unpackMesh(n, PACKED)).toThrow();
});

test("each equal part's mesh is unpacked, its counts, places and faces as they came", () => {
  const one = (mesh: number[] | Uint8Array, places: number) => {
    const head = new Uint8Array(16);
    [8, places, mesh.length, 2].forEach((w, i) => new DataView(head.buffer).setUint32(i * 4, w, true));
    return [...head, ...Array.from({ length: places * 48 }, (_, i) => i & 255), ...mesh, 6, 2];
  };
  // not at the start of its buffer, as a frame's bytes come
  const packed = new Uint8Array([9, 9, 9, ...one(PACKED, 3), ...one(PACKED, 1)]).subarray(3);
  expect([...unpackSame(packed)]).toEqual([...one(PLAIN, 3), ...one(PLAIN, 1)]);
  expect(() => unpackSame(packed.subarray(0, packed.length - 1))).toThrow();
});
