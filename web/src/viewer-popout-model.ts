// Viewer pop-out: the protocol between the main tab (the owner) and a viewer popped out into its own browser window.
// DOM-free so it is unit tested (web/test/viewer-popout.test.ts). The runtime is viewer-popout.ts.
//
// The popped-out window is the same app at `/#bp-popout=…` (a fragment: the hub serves `/` only, never `/?…`). It keeps its
// own hub connection, so its viewer watch is its own; the two windows talk over one BroadcastChannel (same origin only).
//
// Owner → popout: open (retarget: the rail, a file link, a thread switch), has (what the new thread has), focus, close,
//                 owner-hello (a reloaded main tab adopting popouts it lost), owner-gone (the main tab went away).
// Popout → owner: ready (booted, or answering owner-hello), state (its page or file changed inside), dock, closed.

export const POPOUT_CHANNEL = "bp-viewer-popout-v1";
export const POPOUT_HASH_KEY = "bp-popout";
/** Main side: how often a window it opened is checked for having been closed without saying so (a crash, a killed tab). */
export const POPOUT_POLL_MS = 1000;

export interface PopoutTarget {
  path?: string;
  line?: number;
}

export interface PopoutHas {
  board?: boolean;
  schematic?: boolean;
  mech?: boolean;
  gerbers?: boolean;
}

export interface PopoutSpec {
  id: string;
  owner: string;
  kind: string;
  thread: string;
  target?: PopoutTarget;
  title?: string;
}

export type OwnerMsg =
  | { t: "open"; id: string; owner: string; kind: string; thread: string; target?: PopoutTarget; title?: string }
  | { t: "has"; id: string; owner: string; has: PopoutHas }
  | { t: "focus"; id: string; owner: string }
  | { t: "close"; id: string; owner: string }
  /** what the pop-out's header and title say, and the project its BOM / Checks / Plan strip watches */
  | { t: "ctx"; id: string; owner: string; thread: string; title: string; project: string; root: string }
  | { t: "owner-hello"; owner: string }
  | { t: "owner-gone"; owner: string };

export type PopoutMsg =
  | { t: "ready"; id: string; owner: string; kind: string; thread: string; path?: string }
  | { t: "state"; id: string; owner: string; kind: string; thread: string; path?: string }
  | { t: "dock"; id: string; owner: string; kind: string; thread: string; target?: PopoutTarget }
  /** `how`: "close" the pop-out's own ✕ (the page is closed); "window" the window itself went (OS close, Ctrl+W, a reload
   *  that may come back): the owner docks the page back unless the same pop-out says ready again */
  | { t: "closed"; id: string; owner: string; how: "close" | "window" }
  /** the strip's panels (Plan, Checks …) send a message or add to the draft: the main window has the composer */
  | { t: "send"; id: string; owner: string; thread: string; text: string }
  | { t: "draft"; id: string; owner: string; thread: string; text: string };

/** Kinds a pop-out can show: every viewer page except the legacy layout pseudo-kinds. */
const POPPABLE = new Set(["board", "schematic", "3d", "gerbers", "mech", "files", "diff", "review", "browser", "terminal"]);

export function canPopOut(kind: string): boolean {
  return POPPABLE.has(kind);
}

const ID_RE = /^[A-Za-z0-9_-]{1,64}$/;
// thread ids: plain, `project-home-…`, far `<link>~<id>`; never anything that could break out of the fragment
const THREAD_RE = /^[A-Za-z0-9_.:@~-]{1,200}$/;

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function parseTarget(v: unknown): PopoutTarget | undefined {
  if (!v || typeof v !== "object") return undefined;
  const o = v as Record<string, unknown>;
  const path = str(o.path);
  const line = typeof o.line === "number" && Number.isFinite(o.line) && o.line > 0 ? Math.floor(o.line) : 0;
  if (!path) return undefined;
  return line ? { path, line } : { path };
}

function parseHas(v: unknown): PopoutHas | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  const out: PopoutHas = {};
  for (const k of ["board", "schematic", "mech", "gerbers"] as const) {
    if (typeof o[k] === "boolean") out[k] = o[k] as boolean;
  }
  return out;
}

function okIds(id: string, owner: string): boolean {
  return ID_RE.test(id) && ID_RE.test(owner);
}

/** A message for the popout from its owner; anything malformed, or meant for another popout, is null. */
export function parseOwnerMsg(raw: unknown, myId: string): OwnerMsg | null {
  if (!raw || typeof raw !== "object") return null;
  const m = raw as Record<string, unknown>;
  const t = str(m.t);
  const owner = str(m.owner);
  if (t === "owner-hello" || t === "owner-gone") return ID_RE.test(owner) ? { t, owner } : null;
  const id = str(m.id);
  if (id !== myId || !okIds(id, owner)) return null;
  switch (t) {
    case "open": {
      const kind = str(m.kind);
      const thread = str(m.thread);
      if (!canPopOut(kind) || !THREAD_RE.test(thread)) return null;
      const target = parseTarget(m.target);
      const title = str(m.title).slice(0, 200);
      return { t, id, owner, kind, thread, ...(target ? { target } : {}), ...(title ? { title } : {}) };
    }
    case "has": {
      const has = parseHas(m.has);
      return has ? { t, id, owner, has } : null;
    }
    case "ctx": {
      const thread = str(m.thread);
      if (!THREAD_RE.test(thread)) return null;
      return { t, id, owner, thread, title: str(m.title).slice(0, 200), project: str(m.project).slice(0, 200), root: str(m.root).slice(0, 4096) };
    }
    case "focus":
    case "close":
      return { t, id, owner };
    default:
      return null;
  }
}

/** A message for the owner from a popout it owns (or, for `ready`, one it may adopt). */
export function parsePopoutMsg(raw: unknown, owner: string): PopoutMsg | null {
  if (!raw || typeof raw !== "object") return null;
  const m = raw as Record<string, unknown>;
  const t = str(m.t);
  const id = str(m.id);
  if (str(m.owner) !== owner || !okIds(id, owner)) return null;
  switch (t) {
    case "ready":
    case "state": {
      const kind = str(m.kind);
      const thread = str(m.thread);
      if (!canPopOut(kind) || !THREAD_RE.test(thread)) return null;
      const path = str(m.path);
      return { t, id, owner, kind, thread, ...(path ? { path } : {}) };
    }
    case "dock": {
      const kind = str(m.kind);
      const thread = str(m.thread);
      if (!canPopOut(kind) || !THREAD_RE.test(thread)) return null;
      const target = parseTarget(m.target);
      return { t, id, owner, kind, thread, ...(target ? { target } : {}) };
    }
    case "closed":
      return { t, id, owner, how: m.how === "window" ? "window" : "close" };
    case "send":
    case "draft": {
      const thread = str(m.thread);
      const text = str(m.text);
      if (!THREAD_RE.test(thread) || !text.trim() || text.length > 65536) return null;
      return { t, id, owner, thread, text };
    }
    default:
      return null;
  }
}

/** `/#bp-popout=<id>&owner=…&kind=…&thread=…[&path=…&line=…]`: what the new window boots into (and reloads into). */
export function popoutUrl(spec: PopoutSpec): string {
  const q = new URLSearchParams();
  q.set(POPOUT_HASH_KEY, spec.id);
  q.set("owner", spec.owner);
  q.set("kind", spec.kind);
  q.set("thread", spec.thread);
  if (spec.target?.path) q.set("path", spec.target.path);
  if (spec.target?.line) q.set("line", String(spec.target.line));
  return `/#${q.toString()}`;
}

/** The pop-out this page is, from its fragment; null for the ordinary app. */
export function parsePopoutHash(hash: string): PopoutSpec | null {
  const raw = hash.startsWith("#") ? hash.slice(1) : hash;
  if (!raw.startsWith(`${POPOUT_HASH_KEY}=`)) return null;
  const q = new URLSearchParams(raw);
  const id = q.get(POPOUT_HASH_KEY) || "";
  const owner = q.get("owner") || "";
  const kind = q.get("kind") || "";
  const thread = q.get("thread") || "";
  if (!okIds(id, owner) || !canPopOut(kind) || !THREAD_RE.test(thread)) return null;
  const target = parseTarget({ path: q.get("path") || "", line: Number(q.get("line") || 0) });
  return { id, owner, kind, thread, ...(target ? { target } : {}) };
}

/** window.open features: a popup sized like the docked pane, never smaller than the viewer's own minimum. */
export function popoutFeatures(paneW: number, paneH: number, screenX: number, screenY: number): string {
  const w = Math.max(480, Math.min(1600, Math.round(paneW) || 900));
  const h = Math.max(360, Math.min(1200, Math.round(paneH) || 700));
  const left = Math.max(0, Math.round(screenX + 40));
  const top = Math.max(0, Math.round(screenY + 40));
  return `popup=yes,width=${w},height=${h},left=${left},top=${top}`;
}

/** The popped-out window's title: `Board · ecc83.kicad_pcb — Thread title — Project — Backplane`. */
export function popoutTitle(page: string, file: string, thread: string, project = ""): string {
  const head = [page, file].filter(Boolean).join(" · ");
  return [head, thread, project, "Backplane"].filter(Boolean).join(" — ");
}

export interface PopoutTab {
  id: string;
  label: string;
  disabled: boolean;
  why: string;
  active: boolean;
}

/** The pop-out's tab strip from the hub's rail rows: the pages a person can switch to there (no layout pseudo-pages, folded
 *  sub-pages stay under their owner, Gerbers under Board); `kind` lights its own tab or its owner's. */
export function popoutTabs(
  rows: ReadonlyArray<{ id: string; label?: string; state?: string; why?: string; under?: string; group?: string; fold?: boolean }>,
  kind: string
): PopoutTab[] {
  const ownerOf = rows.find((r) => r.id === kind)?.under || "";
  return rows
    .filter((r) => canPopOut(r.id) && r.group !== "layout" && r.fold !== true && !r.under)
    .map((r) => ({
      id: r.id,
      label: r.label || r.id,
      disabled: r.state === "disabled",
      why: r.why || "",
      active: r.id === kind || (ownerOf !== "" && r.id === ownerOf),
    }));
}

// ---------------------------------------------------------------------------------------------------------------------
// Main side: what is popped out. Pure state; the runtime feeds it messages and acts on what it returns.

export interface PoppedState {
  id: string;
  kind: string;
  thread: string;
  path: string;
  /** we hold the window (opened it): can focus it directly and poll `closed`; adopted ones are reached by message only */
  held: boolean;
}

export type HostEffect =
  | { do: "none" }
  | { do: "changed" }
  | { do: "dock"; kind: string; thread: string; target?: PopoutTarget }
  | { do: "gone" }
  /** the window went without asking (OS close): dock it back once it is sure the window is gone, not reloading */
  | { do: "lost"; kind: string; thread: string; target?: PopoutTarget };

/** Apply a popout's message to the owner's record of what is popped out. */
export function applyPopoutMsg(cur: PoppedState | null, msg: PopoutMsg): { next: PoppedState | null; effect: HostEffect } {
  switch (msg.t) {
    case "ready":
      // our own window came up, or (a reloaded owner) one we adopt; one pop-out at a time: a second one is ignored
      if (cur && cur.id !== msg.id) return { next: cur, effect: { do: "none" } };
      return {
        next: { id: msg.id, kind: msg.kind, thread: msg.thread, path: msg.path || "", held: cur?.held ?? false },
        effect: { do: "changed" },
      };
    case "state":
      if (!cur || cur.id !== msg.id) return { next: cur, effect: { do: "none" } };
      if (cur.kind === msg.kind && cur.thread === msg.thread && cur.path === (msg.path || "")) {
        return { next: cur, effect: { do: "none" } };
      }
      return { next: { ...cur, kind: msg.kind, thread: msg.thread, path: msg.path || "" }, effect: { do: "changed" } };
    case "dock":
      if (!cur || cur.id !== msg.id) return { next: cur, effect: { do: "none" } };
      return { next: null, effect: { do: "dock", kind: msg.kind, thread: msg.thread, ...(msg.target ? { target: msg.target } : {}) } };
    case "send":
    case "draft":
      return { next: cur, effect: { do: "none" } };
    case "closed":
      if (!cur || cur.id !== msg.id) return { next: cur, effect: { do: "none" } };
      if (msg.how === "window") {
        // kept until the runtime knows the window is really gone (a reload says ready again with the same id)
        return { next: cur, effect: { do: "lost", ...lostTarget(cur) } };
      }
      return { next: null, effect: { do: "gone" } };
  }
}

/** What to dock back when a pop-out's window is gone: the page, thread and file it showed. */
export function lostTarget(cur: PoppedState): { kind: string; thread: string; target?: PopoutTarget } {
  return { kind: cur.kind, thread: cur.thread, ...(cur.path ? { target: { path: cur.path } } : {}) };
}

export function makePopoutId(): string {
  const rnd = Math.random().toString(36).slice(2, 10);
  return `v${Date.now().toString(36)}${rnd}`;
}
