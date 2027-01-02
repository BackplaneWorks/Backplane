// One alert, one sound and one notification, however many tabs of this browser are open on the hub.
// The notification and the sound are claimed apart. A tab in front takes them at once, one in the background a moment later, so that a front tab
// that was just closed leaves no gap. A tab nobody has clicked in yet may not play a sound: it waits longest, and its claim never holds back a tab
// that can. Where a doubt is left two tabs ring: a missed alert is worse than two.

import { NOTIFY_SOUND_COOLDOWN_MS } from "./notify-sound";

export interface AlertStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface AlertCoordOptions {
  storage?: AlertStorageLike | null;
  isFocused?: () => boolean;
  now?: () => number;
  backgroundDelayMs?: number;
  ttlMs?: number;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
  tabId?: string;
}

const CLAIM_KEY = "bp.alert.claim.v1";
const SOUND_KEY = "bp.alert.sound.v1";
/** Longer than any tab that can play waits: a browser rounds the timers of a hidden tab up to a whole second. */
export const UNABLE_DELAY_MS = 2100;
/** How long a question stays told for the other tabs. Longer than a hidden tab takes to see it in its list (HIDDEN_SECTIONS_MS, and its timer's second). */
const TOLD_MS = 30_000;
const DEFAULT_TTL_MS = 3000;
const DEFAULT_BG_DELAY_MS = 80;
const MAX_ENTRIES = 32;

/** A sound that was played: when its alert came, and whether by a tab that may not have been heard. */
interface Rung { at: number; weak: boolean }
interface SoundState { last?: Rung; told?: Record<string, number> }

export interface SoundAlert {
  /** The questions it is about, as the hub names them: thread or room. */
  ids: string[];
  /** Found in the list rather than told by an alert: no news when another tab rang for all of them. */
  fromList: boolean;
  /** This tab may play: somebody has clicked or typed in it. */
  able: boolean;
}

interface ClaimEntry {
  by: string;
  at: number;
}

/** Build a stable deduplication key for an incoming notify frame across tabs. */
export function alertClaimKey(frame: Record<string, unknown>): string {
  const s = (v: unknown) => (typeof v === "string" ? v.trim() : "");
  const key = s(frame.key);
  if (key) return `k:${key}`;
  const url = s(frame.url);
  if (url) return `u:${url}`;
  const thread = s(frame.thread);
  const kind = s(frame.kind);
  const body = s(frame.body);
  if (thread || kind || body) return `t:${thread}|${kind}|${body.slice(0, 64)}`;
  return `m:${s(frame.title)}`;
}

function defaultStorage(): AlertStorageLike | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

function defaultFocused(): boolean {
  if (typeof document === "undefined") return false;
  return document.visibilityState === "visible" && typeof document.hasFocus === "function" && document.hasFocus();
}

export class AlertCoordinator {
  private readonly storage: AlertStorageLike | null;
  private readonly isFocused: () => boolean;
  private readonly now: () => number;
  private readonly bgDelayMs: number;
  private readonly ttlMs: number;
  private readonly setTimer: (fn: () => void, ms: number) => unknown;
  private readonly clearTimer: (id: unknown) => void;
  private readonly tabId: string;
  private readonly pending = new Map<string, unknown>();
  private rung: Rung | undefined;

  constructor(opts: AlertCoordOptions = {}) {
    this.storage = opts.storage === undefined ? defaultStorage() : opts.storage;
    this.isFocused = opts.isFocused ?? defaultFocused;
    this.now = opts.now ?? (() => Date.now());
    this.bgDelayMs = opts.backgroundDelayMs ?? (DEFAULT_BG_DELAY_MS + Math.floor(Math.random() * 40));
    this.ttlMs = opts.ttlMs ?? DEFAULT_TTL_MS;
    this.setTimer = opts.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
    this.clearTimer = opts.clearTimer ?? ((id) => clearTimeout(id as ReturnType<typeof setTimeout>));
    this.tabId = opts.tabId ?? `tab-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  }

  /** Try to claim `key` for this tab within `ttlMs`. Returns true if this tab won (or if storage is unavailable). */
  public tryClaim(key: string): boolean {
    if (!key || !this.storage) return true;
    const t = this.now();
    try {
      const raw = this.storage.getItem(CLAIM_KEY);
      const map: Record<string, ClaimEntry> = raw ? (JSON.parse(raw) as Record<string, ClaimEntry>) : {};
      // Prune stale entries
      const keys = Object.keys(map);
      for (const k of keys) {
        const e = map[k];
        if (!e || typeof e.at !== "number" || t - e.at > this.ttlMs * 4 || e.at > t + this.ttlMs) {
          delete map[k];
        }
      }
      const existing = map[key];
      if (existing && existing.by !== this.tabId && t - existing.at < this.ttlMs) {
        return false;
      }
      map[key] = { by: this.tabId, at: t };
      const kept = Object.keys(map);
      if (kept.length > MAX_ENTRIES) {
        kept.sort((a, b) => (map[a]?.at ?? 0) - (map[b]?.at ?? 0));
        for (const k of kept.slice(0, kept.length - MAX_ENTRIES)) delete map[k];
      }
      this.storage.setItem(CLAIM_KEY, JSON.stringify(map));
      return true;
    } catch {
      // A missed alert is worse than two: fail open when storage is unavailable.
      return true;
    }
  }

  /** Run `action` if this tab wins the alert claim; focused tabs claim immediately, background tabs wait briefly. */
  public run(key: string, action: () => void): void {
    if (this.isFocused()) {
      if (this.tryClaim(key)) action();
      return;
    }
    const prev = this.pending.get(key);
    if (prev !== undefined) this.clearTimer(prev);
    const id = this.setTimer(() => {
      this.pending.delete(key);
      if (this.tryClaim(key)) action();
    }, this.bgDelayMs);
    this.pending.set(key, id);
  }

  /** Play the sound of an alert if it is this tab's to play. The cooldown is one for all tabs and counts from when the alerts came, not from when a
   *  late timer got to them: several tabs ring as often as one alone. */
  public sound(a: SoundAlert, play: () => void): void {
    const came = this.now();
    const go = (): void => { if (this.takeSound(a, came)) play(); };
    const wait = !a.able ? UNABLE_DELAY_MS : this.isFocused() ? 0 : this.bgDelayMs;
    if (wait) this.setTimer(go, wait);
    else go();
  }

  /** The questions in the list now: one that is gone may ring again when it comes back. */
  public listed(ids: string[]): void {
    const s = this.soundState();
    const gone = Object.keys(s.told ?? {}).filter((id) => !ids.includes(id));
    if (!gone.length) return;
    for (const id of gone) delete s.told![id];
    this.keepSound(s);
  }

  private takeSound(a: SoundAlert, came: number): boolean {
    const s = this.soundState();
    const now = this.now();
    const told = s.told ??= {};
    const fresh = (id: string): boolean => Math.abs(now - (told[id] ?? -Infinity)) < TOLD_MS;
    if (a.fromList && a.ids.length > 0 && a.ids.every(fresh)) return false;
    const near = (r: Rung | undefined): boolean => r !== undefined && (!r.weak || !a.able) && Math.abs(came - r.at) < NOTIFY_SOUND_COOLDOWN_MS;
    const by = [s.last, this.rung].find(near);
    if (!by) s.last = this.rung = { at: came, weak: !a.able };
    // told, by this sound or by one just before it; a tab that may not have been heard tells nobody
    if (!(by ?? s.last!).weak) for (const id of a.ids) told[id] = now;
    for (const id of Object.keys(told)) if (!fresh(id)) delete told[id];
    this.keepSound(s);
    return !by;
  }

  private soundState(): SoundState {
    try {
      const v: unknown = JSON.parse(this.storage?.getItem(SOUND_KEY) ?? "{}");
      return v && typeof v === "object" ? v : {};
    } catch {
      return {};
    }
  }

  private keepSound(s: SoundState): void {
    try { this.storage?.setItem(SOUND_KEY, JSON.stringify(s)); } catch { /* no room or not allowed: each tab rings for itself */ }
  }

  /** Cancel a pending background alert when a clear frame arrives before the stagger expires. */
  public cancel(key: string): void {
    const k = key.trim();
    if (!k) return;
    for (const candidate of [k, `k:${k}`]) {
      const id = this.pending.get(candidate);
      if (id !== undefined) {
        this.clearTimer(id);
        this.pending.delete(candidate);
      }
    }
  }

  public cancelAll(): void {
    for (const id of this.pending.values()) this.clearTimer(id);
    this.pending.clear();
  }
}
