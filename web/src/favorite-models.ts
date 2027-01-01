// The favorite models a long press on the composer's model shows: what the rows say, where the menu stands and what one touch does (slide onto a
// row and let go). The list is the hub's (`thread.picker`'s `favorites`, the setting `models.favorites`, the same on every machine). No DOM here:
// favorite-models.test.ts runs it on test/mobile/favorite_models_cases.json, which iOS (FavoriteModels.swift) and Android (FavoriteModels.kt) read too.
import type { PickerFavoriteItem } from "./model-picker-model";

/** name: "Opus 5.5", the first part of the hub's note, else the model's id. sub: why it cannot be picked, else its id when another row has the same name.
 *  on: the model the thread is on. */
export interface FavoriteRow { provider: string; model: string; name: string; sub: string; on: boolean; ok: boolean }

export function favoriteRows(favorites: readonly Pick<PickerFavoriteItem, "provider" | "model" | "label" | "note" | "ok" | "why">[], provider: string, model: string): FavoriteRow[] {
  const names = favorites.map((f) => f.note.split(" · ")[0]!.trim() || f.label || f.model);
  return favorites.map((f, i) => ({
    provider: f.provider, model: f.model, name: names[i]!,
    sub: !f.ok ? f.why : names.some((n, j) => j !== i && n === names[i]) ? f.model : "",
    on: f.provider === provider && f.model === model, ok: f.ok,
  }));
}

export interface Box { x: number; y: number; w: number; h: number }
const has = (b: Box, x: number, y: number) => x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h;

const WIDTH = 260, MARGIN = 8, GAP = 10, PAD = 4;
/** The half row says that there is more. */
const MOST = 8.5;
/** The strip at the top and bottom where a held finger scrolls, and how fast (px a second). */
const EDGE = 26, SPEED = 420;
/** A finger that holds still still trembles this much. */
export const SLOP = 10;

/** Where the menu stands: over the chip and clear of the finger, whole on the screen; longer than its room, it scrolls.
 *  `above` the chip its first row is the lowest, next to the finger. */
export class FavoritePlace {
  readonly frame: Box;
  readonly above: boolean;
  readonly rows: number;
  /** box: what of the page shows (no keyboard); rows: how many lines, the empty and the loading one too. */
  constructor(box: Box, anchor: Box, rows: number, readonly row: number) {
    this.rows = Math.max(1, rows);
    const want = Math.min(this.rows, MOST) * row + 2 * PAD;
    const low = box.y + box.h, over = anchor.y - GAP - (box.y + MARGIN), under = low - MARGIN - (anchor.y + anchor.h + GAP);
    this.above = over >= Math.min(want, 3 * row) || over >= under;
    const h = Math.max(row, Math.min(want, this.above ? over : under)), w = Math.min(WIDTH, box.w - 2 * MARGIN);
    const x = Math.max(box.x + MARGIN, Math.min(anchor.x, box.x + box.w - MARGIN - w));
    this.frame = { x, y: this.above ? anchor.y - GAP - h : anchor.y + anchor.h + GAP, w, h };
  }
  get scroll(): number { return Math.max(0, this.rows * this.row + 2 * PAD - this.frame.h); }
  /** Where the scrolling starts: with the first row next to the finger. */
  get start(): number { return this.above ? this.scroll : 0; }
  /** A row's place from the top, and back. */
  slot(i: number): number { return this.above ? this.rows - 1 - i : i; }
  has(x: number, y: number): boolean { return has(this.frame, x, y); }
  rowAt(x: number, y: number, offset: number): number | null {
    if (!this.has(x, y)) return null;
    const at = y - this.frame.y - PAD + offset;
    return at < 0 || at >= this.rows * this.row ? null : this.slot(Math.floor(at / this.row));
  }
  /** How fast a finger held there scrolls, in px a second: up is negative, 0 away from the edges and where nothing is left to show. */
  scrolls(x: number, y: number, offset: number): number {
    if (this.scroll <= 0 || !this.has(x, y)) return 0;
    const top = y - this.frame.y, low = this.frame.y + this.frame.h - y;
    if (top < EDGE && offset > 0) return -SPEED * (1 - top / EDGE);
    return low < EDGE && offset < this.scroll ? SPEED * (1 - low / EDGE) : 0;
  }
}

/** pick: switch to that row's model; full: no favorites, the full picker; cancel: nothing changes; stay: left open for a tap. */
export type FavoriteEnd = { do: "pick"; row: number } | { do: "full" | "cancel" | "stay" };

/** One touch: held on the chip until the menu came, then slid and let go. `ok` everywhere: which rows can be picked; empty: no favorites; null: not loaded yet. */
export class FavoriteTouch {
  moved = false;
  hover: number | null = null;
  private over = false;
  constructor(private readonly fromX: number, private readonly fromY: number) {}

  /** The finger is there, or the rows moved under it; true when another row is lit now (a tick). */
  move(x: number, y: number, place: FavoritePlace, ok: readonly boolean[] | null, offset: number): boolean {
    if (Math.hypot(x - this.fromX, y - this.fromY) > SLOP) this.moved = true;
    const was = this.hover;
    this.over = place.has(x, y);
    const at = this.moved ? place.rowAt(x, y, offset) : null;
    this.hover = ok === null || at === null || (ok.length > 0 && !ok[at]) ? null : at;
    return this.hover !== null && this.hover !== was;
  }
  /** What letting go does: always what is lit, never what came under the finger since. */
  end(ok: readonly boolean[] | null): FavoriteEnd {
    if (this.hover !== null) return ok?.length === 0 ? { do: "full" } : { do: "pick", row: this.hover };
    return { do: !this.moved || (ok === null && this.over) ? "stay" : "cancel" };
  }
}
