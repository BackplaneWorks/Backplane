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
