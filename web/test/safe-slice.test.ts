import { describe, expect, test } from "bun:test";
import { safeSlice } from "../src/dom";

describe("safeSlice (r124)", () => {
  test("never splits a UTF-16 surrogate pair at the boundary", () => {
    // 99 'a' + 2-unit emoji '🚀' -> length 101; slicing at 100 would split 🚀 into a lone high surrogate
    const s = "a".repeat(99) + "🚀";
    const cut = safeSlice(s, 100);
    expect(cut).toBe("a".repeat(99));
    expect(cut).not.toMatch(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/);

    // 199 'x' + '🔥' -> length 201; slicing at 200 must keep 199 'x'
    const s2 = "x".repeat(199) + "🔥";
    expect(safeSlice(s2, 200)).toBe("x".repeat(199));

    // When the full emoji fits within max, keep it intact
    const s3 = "a".repeat(98) + "🚀";
    expect(safeSlice(s3, 100)).toBe(s3);
  });
});
