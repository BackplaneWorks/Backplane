// Real browser Terminal pane backed by vendored @xterm/xterm@5.5.0 + @xterm/addon-fit@0.10.0.
// Built as a standalone lazy chunk (/assets/terminal.js) loaded only when Terminal opens,
// keeping the P1 first-load bundle untouched.

import { Terminal } from "../../vendor/xterm/xterm.js";
import { FitAddon } from "../../vendor/xterm/addon-fit.js";
import {
  HeldOutput,
  TerminalSwitchState,
  shellOver,
  TERM_FOCUS_EVENT,
  type PendingTermFocus,
} from "./terminal-state";
import { NO_LINE, SHELL_ENDED, TerminalNotice } from "./terminal-line";
import type { ViewerHostApi } from "../app";
import { restCaret } from "./terminal-caret";
import { ReadPlace } from "./terminal-place";
import { termKeys } from "./terminal-keys";
import { prefillText } from "../copy-kind";

/** Run in terminal (md.ts): what waits to be typed into the chat's shell, set on `window` by the app (this pane is its own chunk). */
export const TERM_PREFILL_EVENT = "bp-term-prefill";
interface PendingPrefill { cmd: string; at: number }
type PrefillWindow = Window & {
  bpTermPrefill?: PendingPrefill | null;
  bpTermFocusKey?: PendingTermFocus | null;
};
/** A shell is at its prompt when it turned on bracketed paste, or printed something and this long has gone by (term.rs PREFILL_WAIT). */
const PREFILL_WAIT_MS = 900;

export interface TerminalPaneHandle {
  setTheme(light: boolean): void;
  destroy(): void;
}

function decodeBase64Bytes(b64: string): Uint8Array {
  try {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return new Uint8Array(0);
  }
}

function encodeBase64Utf8(str: string): string {
  const bytes = new TextEncoder().encode(str);
  let bin = "";
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin);
}

function xtermTheme(light: boolean) {
  if (light) {
    return {
      background: "#f5f4ef",
      foreground: "#1b1d21",
      cursor: "#1f6fd1",
      selectionBackground: "rgba(31,111,209,0.22)",
      black: "#1b1d21",
      red: "#c93434",
      green: "#1c8550",
      yellow: "#9a6700",
      blue: "#1f6fd1",
      magenta: "#a3399a",
      cyan: "#127c84",
      white: "#d3d1ca",
      brightBlack: "#5b6068",
      brightRed: "#e05252",
      brightGreen: "#2ea065",
      brightYellow: "#b87d00",
      brightBlue: "#3b82f6",
      brightMagenta: "#b44bb0",
      brightCyan: "#18949e",
      brightWhite: "#fafaf8",
    };
  }
  return {
    background: "#08090b",
    foreground: "#d9dde4",
    cursor: "#5fb3ff",
    selectionBackground: "rgba(95,179,255,0.25)",
    black: "#13161b",
    red: "#f06a6a",
    green: "#58c28a",
    yellow: "#e3b341",
    blue: "#5fb3ff",
    magenta: "#e07bd0",
    cyan: "#4fc1c9",
    white: "#d9dde4",
    brightBlack: "#5c6473",
    brightRed: "#ff8080",
    brightGreen: "#6ed99e",
    brightYellow: "#f0c85a",
    brightBlue: "#7ec4ff",
    brightMagenta: "#ea94dc",
    brightCyan: "#6fd4dc",
    brightWhite: "#ffffff",
  };
}

function ensureXtermCss(): void {
  if (document.getElementById("bp-xterm-css")) return;
  const link = document.createElement("link");
  link.id = "bp-xterm-css";
  link.rel = "stylesheet";
  link.href = "/assets/xterm.css";
  document.head.appendChild(link);
}

// Track who last asked to watch each key per hub connection so a closed pane never
// unwatches a key that a newer pane has already asked to watch.
const lastWatchOwner = new WeakMap<object, Map<string, symbol>>();
function watchOwners(hub: object): Map<string, symbol> {
  let m = lastWatchOwner.get(hub);
  if (!m) { m = new Map(); lastWatchOwner.set(hub, m); }
  return m;
}

export function mountTerminalPane(
  stage: HTMLElement,
  api: ViewerHostApi,
  threadId: string,
  initialLight: boolean
): TerminalPaneHandle {
  ensureXtermCss();

  let alive = true;
  const paneOwner = Symbol("term-pane");
  const claimWatch = (key: string): void => {
    if (key) watchOwners(api.hub).set(key, paneOwner);
  };
  const releaseWatch = (key: string, allowUnclaimed = false): void => {
    if (!key) return;
    const owners = watchOwners(api.hub);
    const cur = owners.get(key);
    if (cur === paneOwner) {
      owners.delete(key);
    } else if (!(allowUnclaimed && cur === undefined)) {
      return;
    }
    void api.hub.rpc("term.unwatch", { key }).catch(() => {});
  };
  const sw = new TerminalSwitchState();
  let lastCols = 0;
  let lastRows = 0;
  let fitRaf = 0;

  const root = document.createElement("div");
  root.className = "bp-pane bp-term-pane";
  root.setAttribute("data-testid", "pane-terminal");

  const bar = document.createElement("div");
  bar.className = "bp-pane-bar";

  const left = document.createElement("div");
  left.className = "bp-term-tabs";
  const selectEl = document.createElement("select");
  selectEl.className = "bp-v-select";
  selectEl.setAttribute("aria-label", "Terminal session");
  selectEl.setAttribute("data-testid", "terminal-select");
  selectEl.hidden = true;
  const statusEl = document.createElement("span");
  statusEl.className = "bp-term-status";
  statusEl.setAttribute("data-testid", "terminal-status");
  statusEl.textContent = "Connecting…";
  left.append(selectEl, statusEl);

  const acts = document.createElement("div");
  acts.className = "bp-vh-actions";
  const newBtn = document.createElement("button");
  newBtn.type = "button";
  newBtn.className = "bp-v-btn";
  newBtn.textContent = "+ New";
  newBtn.setAttribute("data-testid", "terminal-new-btn");
  const stopBtn = document.createElement("button");
  stopBtn.type = "button";
  stopBtn.className = "bp-v-btn";
  stopBtn.textContent = "Stop";
  stopBtn.setAttribute("data-testid", "terminal-stop-btn");
  acts.append(newBtn, stopBtn);

  bar.append(left, acts);

  const host = document.createElement("div");
  host.className = "bp-term-host";
  host.setAttribute("data-testid", "terminal-host");

  root.append(bar, host);
  stage.replaceChildren(root);

  const term = new Terminal({
    cursorBlink: true,
    scrollback: 5000,
    fontSize: 12,
    fontFamily: 'ui-monospace, "SF Mono", "JetBrains Mono", Menlo, Consolas, "Noto Sans Mono CJK JP", monospace',
    theme: xtermTheme(initialLight),
    convertEol: false,
  });
  const fitAddon = new FitAddon();
  term.loadAddon(fitAddon);
  term.open(host);
  const stopCaret = restCaret(host);
  const place = new ReadPlace(term);
  const notice = new TerminalNotice(host, term);
  const keys = termKeys(root, host, term);
  root.append(keys.el);
  Object.assign(host, { bpWrappedRow: (row: number) => !!term.buffer.active.getLine(term.buffer.active.viewportY + row)?.isWrapped });

  function syncSessionSelect(): void {
    selectEl.hidden = sw.knownKeys.length <= 1;
    selectEl.replaceChildren();
    sw.knownKeys.forEach((k, idx) => {
      const opt = document.createElement("option");
      opt.value = k;
      opt.textContent = sw.labelFor(k, threadId, idx);
      opt.selected = k === sw.activeKey;
      selectEl.append(opt);
    });
  }

  function sendResize(): void {
    if (!alive) return;
    place.hold();
    try {
      fitAddon.fit();
    } catch {
      return;
    }
    const cols = Math.max(20, term.cols || 80);
    const rows = Math.max(5, term.rows || 24);
    if (cols === lastCols && rows === lastRows) return;
    lastCols = cols;
    lastRows = rows;
    if (sw.canSendInput()) {
      void api.hub.rpc("term.resize", { key: sw.activeKey, cols, rows }).catch(() => {});
    }
  }

  function scheduleFit(): void {
    if (fitRaf) return;
    fitRaf = requestAnimationFrame(() => {
      fitRaf = 0;
      sendResize();
    });
  }

  const resizeObs = new ResizeObserver(() => scheduleFit());
  resizeObs.observe(host);

  // Key-by-key input + paste directly to hub `term.write` as base64 bytes.
  // Gated on `sw.canSendInput()` so switching shells never routes typing/paste before the
  // selected shell's snapshot has replaced the screen.
  const dataDisp = term.onData((data: string) => {
    if (!alive || !sw.canSendInput() || !data) return;
    place.drop();
    void api.hub.rpc("term.write", { key: sw.activeKey, b: encodeBase64Utf8(keys.typed(data)) }).catch(() => {});
  });

  // A shell's answer may come late: who types in another field by then keeps it, or the rest of a message would go to the shell.
  let elsewhere: EventTarget | null = null;
  const noteField = (e: Event): void => {
    const el = e.target as HTMLElement | null;
    elsewhere = el && !root.contains(el) && (el.isContentEditable || /^(TEXTAREA|INPUT)$/.test(el.tagName)) ? el : null;
  };
  for (const kind of ["pointerdown", "keydown"]) document.addEventListener(kind, noteField, true);

  type TermSnap = { key?: string; b?: string; g?: unknown; o?: unknown; state?: string; watched?: boolean };

  const held = new HeldOutput();
  function applyWatchSnap(key: string, gen: number, prevKey: string, snap: TermSnap): void {
    if (prevKey && prevKey !== key) {
      releaseWatch(prevKey);
    }
    if (!alive || !sw.resolveWatch(gen, key)) {
      if (key !== sw.activeKey) {
        releaseWatch(key);
      }
      return;
    }
    notice.hide();
    term.reset();
    if (typeof snap?.b === "string" && snap.b.length > 0) {
      term.write(decodeBase64Bytes(snap.b));
    }
    held.snapshot(snap ?? {});
    syncSessionSelect();
    statusEl.textContent = snap?.state ? `${key} · ${snap.state}` : key;
    lastCols = 0;
    lastRows = 0;
    scheduleFit();
    if (!elsewhere || document.activeElement !== elsewhere) term.focus();
  }

  async function watchKey(key: string, existingGen?: number, priorKeyOverride?: string): Promise<void> {
    const prevKey = priorKeyOverride !== undefined ? priorKeyOverride : sw.activeKey;
    const gen = existingGen !== undefined ? existingGen : sw.beginSelect(key);
    if (existingGen !== undefined) {
      sw.inputReady = false;
      sw.activeKey = key;
      sw.rememberKey(key);
    }
    term.reset();
    if (prevKey && prevKey !== key) {
      releaseWatch(prevKey);
    }
    claimWatch(key);
    syncSessionSelect();
    statusEl.textContent = `${key} · connecting…`;

    try {
      const snap = await api.hub.rpc<TermSnap>("term.watch", { key });
      applyWatchSnap(key, gen, "", snap ?? {});
    } catch (err) {
      if (!alive || !sw.isCurrent(gen)) return;
      sw.inputReady = false;
      statusEl.textContent = err instanceof Error ? err.message : String(err);
    }
  }

  /** The page is connected again: the same shell goes on, or it is said that it is over. The focus stays where the person has it. */
  async function comeBack(): Promise<void> {
    const key = sw.activeKey;
    if (!key) {
      notice.hide();
      await openPrimary();
      onPrefill();
      return;
    }
    const gen = sw.beginSelect(key), far = key.includes("~") && !key.includes(":");
    claimWatch(key);
    let snap: { b?: string; g?: unknown; o?: unknown; state?: string } | Error;
    try {
      snap = await api.hub.rpc<{ b?: string; g?: unknown; o?: unknown; state?: string }>("term.watch", { key });
      // a far thread's shell sends its screen only when its size changes, and only to a page that watches it: opened a row smaller, then set right
      if (far && alive && sw.resolveWatch(gen, key)) {
        term.reset();
        const cols = Math.max(20, term.cols), rows = Math.max(5, term.rows);
        await api.hub.rpc("term.new", { chat: key, cols, rows: rows - 1 });
        await api.hub.rpc("term.resize", { key, cols, rows });
      }
    } catch (err) {
      if (sw.isCurrent(gen)) sw.inputReady = false;
      snap = err instanceof Error ? err : new Error(String(err));
    }
    if (!alive || !sw.isCurrent(gen)) return;
    if (shellOver(snap)) {
      statusEl.textContent = `${key} · ended`;
      sw.forgetKey(key);
      notice.show(SHELL_ENDED, { label: "Start a new shell", run: () => { notice.hide(); void (key === threadId ? openPrimary() : createExtraShell()); } });
      return;
    }
    if (snap instanceof Error) {
      // a hub that has just started may not have its terminals yet
      statusEl.textContent = snap.message;
      window.setTimeout(() => { if (alive && sw.isCurrent(gen)) void comeBack(); }, 2_000);
      return;
    }
    sw.resolveWatch(gen, key);
    notice.hide();
    if (!far) term.reset();
    if (snap.b) term.write(decodeBase64Bytes(snap.b));
    if (!far) held.snapshot(snap);
    statusEl.textContent = snap.state ? `${key} · ${snap.state}` : key;
    lastCols = 0;
    lastRows = 0;
    scheduleFit();
  }
  /** Without a connection, also from the start: opened then, the shell waits for the line. */
  let away = false;
  function lineLost(): void {
    away = true;
    sw.lineLost();
    statusEl.textContent = `${sw.activeKey || "Shell"} · no connection`;
    notice.show(NO_LINE);
  }
  const stateOff = api.hub.onState((state) => {
    if (!alive) return;
    if (state === "connected") {
      if (away) { away = false; void comeBack(); }
      return;
    }
    if (!away) lineLost();
  });

  async function openPrimary(): Promise<void> {
    const gen = sw.beginSelect();
    try {
      fitAddon.fit();
    } catch {}
    const cols = Math.max(20, term.cols || 80);
    const rows = Math.max(5, term.rows || 24);
    statusEl.textContent = "Starting shell…";
    claimWatch(threadId);
    try {
      // Use term.new({ chat: threadId, watch: true }) so one round trip opens and watches the primary shell;
      // older hubs omit `watched: true` and fall back to term.watch.
      const res = await api.hub.rpc<TermSnap>("term.new", {
        chat: threadId,
        cols,
        rows,
        watch: true,
      });
      const key = typeof res?.key === "string" && res.key ? res.key : threadId;
      if (!alive) {
        if (res?.watched === true) releaseWatch(key, key !== threadId);
        return;
      }
      const { applied, prevKey } = sw.resolveNew(gen, key);
      if (!applied) {
        if (res?.watched === true && key !== sw.activeKey) {
          releaseWatch(key, key !== threadId);
        }
        syncSessionSelect();
        return;
      }
      if (key !== threadId) claimWatch(key);
      if (res?.watched === true) {
        applyWatchSnap(key, gen, prevKey, res);
      } else {
        await watchKey(key, gen, prevKey);
      }
    } catch (err) {
      if (!alive || !sw.isCurrent(gen)) return;
      statusEl.textContent = err instanceof Error ? err.message : String(err);
    }
  }

  async function createExtraShell(): Promise<void> {
    if (away) return; // the notice says why
    const priorKey = sw.activeKey;
    const gen = sw.beginSelect();
    term.reset();
    try {
      fitAddon.fit();
    } catch {}
    const cols = Math.max(20, term.cols || 80);
    const rows = Math.max(5, term.rows || 24);
    statusEl.textContent = "Starting new shell…";
    try {
      const res = await api.hub.rpc<TermSnap>("term.new", {
        thread: threadId,
        cols,
        rows,
        watch: true,
      });
      if (!alive) {
        if (res?.watched === true && typeof res.key === "string" && res.key) {
          releaseWatch(res.key, true);
        }
        return;
      }
      if (typeof res?.key === "string" && res.key) {
        const { applied, prevKey } = sw.resolveNew(gen, res.key);
        if (!applied) {
          if (res.watched === true && res.key !== sw.activeKey) {
            releaseWatch(res.key, true);
          }
          syncSessionSelect();
          return;
        }
        claimWatch(res.key);
        if (res.watched === true) {
          applyWatchSnap(res.key, gen, prevKey, res);
        } else {
          await watchKey(res.key, gen, prevKey);
        }
      } else if (sw.isCurrent(gen) && priorKey) {
        await watchKey(priorKey, gen, "");
      }
    } catch (err) {
      if (!alive || !sw.isCurrent(gen)) return;
      const msg = err instanceof Error ? err.message : String(err);
      if (priorKey) {
        await watchKey(priorKey, gen, "");
        if (alive && sw.isCurrent(gen)) {
          statusEl.textContent = `${priorKey} · new shell failed: ${msg}`;
        }
      } else {
        statusEl.textContent = msg;
      }
    }
  }

  selectEl.addEventListener("change", () => {
    if (selectEl.value && (selectEl.value !== sw.activeKey || !sw.inputReady)) {
      void watchKey(selectEl.value);
    }
  });
  newBtn.addEventListener("click", () => void createExtraShell());
  stopBtn.addEventListener("click", () => {
    if (!sw.activeKey) return;
    const k = sw.activeKey;
    void api.hub.rpc("term.stop", { key: k }).then(
      () => {
        if (alive && sw.activeKey === k) statusEl.textContent = `${k} · stopped`;
      },
      () => {}
    );
  });

  const unsub = api.hub.onFrame((f) => {
    if (!alive || !sw.inputReady || f.t !== "d" || f.k !== "term") return;
    if (f.key !== sw.activeKey) return;
    if (f.reset) { place.hold(); term.reset(); }
    if (typeof f.b === "string" && f.b.length > 0) {
      term.write(held.fresh(f, decodeBase64Bytes(f.b)), f.reset ? () => place.back() : undefined);
    }
    if (typeof f.state === "string" && f.state) {
      statusEl.textContent = `${sw.activeKey} · ${f.state}`;
    }
  });

  // Run in terminal: type the waiting command once the shell is at its prompt; never Enter, never into a full-screen program
  let prefillTimer = 0;
  function tryPrefill(): void {
    prefillTimer = 0;
    const w = window as PrefillWindow;
    const p = w.bpTermPrefill;
    if (!alive || !p) return;
    if (!sw.inputReady || !sw.activeKey) {
      prefillTimer = window.setTimeout(tryPrefill, 200);
      return;
    }
    const buf = term.buffer.active;
    if (buf.type === "alternate") {
      w.bpTermPrefill = null;
      statusEl.textContent = "The terminal is running a full-screen program: quit it, then try again.";
      return;
    }
    const waited = Date.now() - p.at;
    const bpaste = Boolean(term.modes?.bracketedPasteMode);
    const printed = buf.cursorX > 0 || buf.cursorY > 0 || buf.baseY > 0;
    if (!(bpaste || (printed && waited >= PREFILL_WAIT_MS) || waited >= PREFILL_WAIT_MS * 4)) {
      prefillTimer = window.setTimeout(tryPrefill, 150);
      return;
    }
    w.bpTermPrefill = null;
    const text = prefillText(p.cmd, bpaste);
    if (text) term.paste(text);
    term.focus();
  }
  const onPrefill = (): void => {
    if (!prefillTimer) tryPrefill();
  };
  window.addEventListener(TERM_PREFILL_EVENT, onPrefill);

  const consumeFocusKey = (): boolean => {
    const w = window as PrefillWindow;
    const req = w.bpTermFocusKey;
    if (!alive || !req || !req.key) return false;
    w.bpTermFocusKey = null;
    sw.rememberKey(req.key, req.title);
    if (req.key === sw.activeKey && sw.inputReady) {
      syncSessionSelect();
      term.focus();
      return true;
    }
    if (away) {
      sw.activeKey = req.key; // asked for once there is a connection
      syncSessionSelect();
    } else void watchKey(req.key);
    return true;
  };
  const onFocusKey = (): void => {
    consumeFocusKey();
  };
  window.addEventListener(TERM_FOCUS_EVENT, onFocusKey);

  if (api.hub.getState() !== "connected") lineLost();
  if (!consumeFocusKey() && !away) {
    void openPrimary().then(onPrefill);
  }

  return {
    setTheme(light: boolean) {
      term.options.theme = xtermTheme(light);
    },
    destroy() {
      alive = false;
      for (const kind of ["pointerdown", "keydown"]) document.removeEventListener(kind, noteField, true);
      window.removeEventListener(TERM_PREFILL_EVENT, onPrefill);
      window.removeEventListener(TERM_FOCUS_EVENT, onFocusKey);
      if (prefillTimer) window.clearTimeout(prefillTimer);
      if (fitRaf) cancelAnimationFrame(fitRaf);
      resizeObs.disconnect();
      dataDisp.dispose();
      keys.destroy();
      unsub();
      stateOff();
      stopCaret();
      term.dispose();
      if (sw.activeKey) {
        releaseWatch(sw.activeKey);
      }
    },
  };
}

import { startMachineSession } from "./terminal-state";
import type { HubClient } from "../ws";

export function openMachineTerminal(hub: HubClient, link: string, name: string): void {
  ensureXtermCss();
  const dialog = document.createElement("dialog");
  dialog.className = "bp-machine-terminal";
  dialog.setAttribute("aria-label", "Terminal on " + name);
  const header = document.createElement("header");
  const destination = document.createElement("strong");
  destination.textContent = name;
  destination.title = link;
  const status = document.createElement("span");
  status.setAttribute("role", "status");
  const retry = document.createElement("button");
  retry.textContent = "Reconnect";
  retry.hidden = true;
  const close = document.createElement("button");
  close.textContent = "Close";
  const host = document.createElement("div");
  host.className = "bp-term-host";
  const copy = document.createElement("button");
  copy.textContent = "Copy";
  const paste = document.createElement("button");
  paste.textContent = "Paste";
  header.append(destination, status, copy, paste, retry, close);
  dialog.append(header, host);
  document.body.append(dialog);
  dialog.showModal();
  const term = new Terminal({ scrollback: 5000, cursorBlink: true, theme: xtermTheme(document.documentElement.classList.contains("light")) });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(host);
  const stopCaret = restCaret(host);
  const place = new ReadPlace(term);
  Object.assign(host, { bpWrappedRow: (row: number) => !!term.buffer.active.getLine(term.buffer.active.viewportY + row)?.isWrapped });
  const keys = termKeys(dialog, host, term);
  dialog.append(keys.el);
  let session = "", generation = 0, ready = false, ended = false;
  const fail = (message: unknown) => {
    ready = false;
    const reason = message instanceof Error ? message.message : String(message);
    status.textContent = reason.startsWith("Disconnected") ? reason : "Disconnected · " + reason;
    retry.hidden = false;
  };
  const resize = () => {
    place.hold();
    fit.fit();
    if (ready) void hub.rpc("term.resize", { key: session, cols: term.cols, rows: term.rows }).catch(fail);
  };
  copy.onclick = async () => {
    const text = term.getSelection();
    if (text) try { await navigator.clipboard.writeText(text); } catch { status.textContent = "Clipboard unavailable"; }
    term.focus();
  };
  paste.onclick = async () => {
    if (!ready) return;
    const gen = generation;
    try {
      const text = await navigator.clipboard.readText();
      if (ready && gen === generation && dialog.open) term.paste(text);
    } catch { status.textContent = "Clipboard unavailable"; }
    term.focus();
  };
  const connect = async () => {
    const gen = ++generation;
    ready = false;
    retry.hidden = true;
    status.textContent = "Connecting…";
    try {
      if (!link || link.includes("~") || !hub.hasFeature("machineTerminal")) throw Error("Remote terminal unavailable");
      fit.fit();
      if (ended && session) {
        await hub.rpc("term.unwatch", { key: session });
        if (gen !== generation) return;
        session = "";
        ended = false;
      }
      if (!session) {
        const key = await startMachineSession(link, hub.hasFeature("machineTerminal"), term.cols, term.rows, (m,p) => hub.rpc(m,p));
        if (gen !== generation) {
          if (!dialog.open) void hub.rpc("term.stop", { key }).catch(() => {});
          return;
        }
        session = key;
      }
      const snap = await hub.rpc<{key?: string; on?: string; b?: string; g?: unknown; o?: unknown; state?: string}>("term.watch", { key: session });
      if (gen !== generation) return;
      if (snap.key !== session || snap.on !== link) throw Error("Terminal destination mismatch");
      term.reset();
      if (snap.b && snap.b.length <= 4194304) term.write(decodeBase64Bytes(snap.b));
      held.snapshot(snap);
      ready = snap.state === "running";
      status.textContent = ready ? "Connected" : "Disconnected · " + (snap.state || "No session");
      ended = snap.state === "stopped" || !!snap.state?.startsWith("exited ");
      retry.hidden = ready;
      resize();
      term.focus();
    } catch (err) { if (gen === generation) fail(err); }
  };
  const held = new HeldOutput();
  let writes = Promise.resolve();
  let queued = 0;
  term.onData((typed) => {
    if (!ready || !typed) return;
    const input = keys.typed(typed);
    place.drop();
    const bytes = new TextEncoder().encode(input).length;
    if (queued + bytes > 65536) { status.textContent = "Input buffer full"; return; }
    const gen = generation;
    queued += bytes;
    writes = writes.then(async () => {
      try {
        if (ready && gen === generation) await hub.rpc("term.write", { key: session, b: encodeBase64Utf8(input) });
      } catch (err) { if (gen === generation) fail(err); }
      finally { queued -= bytes; }
    });
  });
  const off = hub.onFrame(f => {
    if (!ready || f.t !== "d" || f.k !== "term" || f.key !== session) return;
    if (f.reset) { place.hold(); term.reset(); }
    if (typeof f.b === "string" && f.b.length <= 4194304) term.write(held.fresh(f, decodeBase64Bytes(f.b)), f.reset ? () => place.back() : undefined);
    if (typeof f.state === "string" && f.state !== "running") {
      ended = f.state === "stopped" || f.state.startsWith("exited ");
      fail("Disconnected · " + f.state);
    }
  });
  const stateOff = hub.onState(state => {
    if (state !== "connected") { ++generation; fail("Disconnected"); }
  });
  const observer = new ResizeObserver(resize);
  observer.observe(host);
  retry.onclick = () => void connect();
  close.onclick = () => dialog.close();
  dialog.addEventListener("close", () => {
    ++generation;
    ready = false;
    observer.disconnect(); off(); stateOff(); stopCaret(); keys.destroy(); term.dispose(); dialog.remove();
    if (session) {
      void hub.rpc("term.stop", { key: session }).catch(() => {}).finally(() => {
        void hub.rpc("term.unwatch", { key: session }).catch(() => {});
      });
    }
  }, { once: true });
  void connect();
}

export {
  mountInlineTerminalCard,
  requestSideTerminalFocus,
  type InlineTerminalHandle,
  type InlineTerminalOptions,
} from "./inline-terminal";
