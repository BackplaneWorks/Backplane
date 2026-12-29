import { describe, expect, it } from "bun:test";
import { fnv1a64Hex } from "../src/viewers/cbor";

function fnv1a64BigInt(b: Uint8Array): string {
  let h = 0xcbf29ce484222325n;
  const prime = 0x100000001b3n;
  const mask = 0xffffffffffffffffn;
  for (let i = 0; i < b.length; i++) {
    h = ((h ^ BigInt(b[i])) * prime) & mask;
  }
  return h.toString(16).padStart(16, "0");
}

function lcgBytes(len: number, seed = 0x12345678): Uint8Array {
  const out = new Uint8Array(len);
  let s = seed >>> 0;
  for (let i = 0; i < len; i++) {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    out[i] = s >>> 24;
  }
  return out;
}

describe("fnv1a64Hex", () => {
  it("matches BigInt FNV-1a for lengths 0..300, all-0, all-255, 200 KB, and 4 MB", () => {
    for (let len = 0; len <= 300; len++) {
      const buf = lcgBytes(len, 0x9e3779b9 + len);
      expect(fnv1a64Hex(buf)).toBe(fnv1a64BigInt(buf));
    }

    const zeros = new Uint8Array(4096);
    expect(fnv1a64Hex(zeros)).toBe(fnv1a64BigInt(zeros));

    const ones = new Uint8Array(4096).fill(0xff);
    expect(fnv1a64Hex(ones)).toBe(fnv1a64BigInt(ones));

    const med = lcgBytes(200_000, 0xdeadbeef);
    expect(fnv1a64Hex(med)).toBe(fnv1a64BigInt(med));

    const big = lcgBytes(4_000_000, 0xcafebabe);
    expect(fnv1a64Hex(big)).toBe(fnv1a64BigInt(big));
  });

  it("matches hub plot::mesh_id vectors", () => {
    // Computed by native/host/crates/bp-kicad-core/src/plot.rs::mesh_id
    expect(fnv1a64Hex(new Uint8Array(0))).toBe("cbf29ce484222325");
    const sample = new Uint8Array([
      ...new TextEncoder().encode("bp-solid-mesh-v1"),
      0x00, 0x01, 0x7f, 0x80, 0xfe, 0xff,
    ]);
    expect(fnv1a64Hex(sample)).toBe("34fbcd33b11e2712");
  });

  it("performs zero BigInt conversions per byte", () => {
    const buf = lcgBytes(1024, 42);
    const origBigInt = globalThis.BigInt;
    let calls = 0;
    const spy = ((v: string | number | bigint | boolean) => {
      calls++;
      return origBigInt(v);
    }) as typeof BigInt;
    spy.asIntN = origBigInt.asIntN;
    spy.asUintN = origBigInt.asUintN;
    globalThis.BigInt = spy;
    try {
      const hex = fnv1a64Hex(buf);
      expect(hex.length).toBe(16);
      expect(calls).toBe(0);
    } finally {
      globalThis.BigInt = origBigInt;
    }
  });
});
