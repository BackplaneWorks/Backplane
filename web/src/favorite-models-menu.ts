// Its own lazy chunk (favorite-models-lazy.ts): what it needs of the page comes through FavoriteMenuHost, so app.js is not in it twice.
import { FavoritePlace, FavoriteTouch, SLOP, favoriteRows, type FavoriteRow } from "./favorite-models";
import type { PickerSnapshot } from "./model-picker-model";

export interface FavoriteMenuHost {
  /** The picker as last listed for the open thread; null before the hub has listed any. */
  listed: () => Pick<PickerSnapshot, "favorites" | "provider" | "model"> | null;
  /** Lists them again; rejects when that failed. */
  load: () => Promise<void>;
  /** The menu comes up: what else stands at the composer goes. */
  opening: () => void;
  pick: (provider: string, model: string) => void;
  /** The full picker, where models are starred. */
  full: () => void;
  failed: (why: string) => void;
  mark: (provider: string) => HTMLElement;
  star: () => Element;
  /** The hub's words in the page's language. */
  trs: (words: string) => string;
  words: { title: string; none: string };
}

/** How long a finger rests on the chip before the menu comes, as on iOS and Android. */
const HOLD = 350;
const ROW = 44;

/** The long press on the composer's model: the favorites come up over it under the same finger, which slides onto one and lets go. Left open (let go
 *  without moving, or opened with the menu key or a right click) its rows are buttons. Until the hold is long enough nothing is taken from the
 *  button, so a tap is still its click and a scroll still scrolls. */
export class FavoriteMenu {
  private el: HTMLElement | null = null;
  private place: FavoritePlace | null = null;
  private shown: FavoriteRow[] | null = null;
  private touch: FavoriteTouch | null = null;
  private finger: number | null = null;
  private from = { x: 0, y: 0 };
  private at = { x: 0, y: 0 };
  private hold: ReturnType<typeof setTimeout> | undefined;
  private frame = 0;
  private gen = 0;
  /** Why the last listing failed with none before it. */
  private lost: string | null = null;
  /** Opened without a finger: its rows take the focus, the nearest first. */
  private byKey = false;

  constructor(private readonly chip: HTMLButtonElement, private readonly host: FavoriteMenuHost) {
    chip.addEventListener("touchstart", (e) => this.down(e), { passive: true });
    chip.addEventListener("touchmove", (e) => this.slid(e), { passive: false });
    chip.addEventListener("touchend", (e) => this.up(e));
    chip.addEventListener("touchcancel", () => { this.forget(); if (this.touch) this.close(); });
    // the browser's own long press (Android) says this too, and would put its menu over ours
    chip.addEventListener("contextmenu", (e) => {
      if (chip.disabled) return;
      e.preventDefault();
      if (this.finger !== null || this.el) return;
      this.byKey = true;
      void this.load();
      this.open();
    });
  }

  get isOpen(): boolean { return this.el !== null; }
  private rows(): FavoriteRow[] | null { const l = this.host.listed(); return l && favoriteRows(l.favorites, l.provider, l.model); }
  private get ok(): boolean[] | null { return this.shown?.map((r) => r.ok) ?? null; }

  down(e: TouchEvent): void {
    if (this.chip.disabled || this.el || e.touches.length !== 1) { this.forget(); return; }
    const t = e.changedTouches[0]!;
    this.finger = t.identifier;
    this.from = this.at = { x: t.clientX, y: t.clientY };
    void this.load(); // now, so the list is there when the hold is long enough
    clearTimeout(this.hold);
    this.hold = setTimeout(() => {
      this.touch = new FavoriteTouch(this.from.x, this.from.y);
      this.open();
      tick(12);
      this.follow();
    }, HOLD);
  }
  private mine(e: TouchEvent): Touch | undefined { return [...e.changedTouches].find((t) => t.identifier === this.finger); }
  private slid(e: TouchEvent): void {
    const t = this.mine(e);
    if (!t) return;
    this.at = { x: t.clientX, y: t.clientY };
    if (!this.touch) { if (Math.hypot(t.clientX - this.from.x, t.clientY - this.from.y) > SLOP) this.forget(); return; }
    if (e.cancelable) e.preventDefault(); // the page does not scroll under it
    this.follow();
  }
  private up(e: TouchEvent): void {
    if (!this.mine(e)) return;
    this.forget();
    const touch = this.touch;
    if (!touch) return;
    if (e.cancelable) e.preventDefault(); // no click: that is the full picker's, and the text keeps its keyboard
    const end = touch.end(this.ok);
    this.touch = null;
    this.light(null);
    if (end.do === "pick") this.press(end.row);
    else if (end.do === "full") this.press(0);
    else if (end.do === "cancel") this.close();
  }
  private forget(): void { clearTimeout(this.hold); this.finger = null; }

  private async load(): Promise<void> {
    const gen = ++this.gen;
    let why = "";
    this.lost = null;
    try { await this.host.load(); } catch (e) { why = e instanceof Error ? e.message : ""; }
    if (gen !== this.gen) return;
    const now = this.rows();
    if (!now) this.lost = why;
    if (!this.el) return;
    if (!now) { this.none(); return; }
    // rows on show never change places (a finger may be on its way to one): only their state does; another list shows the next time
    const key = (rows: FavoriteRow[]) => rows.map((r) => `${r.provider}/${r.model}`).join("\n");
    if (this.shown && key(this.shown) !== key(now)) return;
    const fresh = !this.shown;
    this.shown = now;
    this.draw(fresh);
  }

  /** Nothing was ever listed and the hub did not answer: its words, not a menu that waits for good. */
  private none(): void { if (!this.shown && this.lost !== null) { this.close(); this.host.failed(this.lost); } }

  private open(): void {
    this.host.opening();
    this.shown = this.rows();
    const el = document.createElement("div");
    el.className = "bp-fav-menu";
    el.setAttribute("role", "menu");
    el.setAttribute("aria-label", this.host.words.title);
    el.setAttribute("data-testid", "favorite-models");
    el.addEventListener("mousedown", (e) => e.preventDefault()); // a tap on a row leaves the keyboard up
    el.addEventListener("contextmenu", (e) => e.preventDefault());
    this.el = el;
    document.body.appendChild(el);
    this.chip.classList.add("is-open");
    this.draw(true);
    document.addEventListener("pointerdown", this.outside, true);
    document.addEventListener("keydown", this.key, true);
    window.addEventListener("resize", this.resized);
    window.visualViewport?.addEventListener("resize", this.resized);
    this.none();
  }
  close(): void {
    if (!this.el) return;
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.byKey = false;
    const back = this.el.contains(document.activeElement);
    this.el.remove();
    this.el = this.place = this.touch = this.shown = null;
    this.chip.classList.remove("is-open");
    if (back) this.chip.focus();
    document.removeEventListener("pointerdown", this.outside, true);
    document.removeEventListener("keydown", this.key, true);
    window.removeEventListener("resize", this.resized);
    window.visualViewport?.removeEventListener("resize", this.resized);
  }
  private readonly outside = (e: Event) => { if (!this.touch && !this.el?.contains(e.target as Node)) this.close(); };
  /** The keyboard came or went, the page was turned or folded: the menu no longer stands at its chip. */
  private readonly resized = () => this.close();

  private draw(place: boolean): void {
    const el = this.el;
    if (!el) return;
    if (place) {
      const v = window.visualViewport, a = this.chip.getBoundingClientRect();
      const box = { x: v?.offsetLeft ?? 0, y: v?.offsetTop ?? 0, w: v?.width ?? innerWidth, h: v?.height ?? innerHeight };
      const p = this.place = new FavoritePlace(box, { x: a.left, y: a.top, w: a.width, h: a.height }, this.shown?.length ?? 1, ROW);
      const middle = Math.min(p.frame.w, Math.max(0, a.left + a.width / 2 - p.frame.x));
      el.style.cssText = `left:${p.frame.x}px;top:${p.frame.y}px;width:${p.frame.w}px;height:${p.frame.h}px;transform-origin:${middle}px ${p.above ? "100%" : "0"}`;
    }
    const focus = [...el.children].indexOf(document.activeElement as Element), y = el.scrollTop;
    const lines = this.shown?.length ? this.shown.map((r, i) => this.line(r, i)) : [this.only()];
    el.replaceChildren(...(this.place!.above ? lines.reverse() : lines));
    el.scrollTop = place ? this.place!.start : y;
    if (focus >= 0) (el.children[focus] as HTMLElement | undefined)?.focus();
    else if (this.byKey) [...el.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")].at(this.place!.above ? -1 : 0)?.focus();
    if (this.touch) { this.follow(); this.light(this.touch.hover); }
  }
  private button(cls: string, test: string, press: () => void): HTMLButtonElement {
    const b = document.createElement("button");
    b.type = "button";
    b.tabIndex = -1;
    b.className = `bp-fav-row${cls}`;
    b.setAttribute("data-testid", test);
    b.addEventListener("click", press);
    return b;
  }
  private only(): HTMLElement {
    const none = this.shown !== null;
    const b = this.button(" is-note", none ? "favorite-none" : "favorite-loading", () => this.press(0));
    b.setAttribute("role", "menuitem");
    b.disabled = !none;
    if (none) { const s = document.createElement("span"); s.className = "bp-mp-mark"; s.appendChild(this.host.star()); b.appendChild(s); }
    b.append(none ? this.host.words.none : "…");
    return b;
  }
  private line(r: FavoriteRow, i: number): HTMLElement {
    const b = this.button(r.on ? " is-active" : "", `favorite-${r.provider}-${r.model}`, () => this.press(i));
    b.setAttribute("role", "menuitemradio");
    b.setAttribute("aria-checked", r.on ? "true" : "false");
    b.disabled = !r.ok;
    b.dataset.row = String(i);
    const text = document.createElement("span"), name = document.createElement("span"), check = document.createElement("span");
    text.className = "bp-fav-text";
    name.className = "bp-fav-name";
    name.textContent = r.name;
    text.appendChild(name);
    if (r.sub) { const s = document.createElement("span"); s.className = "bp-fav-sub"; s.textContent = this.host.trs(r.sub); text.appendChild(s); }
    check.className = "bp-mp-check";
    check.textContent = r.on ? "✓" : "";
    b.append(this.host.mark(r.provider), text, check);
    return b;
  }
  private light(row: number | null): void {
    for (const c of this.el?.children ?? []) c.classList.toggle("is-lit", row !== null && (c as HTMLElement).dataset.row === String(row) || row !== null && this.shown?.length === 0);
  }

  private follow(): void {
    const { el, place, touch } = this;
    if (!el || !place || !touch) return;
    if (touch.move(this.at.x, this.at.y, place, this.ok, el.scrollTop)) tick(5);
    this.light(touch.hover);
    if (this.frame || !this.speed()) return;
    let last = performance.now(), y = el.scrollTop;
    const step = (now: number) => {
      this.frame = 0;
      const v = this.speed();
      if (!v) return;
      y = Math.min(place.scroll, Math.max(0, y + v * (now - last) / 1000));
      last = now;
      el.scrollTop = y;
      if (touch.move(this.at.x, this.at.y, place, this.ok, y)) tick(5);
      this.light(touch.hover);
      this.frame = requestAnimationFrame(step);
    };
    this.frame = requestAnimationFrame(step);
  }
  private speed(): number { return this.el && this.place && this.touch?.moved ? this.place.scrolls(this.at.x, this.at.y, this.el.scrollTop) : 0; }

  private press(i: number): void {
    const rows = this.shown;
    if (!rows) return;
    if (!rows.length) { this.close(); this.host.full(); return; }
    const r = rows[i];
    if (!r?.ok) return;
    this.close();
    if (!r.on) this.host.pick(r.provider, r.model);
  }

  private readonly key = (e: KeyboardEvent) => {
    if (e.key === "Escape" || e.key === "Tab") { e.preventDefault(); e.stopPropagation(); this.close(); return; }
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    e.stopPropagation();
    const all = [...this.el!.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")], at = all.indexOf(document.activeElement as HTMLButtonElement);
    if (all.length) all[(at < 0 ? (e.key === "ArrowDown" ? 0 : all.length - 1) : at + (e.key === "ArrowDown" ? 1 : all.length - 1)) % all.length]!.focus();
  };
}

function tick(ms: number): void { try { navigator.vibrate?.(ms); } catch { /* no motor */ } }
