import { expect, test } from "bun:test";
import { project, world } from "../src/viewers/redline";

test("drawing coordinates round-trip after zoom, pan and a narrow resize", () => {
  for (const scale of [0.13, 1, 2750]) {
    const camera = {
      center: [-23.671, 201.716] as [number, number],
      size: [327, 595] as [number, number],
      scale,
      key: "1|/fixture|",
      off: 0,
      dim: 0,
      lift: 255,
      light: false,
    };
    const mm = world(camera, [135.5, 102.125]);
    const [x, y] = project(camera, mm);
    expect(x).toBeCloseTo(135.5, 8);
    expect(y).toBeCloseTo(102.125, 8);
    expect(mm[1]).toBeLessThan(camera.center[1]);
  }
});
