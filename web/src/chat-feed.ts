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
  private unread = false;
  private tail = "";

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
      if (this.pinned) this.unread = false;
      this.paint();
    }, { passive: true });
    if (!jump && typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(() => {
        if (this.pinned) this.end();
        else this.paint();
      });
      observer.observe(viewport);
      if (viewport.firstElementChild) observer.observe(viewport.firstElementChild);
    }
  }

  localize(): void { this.button.textContent = `↓ ${t("web.chat.latest", "Latest")}`; }

  near(): boolean {
    const v = this.viewport;
    return v.scrollHeight - v.scrollTop - v.clientHeight <= 2;
  }

  reset(): void {
    this.tail = "";
    this.pinned = true;
    this.unread = false;
    this.paint();
  }

  end(): void {
    this.pinned = true;
    this.unread = false;
    this.paint();
    this.viewport.scrollTop = this.viewport.scrollHeight;
  }

  update(tail: string): void {
    if (!this.pinned && this.tail && tail && tail !== this.tail) this.unread = true;
    this.tail = tail;
    this.paint();
  }

  private paint(): void {
    const v = this.viewport;
    const show = !this.pinned && (this.unread || shouldShowLatestPill(v.scrollHeight, v.scrollTop, v.clientHeight));
    this.button.classList.toggle("bp-unread", this.unread);
    this.bar.classList.toggle("bp-hidden", !show);
    this.button.classList.toggle("bp-hidden", !show);
  }
}
