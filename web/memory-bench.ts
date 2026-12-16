// Run in a fresh Bun process. heapSize is JSC's live heap after a full GC.
// Track serialized payload separately so the result is independent of GC noise.
import { heapStats } from "bun:jsc";
import { SnapshotCache } from "./src/snapshot-cache";

const cache = new SnapshotCache<{ entries: { id: string; text: string }[]; ids: string[]; olderCursor: string }>();
function exercise(): void {
  for (let t = 0; t < 24; t++) {
    const entries = Array.from({ length: 1024 }, (_, i) => ({
      id: `m${t}-${i}`,
      text: Array.from({ length: 16 }, (_, j) => `- R${j} net **P${t}** on layer L${j%4} at (${i}, ${j})\n`).join(""),
    }));
    cache.set(`t${t}`, { entries, ids: entries.map(e => e.id), olderCursor: `page${t}` });
  }
}
function sample() {
  Bun.gc(true);
  return { heap: heapStats().heapSize, rss: process.memoryUsage().rss };
}
const before = sample();
exercise();
const after = sample();
let count = 0, bytes = 0;
for (let t = 0; t < 24; t++) {
  const snapshot = cache.get(`t${t}`);
  if (!snapshot) continue;
  if (snapshot.entries.length !== 1024 || snapshot.olderCursor !== `page${t}`) throw Error("partial snapshot");
  count++;
  bytes += Buffer.byteLength(JSON.stringify(snapshot));
}
if (!cache.get("t23")) throw Error("missing latest snapshot");
console.log(JSON.stringify({ before, after, retained: after.heap - before.heap, count, bytes }));
