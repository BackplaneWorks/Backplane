// Defers push-triggered background RPC refreshes while a browser tab is hidden,
// marking each surface stale so it refreshes once when the tab becomes visible again.
// While hidden and something moved, `sections` still refreshes at most once every 15 s
// so a needs row on a linked computer or a signed-out account still rings in a lone hidden tab;
// nothing moved = 0 requests. Notifications, sound, and in-band entry/approval updates are NOT
// routed through here and continue immediately while hidden.

export type DeferKind = "sections" | "rail" | "queue" | "sandbox" | "bots";

export const HIDDEN_SECTIONS_MS = 15_000;

export interface HiddenDeferOptions {
  onHiddenSections?: () => void;
  hiddenSectionsMs?: number;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (id: unknown) => void;
}

export class HiddenDefer {
  private readonly dirty = new Set<DeferKind>();
  private readonly onHiddenSections?: () => void;
  private readonly hiddenSectionsMs: number;
  private readonly setTimer: (fn: () => void, ms: number) => unknown;
  private readonly clearTimer: (id: unknown) => void;
  private sectionsTimer: unknown = null;

  constructor(private readonly isHidden: () => boolean, opts: HiddenDeferOptions = {}) {
    this.onHiddenSections = opts.onHiddenSections;
    this.hiddenSectionsMs = opts.hiddenSectionsMs ?? HIDDEN_SECTIONS_MS;
    this.setTimer = opts.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
    this.clearTimer = opts.clearTimer ?? ((id) => clearTimeout(id as ReturnType<typeof setTimeout>));
  }

  /** Mark `kind` stale and return true when the tab is hidden; return false when visible. */
  public defer(kind: DeferKind): boolean {
    if (!this.isHidden()) return false;
    this.dirty.add(kind);
    if (kind === "sections" && this.onHiddenSections && this.sectionsTimer === null) {
      this.sectionsTimer = this.setTimer(() => {
        this.sectionsTimer = null;
        if (!this.isHidden() || !this.dirty.has("sections")) return;
        this.dirty.delete("sections");
        this.onHiddenSections?.();
      }, this.hiddenSectionsMs);
    }
    return true;
  }

  /** Return all stale kinds once the tab is visible again and clear the set. */
  public flush(): DeferKind[] {
    if (this.isHidden()) return [];
    this.cancelTimer();
    if (this.dirty.size === 0) return [];
    const out = [...this.dirty];
    this.dirty.clear();
    return out;
  }

  public has(kind: DeferKind): boolean {
    return this.dirty.has(kind);
  }

  public clear(): void {
    this.cancelTimer();
    this.dirty.clear();
  }

  private cancelTimer(): void {
    if (this.sectionsTimer !== null) {
      this.clearTimer(this.sectionsTimer);
      this.sectionsTimer = null;
    }
  }
}
