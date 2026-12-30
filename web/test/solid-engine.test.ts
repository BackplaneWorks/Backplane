import { expect, test } from "bun:test";

// Exercise the actual boot function. Cache Storage is unavailable in Bun.
const rust = await Bun.file(import.meta.dir + "/../../native/host/src/solidcraft/web.rs").text();
const start = rust.indexOf("async function fetchWasmWithProgress()");
const body = rust.slice(start, rust.indexOf("// The compiled code", start)).replaceAll("{{", "{").replaceAll("}}", "}");
const launch = new Function("WASM_ENTRY", "window", "caches", "location", "fetch", "reportStage", "performance",
  body + "\nreturn fetchWasmWithProgress();");

function rig(payload = "hello", elapsed = 200) {
  const here = new URL("https://example.org/solidcraft-web/");
  const entries = new Map<string, Blob>();
  const state = { calls: 0, length: payload.length, full: false, progress: 0, hash: "abcd", secure: true, denied: false };
  const cache = {
    async match(key: string) { const blob = entries.get(key); return blob && new Response(blob); },
    async put(key: string, response: Response) {
      if (state.full) throw new Error("quota");
      entries.set(key, await response.blob());
    },
    async keys() { return [...entries.keys()].map(k => new Request(new URL(k, here))); },
    async delete(key: Request | string) {
      for (const k of entries.keys()) if (new URL(k, here).href === new URL(typeof key === "string" ? key : key.url, here).href) entries.delete(k);
    },
  };
  async function open(compile = false) {
    const caches = state.secure ? {
      async delete(name: string) { if (name === "bp-solidcraft-engine") entries.clear(); },
      open: async () => { if (state.denied) throw new Error("storage denied"); return cache; } } : undefined;
    let now = 0;
    const response = await launch("./solidcraft-web-" + state.hash + "_bg.wasm", { caches }, caches, here,
      async () => {
        state.calls++;
        return new Response(payload, { headers: { "X-Uncompressed-Length": String(state.length) } });
      }, (_stage: string, _label: string, count: number) => state.progress = count, { now: () => now += elapsed });
    if (compile) {
      const lastCatch = rust.lastIndexOf("  }} catch (err) {{", rust.indexOf('op: "boot"'));
      const handler = rust.slice(lastCatch, rust.indexOf("  }} finally", lastCatch)).replaceAll("{{", "{").replaceAll("}}", "}");
      const boot = new Function("window", "response", "notifyHost",
        "return (async () => { try { await WebAssembly.compile(await response.arrayBuffer());" + handler + " } })();");
      let failure = "";
      await boot({ caches }, response, (msg: { op: string }) => { failure = msg.op; });
      return failure;
    }
    expect(await response.text()).toBe(payload);
    await new Promise(resolve => setTimeout(resolve, 0));
  }
  return { open, state, entries };
}

test("complete engine reused, cut entry replaced, previous version removed", async () => {
  const { open, state, entries } = rig();
  await open();
  expect(state.progress).toBe(5);
  await open();
  expect(state.calls).toBe(1);
  for (const key of entries.keys()) if (key.includes("?part=")) entries.set(key, new Blob(["cut"]));
  await open();
  expect(state.calls).toBe(2);
  state.hash = "123";
  await open();
  expect(state.calls).toBe(3);
  expect([...entries.keys()].every(k => k.includes("123"))).toBe(true);
});

for (const options of [{ length: 6 }, { length: 4 }, { full: true }, { denied: true }, { secure: false }, { hash: "dev" }]) {
  test("falls back " + JSON.stringify(options), async () => {
    const { open, state, entries } = rig();
    Object.assign(state, options);
    await open();
    await open();
    expect(state.calls).toBe(2);
    expect(entries.size).toBe(0);
  });
}

test("fast transfer bypasses storage, slower transfer needs every part", async () => {
  const payload = "a".repeat(8 * 1024 * 1024) + "end";
  const fast = rig(payload, 1);
  await fast.open();
  expect(fast.entries.size).toBe(0);
  const { open, entries, state } = rig(payload);
  await open();
  await open();
  expect(state.calls).toBe(1);
  expect(entries.delete("./solidcraft-web-abcd_bg.wasm?part=1")).toBe(true);
  await open();
  expect(state.calls).toBe(2);
});

test("boot failure drops a damaged engine of the right length, even without a parent", async () => {
  const wasm = "\x00asm\x01\x00\x00\x00";
  const { open, state, entries } = rig(wasm);
  await open();
  for (const key of entries.keys()) if (key.includes("?part=")) entries.set(key, new Blob(["badbytes"]));
  expect(await open(true)).toBe("boot");
  expect(state.calls).toBe(1);
  expect(entries.size).toBe(0);
  expect(await open(true)).toBe("");
  expect(state.calls).toBe(2);
});
