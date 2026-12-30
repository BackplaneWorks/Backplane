import { describe, expect, test } from "bun:test";
import { PictureUpload, PictureUploads, type PieceAnswer, type UploadLine } from "../src/picture-uploads";

/** A hub's waiting folder, and a line of `speed` bytes a second that can fall. */
function hub(speed = 1 << 20) {
  const files = new Map<string, number[]>();
  const posts: Array<{ at: number; bytes: number }> = [];
  const h = { files, posts, clock: 0, cutAfter: Infinity, loseAnswer: false, answer: null as null | PieceAnswer, pauses: [] as number[], hang: false };
  const line: UploadLine = {
    now: () => h.clock,
    pause: async (ms) => { h.pauses.push(ms); h.clock += ms; },
    async post(query, body, signal) {
      await Promise.resolve();
      const q = new URLSearchParams(query.slice(query.indexOf("?")));
      const id = `${q.get("thread")}/${q.get("key")}`;
      if (q.get("drop")) { files.delete(id); return { status: 200, have: 0 }; }
      const bytes = body ? [...new Uint8Array(await body.arrayBuffer())] : [];
      posts.push({ at: Number(q.get("at")), bytes: bytes.length });
      if (h.hang) await new Promise((_, no) => signal.addEventListener("abort", () => no(new Error("stopped"))));
      if (h.answer) return h.answer;
      h.clock += 1000 * bytes.length / speed;
      if (bytes.length && --h.cutAfter < 0) { h.cutAfter = Infinity; throw new Error("the line"); }
      const have = files.get(id) ?? [];
      if (bytes.length && Number(q.get("at")) === have.length) files.set(id, [...have, ...bytes]);
      if (bytes.length && h.loseAnswer) { h.loseAnswer = false; throw new Error("the line"); }
      return { status: 200, have: files.get(id)?.length ?? 0 };
    },
  };
  return Object.assign(h, { line });
}
const bytes = (n: number) => Array.from({ length: n }, (_, i) => i % 251);
const picture = (n: number, key = "0011223344556677") => new PictureUpload("t1", key, "a b.png", "image/png", new Blob([new Uint8Array(bytes(n))]));

describe("pictures go up while the message is written", () => {
  test("one that still goes up is said to, one that is there, refused or taken out is not", async () => {
    const h = hub(), all = new PictureUploads(h.line), u = picture(300_000);
    expect(all.going()).toBe(false);
    all.add(u);
    expect(all.going()).toBe(true);
    await u.settled();
    expect(all.going()).toBe(false);
    h.hang = true;
    const v = all.add(picture(1000, "1111111111111111"));
    expect(all.going()).toBe(true);
    all.drop(v);
    expect(all.going()).toBe(false);
    const no = hub(); no.answer = { status: 413 };
    const w = new PictureUploads(no.line), x = w.add(picture(1000));
    await x.settled();
    expect([x.state, w.going()]).toEqual(["refused", false]);
  });

  test("whole, in pieces of a few seconds each, whatever the line", async () => {
    for (const speed of [40_000, 200_000, 50 << 20]) {
      const h = hub(speed), u = picture(3 << 20);
      new PictureUploads(h.line).add(u);
      await u.settled();
      expect(u.state).toBe("there");
      expect(h.files.get("t1/0011223344556677")).toEqual(bytes(3 << 20));
      expect(Math.max(...h.posts.map((p) => p.bytes))).toBeLessThanOrEqual(Math.min(2 << 20, Math.max(256 << 10, speed * 4 + 1)));
    }
  });

  test("after a cut it goes on from what is there, and a lost answer sends nothing twice", async () => {
    const h = hub(100_000), u = picture(2 << 20);
    h.cutAfter = 2;
    const all = new PictureUploads(h.line);
    all.add(u);
    await u.settled();
    expect(h.files.get("t1/0011223344556677")).toEqual(bytes(2 << 20));
    expect(h.posts.reduce((n, p) => n + p.bytes, 0)).toBeLessThan((2 << 20) + 500_000); // one piece again, not the picture
    expect(h.pauses).toEqual([1000]);
    const l = hub(), v = picture(300_000);
    l.loseAnswer = true;
    new PictureUploads(l.line).add(v);
    await v.settled();
    expect(l.files.get("t1/0011223344556677")).toEqual(bytes(300_000));
    expect(l.posts.reduce((n, p) => n + p.bytes, 0)).toBe(300_000);
  });

  test("a new connection ends a piece that hangs on the old one", async () => {
    const h = hub(), u = picture(1000), all = new PictureUploads(h.line);
    h.hang = true;
    all.add(u);
    await new Promise((r) => setTimeout(r, 0));
    h.hang = false;
    all.lineIsNew();
    await u.settled();
    expect(u.state).toBe("there");
  });

  test("taken out: the upload ends, the hub keeps nothing, and the next one goes on", async () => {
    const h = hub(), a = picture(1000), b = picture(500, "ffff223344556677"), all = new PictureUploads(h.line);
    h.hang = true;
    all.add(a);
    all.add(b);
    await new Promise((r) => setTimeout(r, 0));
    h.hang = false;
    all.drop(a);
    await b.settled();
    expect([a.state, b.state]).toEqual(["gone", "there"]);
    expect([...h.files.keys()]).toEqual(["t1/ffff223344556677"]);
  });

  test("refused, or an older hub that takes the piece for a file: the message carries the picture", async () => {
    for (const answer of [{ status: 404 }, { status: 413 }, { status: 200 }]) {
      const h = hub(), u = picture(1000);
      h.answer = answer;
      new PictureUploads(h.line).add(u);
      await u.settled();
      expect(u.state).toBe("refused");
      expect(h.posts).toHaveLength(1);
    }
  });

  test("a hub that lost it gets it again under the same key", async () => {
    const h = hub(), u = picture(1000), all = new PictureUploads(h.line);
    all.add(u);
    await u.settled();
    await Promise.resolve();
    h.files.clear();
    all.again(u);
    await u.settled();
    expect(h.files.get("t1/0011223344556677")).toEqual(bytes(1000));
  });
});
