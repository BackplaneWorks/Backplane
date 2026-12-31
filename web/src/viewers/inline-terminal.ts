// Interactive inline terminal card for chat/timeline entries (`kind === "term"`).
// Re-exported through `/assets/terminal.js` so `@xterm/xterm` stays out of the first-load bundle.
// Shares the hub's live `term.*` session state with the right-side Terminal pane and supports
// one-click handoff ("Side pane") to dock the same session on the right.

import { copyText } from "../copy-text";
import { restCaret } from "./terminal-caret";
import { ReadPlace } from "./terminal-place";
import { termKeys } from "./terminal-keys";
import { Terminal } from "../../vendor/xterm/xterm.js";
import { FitAddon } from "../../vendor/xterm/addon-fit.js";
import type { HubClient } from "../ws";
import { NO_LINE, SHELL_ENDED, TerminalNotice } from "./terminal-line";
import {
  HeldOutput,
  formatTermState,
  inlineTermRows,
  isTermLive,
  shellOver,
  TERM_FOCUS_EVENT,
  termStateTone,
  type PendingTermFocus,
} from "./terminal-state";

export interface InlineTerminalOptions {
  id: string;
  key: string;
  title: string;
  cols?: number;
  rows?: number;
  state?: string;
  hub: HubClient;
  initialLight: boolean;
  onPopOut?: (key: string, title: string) => void;
  onReturnFocus?: () => void;
}

export interface InlineTerminalHandle {
  setTheme(light: boolean): void;
  setState(state: string): void;
  focus(): void;
  destroy(): void;
}

type FocusWindow = Window & { bpTermFocusKey?: PendingTermFocus | null };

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

function inlineXtermTheme(light: boolean) {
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

function makeTermIcon(): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "13");
  svg.setAttribute("height", "13");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("aria-hidden", "true");
  for (const d of ["M4 17l6-6-6-6", "M12 19h8"]) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

type XtermRuntime = Terminal & {
  attachCustomKeyEventHandler?: (fn: (ev: KeyboardEvent) => boolean) => void;
  blur?: () => void;
  hasSelection?: () => boolean;
  getSelection?: () => string;
  buffer: {
    active: {
      readonly length?: number;
      getLine?: (y: number) => { translateToString(trimRight?: boolean): string } | undefined;
    };
  };
};

function readBufferText(term: XtermRuntime): string {
  const buf = term.buffer?.active;
  const len = typeof buf?.length === "number" ? buf.length : 0;
  const lines: string[] = [];
  for (let i = 0; i < len; i++) {
    const line = buf.getLine?.(i);
    if (line) lines.push(line.translateToString(true));
  }
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines.join("\n");
}

/** Dispatch handoff so the right-side Terminal pane attaches directly to `key`. */
export function requestSideTerminalFocus(key: string, title?: string): void {
  (window as FocusWindow).bpTermFocusKey = { key, title };
  window.dispatchEvent(new CustomEvent(TERM_FOCUS_EVENT, { detail: { key, title } }));
}

export function mountInlineTerminalCard(
  container: HTMLElement,
  opts: InlineTerminalOptions
): InlineTerminalHandle {
  ensureXtermCss();

  let alive = true;
  let ready = false;
  let expanded = false;
  let handedOff = false;
  let stateStr = opts.state ?? "";
  let lastCols = 0;
  let lastRows = 0;
  let fitRaf = 0;
  let copyTimer = 0;

  const card = document.createElement("div");
  card.className = "bp-inline-term";
  card.setAttribute("data-testid", `inline-term-${opts.id}`);
  card.setAttribute("data-term-key", opts.key);

  const head = document.createElement("div");
  head.className = "bp-inline-term-head";

  const left = document.createElement("div");
  left.className = "bp-inline-term-left";

  const iconWrap = document.createElement("span");
  iconWrap.className = "bp-inline-term-icon";
  iconWrap.append(makeTermIcon());

  const titleEl = document.createElement("span");
  titleEl.className = "bp-inline-term-title";
  titleEl.textContent = opts.title || opts.key;

  const stateEl = document.createElement("span");
  stateEl.className = "bp-inline-term-state";
  stateEl.setAttribute("data-testid", `inline-term-state-${opts.id}`);

  const hintEl = document.createElement("span");
  hintEl.className = "bp-inline-term-hint";
  hintEl.textContent = "Shift+Esc to message";
  hintEl.hidden = true;

  left.append(iconWrap, titleEl, stateEl, hintEl);

  const acts = document.createElement("div");
  acts.className = "bp-inline-term-acts";

  const copyBtn = document.createElement("button");
  copyBtn.type = "button";
  copyBtn.className = "bp-v-btn";
  copyBtn.textContent = "Copy";
  copyBtn.title = "Copy terminal output";
  copyBtn.setAttribute("data-testid", `inline-term-copy-${opts.id}`);

  const expandBtn = document.createElement("button");
  expandBtn.type = "button";
  expandBtn.className = "bp-v-btn";
  expandBtn.textContent = "Expand";
  expandBtn.setAttribute("data-testid", `inline-term-expand-${opts.id}`);

  const stopBtn = document.createElement("button");
  stopBtn.type = "button";
  stopBtn.className = "bp-v-btn";
  stopBtn.setAttribute("data-testid", `inline-term-stop-${opts.id}`);

  const sideBtn = document.createElement("button");
  sideBtn.type = "button";
  sideBtn.className = "bp-v-btn";
  sideBtn.textContent = "Side pane";
  sideBtn.title = "Open this terminal in the right-side viewer";
  sideBtn.setAttribute("data-testid", `inline-term-side-${opts.id}`);

  acts.append(copyBtn, expandBtn, stopBtn, sideBtn);
  head.append(left, acts);

  const host = document.createElement("div");
  host.className = "bp-inline-term-host";
  host.setAttribute("data-testid", `inline-term-host-${opts.id}`);

  card.append(head, host);
  container.replaceChildren(card);

  const LINE_H_PX = 17;
  const applyHeight = (): void => {
    const rows = inlineTermRows(expanded, opts.rows);
    host.style.height = `${rows * LINE_H_PX + 12}px`;
    expandBtn.textContent = expanded ? "Collapse" : "Expand";
    card.classList.toggle("is-expanded", expanded);
  };

  const applyState = (next: string): void => {
    stateStr = next;
    const tone = termStateTone(next);
    const live = isTermLive(next);
    stateEl.textContent = formatTermState(next);
    stateEl.className = `bp-inline-term-state is-${tone}`;
    stopBtn.textContent = live ? "Stop" : "Stopped";
    stopBtn.disabled = !live;
    card.classList.toggle("is-ended", !live);
  };

  applyHeight();
  applyState(stateStr);

  const term = new Terminal({
    cursorBlink: true,
    scrollback: 2048,
    fontSize: 12,
    lineHeight: 1.35,
    fontFamily: 'ui-monospace, "SF Mono", "JetBrains Mono", Menlo, Consolas, "Noto Sans Mono CJK JP", monospace',
    theme: inlineXtermTheme(opts.initialLight),
    convertEol: false,
  }) as XtermRuntime;
  const fitAddon = new FitAddon();
  term.loadAddon(fitAddon);
  term.open(host);
  const stopCaret = restCaret(host);
  const place = new ReadPlace(term);
  const notice = new TerminalNotice(host, term);
  const keys = termKeys(card, host, term);
  card.append(keys.el);
  Object.assign(host, { bpWrappedRow: (row: number) => !!term.buffer.active.getLine(term.buffer.active.viewportY + row)?.isWrapped });

  // Shift+Esc returns focus to composer, matching GPUI `term.rs`.
  term.attachCustomKeyEventHandler?.((ev: KeyboardEvent) => {
    if (ev.type === "keydown" && ev.key === "Escape" && ev.shiftKey) {
      ev.preventDefault();
      term.blur?.();
      opts.onReturnFocus?.();
      return false;
    }
    return true;
  });

  const onFocusIn = (): void => {
    card.classList.add("is-focused");
    hintEl.hidden = false;
  };
  const onFocusOut = (): void => {
    card.classList.remove("is-focused");
    hintEl.hidden = true;
  };
  host.addEventListener("focusin", onFocusIn);
  host.addEventListener("focusout", onFocusOut);

  function syncFit(): void {
    if (!alive) return;
    place.hold();
    try {
      fitAddon.fit();
    } catch {
      return;
    }
    const cols = Math.max(20, term.cols || opts.cols || 80);
    const rows = Math.max(4, term.rows || inlineTermRows(expanded, opts.rows));
    if (cols === lastCols && rows === lastRows) return;
    lastCols = cols;
    lastRows = rows;
    if (ready && isTermLive(stateStr)) {
      void opts.hub.rpc("term.resize", { key: opts.key, cols, rows }).catch(() => {});
    }
  }

  function scheduleFit(): void {
    if (fitRaf) return;
    fitRaf = requestAnimationFrame(() => {
      fitRaf = 0;
      syncFit();
    });
  }

  const resizeObs = new ResizeObserver(() => scheduleFit());
  resizeObs.observe(host);

  const dataDisp = term.onData((data: string) => {
    if (!alive || !ready || !data || !isTermLive(stateStr)) return;
    place.drop();
    void opts.hub.rpc("term.write", { key: opts.key, b: encodeBase64Utf8(keys.typed(data)) }).catch(() => {});
  });

  const held = new HeldOutput();
  const unsub = opts.hub.onFrame((f) => {
    if (!alive || !ready || f.t !== "d" || f.k !== "term") return;
    if (f.key !== opts.key) return;
    if (f.reset) { place.hold(); term.reset(); }
    if (typeof f.b === "string" && f.b.length > 0) {
      term.write(held.fresh(f, decodeBase64Bytes(f.b)), f.reset ? () => place.back() : undefined);
    }
    if (typeof f.state === "string" && f.state) {
      applyState(f.state);
    }
  });

  copyBtn.addEventListener("click", () => {
    const text = term.hasSelection?.() ? (term.getSelection?.() ?? "") : readBufferText(term);
    if (!text) return;
    void copyText(text).then(
      () => {
        if (!alive) return;
        copyBtn.textContent = "Copied";
        if (copyTimer) window.clearTimeout(copyTimer);
        copyTimer = window.setTimeout(() => {
          copyTimer = 0;
          if (alive) copyBtn.textContent = "Copy";
        }, 1200);
      },
      () => {}
    );
  });

  expandBtn.addEventListener("click", () => {
    expanded = !expanded;
    applyHeight();
    scheduleFit();
  });

  stopBtn.addEventListener("click", () => {
    if (!isTermLive(stateStr)) return;
    void opts.hub.rpc("term.stop", { key: opts.key }).then(
      () => {
        if (alive) applyState("stopped");
      },
      () => {}
    );
  });

  sideBtn.addEventListener("click", () => {
    handedOff = true;
    requestSideTerminalFocus(opts.key, opts.title || opts.key);
    opts.onPopOut?.(opts.key, opts.title || opts.key);
  });

  // Watch the session and replay its snapshot; again after the page was without a connection, as the hub then no longer sends to it.
  // `refused`: the first watch failed for another reason than that the shell is over; the next connection tries again.
  let watching = 0, away = false, refused = false, shown = false;
  const watch = (): void => {
    const nth = ++watching, again = nth > 1;
    void opts.hub
    .rpc<{ b?: string; g?: unknown; o?: unknown; state?: string }>("term.watch", { key: opts.key })
    .then((snap) => {
      if (!alive || nth !== watching) return;
      ready = true;
      if (refused) { refused = false; applyState("running"); }
      if (shown && shellOver(snap)) notice.show(SHELL_ENDED);
      else notice.hide();
      shown = true;
      term.reset();
      if (typeof snap?.b === "string" && snap.b.length > 0) {
        term.write(decodeBase64Bytes(snap.b));
      }
      held.snapshot(snap ?? {});
      if (typeof snap?.state === "string" && snap.state) {
        applyState(snap.state);
      }
      lastCols = 0;
      lastRows = 0;
      scheduleFit();
    })
    .catch((err) => {
      if (!alive || nth !== watching) return;
      const msg = err instanceof Error ? err.message : String(err);
      const over = err instanceof Error && shellOver(err);
      if (over && shown) {
        applyState("ended");
        notice.show(SHELL_ENDED);
      } else if (again && !over) window.setTimeout(() => { if (alive && nth === watching) watch(); }, 2_000);
      else {
        refused = !over;
        notice.hide();
        if (msg) applyState(msg);
      }
    });
  };
  const lineLost = (): void => {
    away = true;
    ready = false;
    watching++;
    notice.show(NO_LINE);
  };
  if (isTermLive(stateStr) && opts.hub.getState() !== "connected") lineLost();
  else watch();
  const stateOff = opts.hub.onState((state) => {
    if (!alive || !(isTermLive(stateStr) || refused)) return;
    if (state === "connected") {
      if (away) { away = false; watch(); }
      return;
    }
    if (!away) lineLost();
  });

  return {
    setTheme(light: boolean) {
      term.options.theme = inlineXtermTheme(light);
    },
    setState(next: string) {
      if (next && next !== stateStr) applyState(next);
    },
    focus() {
      term.focus();
    },
    destroy() {
      alive = false;
      host.removeEventListener("focusin", onFocusIn);
      host.removeEventListener("focusout", onFocusOut);
      if (fitRaf) cancelAnimationFrame(fitRaf);
      if (copyTimer) window.clearTimeout(copyTimer);
      resizeObs.disconnect();
      dataDisp.dispose();
      keys.destroy();
      unsub();
      stateOff();
      stopCaret();
      term.dispose();
      if (!handedOff) {
        void opts.hub.rpc("term.unwatch", { key: opts.key }).catch(() => {});
      }
    },
  };
}
