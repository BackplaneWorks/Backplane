// The design viewers' modes on a phone's browser: a bar of buttons that says what one finger does, and marks placed, moved, resized and retyped by thumb.
// The rules are design-marks.ts's. The desktop's markup bar is redline.ts.

import { isImeEvent } from "../dom";
import { t } from "../i18n";
import {
  aboutPt, anchored, barY, clipBytes, completed, dragged, gripAt, handles, LETTERS, mainModes, markColor, MarkBook, MORE_TOOLS, placed, rectOf, SLOP, toMm, toPx,
  type DesignMark, type HandMode, type MarkGrip, type MarkRect, type MarkTool, type MarkView, type Pt, type Vec3,
} from "./design-marks";

export { markHand } from "./hand-host";

/** What a box in Select holds: its names, and the lines for the message. */
export interface Boxed { title: string; block: string }
export interface HandHost {
  /** Thread and file: marks are kept under it. Empty: nothing to mark. */
  key: () => string;
  model: boolean;
  /** Sends the marks; the page keeps them when it throws. */
  send?: (book: MarkBook, note: string) => Promise<unknown>;
  /** What is in the box drawn in Select (px of the view). */
  box?: (r: MarkRect) => Promise<Boxed | null>;
  boxed?: (b: Boxed | null) => void;
  attach?: (block: string) => void;
}
/** The view under the marks. */
export interface HandView {
  canvas: HTMLCanvasElement;
  /** Draws the picture at once. */
  draw: () => void;
  /** The camera for a mark: a plot's own, or on a model the plane through its place. */
  view: (anchor?: Vec3) => MarkView | null;
  /** The place on a model under a finger; undefined on a plot. */
  place?: (p: Pt) => Vec3 | undefined;
  panBy: (dx: number, dy: number) => void;
  /** The view as it is now: called, it is that again. */
  keep: () => () => void;
}

const kept = new Map<string, { book: MarkBook; note: string }>();
const PAD = 0.4; // of a letter's height
const FONT = "600 100px system-ui, sans-serif";
let ruler: CanvasRenderingContext2D | null = null;
/** The lines of a text box, measured at one size whatever the zoom. `width` in letter heights. */
function linesOf(text: string, width: number): string[] {
  ruler ??= document.createElement("canvas").getContext("2d");
  const ctx = ruler!;
  ctx.font = FONT;
  const fits = (s: string) => ctx.measureText(s).width <= width * 100, out: string[] = [];
  for (const para of text.split("\n")) {
    let cur = "";
    for (let word of para.split(" ")) {
      const next = cur ? cur + " " + word : word;
      if (fits(next)) { cur = next; continue; }
      if (cur) { out.push(cur); cur = ""; }
      while (word && !fits(word)) { // a word wider than the box breaks where it must
        let n = word.length - 1;
        while (n > 1 && !fits(word.slice(0, n))) n--;
        if (n < 1) break;
        out.push(word.slice(0, n)); word = word.slice(n);
      }
      cur = word;
    }
    out.push(cur);
  }
  return out;
}
function fitted(m: DesignMark): DesignMark {
  if (m.tool !== "Text" || m.letter <= 0) return m;
  const [a, b] = m.points, n = linesOf(m.label, Math.abs(b[0] - a[0]) / m.letter - 2 * PAD).length;
  return { ...m, points: [a, [b[0], a[1] + (n * 1.2 + 2 * PAD) * m.letter]] };
}

/** The marks, drawn on any canvas in CSS pixels. */
export function paintMarks(ctx: CanvasRenderingContext2D, marks: readonly DesignMark[], lens: (m: DesignMark) => MarkView | null, selected = -1, accent = ""): void {
  let pin = 0;
  ctx.save(); ctx.lineCap = "round"; ctx.lineJoin = "round";
  marks.forEach((raw, i) => {
    const v = lens(raw);
    if (raw.tool === "Pin") pin++;
    if (!v) return;
    const m = raw.tool === "Polygon" ? (completed(raw) ?? raw) : raw, ink = "#" + markColor(m).toString(16).padStart(6, "0");
    const s = m.points.map((p) => toPx(v, p)), a = s[0], b = s[s.length - 1], r = rectOf(m, v);
    ctx.setLineDash([]);
    if (m.tool === "Pin") {
      ctx.fillStyle = ink; ctx.beginPath(); ctx.arc(a[0], a[1], 12, 0, 2 * Math.PI); ctx.fill();
      ctx.fillStyle = "#fff"; ctx.font = "700 13px system-ui"; ctx.textAlign = "center"; ctx.textBaseline = "middle"; ctx.fillText(String(pin), a[0], a[1] + 0.5);
    } else if (m.tool === "Text") {
      const size = m.letter * v.scale;
      ctx.beginPath(); ctx.roundRect(r.l, r.t, r.r - r.l, r.b - r.t, Math.min(6, size * 0.3));
      ctx.fillStyle = "#101722e6"; ctx.fill(); ctx.strokeStyle = ink; ctx.lineWidth = 1.5; ctx.stroke();
      if (size >= 3) {
        ctx.save(); ctx.translate(r.l + PAD * size, r.t + PAD * size); ctx.scale(size / 100, size / 100);
        ctx.fillStyle = "#fff"; ctx.font = FONT; ctx.textAlign = "left"; ctx.textBaseline = "middle";
        linesOf(m.label, (r.r - r.l) / size - 2 * PAD).forEach((l, k) => ctx.fillText(l, 0, k * 120 + 60));
        ctx.restore();
      }
    } else {
      ctx.beginPath(); ctx.moveTo(a[0], a[1]);
      if (m.tool === "Box") { ctx.rect(r.l, r.t, r.r - r.l, r.b - r.t); }
      else {
        for (const p of s) ctx.lineTo(p[0], p[1]);
        if (s.length === 1) ctx.lineTo(a[0] + 0.1, a[1]);
        if (m.tool === "Polygon") { ctx.closePath(); ctx.fillStyle = ink + "30"; ctx.fill(); }
        if (m.tool === "Arrow") {
          const q = Math.atan2(b[1] - a[1], b[0] - a[0]);
          for (const w of [-0.48, 0.48]) { ctx.moveTo(b[0], b[1]); ctx.lineTo(b[0] - 14 * Math.cos(q + w), b[1] - 14 * Math.sin(q + w)); }
        }
      }
      ctx.strokeStyle = "#ffffffbf"; ctx.lineWidth = 5; ctx.stroke(); ctx.strokeStyle = ink; ctx.lineWidth = 2.8; ctx.stroke();
      if (m.label && m.tool !== "Box") { ctx.font = "600 13px system-ui"; ctx.textAlign = "left"; ctx.textBaseline = "bottom"; ctx.strokeStyle = "#101722"; ctx.lineWidth = 4; ctx.strokeText(m.label, a[0] + 8, a[1] - 6); ctx.fillStyle = "#fff"; ctx.fillText(m.label, a[0] + 8, a[1] - 6); }
    }
    if (!accent || i !== selected) return;
    ctx.strokeStyle = accent; ctx.lineWidth = 1.5;
    if (m.tool !== "Arrow") { const by = m.tool === "Pin" ? 16 : 5; ctx.setLineDash([5, 4]); ctx.strokeRect(r.l - by, r.t - by, r.r - r.l + 2 * by, r.b - r.t + 2 * by); ctx.setLineDash([]); }
    for (const h of handles(m, v)) { ctx.beginPath(); ctx.arc(h[0], h[1], 9, 0, 2 * Math.PI); ctx.fillStyle = "#fff"; ctx.fill(); ctx.lineWidth = 2.5; ctx.stroke(); }
  });
  ctx.restore();
}

const ICONS: Record<string, string> = {
  move: "M8 13V5.5a1.5 1.5 0 0 1 3 0V11m0-6.5v-1a1.5 1.5 0 0 1 3 0V11m0-5.5a1.5 1.5 0 0 1 3 0V12m0-3.5a1.5 1.5 0 0 1 3 0V15a7 7 0 0 1-7 7h-1a7 7 0 0 1-5.6-2.8L3.6 15a1.6 1.6 0 0 1 2.4-2l2 2",
  select: "M4 4h3M10 4h3M16 4h3v3M19 10v2M4 7v3M4 13v3M4 19h3M10 19h1M13 12l8 4-3.5 1.5L16 21z",
  Text: "M4 7V4h16v3M12 4v16M9 20h6", Box: "M4 5h16v14H4z", Arrow: "M6 18 18 6M9 6h9v9", Pen: "M4 20l1-4L16 5l3 3L8 19zM14 7l3 3", Pin: "M12 21s7-6.2 7-11a7 7 0 0 0-14 0c0 4.800 7 11 7 11zM12 12.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5",
  Polygon: "M12 3l9 6.500-3.500 11h-11L3 9.500z", more: "M5 12h.01M12 12h.01M19 12h.01", trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13", edit: "M4 20l1-4L16 5l3 3L8 19z",
};
function icon(name: string): SVGSVGElement {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg"), p = document.createElementNS("http://www.w3.org/2000/svg", "path");
  s.setAttribute("viewBox", "0 0 24 24"); s.setAttribute("aria-hidden", "true"); p.setAttribute("d", ICONS[name]); s.append(p);
  return s;
}
const title = (m: HandMode): string => ({
  move: () => t("gpui.redline.move", "Move"), select: () => t("viewer.mode.select", "Select"), Text: () => t("viewer.mode.text", "Text box"), Box: () => t("ios.pad.box", "Box"),
  Arrow: () => t("gpui.redline.arrow", "Arrow"), Pen: () => t("ios.pad.pen", "Pen"), Pin: () => t("menu.pin", "Pin"), Polygon: () => t("gpui.redline.keepout", "Keepout"),
})[m]();

export class MarkHand {
  mode: HandMode = "move";
  private over = document.createElement("div");
  private layer = document.createElement("canvas");
  private tools = document.createElement("div");
  private foot = document.createElement("div");
  private bar = document.createElement("div");
  private sheet = document.createElement("dialog");
  private ro: ResizeObserver;
  private book = new MarkBook();
  private note = "";
  private key = "";
  private words: HTMLTextAreaElement | null = null;
  private typed = false;
  /** Puts the view back to what it was before the words. */
  private back: (() => void) | null = null;
  private finger: { id: number; start: Pt; moving: boolean; ghost: boolean } | null = null;
  private held: { grip: MarkGrip; was: DesignMark } | null = null;
  private stroke: DesignMark | null = null;
  private marquee: MarkRect | null = null;
  private card: Boxed | null = null;
  private hint = "";
  private hintTimer = 0;
  private more = false;
  private gen = 0;
  /** The page's own editor takes the finger in Select (Backplane-eCAD's web editor). */
  editor = false;
  /** An editing tool taken up in the page's editor is the finger's at once. */
  toolTaken(tool: string): void { if (tool !== "pan" && tool !== "select" && this.mode !== "select") this.pick("select"); }
  /** An editing tool acts on a whole tap: a finger that turns out to pan or pinch edits nothing. */
  editsWith(tool: string): boolean { return this.editor && this.mode === "select" && tool !== "pan" && tool !== "select"; }
  setEditor(on: boolean): void { if (this.editor !== on) { this.editor = on; this.refresh(); } }

  constructor(private host: HandHost, private v: HandView) {
    const box = v.canvas.parentElement!;
    box.classList.add("bp-hand-on");
    this.over.className = "bp-hand-over"; this.layer.className = "bp-hand-layer"; this.tools.className = "bp-hand-tools"; this.foot.className = "bp-hand-foot";
    this.bar.className = "bp-hand-bar"; this.bar.setAttribute("role", "toolbar"); this.bar.dataset.testid = "viewer-modes"; this.sheet.className = "bp-hand-sheet";
    this.over.append(this.layer, this.tools, this.foot);
    box.append(this.over, this.bar, this.sheet);
    for (const el of [this.tools, this.foot, this.bar, this.sheet]) el.addEventListener("keydown", (e) => e.stopPropagation());
    this.ro = new ResizeObserver(() => { this.paint(); this.reveal(); });
    this.ro.observe(v.canvas);
    window.visualViewport?.addEventListener("resize", this.keyboard);
    window.visualViewport?.addEventListener("scroll", this.keyboard);
    this.refresh();
  }
  destroy(): void {
    this.gen++; this.ro.disconnect(); window.clearTimeout(this.hintTimer);
    window.visualViewport?.removeEventListener("resize", this.keyboard);
    window.visualViewport?.removeEventListener("scroll", this.keyboard);
    this.v.canvas.parentElement?.classList.remove("bp-hand-on", "bp-hand-typing", "bp-hand-none", "bp-hand-editing");
    this.over.remove(); this.bar.remove(); this.sheet.remove();
  }
  /** Another file is on show, or this one came again. */
  shown(): void {
    const key = this.host.send ? this.host.key() : "";
    if (key !== this.key) {
      this.written(); this.gen++; this.key = key; this.card = null; this.marquee = null; this.finger = null; this.held = null; this.stroke = null;
      const had = kept.get(key) ?? { book: new MarkBook(), note: "" };
      if (key) kept.set(key, had);
      this.book = had.book; this.note = had.note;
      if (!key && this.mode !== "move" && this.mode !== "select") this.mode = "move";
    }
    this.refresh();
  }
  private get modes(): HandMode[] { return mainModes(!!this.host.box || this.editor, !!this.key); }
  private get tool(): MarkTool | null { return this.mode === "move" || this.mode === "select" ? null : this.mode; }
  private get writing(): boolean { return !!this.words; }
  private lens = (m: DesignMark) => this.v.view(m.anchor);
  at(e: PointerEvent): Pt { const r = this.v.canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; }

  pick(m: HandMode): void {
    this.written(); this.book.selected = -1; this.more = false; this.closeCard(false);
    this.mode = this.mode === m ? "move" : m;
    this.hint = ({
      move: () => this.host.model ? t("viewer.mode.turn.hint", "One finger turns the model · two fingers move and zoom") : t("viewer.mode.move.hint", "One finger moves the view · two fingers zoom"),
      select: () => t("viewer.mode.select.hint", "Drag a box, or tap a part"), Text: () => t("viewer.mode.text.hint", "Tap where the text goes"), Box: () => t("viewer.mode.box.hint", "Tap or drag to draw a box"),
      Arrow: () => t("viewer.mode.arrow.hint", "Tap what the arrow points at, or drag"), Pen: () => t("ios.pad.hint.pen", "Draw with your finger"), Pin: () => t("viewer.mode.pin.hint", "Tap to drop a pin"),
      Polygon: () => t("viewer.mode.zone.hint", "Trace around the area"),
    })[this.mode]();
    window.clearTimeout(this.hintTimer);
    this.hintTimer = window.setTimeout(() => { this.hint = ""; this.refresh(); }, 3500);
    this.refresh();
  }

  // The finger. The view asks first with each event; true: it is not the camera's.
  down(e: PointerEvent, fingers: number): boolean {
    // a second finger: both are the camera's from now on, whatever the first was doing
    if (fingers === 2) this.cancel();
    if (fingers !== 1) return false;
    const p = this.at(e);
    if (e.button !== 0) return false;
    e.preventDefault(); // (else the browser's mouse events after a tap take the focus, and the keyboard, off the words)
    const ghost = this.writing;
    const own = ghost || !!this.tool || (this.mode === "select" && !!this.host.box && !this.editor) || !!gripAt(p, this.book.marks, this.book.selected, true, this.lens);
    if (!own) return false;
    this.finger = { id: e.pointerId, start: p, moving: false, ghost };
    return true;
  }
  move(e: PointerEvent): boolean {
    const f = this.finger;
    if (!f || f.id !== e.pointerId) return false;
    if (f.ghost) return true;
    const p = this.at(e);
    if (!f.moving) {
      if (Math.hypot(p[0] - f.start[0], p[1] - f.start[1]) < SLOP) return true;
      f.moving = true;
      const g = gripAt(f.start, this.book.marks, this.book.selected, true, this.lens);
      if (g) this.held = { grip: g, was: this.book.marks[g.mark] };
      else if (this.tool && !this.book.full) {
        const anchor = this.v.place?.(f.start), v = this.v.view(anchor);
        if (v) { this.book.selected = -1; this.stroke = { tool: this.tool, points: [toMm(v, f.start)], label: "", letter: 0, ...(anchor ? { anchor } : {}) }; }
      }
    }
    if (this.held) {
      const v = this.lens(this.held.was);
      if (v) this.book.drag(this.held.grip.mark, fitted(dragged(this.held.was, this.held.grip, p[0] - f.start[0], p[1] - f.start[1], v)));
    } else if (this.stroke) {
      const v = this.lens(this.stroke), k = this.stroke;
      if (v) {
        if (k.tool === "Pin") k.points = [toMm(v, p)];
        else if (k.tool === "Pen" || k.tool === "Polygon") {
          const least = k.tool === "Polygon" ? 4 : 1.5;
          for (const c of e.getCoalescedEvents?.() ?? [e]) { const q = this.at(c), l = toPx(v, k.points[k.points.length - 1]); if (Math.hypot(q[0] - l[0], q[1] - l[1]) >= least && k.points.length < 1024) k.points.push(toMm(v, q)); }
        } else k.points = [k.points[0], toMm(v, p)];
      }
    } else if (this.mode === "select") this.marquee = { l: Math.min(f.start[0], p[0]), t: Math.min(f.start[1], p[1]), r: Math.max(f.start[0], p[0]), b: Math.max(f.start[1], p[1]) };
    this.paint();
    return true;
  }
  /** "tap": a tap the page may use to pick a part. */
  up(e: PointerEvent): boolean | "tap" {
    const f = this.finger;
    if (!f || f.id !== e.pointerId) return false;
    if (e.type === "pointercancel") { this.cancel(); return true; }
    this.finger = null;
    if (f.ghost) { this.written(); this.refresh(); return true; }
    if (!f.moving) {
      if (!this.tool) { if (this.tapped(this.at(e))) return true; this.closeCard(true); return "tap"; }
      this.tap(this.at(e)); this.refresh();
      return true;
    }
    const held = this.held, k = this.stroke;
    this.held = null; this.stroke = null;
    if (held) { const now = this.book.marks[held.grip.mark]; this.book.drag(held.grip.mark, held.was); this.book.set(held.grip.mark, this.settled(now)); }
    else if (k) {
      const v = this.lens(k);
      if (v) {
        let m = k;
        if (k.tool === "Text" && k.points.length > 1) { const r = rectOf(k, v); m = fitted({ ...k, points: [toMm(v, [r.l, r.t]), toMm(v, [r.l + Math.max(r.r - r.l, 96), r.t + 30])], letter: LETTERS / v.scale }); }
        const done = completed(m);
        if (done) this.add(this.settled(done));
      }
    } else if (this.marquee) { const r = this.marquee; if (r.r - r.l > 12 || r.b - r.t > 12) void this.ask(r); else this.marquee = null; }
    this.refresh();
    return true;
  }
  /** A second finger came down, or the system took the touch: as if the finger had never moved. */
  cancel(): void {
    if (this.held) this.book.drag(this.held.grip.mark, this.held.was);
    if (this.finger?.moving && this.mode === "select") this.marquee = null;
    this.finger = null; this.held = null; this.stroke = null; this.paint();
  }
  /** A tap while the finger moves the view or selects: a mark under it is taken in hand, and a tap beside them lets go. */
  tapped(p: Pt): boolean {
    const g = gripAt(p, this.book.marks, this.book.selected, false, this.lens);
    if (g) { this.take(g.mark); this.refresh(); return true; }
    if (this.book.selected < 0) return false;
    this.book.selected = -1; this.refresh();
    return true;
  }
  private take(i: number): void { if (this.book.selected === i && this.book.marks[i].tool === "Text") this.edit(); else this.book.selected = i; }
  private tap(p: Pt): void {
    const g = gripAt(p, this.book.marks, this.book.selected, false, this.lens);
    if (g) { this.take(g.mark); return; }
    // with a mark in hand a tap beside it only lets go: no mark nobody meant
    if (this.book.selected >= 0) { this.book.selected = -1; return; }
    const anchor = this.v.place?.(p), v = this.v.view(anchor);
    if (v && !this.book.full) this.add(this.settled(fitted({ ...placed(this.tool!, p, v), ...(anchor ? { anchor } : {}) })));
  }
  private add(m: DesignMark): void { if (this.book.add(m) && m.tool === "Text") this.edit(); }
  private settled(m: DesignMark): DesignMark {
    const old = this.lens(m), to = old && this.v.place?.(aboutPt(m, old)), now = to && this.v.view(to);
    return old && to && now ? anchored(m, old, to, now) : m;
  }

  // the words of a text box, in a field over the keyboard
  private edit(): void {
    const i = this.book.selected;
    if (i < 0) return;
    const f = document.createElement("textarea");
    f.rows = 1; f.value = this.book.marks[i].label; f.placeholder = t("viewer.mark.words", "Type here"); f.setAttribute("aria-label", t("viewer.mark.words", "Type here")); f.dataset.testid = "mark-words";
    f.oninput = () => {
      const m = this.book.marks[this.book.selected];
      if (!m) return;
      this.book.write(this.book.selected, fitted({ ...m, label: clipBytes(f.value, m.tool === "Text" ? 2000 : 200) }), !this.typed); this.typed = true;
      this.grow(f); this.paint();
    };
    f.onkeydown = (e) => { if (!isImeEvent(e) && e.key === "Escape") { this.written(); this.refresh(); } };
    this.words = f; this.typed = false;
    this.refresh(); f.focus(); f.setSelectionRange(f.value.length, f.value.length); this.grow(f); this.reveal();
  }
  private grow(f: HTMLTextAreaElement): void { f.style.height = "auto"; f.style.height = Math.min(f.scrollHeight + 2, 120) + "px"; }
  private written(): void { if (!this.words) return; this.words = null; this.back?.(); this.back = null; this.book.dropEmpty(this.book.selected); this.typed = false; }
  /** A browser keeps the page's height under its keyboard: the field stands on the keyboard's edge, and the mark above both. */
  private covered(): number {
    const view = window.visualViewport;
    return view ? Math.max(0, Math.round(this.over.getBoundingClientRect().bottom - view.offsetTop - view.height)) : 0;
  }
  private keyboard = () => { if (this.words) { this.foot.style.bottom = this.covered() + "px"; this.reveal(); } };
  private reveal(): void {
    const m = this.words && this.book.marks[this.book.selected], v = m && this.lens(m);
    if (!m || !v) return;
    const room = v.h - this.covered() - this.foot.offsetHeight, r = rectOf(m, v);
    const by = r.t < 12 ? 12 - r.t : r.b > room - 8 ? Math.max(room * 0.4 - (r.t + r.b) / 2, 12 - r.t) : 0;
    if (by) { this.back ??= this.v.keep(); this.v.panBy(0, by); }
  }

  private async ask(r: MarkRect): Promise<void> {
    const gen = this.gen;
    const got = await this.host.box!(r).catch(() => null);
    if (gen !== this.gen || this.mode !== "select") return;
    this.card = got; if (!got) this.marquee = null;
    this.refresh();
  }
  private closeCard(say: boolean): void {
    const had = this.card;
    this.card = null; this.marquee = null;
    if (had) this.host.boxed?.(null);
    if (say) this.refresh();
  }

  /** The view and its marks as one picture, for a message. */
  png(): Promise<Blob | null> {
    const c = this.v.canvas, out = document.createElement("canvas"), ctx = out.getContext("2d");
    this.v.draw();
    out.width = c.width; out.height = c.height;
    if (!ctx) return Promise.resolve(null);
    ctx.drawImage(c, 0, 0);
    ctx.scale(c.width / (c.clientWidth || 1), c.width / (c.clientWidth || 1));
    paintMarks(ctx, this.book.marks, this.lens);
    return new Promise((ok) => out.toBlob(ok, "image/png"));
  }
  /** Drawn again after each picture of the view. */
  paint(): void {
    const c = this.v.canvas, w = c.clientWidth, h = c.clientHeight, d = Math.min(window.devicePixelRatio || 1, 3), ctx = this.layer.getContext("2d");
    if (!ctx || !w || !h) return;
    if (this.layer.width !== Math.round(w * d) || this.layer.height !== Math.round(h * d)) { this.layer.width = Math.round(w * d); this.layer.height = Math.round(h * d); this.layer.style.width = w + "px"; this.layer.style.height = h + "px"; }
    ctx.setTransform(d, 0, 0, d, 0, 0); ctx.clearRect(0, 0, w, h);
    const accent = getComputedStyle(this.bar).getPropertyValue("--accent").trim() || "#1f6fd1";
    paintMarks(ctx, this.stroke ? [...this.book.marks, this.stroke] : this.book.marks, this.lens, this.writing ? -1 : this.book.selected, accent);
    const q = this.marquee;
    if (q) { ctx.fillStyle = accent; ctx.globalAlpha = 0.14; ctx.fillRect(q.l, q.t, q.r - q.l, q.b - q.t); ctx.globalAlpha = 1; ctx.strokeStyle = accent; ctx.lineWidth = 1.5; ctx.strokeRect(q.l, q.t, q.r - q.l, q.b - q.t); }
    this.placeTools();
  }
  /** The small bar over the mark in hand. */
  private placeTools(): void {
    const m = this.book.marks[this.book.selected], v = m && this.lens(m), el = this.tools;
    el.hidden = !m || !v || this.writing || !!this.held || !!this.stroke;
    if (el.hidden || !m || !v) return;
    const r = rectOf(m, v), w = el.offsetWidth, h = el.offsetHeight;
    const y = barY(r, h, 8, v.h - 62); // (under it: Undo and Send)
    el.style.transform = `translate(${Math.round(Math.max(6, Math.min((r.l + r.r) / 2 - w / 2, v.w - w - 6)))}px, ${Math.round(y)}px)`;
  }

  private button(label: string, testid: string, act: () => void, face: string | SVGSVGElement = label, cls = ""): HTMLButtonElement {
    const b = document.createElement("button");
    b.type = "button"; b.className = cls; b.dataset.testid = testid; b.setAttribute("aria-label", label); b.append(face);
    b.onclick = act;
    return b;
  }
  private letters(k: number): void {
    const i = this.book.selected, m = this.book.marks[i];
    if (!m) return;
    const [a, b] = m.points;
    this.book.set(i, fitted({ ...m, letter: m.letter * k, points: [a, [a[0] + (b[0] - a[0]) * k, b[1]]] })); this.refresh();
  }
  refresh(): void {
    const modes = this.modes, box = this.v.canvas.parentElement;
    box?.classList.toggle("bp-hand-typing", this.writing);
    this.bar.hidden = modes.length < 2 || this.writing;
    box?.classList.toggle("bp-hand-none", modes.length < 2);
    box?.classList.toggle("bp-hand-editing", this.editor && this.mode === "select");
    const one = (m: HandMode) => {
      const b = this.button(title(m), "mode-" + m.toLowerCase(), () => this.pick(m), icon(m)), s = document.createElement("span");
      s.textContent = title(m); b.append(s); b.setAttribute("aria-pressed", String(this.mode === m));
      return b;
    };
    const other = MORE_TOOLS.find((m) => m === this.mode);
    const row: HTMLElement[] = modes.map(one);
    if (this.key) {
      const label = other ? title(other) : t("viewer.mode.more", "More tools");
      const b = this.button(label, "mode-more", () => { this.more = !this.more; this.refresh(); }, icon(other ?? "more")), s = document.createElement("span");
      s.textContent = label; b.append(s); b.setAttribute("aria-pressed", String(!!other)); b.setAttribute("aria-expanded", String(this.more)); row.push(b);
    }
    if (this.more) { const menu = document.createElement("div"); menu.className = "bp-hand-more"; menu.append(...MORE_TOOLS.map(one)); row.push(menu); }
    this.bar.replaceChildren(...row);

    const m = this.book.marks[this.book.selected];
    const acts: HTMLElement[] = [];
    if (m?.tool === "Text") acts.push(
      this.button(t("viewer.mark.edit", "Edit text"), "mark-edit", () => this.edit(), icon("edit")),
      this.button(t("viewer.mark.smaller", "Smaller text"), "mark-smaller", () => this.letters(1 / 1.2), "A−"),
      this.button(t("viewer.mark.larger", "Larger text"), "mark-larger", () => this.letters(1.2), "A+"));
    if (m) acts.push(this.button(t("common.delete", "Delete"), "mark-delete", () => { this.book.remove(this.book.selected); this.refresh(); }, icon("trash"), "is-bad"));
    this.tools.replaceChildren(...acts);

    const foot: HTMLElement[] = [];
    this.foot.className = "bp-hand-foot" + (this.writing ? " is-words" : "");
    if (this.words) foot.push(this.words, this.button(t("tour.done", "Done"), "mark-done", () => { this.written(); this.refresh(); }, undefined, "is-primary"));
    else if (this.card) {
      const card = document.createElement("div"), name = document.createElement("span"), b = this.card;
      card.className = "bp-hand-card"; name.textContent = b.title || t("viewer.box.none", "Nothing is selected"); card.append(name);
      if (this.host.attach) card.append(this.button(t("viewer.box.attach", "Attach selection"), "box-attach", () => { this.host.attach!(b.block); this.closeCard(true); }, undefined, "is-primary"));
      card.append(this.button(t("common.close", "Close"), "box-close", () => this.closeCard(true), "✕"));
      foot.push(card);
    } else {
      if (this.hint && this.book.selected < 0) { const h = document.createElement("div"); h.className = "bp-hand-hint"; h.textContent = this.hint; h.setAttribute("role", "status"); foot.push(h); }
      const marked = this.book.marks.length > 0;
      if (marked || this.book.canUndo) {
        const r = document.createElement("div"), undo = this.button(t("ios.pad.undo", "Undo"), "mark-undo", () => { this.book.undo(); this.refresh(); });
        r.className = "bp-hand-row"; undo.disabled = !this.book.canUndo; r.append(undo);
        if (marked) r.append(this.button(t("gpui.redline.send", "Send to thread"), "mark-send", () => this.review(), undefined, "is-primary"));
        foot.push(r);
      }
    }
    // the field of the words stays where it is: put in again it would lose the keyboard
    if (!this.words || this.words.parentElement !== this.foot) this.foot.replaceChildren(...foot);
    this.foot.style.bottom = this.words ? this.covered() + "px" : "";
    this.paint();
  }

  /** What goes to the thread: a note, each mark with its words, and Send. */
  private review(): void {
    const note = document.createElement("textarea"), err = document.createElement("div"), rows = document.createElement("div"), key = this.key;
    note.rows = 2; note.maxLength = 4096; note.value = this.note; note.placeholder = t("review.note", "Note"); note.setAttribute("aria-label", t("review.note", "Note")); note.dataset.testid = "mark-note";
    note.oninput = () => { this.note = note.value; const k = kept.get(key); if (k) k.note = note.value; };
    err.className = "bp-hand-err"; err.setAttribute("role", "alert");
    const send = this.button(t("gpui.redline.send", "Send to thread"), "mark-send-now", () => {
      const book = this.book, marks = book.marks, words = this.note;
      send.disabled = true; err.textContent = "";
      this.host.send!(book, words.trim()).then(() => {
        const k = kept.get(key);
        // drawn or typed while it was on its way: that was not sent, so all of it stays, to be sent again or undone
        if (k && (k.book !== book || book.marks !== marks || k.note !== words)) { send.disabled = false; return; }
        kept.delete(key); this.sheet.close();
        if (this.key === key) { this.key = ""; this.mode = "move"; this.shown(); }
      }, (e) => { send.disabled = false; err.textContent = e instanceof Error ? e.message : String(e); });
    }, undefined, "is-primary");
    this.book.marks.forEach((m, i) => {
      const r = document.createElement("label"), f = document.createElement("textarea");
      f.rows = 1; f.value = m.label; f.placeholder = t("gpui.redline.label", "Label"); f.setAttribute("aria-label", `${title(m.tool)} ${i + 1}`); f.dataset.testid = "mark-label-" + i;
      let first = true;
      f.oninput = () => { const now = this.book.marks[i]; this.book.write(i, fitted({ ...now, label: clipBytes(f.value, m.tool === "Text" ? 2000 : 200) }), first); first = false; this.paint(); };
      r.append(icon(m.tool), f); rows.append(r);
    });
    const end = document.createElement("div");
    end.className = "bp-hand-row";
    end.append(this.button(t("viewer.mark.clear", "Remove all marks"), "mark-clear", () => { this.book.clear(); this.sheet.close(); this.refresh(); }, undefined, "is-bad"),
      this.button(t("common.cancel", "Cancel"), "mark-cancel", () => { this.sheet.close(); this.refresh(); }));
    this.sheet.replaceChildren(note, err, send, rows, end);
    this.sheet.showModal();
  }
}
