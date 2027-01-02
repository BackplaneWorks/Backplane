// Custom notification sound for incoming "Needs you" items and alert frames.
// Coalesces bursts with a 3-second cooldown, never chimes on initial hydration/reconnect,
// and handles browser autoplay restrictions gracefully.

import type { AlertCoordinator } from "./alert-coord";

export interface NeedsSectionLike {
  id?: string;
  rows?: Array<{ id?: string }>;
}

export const NOTIFY_SOUND_COOLDOWN_MS = 3000;
export const NOTIFY_SOUND_URL = "/assets/notify.mp3";
/** How long an idle audio context stays awake: after the unlock, and after the last sound (its tail is still on its way to a slow headset). */
export const NOTIFY_SOUND_REST_MS = 500;
/** How long a sleeping context gets to wake up before the sound is played without it. */
export const NOTIFY_SOUND_WAKE_MS = 300;
export function clampNotifyVolume(pct: number): number {
  return Number.isFinite(pct) ? Math.max(0, Math.min(100, Math.round(pct))) : 100;
}

export function notifyVolumeGain(pct: number): number {
  const x = clampNotifyVolume(pct) / 100;
  return x * x;
}

/** Pure tracker for newly arrived "needs" items and alert frames with cooldown coalescing. */
export class NeedsSoundTracker {
  private hydrated = false;
  private rebasePending = false;
  private seen = new Set<string>();
  /** Threads and rooms whose question an alert frame has told since the last list: their new row is no news. A hidden tab gets the list up to 15 s later. */
  private told = new Set<string>();
  private lastPlayedMs = -Infinity;
  private enabled = true;
  private readonly cooldownMs: number;
  /** The questions of the last list, and those of them that were news: thread or room, without the hub's name. */
  public listed: string[] = [];
  public news: string[] = [];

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
    this.rebasePending = false;
    this.seen.clear();
    this.told.clear();
  }

  /** Take the next sections snapshot as the new baseline without chiming (e.g. when a hidden tab returns). */
  public rebase(): void {
    this.rebasePending = true;
  }

  /** Observe the current sidebar sections. Returns true iff a new "needs" item arrived after hydration and cooldown allows. */
  public observeSections(sections: NeedsSectionLike[] | null | undefined, nowMs = Date.now()): boolean {
    if (!Array.isArray(sections)) return false;
    const { told } = this;
    const bare = (id: string): string => id.slice(id.lastIndexOf("|") + 1); // a row is named hub|thread
    this.told = new Set();
    const next = new Set<string>();
    for (const s of sections) {
      if (s.id !== "needs" || !Array.isArray(s.rows)) continue;
      for (const r of s.rows) {
        if (typeof r.id === "string" && r.id.length > 0) next.add(r.id);
      }
    }
    this.listed = [...next].map(bare);
    this.news = [];
    if (!this.hydrated || this.rebasePending) {
      this.hydrated = true;
      this.rebasePending = false;
      this.seen = next;
      return false;
    }
    this.news = [...next].filter((id) => !this.seen.has(id)).map(bare).filter((id) => !told.has(id));
    this.seen = next;
    if (!this.news.length) return false;
    return this.takeSlot(nowMs);
  }

  /** Observe an incoming notify frame. Returns true iff sound is enabled and cooldown allows. */
  public observeNotifyFrame(frame: { sound?: unknown; kind?: unknown; ask?: unknown; thread?: unknown; room?: unknown }, nowMs = Date.now()): boolean {
    if (frame.sound === false) return false;
    this.news = frame.ask || frame.kind === "ask" || frame.kind === "needs_you"
      ? [frame.thread, frame.room].filter((id): id is string => typeof id === "string" && id !== "")
      : [];
    for (const id of this.news) this.told.add(id);
    return this.takeSlot(nowMs);
  }

  private takeSlot(nowMs: number): boolean {
    if (!this.enabled) return false;
    if (nowMs - this.lastPlayedMs < this.cooldownMs) return false;
    this.lastPlayedMs = nowMs;
    return true;
  }
}

/** Chrome and Firefox on a computer play the plain audio element. WebKit, which has no requestIdleCallback, wants a context; on Android the
 * element would ask for the phone's sound and lower other music, which a context does not. */
export function playsPlainly(): boolean {
  return typeof window !== "undefined" && "requestIdleCallback" in window && !/Android/.test(navigator.userAgent);
}

/** Browser audio player. Once the person has clicked or typed, Chrome and Firefox on a computer play the plain audio element: opening an audio context
 * makes the page wait for the computer's audio system, on Linux measured up to 2.4 s with nothing answering. WebKit and Android play through a context,
 * which WebKit wants opened in a gesture; so does any browser that refuses the element.
 * An awake context renders silence some 290 times a second, in a hidden tab too, so it sleeps whenever nothing plays. */
export class NotifySoundPlayer {
  private readonly tracker: NeedsSoundTracker;
  private ctx: AudioContext | null = null;
  private buffer: AudioBuffer | null = null;
  private loading: Promise<AudioBuffer | null> | null = null;
  private unlocked = false;
  /** Sounds on their way or playing: the context stays awake while there is one. */
  private busy = 0;
  /** We asked the context to suspend. Its `state` may still say "running" for a moment. */
  private asleep = false;
  /** The browser did not wake the context without a gesture: it is never put to sleep again on this page. */
  private stayAwake = false;
  /** Plays instead of the context, or when that will not. Loaded once in a gesture: WebKit lets no other element play later without one. */
  private spare: HTMLAudioElement | null = null;
  private restTimer: ReturnType<typeof setTimeout> | null = null;
  private volumePct = 100;

  /** `coord` lets one tab ring for all (alert-coord.ts) and keeps the cooldown for them; without it this tab rings by itself. */
  constructor(private readonly coord?: Pick<AlertCoordinator, "sound" | "listed">) {
    this.tracker = new NeedsSoundTracker(coord ? 0 : NOTIFY_SOUND_COOLDOWN_MS);
  }

  public setEnabled(on: boolean): void {
    this.tracker.setEnabled(on);
  }

  public isEnabled(): boolean {
    return this.tracker.isEnabled();
  }

  public setVolume(pct: number): void {
    this.volumePct = clampNotifyVolume(pct);
  }

  public getVolume(): number {
    return this.volumePct;
  }

  public reset(): void {
    this.tracker.reset();
  }

  /** Absorb the next sections refresh as baseline without playing a late sound (used when a hidden tab returns). */
  public rebase(): void {
    this.tracker.rebase();
  }

  public onSections(sections: NeedsSectionLike[] | null | undefined): void {
    const news = this.tracker.observeSections(sections);
    this.coord?.listed(this.tracker.listed);
    if (news) this.ring(true);
  }

  public onNotifyFrame(frame: { sound?: unknown; soundVolume?: unknown; [k: string]: unknown }): void {
    if (typeof frame.soundVolume === "number") this.setVolume(frame.soundVolume);
    if (this.tracker.observeNotifyFrame(frame)) this.ring(false);
  }

  private ring(fromList: boolean): void {
    if (this.volumePct <= 0) return; // silent: leave it to a tab that is not
    const play = (): void => { void this.playNow(); };
    if (this.coord) this.coord.sound({ ids: this.tracker.news, fromList, able: this.unlocked }, play);
    else play();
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
      this.spareElement()?.load();
      const open = () => {
        const ctx = this.ensureContext();
        if (ctx) ctx.resume().then(() => { this.asleep = false; this.restSoon(); }, () => {});
      };
      // WebKit, which wants it inside the gesture, has no requestIdleCallback; a browser that refused once gets it inside the gesture too.
      // Where the element plays none is needed, unless a sound from before this gesture opened one and waits in it.
      if (!window.requestIdleCallback || this.stayAwake) open();
      else if (this.ctx || !playsPlainly()) window.requestIdleCallback(open, { timeout: 900 });
      window.removeEventListener("pointerdown", unlock, true);
      window.removeEventListener("keydown", unlock, true);
    };
    window.addEventListener("pointerdown", unlock, { capture: true, passive: true });
    window.addEventListener("keydown", unlock, { capture: true, passive: true });
  }

  private restSoon(): void {
    if (this.restTimer !== null) clearTimeout(this.restTimer);
    this.restTimer = null;
    if (this.stayAwake) return;
    this.restTimer = setTimeout(() => {
      this.restTimer = null;
      if (this.busy > 0 || this.stayAwake || this.ctx?.state !== "running") return;
      this.asleep = true;
      void this.ctx.suspend().catch(() => {});
    }, NOTIFY_SOUND_REST_MS);
  }

  private soundDone(): void {
    this.busy--;
    if (this.busy === 0) this.restSoon();
  }

  /** Awake and ready to play. False: the browser refused, and the caller plays the sound another way. */
  private async wake(ctx: AudioContext): Promise<boolean> {
    if (ctx.state === "running" && !this.asleep) return true;
    const resumed = ctx.resume();
    // Before the first gesture nothing was put to sleep by us: the browser holds the sound back until there is one, as ever.
    if (!this.unlocked && !this.stayAwake) { await resumed; return true; }
    const ok = await new Promise<boolean>((done) => {
      const timer = setTimeout(() => done(false), NOTIFY_SOUND_WAKE_MS);
      const end = (awake: boolean) => { clearTimeout(timer); done(awake); };
      resumed.then(() => end(ctx.state === "running"), () => end(false));
    });
    if (ok) { this.asleep = false; return true; }
    if (!this.stayAwake) {
      this.stayAwake = true;
      this.unlocked = false;
      this.installUnlockListeners(); // the next gesture wakes it, and awake it stays
    }
    return false;
  }

  private spareElement(): HTMLAudioElement | null {
    if (!this.spare && typeof Audio !== "undefined") {
      this.spare = new Audio();
      this.spare.preload = "none"; // nothing is fetched before it is needed
      this.spare.src = NOTIFY_SOUND_URL;
    }
    return this.spare;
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

  private async playPlain(gain: number): Promise<boolean> {
    if (gain <= 0) return true;
    try {
      const el = this.spareElement();
      if (!el) return false;
      el.volume = Math.max(0, Math.min(1, gain));
      if (el.currentTime > 0) el.currentTime = 0;
      await el.play();
      return true;
    } catch {
      return false; // Browser autoplay blocked before user gesture — ignore silently.
    }
  }

  private async playNow(): Promise<void> {
    const gain = notifyVolumeGain(this.volumePct);
    if (gain <= 0) return;
    if (this.unlocked && !this.stayAwake && playsPlainly() && await this.playPlain(gain)) return;
    const ctx = this.ensureContext();
    if (ctx) {
      this.busy++;
      let started = false;
      try {
        if (await this.wake(ctx)) {
          const buf = await this.loadBuffer(ctx);
          if (buf) {
            const src = ctx.createBufferSource();
            src.buffer = buf;
            if (typeof ctx.createGain === "function") {
              const gainNode = ctx.createGain();
              gainNode.gain.value = gain;
              src.connect(gainNode);
              gainNode.connect(ctx.destination);
            } else {
              src.connect(ctx.destination);
            }
            src.onended = () => this.soundDone();
            src.start(0);
            started = true;
            return;
          }
        }
      } catch {
        // Fall through to HTMLAudioElement or silently ignore autoplay restriction.
      } finally {
        if (!started) this.soundDone();
      }
    }
    await this.playPlain(gain);
  }
}
