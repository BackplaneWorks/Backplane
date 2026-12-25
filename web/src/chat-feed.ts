import { t } from "./i18n";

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
  private observer?: ResizeObserver;

  constructor(private viewport: HTMLElement, jump?: () => void) {
    this.bar.className = "bp-to-latest-bar bp-hidden";
    this.button.type = "button";
    this.button.className = "bp-to-latest bp-hidden";
    this.button.setAttribute("data-testid", "to-latest-btn");
    this.localize();
    this.button.addEventListener("click", () => {
      this.end();
      jump?.();
    });
    this.bar.appendChild(this.button);
    viewport.addEventListener("scroll", () => {
      if (!viewport.clientHeight) return;
      this.pinned = this.near();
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

  reset(): void {
    this.tail = "";
    this.pinned = true;
    this.unread = 0;
    this.paint();
  }

  end(): void {
    this.pinned = true;
    this.unread = 0;
    this.paint();
    this.viewport.scrollTop = this.viewport.scrollHeight;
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
    const show = !this.pinned && (this.unread > 0 || (this.visible && v.scrollHeight - v.scrollTop - v.clientHeight > 24) || shouldShowLatestPill(v.scrollHeight, v.scrollTop, v.clientHeight));
    this.visible = show;
    this.button.classList.toggle("bp-unread", this.unread > 0);
    this.localize();
    this.bar.classList.toggle("bp-hidden", !show);
    this.button.classList.toggle("bp-hidden", !show);
  }
}
