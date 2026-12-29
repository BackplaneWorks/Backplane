import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { applyPatch, HeldModel } from "../src/viewers/byte-patch";
import { decodeCbor, fnv1a64Hex, type CborValue } from "../src/viewers/cbor";

// written by the hub's own test (native/host/src/wire/bytepatch.rs); the phones' tests read it too
const cases: { name: string; held: string; patch: string; whole: string }[] =
  JSON.parse(readFileSync(new URL("../../test/mobile/model_patch_cases.json", import.meta.url), "utf8"));
const bytes = (s: string) => new Uint8Array(Buffer.from(s, "base64"));
const map = (b: Uint8Array) => decodeCbor(b) as Record<string, CborValue>;
const take = (h: HeldModel, b: Uint8Array) => h.take(b, map(b));

test("the hub's patches give the whole model, one after another", () => {
  expect(cases.length).toBeGreaterThanOrEqual(3);
  let refused = 0;
  for (const c of cases) {
    const h = new HeldModel(), held = bytes(c.held), whole = bytes(c.whole);
    expect(take(h, held)).toBe(held);
    expect(take(h, bytes(c.patch))).toEqual(whole);
    expect(map(whole).mesh).toBeInstanceOf(Uint8Array);
    // once more: the model it was a patch of is no longer the one held. Refused, or (a change in place) the same model again
    const again = take(h, bytes(c.patch));
    if (again) expect(again).toEqual(whole); else refused++;
    expect(take(h, whole)).toBe(whole);
  }
  expect(refused).toBeGreaterThan(0);
});

test("a patch of nothing held, or of another source's model, does not fit", () => {
  const h = new HeldModel(), held = bytes(cases[0].held), patch = bytes(cases[0].patch);
  expect(take(h, patch)).toBeNull();
  h.take(held, { ...map(held), key: "2|/p|other" });
  expect(take(h, patch)).toBeNull();
  h.take(held, map(held));
  const part = { key: "2|/p|b", part: "R1", mesh: new Uint8Array(4) };
  expect(h.take(held, part)).toBe(held); // a part is not the model
  expect(take(h, patch)).toEqual(bytes(cases[0].whole));
  h.clear();
  expect(take(h, patch)).toBeNull();
});

test("what is no patch of these bytes is refused", () => {
  const held = new TextEncoder().encode("0123456789"), h = fnv1a64Hex(held);
  expect(applyPatch(held, [0, 10], h)).toEqual(held);
  expect(applyPatch(held, [held.subarray(0, 4), 4, 6], h)).toEqual(held);
  for (const bad of [[0, 11], [-1, 5], [0, -1], [11, 0], [3], [3, "x"], ["x"], [0, 9]] as CborValue[][]) expect(applyPatch(held, bad, h)).toBeNull();
});

test("the hash is FNV-1a, 64 bits", () => {
  const slow = (b: Uint8Array) => {
    let h = 0xcbf29ce484222325n;
    for (const x of b) h = ((h ^ BigInt(x)) * 0x100000001b3n) & 0xffffffffffffffffn;
    return h.toString(16).padStart(16, "0");
  };
  expect(fnv1a64Hex(new Uint8Array())).toBe("cbf29ce484222325");
  expect(fnv1a64Hex(new TextEncoder().encode("a"))).toBe("af63dc4c8601ec8c");
  let s = 1;
  for (let n = 0; n < 300; n++) {
    const b = Uint8Array.from({ length: n }, () => (s = (s * 48271) % 2147483647) & 255);
    expect(fnv1a64Hex(b)).toBe(slow(b));
  }
});
