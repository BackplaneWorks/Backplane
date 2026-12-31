import { plotOffer } from "../src/viewers/viewer-tools";
import { expect, test } from "bun:test";
import { decodePlot2DFrame, type PlotChunk } from "../src/viewers/cbor";

test("a large sheet resolves its final hash before eviction", () => {
  const cache = new Map<string, PlotChunk>();
  const old = decodePlot2DFrame({ cs: [{ h: "old", l: 3 }] }, [], cache)!;
  const fresh = Array.from({ length: 1025 }, (_, i) => ({ h: String(i), l: 1 }));
  const frame = decodePlot2DFrame({ cs: [...fresh, "old"] }, [], cache)!;
  expect(frame.chunks[1025]).toBe(old.chunks[0]);
  expect(cache.size).toBe(1024);
  expect(decodePlot2DFrame({ cs: [{ h: "new" }, "old"] }, [], cache)).toBeNull();
  expect(cache.has("new")).toBe(false);
});

test("a skipped sheet save cannot silently reuse a board or older sheet index", () => {
  const old = decodePlot2DFrame({ cs: [{ l: 3 }] }, [])!;
  const delta = { key: "1|p|sheet", base: "1|p|sheet", baseId: "second", cs: [0] };
  for (const id of ["board", "first", undefined]) {
    expect(decodePlot2DFrame(delta, old.chunks, undefined, id)).toBeNull();
  }
  expect(decodePlot2DFrame(delta, old.chunks, undefined, "second")?.chunks).toEqual(old.chunks);
  expect(decodePlot2DFrame({ cs: [0, 1] }, old.chunks)).toBeNull();
});

test("plain 3D offers the board pieces except on retry or an older hub", () => {
  const cache = new Map<string, PlotChunk>();
  expect(plotOffer("3d", true, false, true, cache)).toEqual([]);
  decodePlot2DFrame({ cs: [{ h: "a" }, { h: "b" }] }, [], cache);
  expect(plotOffer("3d", true, false, true, cache)).toEqual(["a", "b"]);
  expect(plotOffer("3d", true, true, true, cache)).toBeUndefined();
  expect(plotOffer("3d", true, false, false, cache)).toBeUndefined();
  expect(plotOffer("3d", false, false, true, cache)).toBeUndefined();
  expect(plotOffer("mech", false, false, true, cache)).toBeUndefined();
});

test("a changed board reuses only matching pieces and never offers evicted ones", () => {
  const cache = new Map<string, PlotChunk>();
  const before = decodePlot2DFrame({ cs: [{ h: "old" }, { h: "same" }] }, [], cache)!;
  const next = decodePlot2DFrame({ cs: [{ h: "new", l: 4 }, "same"] }, [], cache)!;
  expect(next.chunks[0]).not.toBe(before.chunks[0]);
  expect(next.chunks[1]).toBe(before.chunks[1]);
  decodePlot2DFrame({ cs: Array.from({ length: 1023 }, (_, i) => ({ h: String(i) })) }, [], cache);
  const ids = plotOffer("3d", true, false, true, cache)!;
  expect(ids).toHaveLength(1024);
  expect(ids).not.toContain("old");
  expect(ids).toContain("new");
});
