import { expect, test } from "bun:test";
import { decodePlotChunk, type PlotChunk } from "../src/viewers/cbor";
import { aeChunkColor, aePalette } from "../src/viewers/ae-theme";

test("schematic notes and outlines retain file colors or follow the active theme", () => {
  for (const [l, c] of [[5, 0x0000ff], [5, 0x00ff00], [4, 0xff8000]] as const) {
    const wire = { l, m: 1, w: 200, c, a: 128 };
    const custom = decodePlotChunk({ ...wire, own: 1 });
    const auto = decodePlotChunk(wire);
    expect(custom.r).toBe(100);
    expect(decodePlotChunk({ ...wire, m: 0 }).own).toBe(true);
    for (const light of [false, true]) {
      const color = (ch: PlotChunk) =>
        aeChunkColor(light, "1|sheet", ch.layer, ch.color, ch.alpha, ch.own);
      expect(color(custom)).toEqual([c, 128 / 255]);
      expect(color(auto)).toEqual(aePalette(light).sch[l]);
    }
  }
});
