// Run each workload in its own Bun process. The reference predates leave()
// and ImageUrlCache. Its app kept merged pages and used a plain Map for URLs.
import { heapStats } from "bun:jsc";
import * as caches from "./src/snapshot-cache";

type Page = { entries: {id: string; text: string}[]; ids: string[]; hashes: Record<string,string>; olderCursor: string | null };
type Pages = { get(id:string): Page|undefined; set(id:string,p:Page):void; leave?():void };
type Images = { get(id:string): string|undefined; set(id:string,url:string):void };
let pages: Pages = new caches.SnapshotCache<Page>();
const Urls = (caches as {ImageUrlCache?: new()=>Images}).ImageUrlCache ?? Map;
const images: Images = new Urls();
const mode = process.argv[2];
if (!["normal","mixed","images"].includes(mode)) throw Error("expected normal, mixed or images");
function sample() {
  Bun.gc(true);
  return {heap: heapStats().heapSize, rss: process.memoryUsage().rss};
}
function page(t: number, n: number): Page {
  const entries = Array.from({length:n}, (_, i) => ({
    id: "m"+t+"-"+(1024-n+i),
    text: Array.from({length:16}, (_,j)=>`- R${j} net **P${t}** on layer L${j%4} at (${1024-n+i}, ${j})\n`).join(""),
  }));
  return {entries, ids:entries.map(e=>e.id), hashes:{"@head":String(t)}, olderCursor:n === 40 ? "p"+t : null};
}
let hits = 0, probes = 0, largeHits = 0, largeProbes = 0;
function run() {
  if (mode === "images") {
    for (let i=0; i<256; i++) {
      const url = "data:image/png;base64," + Buffer.alloc(i%8 ? 8192 : 131072,i).toString("base64");
      images.set(String(i),url);
      if (i%8 === 7) {
        for (let k = i-7; k <= i; k++) {
          const hit = images.get(String(k));
          if (hit && hit !== "data:image/png;base64," + Buffer.alloc(k%8 ? 8192 : 131072,k).toString("base64")) {
            throw Error("wrong image on remount");
          }
          if (k%8) {
            probes++;
            if (hit) hits++;
          } else {
            largeProbes++;
            if (hit) largeHits++;
          }
        }
      }
    }
    return;
  }
  const count = mode === "normal" ? 20 : 26;
  for (let t=0;t<count;t++) {
    const key = String(t);
    pages.set(key,page(t,40));
    if (t >= 20) {
      const merged = page(t,1024);
      if (merged.entries[0].id !== "m"+t+"-0") throw Error("oldest row");
      if (!pages.leave) pages.set(key,merged);
    }
    if (t>0) {
      probes++;
      const prev = pages.get(String(t-1));
      if (prev?.hashes["@head"]===String(t-1)) hits++;
    }
    if (t+1 < count) pages.leave?.();
  }
}
// Keep the original cold-process measurement. Separately measure the
// additional working set in a VM that already ran the same workload.
if (process.argv[3] === "warm") {
  if (mode !== "normal") throw Error("warm comparison is for standard pages");
  run();
  pages = new caches.SnapshotCache<Page>();
  hits = probes = 0;
}
const before=sample();
run();
const after=sample();
let count=0,bytes=0;
for(let i=0;i<256;i++){
  const item = mode==="images" ? images.get(String(i)) : pages.get(String(i));
  if (!item) continue;
  if (typeof item!=="string") {
    if (item.ids.length!==item.entries.length || item.ids.some((id,k)=>id!==item.entries[k].id)) throw Error("bad ids");
    if (pages.leave && (item.entries.length!==40 || item.olderCursor!=="p"+i)) throw Error("stale cursor");
  }
  bytes+=Buffer.byteLength(typeof item==="string" ? item : JSON.stringify(item));
  count++;
}
if (hits!==probes || !count) throw Error("recent cache miss");
function latency(get: () => Page) {
  const ns: number[] = [];
  for (let i=0;i<1000;i++) {
    const start = Bun.nanoseconds();
    const result = get();
    ns.push(Bun.nanoseconds()-start);
    if (result.entries.length !== 40 || result.olderCursor !== "p18") throw Error("wrong 40-entry page");
  }
  ns.sort((a,b)=>a-b);
  return {n:ns.length, p50_ns:ns[499], p95_ns:ns[949]};
}
const times = mode === "normal" ? (() => {
  const json = JSON.stringify(page(18,40));
  return {get:latency(()=>pages.get("18")!), parse:latency(()=>JSON.parse(json))};
})() : undefined;
console.log(JSON.stringify({mode, before, after, retained:after.heap-before.heap, hits, probes, largeHits, largeProbes, count, bytes, times}));
