// Developer-only profiling of the web client (docs/DEV-PROFILE.md). Compiled in only by `bun web/build.ts --dev-profile`, which writes
// web/dist-dev-profile/ (never web/dist): every other build defines __BP_DEV_PROFILE__ as false, so each `if (DEV_PROFILE)` and this module's
// code are dropped by the minifier, and build.ts refuses a production bundle that still holds the marker below.
// Measured: each hub RPC's round trip (`rpc.<method>`), each animation frame's interval (`frame`, jank over 16.6/50 ms), long tasks
// (`longtask`), and the work of every JSON frame from the hub (`ws.frame`). Every 10 s the values go to the hub (`dev.profile.web`), which writes
// them as `<home>/dev-profile/web.jsonl` snapshots beside the hub's and the window's, so `backplane-hub dev-profile report` covers all three.
declare const __BP_DEV_PROFILE__: boolean;
export const DEV_PROFILE: boolean = typeof __BP_DEV_PROFILE__ !== "undefined" && __BP_DEV_PROFILE__;

const MARK = "bp-dev-profile-web-enabled";
const MAX_NAMES = 256; // bounded: a method name past it counts as rpc.other
const MAX_VALUES = 4096; // values held between two posts, at most
type Values = number[];
let spans = new Map<string, Values>();
let counters = new Map<string, number>();

/** One measured duration (ms) under `name`. */
export function devRecord(name: string, ms: number): void {
  if (!DEV_PROFILE) return;
  const key = spans.has(name) || spans.size < MAX_NAMES ? name : name.split(".")[0] + ".other";
  const v = spans.get(key) ?? [];
  if (v.length < MAX_VALUES) v.push(ms);
  spans.set(key, v);
}
export function devCount(name: string, n = 1): void {
  if (!DEV_PROFILE) return;
  counters.set(name, (counters.get(name) ?? 0) + n);
}

/** Starts the frame and long-task watchers and the posts to the hub. `rpc` is the hub client's call. */
export function devStart(rpc: (method: "dev.profile.web", params: Record<string, unknown>) => Promise<unknown>): void {
  if (!DEV_PROFILE) return;
  (window as unknown as Record<string, unknown>).__bpDevProfile = { marker: MARK, snapshot: () => ({ spans: Object.fromEntries(spans), counters: Object.fromEntries(counters) }) };
  let last = 0;
  const tick = (t: number): void => {
    if (last > 0 && document.visibilityState === "visible") {
      const ms = t - last;
      devRecord("frame", ms);
      if (ms > 16.6) devCount("frame.jank16");
      if (ms > 50) devCount("frame.jank50");
    }
    last = t;
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
  try {
    new PerformanceObserver((list) => { for (const e of list.getEntries()) devRecord("longtask", e.duration); }).observe({ type: "longtask", buffered: true });
  } catch { /* no long-task timing in this browser */ }
  window.setInterval(() => {
    if (spans.size === 0 && counters.size === 0) return;
    const body = { spans: Object.fromEntries(spans), counters: Object.fromEntries(counters), ua: navigator.userAgent.slice(0, 120) };
    spans = new Map(); counters = new Map();
    rpc("dev.profile.web", body).catch(() => { /* a hub built without dev-profile: nothing to keep them */ });
  }, 10_000);
}
