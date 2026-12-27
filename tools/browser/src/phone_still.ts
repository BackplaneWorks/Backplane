// Phone takeover casts at CSS resolution while the page moves, then replaces
// the resting frame with one device-resolution still once the page goes idle.
// Chrome briefly repaints during Page.captureScreenshot at DPR > 1; holding
// screencast frames through capture plus a short settle window lets the
// transient repaint collapse back to the prior cast hash instead of flashing
// blurry or looping.

export const PHONE_STILL_IDLE_MS = 1000;
export const PHONE_STILL_SETTLE_MS = 100;
export const PHONE_STILL_CAPTURE_TIMEOUT_MS = 2000;
export const PHONE_STILL_MAX_RETRIES = 2;

const CAPTURE_TIMEOUT = Symbol("capture-timeout");

export type PhoneStillHooks = {
  active: () => boolean;
  deliverCast: (jpeg: Buffer) => void;
  deliverStill: (jpeg: Buffer) => void;
  capture: () => Promise<Buffer | null>;
  // Called when a screencast frame is buffered while refining is in flight,
  // so an older concurrent manual capture knows newer frames arrived.
  onBuffered?: () => void;
  hash?: (jpeg: Buffer) => bigint;
  setTimer?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimer?: (t: ReturnType<typeof setTimeout>) => void;
  idleMs?: number;
  settleMs?: number;
  captureTimeoutMs?: number;
  maxRetries?: number;
};

export class PhoneStill {
  private castHash: bigint | undefined;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private refining: { latest?: Buffer; stop?: () => void } | null = null;
  private gen = 0;
  private retries = 0;
  private needStill = false;

  private readonly hash: (jpeg: Buffer) => bigint;
  private readonly setTimer: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  private readonly clearTimer: (t: ReturnType<typeof setTimeout>) => void;
  private readonly idleMs: number;
  private readonly settleMs: number;
  private readonly captureTimeoutMs: number;
  private readonly maxRetries: number;

  constructor(private readonly hooks: PhoneStillHooks) {
    this.hash = hooks.hash ?? ((b) => Bun.hash(b) as bigint);
    this.setTimer = hooks.setTimer ?? setTimeout;
    this.clearTimer = hooks.clearTimer ?? clearTimeout;
    this.idleMs = hooks.idleMs ?? PHONE_STILL_IDLE_MS;
    this.settleMs = hooks.settleMs ?? PHONE_STILL_SETTLE_MS;
    this.captureTimeoutMs = hooks.captureTimeoutMs ?? PHONE_STILL_CAPTURE_TIMEOUT_MS;
    this.maxRetries = hooks.maxRetries ?? PHONE_STILL_MAX_RETRIES;
  }

  onFrame(jpeg: Buffer): void {
    if (this.refining) {
      this.refining.latest = jpeg;
      this.hooks.onBuffered?.();
      return;
    }
    this.acceptFrame(jpeg);
  }

  onInput(): void {
    if (!this.timer && !this.refining && !this.needStill) return;
    const latest = this.refining?.latest;
    if (this.hooks.active()) {
      this.retries = 0;
      this.arm();
      if (latest) this.acceptFrame(latest);
    } else {
      this.cancel();
    }
  }

  // Cancel any armed idle timer or in-flight still capture while keeping castHash.
  cancel(): void {
    this.gen += 1;
    if (this.timer) this.clearTimer(this.timer);
    this.timer = null;
    const r = this.refining;
    this.refining = null;
    r?.stop?.();
  }

  // A manual high-DPI capture delivered cleanly: cancel redundant refinement.
  markSharp(): void {
    this.cancel();
    this.needStill = false;
    this.retries = 0;
  }

  // Full reset on resize, screencast stop, tab switch, or teardown.
  reset(): void {
    this.cancel();
    this.castHash = undefined;
    this.needStill = false;
    this.retries = 0;
  }

  private wait(ms: number): { promise: Promise<boolean>; cancel: () => void } {
    let done = false;
    let resolve!: (fired: boolean) => void;
    let t: ReturnType<typeof setTimeout> | null = null;
    const promise = new Promise<boolean>((res) => {
      resolve = res;
      t = this.setTimer(() => {
        t = null;
        if (!done) { done = true; resolve(true); }
      }, ms);
    });
    return {
      promise,
      cancel: () => {
        if (t) { this.clearTimer(t); t = null; }
        if (!done) { done = true; resolve(false); }
      },
    };
  }

  private acceptFrame(jpeg: Buffer): void {
    const hash = this.hash(jpeg);
    if (hash === this.castHash) return;
    this.castHash = hash;
    this.needStill = true;
    this.retries = 0;
    this.arm();
    this.hooks.deliverCast(jpeg);
  }

  private arm(): void {
    this.cancel();
    const token = this.gen;
    this.timer = this.setTimer(() => {
      this.timer = null;
      if (this.gen !== token || !this.hooks.active()) return;
      void this.refine(token);
    }, this.idleMs);
  }

  private async refine(token: number): Promise<void> {
    const refining: { latest?: Buffer; stop?: () => void } = {};
    this.refining = refining;
    const capture = Promise.resolve().then(() => this.hooks.capture()).catch(() => null);
    const captureWait = this.wait(this.captureTimeoutMs);
    refining.stop = captureWait.cancel;
    const still = await Promise.race([
      capture,
      captureWait.promise.then(() => CAPTURE_TIMEOUT as const),
    ]);
    captureWait.cancel();
    if (this.gen !== token || this.refining !== refining) return;
    if (still === CAPTURE_TIMEOUT || !still || !this.hooks.active()) {
      this.cancel();
      if (!this.hooks.active()) return;
      const afterCancel = this.gen;
      if (refining.latest) {
        this.acceptFrame(refining.latest);
        if (this.gen !== afterCancel) return;
      }
      if (this.retries < this.maxRetries) {
        this.retries += 1;
        this.arm();
      }
      return;
    }
    const settleWait = this.wait(this.settleMs);
    refining.stop = settleWait.cancel;
    await settleWait.promise;
    settleWait.cancel();
    if (this.gen !== token || this.refining !== refining) return;
    this.refining = null;
    if (!this.hooks.active()) return;
    if (refining.latest) {
      this.acceptFrame(refining.latest);
      if (this.gen !== token) return;
    }
    this.needStill = false;
    this.retries = 0;
    this.hooks.deliverStill(still);
  }
}
