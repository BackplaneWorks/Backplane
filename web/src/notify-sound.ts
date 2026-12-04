// Custom notification sound for incoming "Needs you" items and alert frames.
// Coalesces bursts with a 3-second cooldown, never chimes on initial hydration/reconnect,
// and handles browser autoplay restrictions gracefully.

export interface NeedsSectionLike {
  id?: string;
  rows?: Array<{ id?: string }>;
}

export const NOTIFY_SOUND_COOLDOWN_MS = 3000;
export const NOTIFY_SOUND_URL = "/assets/notify.mp3";

/** Pure tracker for newly arrived "needs" items and alert frames with cooldown coalescing. */
export class NeedsSoundTracker {
  private hydrated = false;
  private seen = new Set<string>();
  private lastPlayedMs = -Infinity;
  private enabled = true;
  private readonly cooldownMs: number;

  constructor(cooldownMs = NOTIFY_SOUND_COOLDOWN_MS) {
    this.cooldownMs = cooldownMs;
  }

  public setEnabled(on: boolean): void {
    this.enabled = on;
  }

  public isEnabled(): boolean {
    return this.enabled;
  }

  /** Reset hydration baseline on disconnect/reconnect so initial load never chimes. */
  public reset(): void {
    this.hydrated = false;
    this.seen.clear();
  }

  /** Observe the current sidebar sections. Returns true iff a new "needs" item arrived after hydration and cooldown allows. */
  public observeSections(sections: NeedsSectionLike[] | null | undefined, nowMs = Date.now()): boolean {
    if (!Array.isArray(sections)) return false;
    const next = new Set<string>();
    for (const s of sections) {
      if (s.id !== "needs" || !Array.isArray(s.rows)) continue;
      for (const r of s.rows) {
        if (typeof r.id === "string" && r.id.length > 0) next.add(r.id);
      }
    }
    if (!this.hydrated) {
      this.hydrated = true;
      this.seen = next;
      return false;
    }
    let added = false;
    for (const id of next) {
      if (!this.seen.has(id)) {
        added = true;
        break;
      }
    }
    this.seen = next;
    if (!added) return false;
    return this.takeSlot(nowMs);
  }

  /** Observe an incoming notify frame. Returns true iff sound is enabled and cooldown allows. */
  public observeNotifyFrame(frame: { sound?: unknown }, nowMs = Date.now()): boolean {
    if (frame.sound === false) return false;
    return this.takeSlot(nowMs);
  }

  private takeSlot(nowMs: number): boolean {
    if (!this.enabled) return false;
    if (nowMs - this.lastPlayedMs < this.cooldownMs) return false;
    this.lastPlayedMs = nowMs;
    return true;
  }
}

/** Browser audio player backed by Web Audio API with HTMLAudioElement fallback. */
export class NotifySoundPlayer {
  private readonly tracker = new NeedsSoundTracker();
  private ctx: AudioContext | null = null;
  private buffer: AudioBuffer | null = null;
  private loading: Promise<AudioBuffer | null> | null = null;
  private unlocked = false;

  public setEnabled(on: boolean): void {
    this.tracker.setEnabled(on);
  }

  public isEnabled(): boolean {
    return this.tracker.isEnabled();
  }

  public reset(): void {
    this.tracker.reset();
  }

  public onSections(sections: NeedsSectionLike[] | null | undefined): void {
    if (this.tracker.observeSections(sections)) {
      void this.playNow();
    }
  }

  public onNotifyFrame(frame: { sound?: unknown }): void {
    if (this.tracker.observeNotifyFrame(frame)) {
      void this.playNow();
    }
  }

  /** Preview sound immediately (Settings -> Test sound), bypassing mute and cooldown. */
  public playTest(): void {
    void this.playNow();
  }

  /** Unlock Web Audio on the first user gesture so later background alerts play cleanly. */
  public installUnlockListeners(): void {
    if (typeof window === "undefined") return;
    const unlock = () => {
      if (this.unlocked) return;
      this.unlocked = true;
      const ctx = this.ensureContext();
      if (ctx && ctx.state === "suspended") {
        void ctx.resume().catch(() => {});
      }
      window.removeEventListener("pointerdown", unlock, true);
      window.removeEventListener("keydown", unlock, true);
    };
    window.addEventListener("pointerdown", unlock, { capture: true, passive: true });
    window.addEventListener("keydown", unlock, { capture: true, passive: true });
  }

  private ensureContext(): AudioContext | null {
    if (this.ctx) return this.ctx;
    if (typeof window === "undefined") return null;
    const Ctor =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!Ctor) return null;
    try {
      this.ctx = new Ctor();
    } catch {
      this.ctx = null;
    }
    return this.ctx;
  }

  private async loadBuffer(ctx: AudioContext): Promise<AudioBuffer | null> {
    if (this.buffer) return this.buffer;
    if (!this.loading) {
      this.loading = fetch(NOTIFY_SOUND_URL, { credentials: "same-origin" })
        .then((res) => (res.ok ? res.arrayBuffer() : null))
        .then((arr) => (arr ? ctx.decodeAudioData(arr) : null))
        .then((decoded) => {
          this.buffer = decoded;
          return decoded;
        })
        .catch(() => null);
    }
    return this.loading;
  }

  private async playNow(): Promise<void> {
    const ctx = this.ensureContext();
    if (ctx) {
      try {
        if (ctx.state === "suspended") await ctx.resume();
        const buf = await this.loadBuffer(ctx);
        if (buf) {
          const src = ctx.createBufferSource();
          src.buffer = buf;
          src.connect(ctx.destination);
          src.start(0);
          return;
        }
      } catch {
        // Fall through to HTMLAudioElement or silently ignore autoplay restriction.
      }
    }
    if (typeof Audio !== "undefined") {
      try {
        const el = new Audio(NOTIFY_SOUND_URL);
        el.preload = "auto";
        await el.play();
      } catch {
        // Browser autoplay blocked before user gesture — ignore silently.
      }
    }
  }
}
