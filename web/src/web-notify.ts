// Browser pop-up notifications with click-to-focus and deep-link navigation.
// Shows OS-level browser notifications for incoming hub `notify` frames, dismisses
// them on `notify.clear`, and on click calls `window.focus()` and routes directly to
// the target thread, sub-chat (subview), pending approval/ask, swarm room, account, or settings page.

export interface WebNotifyTarget {
  thread: string;
  ask: string;
  sub: string;
  room: string;
  account: string;
  settings: string;
  secret: boolean;
  link: string;
  url: string;
  key: string;
  kind: string;
  title: string;
  body: string;
}

export interface BrowserNotificationLike {
  onclick: ((ev: Event) => unknown) | null;
  onclose?: ((ev: Event) => unknown) | null;
  close(): void;
}

export interface BrowserNotificationEnv {
  permission: NotificationPermission | "unsupported";
  isDocumentFocused: () => boolean;
  focusWindow: () => void;
  create: (title: string, options: NotificationOptions) => BrowserNotificationLike;
}

function asStr(v: unknown): string {
  return typeof v === "string" ? v.trim() : "";
}

function pctDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Parse a `backplane://` / `bpgpui://` / `backplane-gpui://` deep-link URL into partial target fields. */
export function parseDeepLinkUrl(url: string): Partial<WebNotifyTarget> {
  const raw = url.trim();
  let rest = "";
  for (const scheme of ["backplane://", "bpgpui://", "backplane-gpui://"]) {
    if (raw.startsWith(scheme)) {
      rest = raw.slice(scheme.length);
      break;
    }
  }
  if (!rest) return {};
  const hashIdx = rest.indexOf("#");
  const withoutFrag = hashIdx >= 0 ? rest.slice(0, hashIdx) : rest;
  const frag = hashIdx >= 0 ? rest.slice(hashIdx + 1) : "";
  const qIdx = withoutFrag.indexOf("?");
  const path = qIdx >= 0 ? withoutFrag.slice(0, qIdx) : withoutFrag;
  const query = qIdx >= 0 ? withoutFrag.slice(qIdx + 1) : "";

  const out: Partial<WebNotifyTarget> = {};
  if (frag.startsWith("secret:")) out.secret = true;

  if (query) {
    for (const pair of query.split("&")) {
      const eq = pair.indexOf("=");
      if (eq <= 0) continue;
      const k = pair.slice(0, eq);
      const v = pctDecode(pair.slice(eq + 1));
      if (k === "ask" && v) out.ask = v;
      else if (k === "sub" && v) out.sub = v;
      else if (k === "thread" && v) out.thread = v;
      else if (k === "room" && v) out.room = v;
      else if (k === "secret" && (v === "1" || v === "true")) out.secret = true;
    }
  }

  const trimSlash = (s: string) => s.replace(/\/+$/, "");
  if (path.startsWith("thread/")) {
    const id = pctDecode(trimSlash(path.slice("thread/".length)));
    if (id) out.thread = id;
  } else if (path.startsWith("room/")) {
    const id = pctDecode(trimSlash(path.slice("room/".length)));
    if (id) out.room = id;
  } else if (path.startsWith("account/")) {
    const id = pctDecode(trimSlash(path.slice("account/".length)));
    if (id) out.account = id;
  } else if (path.startsWith("settings/")) {
    const page = pctDecode(trimSlash(path.slice("settings/".length)));
    if (page) out.settings = page;
  }
  return out;
}

/** Parse an incoming `{"t":"notify"}` or `{"t":"d","k":"notify"}` frame into a unified navigation target. */
export function parseNotifyTarget(frame: Record<string, unknown>): WebNotifyTarget {
  const link = asStr(frame.link);
  const url = asStr(frame.url);
  const fromUrl = parseDeepLinkUrl(url || (link.startsWith("backplane://") || link.startsWith("bpgpui://") || link.startsWith("backplane-gpui://") ? link : ""));
  const key = asStr(frame.key);
  let account = fromUrl.account ?? "";
  if (!account && link.startsWith("account:")) {
    account = link.slice("account:".length).trim();
  }
  const thread = asStr(frame.thread) || fromUrl.thread || "";
  const ask = asStr(frame.ask) || fromUrl.ask || "";
  const sub = asStr(frame.subKey) || asStr(frame.sub) || fromUrl.sub || "";
  const room = asStr(frame.room) || fromUrl.room || "";
  const settings = fromUrl.settings ?? "";
  const secret = Boolean(fromUrl.secret || key.startsWith("secret-"));
  const title = asStr(frame.title) || "Backplane";
  const body = asStr(frame.body);
  const kind = asStr(frame.kind);

  return {
    thread,
    ask,
    sub,
    room,
    account,
    settings,
    secret,
    link,
    url,
    key,
    kind,
    title,
    body,
  };
}

function defaultEnv(): BrowserNotificationEnv {
  const hasApi = typeof window !== "undefined" && typeof Notification !== "undefined";
  return {
    get permission(): NotificationPermission | "unsupported" {
      if (!hasApi) return "unsupported";
      return Notification.permission;
    },
    isDocumentFocused: () => {
      if (typeof document === "undefined") return false;
      return document.visibilityState === "visible" && typeof document.hasFocus === "function" && document.hasFocus();
    },
    focusWindow: () => {
      if (typeof window !== "undefined" && typeof window.focus === "function") {
        window.focus();
      }
    },
    create: (title, options) => new Notification(title, options),
  };
}

/** Manages browser pop-up notifications, click-to-focus deep-link routing, and `notify.clear` dismissal. */
export class WebNotifier {
  private readonly shown = new Map<string, BrowserNotificationLike>();
  private readonly env: BrowserNotificationEnv;
  private readonly onNavigate: (target: WebNotifyTarget) => void;
  private readonly suppressed: () => boolean;
  private readonly getViewedThread: () => string;

  constructor(opts: {
    onNavigate: (target: WebNotifyTarget) => void;
    getViewedThread: () => string;
    env?: BrowserNotificationEnv;
    suppressed?: () => boolean;
  }) {
    this.onNavigate = opts.onNavigate;
    this.getViewedThread = opts.getViewedThread;
    this.suppressed = opts.suppressed ?? (() => false);
    this.env = opts.env ?? defaultEnv();
  }

  /** Show a browser notification for a hub notify frame, wiring onclick to focus + deep-link. */
  public onNotify(frame: Record<string, unknown>): boolean {
    if (this.suppressed() || this.env.permission !== "granted") return false;
    const target = parseNotifyTarget(frame);
    // Avoid popping an OS toast when the user is already focused on this exact thread (unless it targets a specific sub-chat/room/account/settings).
    const focusedHere =
      this.env.isDocumentFocused() &&
      Boolean(target.thread) &&
      target.thread === this.getViewedThread() &&
      !target.secret &&
      !target.sub &&
      !target.room &&
      !target.account &&
      !target.settings;
    if (focusedHere) return false;
    // A question never pops up over the app: with Backplane in front, its card in the thread and the thread's row say it.
    const asks = target.kind === "ask" || target.kind === "needs_you" || Boolean(target.ask);
    if (asks && this.env.isDocumentFocused()) return false;

    const mapKey = target.key || target.url || target.thread || `notify-${Date.now()}`;
    const prev = this.shown.get(mapKey);
    if (prev) {
      try { prev.close(); } catch { /* ignore */ }
      this.shown.delete(mapKey);
    }

    let notif: BrowserNotificationLike;
    try {
      notif = this.env.create(target.title, {
        body: target.body,
        tag: mapKey,
        // Audio is played by NotifySoundPlayer according to the synced `notify.sound` preference.
        silent: true,
      });
    } catch {
      return false;
    }

    notif.onclick = (ev: Event) => {
      try { ev.preventDefault(); } catch { /* ignore */ }
      if (this.shown.get(mapKey) !== notif || this.suppressed()) return;
      this.env.focusWindow();
      try { notif.close(); } catch { /* ignore */ }
      this.shown.delete(mapKey);
      this.onNavigate(target);
    };
    notif.onclose = () => {
      if (this.shown.get(mapKey) === notif) {
        this.shown.delete(mapKey);
      }
    };

    this.shown.set(mapKey, notif);
    if (this.shown.size > 64) {
      const oldest = this.shown.keys().next().value;
      if (oldest !== undefined) this.onClear(oldest);
    }
    return true;
  }

  public clearAll(): void {
    for (const key of [...this.shown.keys()]) this.onClear(key);
  }

  /** What a clear frame of the hub says: every notification (`all`, Mark all as read), or the ones it names (`keys`, `key`). */
  public onClearFrame(f: Record<string, unknown>): void {
    if (f.all === true) { this.clearAll(); return; }
    for (const k of Array.isArray(f.keys) ? f.keys : []) if (typeof k === "string") this.onClear(k);
    if (typeof f.key === "string") this.onClear(f.key);
  }

  /** Dismiss a previously shown browser notification when the hub sends `notify.clear`. */
  public onClear(key: string): void {
    const k = key.trim();
    if (!k) return;
    const notif = this.shown.get(k);
    if (!notif) return;
    this.shown.delete(k);
    try { notif.close(); } catch { /* ignore */ }
  }
}
