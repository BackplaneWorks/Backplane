import { expect, test } from "bun:test";
import { ImageUrlCache, SnapshotCache } from "../src/snapshot-cache";

test("deep history stays intact on screen and a cold miss has no orphaned delta hashes", () => {
  const cache = new SnapshotCache<{ entries: string[]; hashes: Record<string, string>; olderCursor: string }>();
  const full = { entries: Array.from({ length: 1024 }, (_, i) => String(i)), hashes: { ids: "prior" }, olderCursor: "next" };
  cache.set("a", full);
  expect(cache.get("a")).toBe(full);
  cache.leave();
  expect(cache.get("a")).toBeUndefined();
  expect(full.entries.length).toBe(1024);
  const small = { ...full, entries: ["one"] };
  for (let i = 0; i < 6; i++) cache.set(String(i), small);
  expect(cache.get("0")).toBeUndefined();
  expect(cache.get("1")).toEqual(small);
  cache.set("6", { ...small, entries: ["x".repeat(150_000)] });
  cache.leave();
  expect(cache.get("6")).toBeUndefined();
  expect(cache.get("5")).toEqual(small);
});

test("image URL cache handles replacement, recency, count and payload pressure", () => {
  const cache = new ImageUrlCache();
  for (let i = 0; i < 128; i++) cache.set(String(i), "/blob/a");
  expect(cache.get("0")).toBe("/blob/a");
  cache.set("128", "new");
  expect(cache.get("1")).toBeUndefined();
  expect(cache.get("0")).toBe("/blob/a");
  cache.set("0", "x".repeat(150_000));
  expect(cache.get("0")).toBeUndefined();
  for (let i = 0; i < 6; i++) cache.set(String(i), "x".repeat(120_000));
  expect(cache.get("1")).toBeUndefined();
  expect(cache.get("2")?.length).toBe(120_000);
});

test("reading a cold snapshot protects it against the next admission", () => {
  const cache = new SnapshotCache<{entries: string[]}>();
  for (const id of ["a", "b", "c", "d", "e"]) cache.set(id, {entries:[id]});
  expect(cache.get("a")?.entries).toEqual(["a"]);
  cache.set("f", {entries:["f"]});
  expect(cache.get("b")).toBeUndefined();
  expect(cache.get("a")?.entries).toEqual(["a"]);
});

test("cold pages preserve JSON across overlapping copies, UTF-8 and long literal runs", () => {
  const cache = new SnapshotCache<{entries: {text:string}[]; olderCursor:string; hashes:Record<string,string>}>();
  const literal = Array.from({length: 19000}, (_, i) => String.fromCodePoint(0x5000+i)).join("");
  for (const text of ["é🌏".repeat(3000), literal, "hello".repeat(14000) + literal, "x".repeat(70000), "a\u0000\ud800".repeat(129)]) {
    const page = {entries:[{text}], olderCursor:"🥝", hashes:{"#":"先"}};
    cache.set("key", page);
    cache.leave();
    const copy = cache.get("key")!;
    expect(copy).toEqual(page);
    copy.entries[0].text = "changed";
    expect(cache.get("key")).toEqual(page);
  }
});

test("short and long distances and wrapped history preserve every cold entry", () => {
  const pages = new SnapshotCache<{entries: string[]}>();
  const entries = [31, 32, 255, 256, 257, 1023, 1024, 1025, 65535].map((distance, i) => {
    const marker = String.fromCharCode(65 + i).repeat(12);
    return marker + "x".repeat(distance - marker.length) + marker + "中文".repeat(50);
  });
  pages.set("a", {entries});
  pages.leave();
  expect(pages.get("a")?.entries).toEqual(entries);
});
