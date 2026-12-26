import { describe, expect, test } from "bun:test";
import { looksText } from "../src/viewers/archive-model";

const utf8 = (s: string) => new TextEncoder().encode(s);

describe("archive-model: text or bytes", () => {
  test("text whose last characters take several bytes is text", () => {
    for (const s of ["Größe", "日本語", "Résistance é", "10kΩ ±5%", "ok 🔥"]) expect(looksText(utf8(s))).toBe(true);
  });
  test("bytes that stop inside a character are still text", () => {
    const b = utf8("基板の配線を確認してください。".repeat(400));
    for (const n of [511, 512, 513, 8191, 8192, 8193, b.length]) expect(looksText(b.subarray(0, n))).toBe(true);
  });
  test("Latin-1 is text; a NUL, control bytes and a broken character in the middle are not", () => {
    expect(looksText(Uint8Array.from([0x47, 0x72, 0xf6, 0xdf, 0x65, 0x20, 0x31, 0x32]))).toBe(true);
    expect(looksText(utf8("a\0b"))).toBe(false);
    expect(looksText(Uint8Array.from([1, 2, 3, 4, 5, 6, 7, 8]))).toBe(false);
    expect(looksText(Uint8Array.from([0x61, 0xe6, 0x97, 0x61, 0x62, 0x63, 0x64, 0x65]))).toBe(false);
    // Stray continuation / C1-range invalid UTF-8 bytes are rejected even at the end of the buffer,
    // while invalid UTF-8 in the printable Latin-1 range (0xa0..0xff) still falls back to Latin-1 text.
    expect(looksText(Uint8Array.from([0x61, 0x80, 0x62]))).toBe(false);
    expect(looksText(Uint8Array.from([0x61, 0x80]))).toBe(false);
    expect(looksText(Uint8Array.from([0x61, 0xff]))).toBe(true);
  });
});
