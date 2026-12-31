import { describe, expect, test } from "bun:test";
import { formatTime24 } from "../src/chat";

describe("formatTime24", () => {
  test("returns empty string for zero timestamp", () => {
    expect(formatTime24(0)).toBe("");
  });

  test("formats 00:05 at midnight as 00:05 (never Chrome's 24:05)", () => {
    const midnightFive = new Date(2026, 11, 31, 0, 5, 0, 0).getTime();
    expect(formatTime24(midnightFive)).toBe("00:05");
  });

  test("zero-pads single-digit hours and minutes and handles late evening", () => {
    const morning = new Date(2026, 11, 31, 9, 7, 0, 0).getTime();
    const evening = new Date(2026, 11, 31, 23, 59, 0, 0).getTime();
    expect(formatTime24(morning)).toBe("09:07");
    expect(formatTime24(evening)).toBe("23:59");
  });

  test("accepts unix seconds as well as milliseconds", () => {
    const midnightFiveSec = Math.floor(new Date(2026, 11, 31, 0, 5, 0, 0).getTime() / 1000);
    expect(formatTime24(midnightFiveSec)).toBe("00:05");
  });
});
