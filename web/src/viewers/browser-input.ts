import { isAltGr, isMac, shortcutKey } from "../dom";

// Pure coordinate mapping and input-serialization helpers for the web Browser pane.
// Mirrors mobile/ios/Backplane/DataViewer.swift (0..1000 click mapping on object-fit:contain
// frame + scroll scaling + serialized op queue).

export interface ImageBox {
  /** Bounding client rect of the <img> element */
  left: number;
  top: number;
  width: number;
  height: number;
  /** Natural pixel dimensions of the loaded screen.jpg */
  naturalWidth: number;
  naturalHeight: number;
}

/**
 * Map a pointer event (clientX, clientY) over an `object-fit: contain` (aligned top-center
 * or center) image into the hub's 0..1000 page coordinates. Returns null if natural size is 0
 * or the click lands outside the rendered image bounds.
 */
export function mapClickToPageCoords(
  clientX: number,
  clientY: number,
  box: ImageBox,
  alignTop = true
): { x: number; y: number } | null {
  if (box.width <= 0 || box.height <= 0 || box.naturalWidth <= 0 || box.naturalHeight <= 0) {
    return null;
  }
  const scale = Math.min(box.width / box.naturalWidth, box.height / box.naturalHeight);
  const w = box.naturalWidth * scale;
  const h = box.naturalHeight * scale;
  const x0 = box.left + (box.width - w) / 2;
  const y0 = alignTop ? box.top : box.top + (box.height - h) / 2;
  const rx = (clientX - x0) / w;
  const ry = (clientY - y0) / h;
  if (rx < 0 || rx > 1 || ry < 0 || ry > 1) return null;
  return {
    x: Math.max(0, Math.min(1000, Math.round(rx * 1000))),
    y: Math.max(0, Math.min(1000, Math.round(ry * 1000))),
  };
}

/** Allowed toolbar commands per hub webpolicy.rs (PR #1433). */
export type BrowserToolbarCommand = "back" | "forward" | "reload";

/** Quick key buttons matching mobile/ios/Backplane/BrowserInput. */
export const BROWSER_KEY_BUTTONS: ReadonlyArray<readonly [label: string, key: string]> = [
  ["Enter", "Enter"],
  ["Tab", "Tab"],
  ["Bksp", "Backspace"],
  ["Esc", "Escape"],
  ["↑", "ArrowUp"],
  ["↓", "ArrowDown"],
  ["←", "ArrowLeft"],
  ["→", "ArrowRight"],
];

function validPort(p: string): boolean {
  if (!/^\d+$/.test(p)) return false;
  const n = Number(p);
  return n >= 1 && n <= 65535;
}

function parseIpv6Host(bracketed: string): { valid: boolean; local: boolean } {
  try {
    const u = new URL(`http://${bracketed}`);
    if (
      u.hostname.startsWith("[") &&
      u.hostname.endsWith("]") &&
      u.port === "" &&
      u.pathname === "/" &&
      u.search === "" &&
      u.hash === ""
    ) {
      return { valid: true, local: u.hostname === "[::1]" || u.hostname === "[::]" };
    }
  } catch {
    // invalid IPv6 literal
  }
  return { valid: false, local: false };
}

function parseHostPort(hp: string): { local: boolean; hasPort: boolean } | null {
  if (!hp || hp.includes("\\") || hp.includes("@")) return null;
  if (hp.startsWith("[")) {
    const end = hp.indexOf("]");
    if (end < 0) return null;
    const ip = parseIpv6Host(hp.slice(0, end + 1));
    if (!ip.valid) return null;
    const rest = hp.slice(end + 1);
    let hasPort = false;
    if (rest) {
      if (!rest.startsWith(":") || !validPort(rest.slice(1))) return null;
      hasPort = true;
    }
    return { local: ip.local, hasPort };
  }
  if (hp.includes("[") || hp.includes("]")) return null;
  const colon = hp.indexOf(":");
  let host = hp;
  let hasPort = false;
  if (colon >= 0) {
    host = hp.slice(0, colon);
    const port = hp.slice(colon + 1);
    if (!host || !validPort(port)) return null;
    hasPort = true;
  }
  const lh = host.toLowerCase();
  if (lh.startsWith(".")) return null;
  const local =
    lh === "localhost" ||
    lh.endsWith(".localhost") ||
    lh === "0.0.0.0" ||
    /^127(?:\.(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/.test(lh);
  return { local, hasPort };
}

/**
 * Normalize a user-entered URL for `browser {op:"navigate", url}`.
 * Matches host `cef_url`: keeps http(s) and about:blank/credits, prepends http:// for localhost/loopback/host:port,
 * prepends https:// for bare hosts, and rejects unsafe schemes (javascript:, file:, data:, mailto:).
 * A colon after the host is part of the page (wiki/Special:Search).
 */
export function normalizeBrowserUrl(raw: string): string {
  const s = raw.trim();
  if (!s || /[\s\x00-\x1f\x7f-\x9f]/.test(s)) return "";
  const lower = s.toLowerCase();
  if (lower === "about:blank" || lower === "about:credits") return lower;
  if (lower.startsWith("http://") || lower.startsWith("https://")) {
    const rest = s.slice(lower.startsWith("https://") ? 8 : 7);
    const restAuth = rest.split(/[/?#]/)[0] ?? "";
    if (restAuth.includes("\\")) return "";
    const at = restAuth.indexOf("@");
    const hostPort = at >= 0 ? restAuth.slice(at + 1) : restAuth;
    if (!parseHostPort(hostPort)) return "";
    return s;
  }
  const auth = s.split(/[/?#]/)[0] ?? "";
  const parsed = parseHostPort(auth);
  if (!parsed) return "";
  return `${parsed.local || parsed.hasPort ? "http://" : "https://"}${s}`;
}

export interface BrowserTabItem {
  id: string;
  title: string;
  url: string;
  active: boolean;
}

export function parseBrowserTabs(raw: string): { url: string; tabs: BrowserTabItem[] } {
  if (!raw) return { url: "", tabs: [] };
  try {
    const v = JSON.parse(raw) as {
      url?: unknown;
      tabs?: Array<{ id?: unknown; title?: unknown; url?: unknown; active?: unknown }>;
    };
    const tabs: BrowserTabItem[] = Array.isArray(v.tabs)
      ? v.tabs.map((t) => ({
          id: typeof t.id === "string" ? t.id : "",
          title: typeof t.title === "string" ? t.title : "",
          url: typeof t.url === "string" ? t.url : "",
          active: t.active === true,
        }))
      : [];
    const activeUrl = tabs.find((t) => t.active)?.url ?? "";
    const url = typeof v.url === "string" && v.url ? v.url : activeUrl;
    return { url, tabs };
  } catch {
    return { url: "", tabs: [] };
  }
}

export function mapKeyToBrowserOp(e: {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  getModifierState?: (k: string) => boolean;
}, onMac = isMac): { op: "type"; text: string } | { op: "press"; key: string } | null {
  const mod = Boolean(e.ctrlKey || e.metaKey);
  const named = new Set([
    "Enter",
    "Backspace",
    "Tab",
    "Escape",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
  ]);
  const printable = e.key.length > 0 && !named.has(e.key) && Array.from(e.key).length === 1;
  // AltGr types @ { [ ] } \ | € ~ on many layouts, and Option does on a Mac. Alt with a letter elsewhere is the browser's own menu key: not typed.
  if (printable && (isAltGr(e, onMac) || (!mod && e.altKey && onMac))) {
    return { op: "type", text: e.key };
  }
  if (mod && !e.altKey) {
    const k = shortcutKey(e);
    if (k === "a") return { op: "press", key: "ControlOrMeta+a" };
    if (k === "c") return { op: "press", key: "ControlOrMeta+c" };
    if (k === "x") return { op: "press", key: "ControlOrMeta+x" };
    if (k === "z") return { op: "press", key: e.shiftKey ? "Shift+ControlOrMeta+z" : "ControlOrMeta+z" };
    if (k === "y") return { op: "press", key: "ControlOrMeta+y" };
    return null;
  }
  if (named.has(e.key)) return { op: "press", key: e.key };
  if (!mod && !e.altKey && printable) {
    return { op: "type", text: e.key };
  }
  return null;
}

/** While the person goes on, `takeover` is said again this far apart at most: it keeps the hub from handing the page back. */
export const CLAIM_AGAIN_MS = 2000;

/**
 * Whether the person's next input goes with a `takeover`: the agent has the page, or the last one was said a while ago. The hub hands the page
 * back once the person leaves it alone, so the first input after a pause takes it over again whatever this client has heard since.
 */
export function claimDue(driving: boolean, saidAt: number, now: number): boolean {
  return !driving || now - saidAt >= CLAIM_AGAIN_MS;
}

/** Tab and Escape on a page the agent has stay this window's: they must not trap the keyboard in the page. */
export function keyTakesOver(key: string): boolean {
  return key !== "Tab" && key !== "Escape";
}

/**
 * Serialized async queue matching iOS `DataBrowserTab.run`: ensures browser RPCs
 * (takeover, click, type, press, scroll, navigate, toolbar) execute strictly
 * in send order.
 */
export class SerialQueue {
  private tail: Promise<void> = Promise.resolve();

  enqueue(fn: () => Promise<void>): Promise<void> {
    const next = this.tail.then(fn, fn);
    this.tail = next.catch(() => {});
    return next;
  }
}

/** The read-only address label. Editing always uses the exact URL from the hub. */
export function browserAddress(value: string): [string, string] {
  const match = /^(https?:\/\/)([^/?#]+)(.*)$/.exec(value);
  if (!match) return [value, ""];
  const authority = match[2]!;
  const host = authority.slice(authority.lastIndexOf("@") + 1);
  if (!host) return [value, ""];
  return [(match[1] === "http://" ? "http://" : "") + host, match[3]!];
}

/** Preserve explicit disclosure across title/URL updates. A change in tab count resets it. */
export function browserTabsOpen(previous: number, next: number, open: boolean): boolean {
  return next === previous ? open : next > 1;
}
