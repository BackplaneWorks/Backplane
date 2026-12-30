import { afterEach, beforeEach, describe, expect, jest, test } from "bun:test";
import { FileUploads, type FileAnswer } from "../src/file-uploads";
import { browserLine } from "../src/picture-uploads";

type Way = (moved: (n: number) => void) => FileAnswer | "cut" | "hang";
/** A hub that keeps what arrives, and a line that goes each try's own way; past the last way it is fine. */
function hub(ways: Way[] = []) {
  const h = { kept: new Map<string, number>(), tries: [] as string[], asked: 0, silent: 0, offline: 0, back: [] as Array<() => void>, pauses: [] as number[], keys: 0, live: null as null | ((n: number) => void) };
  const up = new FileUploads({
    key: () => `k${++h.keys}`,
    pause: async (ms) => { h.pauses.push(ms); },
    online: async (signal) => { if (h.offline) await new Promise<void>((ok) => { h.offline--; h.back.push(ok); signal.addEventListener("abort", () => ok()); }); },
    asks: async () => { h.asked++; return h.silent-- <= 0; },
    post: (query, body, signal, moved) => new Promise((ok, fail) => {
      const key = new URLSearchParams(query.slice(query.indexOf("?"))).get("key")!;
      h.tries.push(key);
      h.live = moved;
      signal.addEventListener("abort", () => fail(new Error("aborted")));
      const whole = () => { h.kept.set(key, body.size); moved(body.size); return { status: 200, attached: `/att/t1/${key}-a.pdf` }; };
      const r = ways.length ? ways.shift()!(moved) : whole();
      if (r === "cut") fail(new Error("the line"));
      else if (r !== "hang") ok(r);
    }),
  }, () => "did not reach the hub");
  return Object.assign(h, { up });
}
const file = (n: number) => new File([new Uint8Array(n)], "a.pdf", { type: "application/pdf" });
const turn = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };
const cutAt = (n: number): Way => (moved) => { moved(n); return "cut"; };
/** How a send ends, once it has. */
function watch(p: Promise<string>) { const w = { end: "" }; p.then((x) => { w.end = x; }, (e) => { w.end = `failed: ${e.message}`; }); return w; }

beforeEach(() => { jest.useFakeTimers(); });
afterEach(() => { jest.useRealTimers(); });

describe("a video or a PDF over a line that fails", () => {
  test("starts again by itself under a new key, and only the file that was answered is named", async () => {
    const h = hub([cutAt(400_000)]), w = watch(h.up.send("t1", file(1_000_000), "a.pdf", new AbortController().signal));
    await turn();
    expect(h.tries).toEqual(["k1", "k2"]);
    expect(w.end).toBe("/att/t1/k2-a.pdf");
  });

  test("arrived whole, the answer lost: it goes again, and one path comes back", async () => {
    let first = "";
    const lost: Way = (moved) => { first = h.tries[0]; moved(1_000_000); return "cut"; };
    const h = hub([lost]), w = watch(h.up.send("t1", file(1_000_000), "a.pdf", new AbortController().signal));
    await turn();
    expect([first, h.tries, w.end]).toEqual(["k1", ["k1", "k2"], "/att/t1/k2-a.pdf"]);
  });

  test("a slow line that moves is left alone for hours, also when the page connects anew", async () => {
    const h = hub([() => "hang"]), w = watch(h.up.send("t1", file(200 << 20), "a.mp4", new AbortController().signal));
    for (let i = 1; i <= 400; i++) {
      jest.advanceTimersByTime(19_000);
      h.live!(i * 1_000);
      if (i % 3 === 0) h.up.lineIsNew();
      await turn();
    }
    expect([h.tries, w.end]).toEqual([["k1"], ""]);
  });

  test("nothing moves: ended after 2 minutes, 20 s after a new connection", async () => {
    const h = hub([() => "hang", () => "hang"]), w = watch(h.up.send("t1", file(1_000_000), "a.pdf", new AbortController().signal));
    jest.advanceTimersByTime(119_000); await turn();
    expect(h.tries).toHaveLength(1);
    jest.advanceTimersByTime(1_000); await turn();
    expect(h.tries).toHaveLength(2);
    h.up.lineIsNew();
    jest.advanceTimersByTime(19_000); await turn();
    expect(h.tries).toHaveLength(2);
    jest.advanceTimersByTime(1_000); await turn();
    expect([h.tries.length, w.end]).toEqual([3, "/att/t1/k3-a.pdf"]);
  });

  test("the browser has all of it and the line is slow: a new connection does not end it, and the next try has longer", async () => {
    const all: Way = (moved) => { moved(1_000_000); return "hang"; };
    const h = hub([all, all]), w = watch(h.up.send("t1", file(1_000_000), "a.pdf", new AbortController().signal));
    h.up.lineIsNew();
    jest.advanceTimersByTime(119_000); h.up.lineIsNew(); await turn();
    expect(h.tries).toHaveLength(1);
    jest.advanceTimersByTime(1_000); await turn();
    expect(h.tries).toHaveLength(2);
    jest.advanceTimersByTime(239_000); await turn();
    expect(h.tries).toHaveLength(2);
    jest.advanceTimersByTime(1_000); await turn();
    expect([h.tries.length, w.end]).toEqual([3, "/att/t1/k3-a.pdf"]);
  });

  test("the same count again is no movement", async () => {
    const h = hub([() => "hang"]);
    watch(h.up.send("t1", file(1_000_000), "a.pdf", new AbortController().signal));
    h.live!(5_000);
    for (let i = 0; i < 12; i++) { jest.advanceTimersByTime(10_000); h.live!(5_000); }
    await turn();
    expect(h.tries).toHaveLength(2);
  });

  test("what the hub refuses ends it at once with the hub's words", async () => {
    for (const [answer, said] of [
      [{ status: 413, text: "attachments are limited to 512 MB" }, "attachments are limited to 512 MB"],
      [{ status: 404, text: "No folder for this thread" }, "No folder for this thread"],
      [{ status: 401 }, "Upload failed"], [{ status: 500, text: "no space left" }, "no space left"],
    ] as Array<[FileAnswer, string]>) {
      const h = hub([() => answer]), w = watch(h.up.send("t1", file(1000), "a.pdf", new AbortController().signal));
      await turn();
      expect([h.tries.length, w.end]).toEqual([1, `failed: ${said}`]);
    }
    const h = hub([() => ({ status: 502 })]), w = watch(h.up.send("t1", file(1000), "a.pdf", new AbortController().signal));
    await turn();
    expect([h.tries.length, w.end]).toEqual([2, "/att/t1/k2-a.pdf"]); // a tunnel's word for a hub that is away
  });

  test("four tries in a row that get no further end it; one that gets further begins the count anew", async () => {
    const same = hub([1, 2, 3, 4, 5].map((i) => cutAt(200_000 + i))), w = watch(same.up.send("t1", file(9 << 20), "a.mp4", new AbortController().signal));
    await turn(); await turn(); await turn();
    expect([same.tries.length, w.end]).toEqual([4, "failed: did not reach the hub"]);
    const more = hub([1, 2, 3, 4, 5, 6, 7].map((i) => cutAt(i << 20))), m = watch(more.up.send("t1", file(9 << 20), "a.mp4", new AbortController().signal));
    for (let i = 0; i < 8; i++) await turn();
    expect([more.tries.length, m.end]).toEqual([8, "/att/t1/k8-a.pdf"]);
  });

  test("a try begins when a small question got through, not over lines that are gone too", async () => {
    const h = hub([cutAt(0)]);
    h.silent = 3;
    const w = watch(h.up.send("t1", file(1000), "a.pdf", new AbortController().signal));
    await turn(); await turn();
    expect([h.asked, h.tries.length, h.pauses, w.end]).toEqual([4, 2, [1000, 2000, 4000, 8000], "/att/t1/k2-a.pdf"]);
  });

  test("taken back while it waits between two tries: it ends, and nothing more goes up", async () => {
    const h = hub([cutAt(1000)]), stop = new AbortController();
    h.offline = 1;
    const w = watch(h.up.send("t1", file(5000), "a.pdf", stop.signal));
    await turn();
    expect([h.tries.length, w.end]).toEqual([1, ""]);
    stop.abort(); await turn();
    expect([h.tries.length, h.asked, w.end]).toEqual([1, 0, "failed: upload: stopped"]);
  });

  test("where nobody can take it back (a command) it is tried once, as ever", async () => {
    const h = hub([cutAt(1000)]), w = watch(h.up.send("t1", file(5000), "a.pdf"));
    await turn();
    expect([h.tries.length, w.end]).toEqual([1, "failed: did not reach the hub"]);
  });

  test("and has 8 minutes without movement, whether bytes are still to go or not, and whatever connection comes", async () => {
    for (const there of [400_000, 1_000_000]) {
      const h = hub([(moved) => { moved(there); return "hang"; }]), w = watch(h.up.send("t1", file(1_000_000), "a.pdf"));
      jest.advanceTimersByTime(60_000); h.up.lineIsNew();
      jest.advanceTimersByTime(419_000); await turn();
      expect(w.end).toBe("");
      jest.advanceTimersByTime(1_000); await turn();
      expect([h.tries.length, w.end]).toEqual([1, "failed: did not reach the hub"]);
    }
  });
});

test("the question how much is there has 10 s, a piece a minute, a whole file no limit", async () => {
  const had = (globalThis as Record<string, unknown>).XMLHttpRequest, limits: number[] = [];
  (globalThis as Record<string, unknown>).XMLHttpRequest = class {
    timeout = 0; upload = {}; status = 200; responseText = "{}"; onload = () => {};
    open() {} send() { limits.push(this.timeout); this.onload(); }
  };
  try {
    const signal = new AbortController().signal, off = () => () => {};
    await browserLine(off).post("/attach", null, signal, () => {});
    await browserLine(off).post("/attach", new Blob(["x"]), signal, () => {});
    await browserLine(off, () => 0).post("/attach", new Blob(["x"]), signal, () => {});
  } finally { (globalThis as Record<string, unknown>).XMLHttpRequest = had; }
  expect(limits).toEqual([10_000, 60_000, 0]);
});
