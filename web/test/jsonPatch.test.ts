import { test, expect } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { RawInflater } from "../src/inflate";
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

// One session from Rust's Deflater::patched. Rust verifies both directions
// against these same bytes in wire/json_patch.rs.
const vectors: {
  frames: { text: string; repeat: number; request: string | null; reply: string }[];
  overflow: string;
} = JSON.parse(readFileSync(join(import.meta.dir, "../../test/fixtures/json_patch.json"), "utf8"));

function packet(hex: string): Uint8Array {
  const raw = Buffer.from(hex, "hex");
  const padded = new Uint8Array(raw.length + 9).fill(0xff);
  padded.set(raw, 5);
  return padded.subarray(5, 5 + raw.length);
}

test("browser and Rust agree on request and reply bytes across a persistent stream", () => {
  const tx = new JsonPatch();
  const rx = new JsonPatch();
  const inflater = new RawInflater();
  const modes: string[] = [];
  for (const { text, repeat, request, reply } of vectors.frames) {
    const json = JSON.stringify({ text: text.repeat(repeat) });
    const sent = tx.request(json);
    if (request === null) {
      expect(new TextEncoder().encode(json).length).toBeGreaterThan(256 << 10);
      expect(sent).toBe(json);
    } else {
      expect(sent).toEqual(packet(request));
    }
    const encoded = packet(reply);
    let mode = String(encoded[1]);
    const raw = rx.reply(encoded, (bytes, max) => {
      expect(bytes.byteOffset).toBe(encoded.byteOffset + 2);
      expect(max).toBe(encoded[1] === 3 ? 512 : undefined);
      const result = inflater.feed(bytes, max);
      if (encoded[1] === 3) mode += "/" + result[0];
      return result;
    });
    modes.push(mode);
    expect(new TextDecoder("utf-8", { fatal: true }).decode(raw)).toBe(json);
  }
  expect(modes).toEqual(["0", "1", "2", "3/1", "3/2", "3/3", "0", "0"]);
});

test("an oversized mode 3 script stops in the inflater at byte 513", () => {
  const encoded = packet(vectors.overflow);
  expect(new RawInflater().feed(encoded.subarray(2)).length).toBe(513);
  const inflater = new RawInflater();
  expect(() => new JsonPatch().reply(encoded, (bytes, max) => {
    expect(max).toBe(512);
    return inflater.feed(bytes, max);
  })).toThrow("inflated frame exceeds limit");
});
