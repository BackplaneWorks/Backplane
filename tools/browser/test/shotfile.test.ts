import { expect, test } from "bun:test";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ShotFiles } from "../src/shotfile";

const pic = (s: string) => Buffer.from(s);
// a disk in memory whose every step waits until the test lets it go on
function slow() {
  const files = new Map<string, string>(), did: string[] = [], held: (() => void)[] = [];
  const step = (what: string, act: () => void) => { did.push(what); return new Promise<void>((ok) => held.push(() => { act(); ok(); })); };
  const disk = {
    writeFile: (p: string, d: Uint8Array) => step(`write ${p} ${Buffer.from(d)}`, () => files.set(p, String(Buffer.from(d)))),
    rename: (a: string, b: string) => step(`rename ${b}`, () => { files.set(b, files.get(a)!); files.delete(a); }),
    rm: (p: string) => step(`rm ${p}`, () => files.delete(p)),
    now: (p: string, d: Uint8Array) => { did.push(`now ${p}`); files.set(p, String(Buffer.from(d))); },
  };
  const go = async () => { held.shift()?.(); await Bun.sleep(0); };
  return { files, did, held, disk, go, all: async () => { while (held.length) await go(); } };
}

test("one write at a time, the newest waiting frame wins, and a frame is told only when it is in its place", async () => {
  const d = slow(), w = new ShotFiles(d.disk), told: string[] = [];
  for (const n of ["1", "2", "3"]) w.put("a", pic(n), () => told.push(`${n}: ${d.files.get("a")}`));
  expect(d.did).toEqual(["write a.tmp 1"]);
  await d.go(); expect(told).toEqual([]); // written, not renamed
  await d.go(); expect(told).toEqual(["1: 1"]);
  await d.all(); expect(told).toEqual(["1: 1", "3: 3"]);
  expect(d.did).toEqual(["write a.tmp 1", "rename a", "write a.tmp 3", "rename a"]);
  expect([...d.files]).toEqual([["a", "3"]]);
});

test("the last frame of a page at rest is written, however slow the disk and however much another page moves", async () => {
  const d = slow(), w = new ShotFiles(d.disk);
  w.put("busy", pic("0"), () => {}); w.put("rest", pic("old"), () => {}); w.put("rest", pic("last"), () => {});
  for (let i = 1; i < 12; i++) { w.put("busy", pic(String(i)), () => {}); await d.go(); }
  await d.all();
  expect([...d.files].sort()).toEqual([["busy", "11"], ["rest", "last"]]);
  expect(d.did.indexOf("rename rest")).toBeLessThan(6); // its place in the line is kept
});

test("a closed page: nothing is written or told afterwards, its file and the temp file are gone", async () => {
  for (const steps of [0, 1]) {
    const d = slow(), w = new ShotFiles(d.disk); let told = 0, gone = false;
    d.files.set("a", "before");
    w.put("a", pic("1"), () => told++); w.put("a", pic("2"), () => told++);
    for (let i = 0; i < steps; i++) await d.go();
    void w.remove("a").then(() => (gone = true)); w.drop("a"); // its tab says "closed" after that
    expect(gone).toBe(false);
    await d.all(); expect([gone, told, d.files.size]).toEqual([true, 0, 0]);
  }
});

test("a page opened anew under the name of a closed one keeps its frame", async () => {
  const d = slow(), w = new ShotFiles(d.disk); let told = 0, gone = false;
  w.put("a", pic("old"), () => told--); void w.remove("a").then(() => (gone = true)); w.put("a", pic("new"), () => told++);
  await d.all(); expect([gone, told, ...d.files]).toEqual([true, 1, ["a", "new"]]);
});

test("the end: the write under way leaves no temp file, and nothing is written afterwards", async () => {
  const d = slow(), w = new ShotFiles(d.disk); let told = 0, ended = false;
  w.put("a", pic("1"), () => told++); w.put("b", pic("1"), () => told++);
  void w.end().then(() => (ended = true)); w.put("c", pic("1"), () => told++);
  await Bun.sleep(0); expect(ended).toBe(false);
  await d.all(); expect([ended, told, d.files.size]).toEqual([true, 0, 0]);
});

test("without a worker the frame is written the plain way; a disk that refuses is told, and the next frame is tried", async () => {
  const d = slow(), told: unknown[] = []; const fail = () => Promise.reject(new Error("no worker"));
  const w = new ShotFiles({ ...d.disk, writeFile: fail }); w.put("a", pic("1"), (e) => told.push(e)); await Bun.sleep(0); await d.all();
  expect([told, ...d.files]).toEqual([[null], ["a", "1"]]);
  const full = new ShotFiles({ ...d.disk, writeFile: fail, now: () => { throw new Error("disk full"); } }); told.length = 0;
  for (const n of ["2", "3"]) { full.put("a", pic(n), (e) => told.push(String(e))); await Bun.sleep(0); await d.all(); await Bun.sleep(0); }
  expect([told, d.files.get("a")]).toEqual([["Error: disk full", "Error: disk full"], "1"]);
});

test("a told that throws is logged, and the next frame is still written", async () => {
  const d = slow(), logged: string[] = [], w = new ShotFiles(d.disk, (m) => logged.push(m)); let told = 0;
  w.put("a", pic("1"), () => { throw new Error("nobody listens"); }); w.put("b", pic("1"), () => told++); await d.all();
  w.put("a", pic("2"), () => told++); await d.all();
  expect([logged, told, ...[...d.files].sort()]).toEqual([["shot: Error: nobody listens"], 2, ["a", "2"], ["b", "1"]]);
});

test("on a real disk", async () => {
  const dir = mkdtempSync(join(tmpdir(), "bp-shotfile-")), w = new ShotFiles(), last: Promise<void>[] = [], errors: unknown[] = [];
  for (let i = 0; i < 200; i++) {
    const told = Promise.withResolvers<void>(); if (i >= 197) last.push(told.promise);
    w.put(join(dir, `p${i % 3}.jpg`), pic(String(i)), (e) => { if (e) errors.push(e); told.resolve(); }); if (i % 7 === 0) await Bun.sleep(1);
  }
  await Promise.all(last); // the last frame of each page, however long the disk takes
  expect(errors).toEqual([]); expect(readdirSync(dir).sort()).toEqual(["p0.jpg", "p1.jpg", "p2.jpg"]);
  expect([0, 1, 2].map((i) => String(readFileSync(join(dir, `p${i}.jpg`))))).toEqual(["198", "199", "197"]);
  await w.remove(join(dir, "p0.jpg")); await w.end(); expect(readdirSync(dir).sort()).toEqual(["p1.jpg", "p2.jpg"]);
  rmSync(dir, { recursive: true });
}, 60_000);
