// Setup (onboard.ts with its pages) is a lazy chunk, /assets/onboard.js: most starts have no setup to show. This asks the hub whether there is
// one, covers the page at once when there is, and hands over to the real overlay as soon as it is here.
import { trapDialog } from "./dom";
import { t, trs } from "./i18n";
import { chunk, chunkFailed } from "./lazy-chunk";
import type { OnboardOptions, OnboardOverlay, OnboardResumeBanner, OnboardTour } from "./onboard";

export interface OnboardChunkModule { OnboardOverlay: typeof OnboardOverlay }

export class LazyOnboardOverlay {
  private overlay: OnboardOverlay | null = null;
  private starting: Promise<OnboardOverlay | null> | null = null;
  /** The setup the hub has for this page, until the overlay is here to draw it. */
  private tour: OnboardTour | null = null;
  private resume: OnboardResumeBanner | null = null;
  /** "Continue setup" was pressed and waits for the chunk. */
  private pressed: "start" | "resume" | null = null;
  private asked = 0;
  private answered = 0;
  private cover: HTMLElement | null = null;
  private release: (() => void) | null = null;
  private slow: ReturnType<typeof setTimeout> | undefined;
  /** Skipped while it was not here: the hub's next word does not cover the page again. */
  private away = false;

  constructor(
    private opts: OnboardOptions,
    private connected: () => boolean,
    private load: () => Promise<OnboardChunkModule> = chunk<OnboardChunkModule>("onboard.js"),
  ) {}

  public isOpen(): boolean {
    return this.cover !== null || Boolean(this.overlay?.isOpen());
  }

  public recheck(): void {
    this.overlay?.recheck();
  }

  public async refresh(): Promise<void> {
    if (this.overlay) return this.overlay.refresh();
    const mine = ++this.asked;
    let res: Record<string, unknown>;
    try {
      res = await this.opts.rpc("onboard.view", { web: true, drafts: {}, force: false });
    } catch {
      return; // Older hubs or restricted paired browsers may deny onboard.view; stay closed cleanly.
    }
    const overlay = this.overlay as OnboardOverlay | null; // it may have come while the hub was asked
    if (overlay) return overlay.refresh();
    if (mine < this.answered) return;
    this.answered = mine;
    this.setResume(res);
    this.tour = (res?.tour ?? null) as OnboardTour | null;
    if (this.tour && !this.away) return this.start(true);
    if (!this.tour && !this.pressed) this.uncover();
    // setup can be continued from the banner: its code is here before the press
    if (this.resume) await this.start(false);
  }

  public async open(mode: "start" | "resume" = "resume"): Promise<void> {
    if (this.overlay) return this.overlay.open(mode);
    this.pressed = mode;
    this.away = false;
    await this.start(true);
  }

  private setResume(res: Record<string, unknown>): void {
    this.resume = res?.resume && typeof res.resume === "object" ? res.resume as OnboardResumeBanner : null;
    this.opts.onResumeChange?.(this.resume);
  }

  private async start(show: boolean): Promise<void> {
    if (show && !this.cover) this.show();
    this.starting ??= this.load().then((m) => (this.overlay ??= new m.OnboardOverlay(this.opts)), (e: unknown) => {
      if (this.cover) this.failed(e instanceof SyntaxError);
      return null;
    }).finally(() => { this.starting = null; });
    const overlay = await this.starting;
    const { tour, pressed } = this;
    if (!overlay || this.away || (!tour && !pressed)) return;
    this.tour = this.pressed = null;
    // the real page is drawn under the cover before the cover goes: nothing of the app shows in between
    if (pressed) await overlay.open(pressed);
    else if (tour) {
      this.letGo(); // first, so that the overlay knows what had the keyboard before
      overlay.show(tour, this.resume);
    }
    this.uncover();
  }

  private show(): void {
    this.cover = document.createElement("div");
    this.cover.className = "bp-ob-backdrop";
    this.cover.setAttribute("data-testid", "ob-cover");
    document.body.append(this.cover);
    this.release = trapDialog(this.cover, { label: trs("Setup"), onEscape: () => this.skip() });
    this.wait();
  }

  /** Nothing is said for a moment: mostly the code is here before a word could be read. */
  private wait(): void {
    this.cover?.replaceChildren();
    clearTimeout(this.slow);
    this.slow = setTimeout(() => {
      const msg = document.createElement("div");
      msg.className = "bp-dim bp-viewer-msg";
      msg.setAttribute("role", "status");
      msg.textContent = t("viewer.loading", "Loading…");
      this.cover?.replaceChildren(msg);
    }, 400);
  }

  private letGo(): void {
    this.release?.();
    this.release = null;
  }

  private uncover(): void {
    clearTimeout(this.slow);
    this.letGo();
    this.cover?.remove();
    this.cover = null;
  }

  /** As Escape on the real page: setup is left, and the hub's banner brings it back. */
  private skip(): void {
    const had = this.tour;
    this.away = true;
    this.pressed = this.tour = null;
    this.uncover();
    if (had) void this.opts.rpc("onboard.act", { web: true, action: "ob-skip", value: "", drafts: {} }).then((res) => this.setResume(res), () => {});
  }

  private failed(mismatch: boolean): void {
    clearTimeout(this.slow);
    chunkFailed(this.cover!, mismatch || this.connected(), () => { this.wait(); void this.start(true); });
    const skip = document.createElement("button");
    skip.type = "button";
    skip.className = "bp-v-btn";
    skip.textContent = t("onboard.skip.setup", "Skip setup");
    skip.addEventListener("click", () => this.skip());
    this.cover!.append(skip);
  }
}
