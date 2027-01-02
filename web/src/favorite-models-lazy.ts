// The favorites a long press on the composer's model shows (favorite-models-menu.ts) are a chunk of their own (/assets/favorite-models-menu.js),
// fetched once the page is idle, so that a page's start does not grow. A press before it came waits for it; one that failed is fetched again.
import type { FavoriteMenu, FavoriteMenuHost } from "./favorite-models-menu";
import { chunk } from "./lazy-chunk";

const fetchMenu = chunk<typeof import("./favorite-models-menu")>("favorite-models-menu.js");

export class LazyFavoriteMenu {
  private menu: FavoriteMenu | null = null;
  /** The finger that came before the chunk, while it rests. */
  private early: TouchEvent | null = null;

  constructor(private readonly chip: HTMLButtonElement, private readonly host: FavoriteMenuHost) {
    chip.addEventListener("touchstart", (e) => { if (!this.menu) { this.early = e; void this.load(); } }, { passive: true });
    for (const off of ["touchmove", "touchend", "touchcancel"]) chip.addEventListener(off, () => { this.early = null; }, { passive: true });
    if (typeof requestIdleCallback === "function") requestIdleCallback(() => void this.load(), { timeout: 3000 });
    else setTimeout(() => void this.load(), 1000);
  }

  close(): void { this.menu?.close(); }

  private async load(): Promise<void> {
    const mod = await fetchMenu().catch(() => null); // (the next press asks again)
    if (!mod || this.menu) return;
    this.menu = new mod.FavoriteMenu(this.chip, this.host);
    if (this.early) this.menu.down(this.early);
    this.early = null;
  }
}
