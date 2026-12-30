import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { HeldReply, resultText, type Said } from "../src/held-reply";
import { fnv1a64Hex } from "../src/viewers/cbor";

// written by the hub's own test (native/host/src/wire/bytepatch.rs); the phones' tests read it too
const cases: { name: string; held: string; whole: string; reply: { from: string; hash: string; patch: unknown[] } }[] =
  JSON.parse(readFileSync(new URL("../../test/mobile/byte_patch_cases.json", import.meta.url), "utf8"));
const id = (s: string): string => fnv1a64Hex(new TextEncoder().encode(s));
const said = (text: string): Said => ({ result: JSON.parse(text), text });
/** A hub that answers from a list, and what it was asked. */
const hub = (...says: string[]) => {
  const asked: string[] = [];
  return { asked, ask: async (have: string): Promise<Said> => { const t = says[asked.length]; asked.push(have); return said(t); } };
};
const one = JSON.stringify({ sections: [{ id: "needs", title: "Näher dran 漢" }], tabs: [] });
const two = one.replace("Näher dran 漢", "Weiter weg");
const three = one.replace("needs", "recent");
/** As the hub does it: what is the same in front and behind, in bytes. */
const patch = (from: string, to: string, hash = id(to)): string => {
  const a = Buffer.from(from), b = Buffer.from(to);
  let i = 0, j = 0;
  while (a[i] === b[i]) i++;
  while ((b[i] & 0xc0) === 0x80) i--;
  while (a[a.length - 1 - j] === b[b.length - 1 - j]) j++;
  while ((b[b.length - j] & 0xc0) === 0x80) j--;
  return JSON.stringify({ from: id(from), hash, patch: [0, i, b.subarray(i, b.length - j).toString(), a.length - j, j] });
};

test("the hub's own patches give the whole text", async () => {
  expect(cases.length).toBeGreaterThanOrEqual(6);
  for (const c of cases) {
    const wrap = (s: string): Said => ({ result: {}, text: s });
    const h = new HeldReply();
    await h.read(async () => wrap(c.held));
    // the cases are text, not JSON: that the reader reaches JSON.parse says that the hash was right
    const parse = JSON.parse; let got = "";
    JSON.parse = ((s: string) => { got = s; return {}; }) as typeof JSON.parse;
    try { await h.read(async (have) => { expect(have).toBe(c.reply.from); return { result: c.reply, text: null }; }); } finally { JSON.parse = parse; }
    expect(got).toBe(c.whole);
  }
});

test("the second read is a patch of the first, the third of the second", async () => {
  const h = new HeldReply(), b = hub(one, patch(one, two), patch(two, three));
  expect(await h.read(b.ask)).toEqual(JSON.parse(one));
  expect(await h.read(b.ask)).toEqual(JSON.parse(two));
  expect(await h.read(b.ask)).toEqual(JSON.parse(three));
  expect(b.asked).toEqual(["", id(one), id(two)]);
});

test("a patch that does not fit: the whole, asked for once", async () => {
  const h = new HeldReply(), b = hub(one, patch(one, two, "0123456789abcdef"), two, two);
  await h.read(b.ask);
  expect(await h.read(b.ask)).toEqual(JSON.parse(two));
  await h.read(b.ask);
  expect(b.asked).toEqual(["", id(one), "", id(two)]);
  const no = hub(patch(one, two), patch(one, two));
  await expect(new HeldReply().read(no.ask)).rejects.toThrow();
  expect(no.asked).toEqual(["", ""]);
});

test("an older hub sends the whole each time; two reads at once each stand on what they named", async () => {
  const h = new HeldReply(), b = hub(one, two);
  await h.read(b.ask);
  expect(await h.read(b.ask)).toEqual(JSON.parse(two));
  const g = new HeldReply(); await g.read(async () => said(one));
  const got = await Promise.all([two, three].map((x) => g.read(async (have) => { expect(have).toBe(id(one)); await Bun.sleep(1); return said(patch(one, x)); })));
  expect(got).toEqual([JSON.parse(two), JSON.parse(three)]);
});

test("the result's text out of a frame", () => {
  expect(resultText('{"t":"reply","id":7,"ok":true,"result":{"a":{}}}', 7)).toBe('{"a":{}}');
  expect(resultText('{"t":"reply","id":7,"ok":true,"result":{}}', 8)).toBeNull();
  expect(resultText('{"id":7,"t":"reply","ok":true,"result":{}}', 7)).toBeNull();
});
