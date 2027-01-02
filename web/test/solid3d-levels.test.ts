import { expect, test } from "bun:test";
import { Solid3DViewer } from "../src/viewers/solid3d";

/** A viewer whose worker and graphics are stand-ins: what it posts is answered by hand. */
function viewer() {
  const g = globalThis as any;
  const names = ["document", "window", "ResizeObserver", "requestAnimationFrame", "cancelAnimationFrame", "Worker"];
  const prev = names.map((n) => [n, g[n]] as const);
  const gl = new Proxy({} as any, {
    get: (_t, k) => (k === "getExtension" ? () => null : k === "getShaderParameter" || k === "getProgramParameter" ? () => true : typeof k === "string" && k === k.toUpperCase() ? 1 : () => ({})),
  });
  const el = (): any => ({
    style: {}, width: 300, height: 150, clientWidth: 300, clientHeight: 150, appendChild: (c: any) => c, addEventListener() {}, removeEventListener() {}, remove() {}, setAttribute() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 300, height: 150 }), getContext: () => gl,
  });
  let worker: any;
  g.document = { createElement: el };
  g.window = { devicePixelRatio: 1 };
  g.ResizeObserver = class { observe() {} disconnect() {} };
  g.requestAnimationFrame = () => 1;
  g.cancelAnimationFrame = () => {};
  g.Worker = class { onmessage: any = null; posted: any[] = []; constructor() { worker = this; } terminate() {} postMessage(m: any) { this.posted.push(m); } };
  const asked: unknown[] = [];
  const v = new Solid3DViewer(el(), { t: (_key, english) => english ?? "", hub: { rpc: async (_m, { at, r }) => asked.push([at, r]) } });
  const frame = (level?: number) => v.handleFrame({ key: "2|/p|/p/lid.step", n: 1, mesh: new Uint8Array(10), ...(level === undefined ? { id: "feed" } : { level }) } as any);
  const decoded = (radius: number, id = worker.posted.at(-1).id) =>
    worker.onmessage({ data: { id, kind: "solid", key: "2|/p|/p/lid.step", positions: new Float32Array(9), normals: new Float32Array(9), colors: new Uint32Array(1), center: [0, 0, 0], radius } });
  const camera = () => { const { dist, yaw, pitch, target } = v as any; return JSON.stringify([dist, yaw, pitch, target]); };
  return { v, line: () => (v as any).line?.textContent ?? "", asked, frame, decoded, camera, worker, done: () => { v.destroy(); for (const [n, x] of prev) { if (x === undefined) delete g[n]; else g[n] = x; } } };
}

test("a STEP sharpens in place: the camera stays, the quiet line goes, and only the model is named as held", () => {
  const t = viewer();
  try {
    t.frame(0); t.decoded(10);
    expect([t.v.rough, t.line(), t.v.keptToken()]).toEqual([true, "Loading detail…", ""]);
    expect([t.v.staysRough("2|/p|/p/other.step", "why"), t.line()]).toEqual([false, "Loading detail…"]);
    expect([t.v.staysRough("2|/p|/p/lid.step", "why"), t.line(), t.v.rough]).toEqual([true, "{why} — rough picture shown", true]);
    const was = t.camera();
    t.frame(); expect(t.v.rough).toBe(true); // what is on show until the model is ready
    t.decoded(14);
    expect(t.camera()).toBe(was);
    expect([t.v.rough, t.line(), t.v.keptToken()]).toEqual([false, "", "2|/p|/p/lid.step\tfeed"]);
    t.frame(); t.decoded(30);
    expect(t.camera()).not.toBe(was); // a changed model fits again, as before
  } finally { t.done(); }
});

test("a rough picture ready after its model was sent never shows", () => {
  const t = viewer();
  try {
    expect(t.v.staysRough("2|/p|/p/lid.step", "why")).toBe(false);
    t.frame(0); const first = t.worker.posted.at(-1).id;
    t.frame(); t.decoded(14); t.decoded(10, first);
    expect([t.v.rough, t.line()]).toEqual([false, ""]);
  } finally { t.done(); }
});

test("at rest close to a STEP its solids there are asked for finer: once a place, never of the rough picture", async () => {
  const t = viewer();
  const rest = () => new Promise((r) => setTimeout(r, 360));
  const zoom = (n: number) => { for (let i = 0; i < n; i++) (t.v as any).onWheel({ preventDefault() {}, deltaY: -1 }); };
  try {
    t.frame(0); t.decoded(10); zoom(14); await rest();
    expect(t.asked).toEqual([]);
    t.frame(); t.decoded(10); await rest();
    expect(t.asked.length).toBe(1); // zoomed in already when the model came
    const was = t.camera();
    t.frame(); t.decoded(10); await rest();
    expect([t.camera(), t.asked.length]).toEqual([was, 1]); // the finer model, in place
    zoom(3); await rest();
    expect(t.asked.length).toBe(1); // within what was asked for
    zoom(14); await rest();
    expect(t.asked.length).toBe(2); // much closer: meshed by what is seen
  } finally { t.done(); }
});
