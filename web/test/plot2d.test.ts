import { describe, expect, test } from "bun:test";
import { clipSegment2D } from "../src/viewers/plot2d.ts";

describe("plot2d deep-zoom geometry", () => {
  test("clipSegment2D bounds extreme deep-zoom spans to viewport margin", () => {
    const seg = clipSegment2D(-500_000, 300, 500_000, 300, -50, -50, 850, 650);
    expect(seg).not.toBeNull();
    expect(seg![0]).toBeCloseTo(-50, 4);
    expect(seg![1]).toBeCloseTo(300, 4);
    expect(seg![2]).toBeCloseTo(850, 4);
    expect(seg![3]).toBeCloseTo(300, 4);
  });

  test("clipSegment2D rejects diagonal segments whose AABB overlaps but line misses", () => {
    expect(clipSegment2D(-100, 40, 40, -100, 0, 0, 800, 600)).toBeNull();
  });

  test("clipSegment2D leaves interior segments untouched", () => {
    expect(clipSegment2D(10, 20, 30, 40, 0, 0, 800, 600)).toEqual([10, 20, 30, 40]);
  });
});
