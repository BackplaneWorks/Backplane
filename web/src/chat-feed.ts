import { t } from "./i18n";

// Browsers can keep dispatching wheel and compositor scroll events after
// an instant scroll. Consecutive deltas of a burst have no standard phase.
const BURST_GAP_MS = 120;

export const WEB_LATEST_FAR_PX = 112;
export function shouldShowLatestPill(height: number, top: number, viewport: number): boolean {
  return viewport > 0 && height - top - viewport > WEB_LATEST_FAR_PX;
}

/** An in-flow control, outside the scrolling region. History prepends and
 * same-id streaming edits leave the unread marker alone. */
export class ChatFeed {
  readonly bar = document.createElement("div");
  readonly button = document.createElement("button");
  pinned = true;
  private unread = 0;
  private tail = "";
  private visible = false;
  private lastMotion = -Infinity;
  private lastWheel = -Infinity;
  private direction = 0;
  private interrupted = false;
  private pressed?: number;
  private observer?: ResizeObserver;

  constructor(private viewport: HTMLElement, jump?: () => void) {
    this.bar.className = "bp-to-latest-bar bp-hidden";
    this.button.type = "button";
    this.button.className = "bp-to-latest bp-hidden";
    this.button.setAttribute("data-testid", "to-latest-btn");
    this.localize();
    const activate = () => {
      this.interrupted = performance.now() - this.lastMotion < BURST_GAP_MS;
      this.end();
      jump?.();
    };
    // A touch that stops a fling may never generate a click. Capture it
    // and keep the dock in place until release so no row receives the tap.
    this.button.addEventListener("pointerdown", e => {
      if (!e.isPrimary || e.button !== 0) return;
      this.pressed = e.pointerId;
      this.button.setPointerCapture(e.pointerId);
      activate();
    });
    const release = (e: PointerEvent) => {
      if (this.pressed !== e.pointerId) return;
      this.pressed = undefined;
      this.paint();
    };
    this.button.addEventListener("pointerup", release);
    this.button.addEventListener("pointercancel", release);
    this.button.addEventListener("lostpointercapture", release);
    // Keyboard and accessibility activation can arrive without pointerdown.
    this.button.addEventListener("click", () => { if (!this.pinned) activate(); });
    this.bar.appendChild(this.button);
    viewport.addEventListener("pointerdown", () => this.resume(), { passive: true });
    viewport.addEventListener("keydown", () => this.resume());
    viewport.addEventListener("wheel", e => {
      if (!e.deltaY || e.ctrlKey) return;
      const now = performance.now();
      const direction = Math.sign(e.deltaY);
      if (direction !== this.direction || now - this.lastWheel >= BURST_GAP_MS) this.resume();
      this.direction = direction;
      this.lastMotion = this.lastWheel = now;
    }, { passive: true });
    viewport.addEventListener("scroll", () => {
      if (!viewport.clientHeight) return;
      const now = performance.now();
      if (now - this.lastMotion >= BURST_GAP_MS) this.interrupted = false;
      const near = this.near();
      if (!near) this.lastMotion = now;
      if (this.interrupted && !near) {
        this.end();
        return;
      }
      this.pinned = near;
      if (this.pinned) this.unread = 0;
      this.paint();
    }, { passive: true });
    if (!jump && typeof ResizeObserver !== "undefined") {
      this.observer = new ResizeObserver(() => {
        if (this.pinned) this.end();
        else this.paint();
      });
      this.observe();
    }
  }

  observe(): void {
    this.observer?.observe(this.viewport);
    if (this.viewport.firstElementChild) this.observer?.observe(this.viewport.firstElementChild);
  }

  disconnect(): void { this.observer?.disconnect(); }

  localize(): void {
    const label = "↓ " + (this.unread
      ? t("native.thread.new", "{n} new", { n: this.unread })
      : t("web.chat.latest", "Latest"));
    if (this.button.textContent !== label) {
      this.button.textContent = label;
      this.button.setAttribute("aria-label", label);
    }
  }

  near(): boolean {
    const v = this.viewport;
    return v.scrollHeight - v.scrollTop - v.clientHeight <= 2;
  }

  // A resize or a queued compositor delta may precede its scroll event.
  // Keep rendering new rows at the end throughout the interrupted burst.
  following(): boolean {
    return (this.interrupted && performance.now() - this.lastMotion < BURST_GAP_MS) || this.near();
  }

  resume(): void {
    this.interrupted = false;
    this.lastMotion = this.lastWheel = -Infinity;
  }

  reset(): void {
    this.pressed = undefined;
    this.resume();
    this.tail = "";
    this.pinned = true;
    this.unread = 0;
    this.paint();
  }

  end(): void {
    this.pinned = true;
    this.unread = 0;
    this.paint();
    const v = this.viewport;
    if (v.scrollTo) v.scrollTo({ top: v.scrollHeight, behavior: "instant" });
    else v.scrollTop = v.scrollHeight;
  }

  update(rows: readonly { id: string }[]): void {
    const tail = rows.at(-1)?.id ?? "";
    if (!this.pinned && this.tail && tail && tail !== this.tail) {
      for (let i = rows.length - 2; i >= 0; --i) {
        if (rows[i].id === this.tail) {
          this.unread += rows.length - i - 1;
          break;
        }
      }
    }
    this.tail = tail;
    this.paint();
  }

  private paint(): void {
    const v = this.viewport;
    const show = this.pressed !== undefined || !this.pinned && (this.unread > 0 || (this.visible && v.scrollHeight - v.scrollTop - v.clientHeight > 24) || shouldShowLatestPill(v.scrollHeight, v.scrollTop, v.clientHeight));
    this.visible = show;
    this.button.classList.toggle("bp-unread", this.unread > 0);
    this.localize();
    this.bar.classList.toggle("bp-hidden", !show);
    this.button.classList.toggle("bp-hidden", !show);
  }
}
