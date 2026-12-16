import { test, expect } from "bun:test";
import { JsonPatch } from "../src/jsonPatch";

test("patch/1 sends UTF-8 literals, sparse replacements, then exact linear deltas", () => {
  const tx = new JsonPatch();
  const rx = new JsonPatch();
  const literal = (x: Uint8Array) => x;
  for (let i = 0; i < 300; i++) {
    const text = JSON.stringify({id: i, m: "thread.open", p: {thread: "λ"}});
    const frame = tx.request(text) as Uint8Array;
    expect(frame[0]).toBe(255);
    if (i === 2) expect([...frame]).toEqual([255, 2, 2]);
    const reply = frame[1] === 0 ? new Uint8Array([7, 0, ...frame.slice(3)]) : new Uint8Array([7, ...frame.slice(1)]);
    expect(new TextDecoder().decode(rx.reply(reply, literal))).toBe(text);
  }
  expect(() => new JsonPatch().reply(new Uint8Array([7,1,0]), literal)).toThrow();
  expect(() => rx.reply(new Uint8Array([7,1,44,255]), literal)).toThrow();
  expect(() => rx.reply(new Uint8Array([7,1,43]), literal)).toThrow();
  expect(rx.reply(new Uint8Array([3,1]), literal)).toEqual(new Uint8Array([3,1]));
});

test("compressed edit scripts preserve insertions, deletions and replacements", () => {
  const rx = new JsonPatch();
  const text = new TextDecoder();
  const base = new TextEncoder().encode("0123456789");
  const init = rx.reply(new Uint8Array([7,0,...base]), x => x);
  expect(text.decode(init)).toBe("0123456789");
  // Keep two, insert A, keep three, skip one, replace one, keep the tail.
  const packet = new Uint8Array([7,3,3,1,9,65,14,0,66]);
  expect(text.decode(rx.reply(packet, x => x))).toBe("01A234B789");
  expect(() => rx.reply(packet, x => x)).toThrow();
  expect(() => rx.reply(new Uint8Array([7,3,3,2,255]), x => x)).toThrow();
});
