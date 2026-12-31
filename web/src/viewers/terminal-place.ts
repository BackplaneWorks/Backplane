/** The place of a reader who has scrolled up, kept while the hub draws the terminal again: a snapshot at a new size starts on a blank screen, and the older
 *  lines come with a later one, once the size rests. The line at the top is known by its text and by how many like it come after it. */
interface Line { readonly isWrapped: boolean; translateToString(trimRight?: boolean): string }
export interface PlacedTerm {
  readonly buffer: { readonly active: { readonly type: string; readonly baseY: number; readonly viewportY: number; readonly length?: number; getLine(y: number): Line | undefined } };
  scrollToLine?(y: number): void;
}
/** Longer than the hub ever waits with the older lines (term/mod.rs, REST_MOST). */
const KEEP_MS = 3_000;

/** One text is the other's beginning: the same line, cut or wrapped at another width. */
const same = (a: string, b: string): boolean => a === b || (Math.min(a.length, b.length) >= 8 && (a.startsWith(b) || b.startsWith(a)));

export class ReadPlace {
  private place: { text: string; after: number; down: number; at: number } | null = null;
  constructor(private readonly term: PlacedTerm, private readonly now: () => number = Date.now) {}

  /** Before the screen changes. A place that still waits for its line stays the one looked for. */
  hold(): void {
    if (this.place && this.now() - this.place.at < KEEP_MS) return;
    this.place = null;
    const b = this.term.buffer.active;
    if (b.type === "alternate" || b.viewportY >= b.baseY) return;
    const text = (y: number): string => b.getLine(y)?.translateToString(true).trimEnd() ?? "";
    let y = b.viewportY;
    while (y < b.baseY && !text(y)) y++;
    const top = text(y);
    if (!top) return;
    let after = 0;
    for (let i = y + 1; i < (b.length ?? b.baseY); i++) if (same(top, text(i))) after++;
    this.place = { text: top, after, down: y - b.viewportY, at: this.now() };
  }

  /** After a snapshot is drawn: to the line, when it is there again. */
  back(): void {
    const p = this.place;
    if (!p) return;
    if (this.now() - p.at >= KEEP_MS) { this.place = null; return; }
    const b = this.term.buffer.active;
    let left = p.after;
    for (let y = (b.length ?? b.baseY) - 1; y >= 0; y--) {
      if (!same(p.text, b.getLine(y)?.translateToString(true).trimEnd() ?? "") || left-- > 0) continue;
      if (b.baseY > 0) { this.term.scrollToLine?.(Math.min(b.baseY, Math.max(0, y - p.down))); this.place = null; }
      return;
    }
  }

  /** The person types: the prompt is what they look at. */
  drop(): void { this.place = null; }
}
