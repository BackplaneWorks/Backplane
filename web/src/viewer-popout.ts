// Viewer pop-out runtime (protocol and pure state: viewer-popout-model.ts).
// - ViewerPopoutHost: the main tab's side. Opens the window, keeps it in step (rail, file links, thread switches, `has`),
//   focuses it, closes it, takes it back (Dock), and notices it went away (its own message, or `closed` on the window).
// - mountPopoutWindow: the popped-out window itself: one viewer pane filling the window, on its own hub connection.

import { t } from "./i18n";
import { shortcutKey } from "./dom";
import { CHANGE_EVENT, STORAGE_KEY, isStreamerOn } from "./streamer";
import type { HubClient } from "./ws";
import {
  POPOUT_CHANNEL,
  canPopOut,
  POPOUT_POLL_MS,
  applyPopoutMsg,
  lostTarget,
  makePopoutId,
  parseOwnerMsg,
  parsePopoutMsg,
  popoutFeatures,
  popoutTitle,
  popoutUrl,
  type OwnerMsg,
  type PopoutHas,
  type PopoutMsg,
  type PopoutSpec,
  type PopoutTarget,
  type PoppedState,
} from "./viewer-popout-model";

export { canPopOut } from "./viewer-popout-model";

/** The owner id lives in sessionStorage: a reloaded main tab keeps it, so its pop-out answers it again at once. */
export function popoutOwnerId(): string {
  try {
    const have = sessionStorage.getItem("bp.popout.owner");
    if (have && /^[A-Za-z0-9_-]{1,64}$/.test(have)) return have;
    const made = makePopoutId();
    sessionStorage.setItem("bp.popout.owner", made);
    return made;
  } catch {
    return makePopoutId();
  }
}

function openChannel(): BroadcastChannel | null {
  try {
    return typeof BroadcastChannel === "function" ? new BroadcastChannel(POPOUT_CHANNEL) : null;
  } catch {
    return null;
  }
}

export interface PopoutHostEvents {
  /** what is popped out changed (null: nothing is); the rail and header redraw from it */
  onChange: (state: PoppedState | null) => void;
  /** the pop-out asked to come back: show this inline */
  onDock: (kind: string, thread: string, target?: PopoutTarget) => void;
  /** the pop-out's strip panels sent a message / added to the draft on `thread` */
  onSend?: (thread: string, text: string) => void;
  onDraft?: (thread: string, text: string) => void;
}

export interface PopoutContext {
  thread: string;
  title: string;
  project: string;
  root: string;
}

export class ViewerPopoutHost {
  private readonly owner: string;
  private readonly chan: BroadcastChannel | null;
  private cur: PoppedState | null = null;
  private win: Window | null = null;
  private poll = 0;
  private lostTimer = 0;
  /** bumped by every `ready`: a window that said it was going and then came back (a reload) is not lost */
  private readyGen = 0;
  private ctx: PopoutContext | null = null;

  constructor(private readonly ev: PopoutHostEvents) {
    this.owner = popoutOwnerId();
    this.chan = openChannel();
    this.chan?.addEventListener("message", (e) => {
      const msg = parsePopoutMsg((e as MessageEvent).data, this.owner);
      if (msg) this.onMsg(msg);
    });
    // a pop-out left by this tab before a reload: take it back
    this.post({ t: "owner-hello", owner: this.owner });
    window.addEventListener("pagehide", () => this.post({ t: "owner-gone", owner: this.owner }));
  }

  /** False when pop-outs cannot work here (no BroadcastChannel: the windows could not stay in step). */
  get supported(): boolean {
    return this.chan !== null;
  }

  state(): PoppedState | null {
    return this.cur;
  }

  isPopped(kind?: string): boolean {
    return Boolean(this.cur && (!kind || this.cur.kind === kind));
  }

  /** Open `kind` in a window of its own. False when the browser blocked the window (the caller keeps it docked). */
  popOut(kind: string, thread: string, target: PopoutTarget | undefined, rect: DOMRect | null): boolean {
    if (!this.chan) return false;
    if (this.cur) {
      // one pop-out at a time: retarget the one there is
      this.retarget(kind, thread, target);
      this.focus();
      return true;
    }
    const id = makePopoutId();
    const spec: PopoutSpec = { id, owner: this.owner, kind, thread, ...(target ? { target } : {}) };
    const features = popoutFeatures(
      rect?.width ?? 900,
      rect?.height ?? 700,
      (window.screenX || 0) + (rect?.left ?? 0),
      (window.screenY || 0) + (rect?.top ?? 0)
    );
    let win: Window | null = null;
    try {
      if (isStreamerOn()) {
        // A new same-origin window inherits a snapshot of the opener's session
        // storage. Keep paths out of the URL, including its very first frame.
        const key = "bp.viewer." + id;
        sessionStorage.setItem(key, popoutUrl(spec));
        try { win = window.open("/#viewer=" + id, "bp-viewer-" + id, features); }
        finally { sessionStorage.removeItem(key); }
      } else {
        win = window.open(popoutUrl(spec), "bp-viewer-" + id, features);
      }
    } catch {
      win = null;
    }
    if (!win) return false;
    this.win = win;
    this.cur = { id, kind, thread, path: target?.path || "", held: true };
    this.startPoll();
    this.ev.onChange(this.cur);
    return true;
  }

  /** Show something else in the pop-out (a rail press, a file link, a thread switch). */
  retarget(kind: string, thread: string, target?: PopoutTarget, title?: string): void {
    const cur = this.cur;
    if (!cur) return;
    const path = target?.path || "";
    if (cur.kind === kind && cur.thread === thread && cur.path === path && !target?.line && !title) return;
    this.cur = { ...cur, kind, thread, path };
    this.post({ t: "open", id: cur.id, owner: this.owner, kind, thread, ...(target ? { target } : {}), ...(title ? { title } : {}) });
    this.ev.onChange(this.cur);
  }

  /** The main tab moved to another thread: the pop-out follows with the same page. */
  followThread(thread: string, title?: string): void {
    const cur = this.cur;
    if (!cur || !thread || cur.thread === thread) return;
    this.retarget(cur.kind, thread, undefined, title);
  }

  /** What the pop-out's header says (thread, project) and which project its BOM / Checks / Plan strip watches. */
  setContext(ctx: PopoutContext): void {
    this.ctx = ctx;
    if (this.cur) this.post({ t: "ctx", id: this.cur.id, owner: this.owner, ...ctx });
  }

  reconcileHas(has: PopoutHas): void {
    if (this.cur) this.post({ t: "has", id: this.cur.id, owner: this.owner, has });
  }

  focus(): void {
    if (!this.cur) return;
    if (this.win && !this.win.closed) {
      try { this.win.focus(); } catch { /* ignore */ }
    }
    // an adopted pop-out (no handle) focuses itself; browsers may only flash it
    this.post({ t: "focus", id: this.cur.id, owner: this.owner });
  }

  /** Dock Back from the main window: the page comes back inline (same page, thread and file) and its window closes. */
  dockBack(): void {
    const cur = this.cur;
    if (!cur) return;
    const back = lostTarget(cur);
    this.post({ t: "close", id: cur.id, owner: this.owner });
    if (this.win && !this.win.closed) {
      try { this.win.close(); } catch { /* ignore */ }
    }
    this.drop();
    this.ev.onDock(back.kind, back.thread, back.target);
  }

  /** Close the pop-out window from the main tab. */
  close(): void {
    const cur = this.cur;
    if (!cur) return;
    this.post({ t: "close", id: cur.id, owner: this.owner });
    if (this.win && !this.win.closed) {
      try { this.win.close(); } catch { /* ignore */ }
    }
    this.drop();
  }

  private onMsg(msg: PopoutMsg): void {
    if (msg.t === "send" || msg.t === "draft") {
      if (!this.cur || this.cur.id !== msg.id) return;
      (msg.t === "send" ? this.ev.onSend : this.ev.onDraft)?.(msg.thread, msg.text);
      return;
    }
    if (msg.t === "ready") this.readyGen++;
    const { next, effect } = applyPopoutMsg(this.cur, msg);
    this.cur = next;
    switch (effect.do) {
      case "none":
        return;
      case "changed":
        this.ev.onChange(this.cur);
        // a pop-out that (re)booted needs its header and strip context again
        if (msg.t === "ready" && this.cur && this.ctx) this.post({ t: "ctx", id: this.cur.id, owner: this.owner, ...this.ctx });
        return;
      case "dock":
        this.stopPoll();
        this.win = null;
        this.ev.onChange(null);
        this.ev.onDock(effect.kind, effect.thread, effect.target);
        return;
      case "gone":
        this.drop();
        return;
      case "lost":
        this.confirmLost(msg.id);
        return;
    }
  }

  /** The pop-out's window said it is going. Gone for good (OS close): dock back. Reloading: it says ready again; keep it. */
  private confirmLost(id: string): void {
    if (this.lostTimer) window.clearTimeout(this.lostTimer);
    const gen = this.readyGen;
    const held = this.win;
    this.lostTimer = window.setTimeout(() => {
      this.lostTimer = 0;
      if (!this.cur || this.cur.id !== id) return;
      // a window we hold answers for itself; an adopted one is gone if it did not come back
      const gone = held ? held.closed : this.readyGen === gen;
      if (gone) this.lose();
    }, held ? 400 : 1500);
  }

  /** The window went without docking or closing the page: put the page back in the main window. */
  private lose(): void {
    const cur = this.cur;
    if (!cur) return;
    const back = lostTarget(cur);
    this.drop();
    this.ev.onDock(back.kind, back.thread, back.target);
  }

  private drop(): void {
    if (this.lostTimer) window.clearTimeout(this.lostTimer);
    this.lostTimer = 0;
    this.stopPoll();
    this.win = null;
    this.cur = null;
    this.ev.onChange(null);
  }

  private startPoll(): void {
    this.stopPoll();
    this.poll = window.setInterval(() => {
      if (this.win && this.win.closed) {
        // closed from outside; a ✕ in the pop-out says so first (its message may still be on the way): let it land
        this.stopPoll();
        const id = this.cur?.id;
        window.setTimeout(() => { if (this.cur && this.cur.id === id) this.lose(); }, 200);
      }
    }, POPOUT_POLL_MS);
  }

  private stopPoll(): void {
    if (this.poll) window.clearInterval(this.poll);
    this.poll = 0;
  }

  private post(msg: OwnerMsg): void {
    try { this.chan?.postMessage(msg); } catch { /* ignore */ }
  }
}

// ---------------------------------------------------------------------------------------------------------------------
// The popped-out window.

export interface PopoutViewerApi {
  /** the pane asks to go back into the main window */
  dock: (kind: string, target?: PopoutTarget) => void;
  /** false while no main window owns this pop-out (Dock waits for one) */
  canDock: () => boolean;
  /** the pane's page or file changed inside it (Gerbers toggle, Files → Open in board) */
  onPageChange: (kind: string, label: string, file: string, path: string) => void;
  closeViewer: () => void;
  getThreadId: () => string;
  /** the strip's panels: the main window sends / drafts (it has the composer) */
  sendText: (text: string) => void;
  insertDraft: (text: string) => void;
}

export interface PopoutController {
  open: (kind: string, threadId: string, target?: PopoutTarget) => void;
  reconcileHas?: (has: PopoutHas) => void;
  refreshHeader?: () => void;
  /** the owner said which thread / project this is (header, title, the strip's project) */
  setContext?: (ctx: PopoutContext) => void;
}

/** Wire a mounted pop-out pane to its owner. `mount` builds the pane with the api it is handed. */
export function runPopoutWindow(
  spec: PopoutSpec,
  hub: HubClient,
  mount: (api: PopoutViewerApi) => PopoutController
): void {
  const chan = openChannel();
  let owner = spec.owner;
  let ownerAlive = true;
  let kind = spec.kind;
  let thread = spec.thread;
  let target = spec.target;
  let threadTitle = "";
  let projectTitle = "";
  let lastPage = { label: "", file: "" };
  let lastSent = "";
  let ending = false;

  const post = (msg: PopoutMsg): void => {
    try { chan?.postMessage(msg); } catch { /* ignore */ }
  };
  const say = (t0: "ready" | "state", path: string): void => {
    post({ t: t0, id: spec.id, owner, kind, thread, ...(path ? { path } : {}) });
  };

  const end = (): void => {
    if (ending) return;
    ending = true;
    post({ t: "closed", id: spec.id, owner, how: "close" });
    window.close();
  };

  const ctl = mount({
    dock: (k, tg) => {
      if (!ownerAlive || ending) return;
      ending = true;
      post({ t: "dock", id: spec.id, owner, kind: k, thread, ...(tg ? { target: tg } : {}) });
      window.close();
    },
    canDock: () => ownerAlive && chan !== null,
    onPageChange: (page, label, file, path) => {
      lastPage = { label, file };
      document.title = popoutTitle(label, file, threadTitle, projectTitle);
      if (!canPopOut(page)) return;
      const key = `${page}\u0000${thread}\u0000${path}`;
      if (key === lastSent) return;
      lastSent = key;
      kind = page;
      target = path ? { path } : undefined;
      writeHash();
      say("state", path);
    },
    closeViewer: end,
    getThreadId: () => thread,
    sendText: (text) => { if (ownerAlive) post({ t: "send", id: spec.id, owner, thread, text }); },
    insertDraft: (text) => { if (ownerAlive) post({ t: "draft", id: spec.id, owner, thread, text }); },
  });

  chan?.addEventListener("message", (e) => {
    const msg = parseOwnerMsg((e as MessageEvent).data, spec.id);
    if (!msg) return;
    if (msg.t === "owner-hello") {
      // the same tab reloaded, or a new main tab while ours is gone: answer it, it owns us now
      if (msg.owner !== owner && ownerAlive) return;
      owner = msg.owner;
      ownerAlive = true;
      say("ready", target?.path || "");
      ctl.refreshHeader?.();
      return;
    }
    if (msg.owner !== owner) return;
    switch (msg.t) {
      case "owner-gone":
        ownerAlive = false;
        ctl.refreshHeader?.();
        return;
      case "open":
        ownerAlive = true;
        kind = msg.kind;
        thread = msg.thread;
        target = msg.target;
        if (msg.title) threadTitle = msg.title;
        lastSent = `${kind}\u0000${thread}\u0000${target?.path || ""}`;
        writeHash();
        if (hub.getState() === "connected") ctl.open(kind, thread, target);
        return;
      case "has":
        ctl.reconcileHas?.(msg.has);
        return;
      case "ctx":
        if (msg.thread !== thread) return;
        threadTitle = msg.title;
        projectTitle = msg.project;
        document.title = popoutTitle(lastPage.label, lastPage.file, threadTitle, projectTitle);
        ctl.setContext?.({ thread: msg.thread, title: msg.title, project: msg.project, root: msg.root });
        return;
      case "focus":
        try { window.focus(); } catch { /* ignore */ }
        return;
      case "close":
        ending = true;
        window.close();
        return;
    }
  });

  // a reload of the pop-out comes back to what it shows now
  function writeHash(): void {
    try {
      const url = popoutUrl({ id: spec.id, owner, kind, thread, ...(target ? { target } : {}) });
      if (isStreamerOn()) history.replaceState({ viewer: url }, "", "/#viewer=" + spec.id);
      else history.replaceState(null, "", url);
    } catch { /* ignore */ }
  }

  window.addEventListener(CHANGE_EVENT, writeHash);
  window.addEventListener("storage", e => { if (e.key === STORAGE_KEY || e.key === null) writeHash(); });
  if (isStreamerOn()) writeHash();

  window.addEventListener("pagehide", () => {
    // the window itself is going (OS close, Ctrl+W, a reload): the owner docks the page back unless we say ready again
    if (!ending) post({ t: "closed", id: spec.id, owner, how: "window" });
  });
  window.addEventListener("keydown", (e) => {
    // Ctrl/Cmd+W closes the window anyway; Escape is the viewer's own (probe, menus)
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && shortcutKey(e) === "d") {
      e.preventDefault();
      if (ownerAlive) {
        ending = true;
        post({ t: "dock", id: spec.id, owner, kind, thread, ...(target ? { target } : {}) });
        window.close();
      }
    }
  });

  hub.onState((state) => {
    // (re)connected: watch again (the hub forgets a closed connection's watch)
    if (state === "connected") ctl.open(kind, thread, target);
  });
  document.title = popoutTitle(t("gpui.c.term.pop", "Pop out"), "", "");
  say("ready", target?.path || "");
}
