import { imageTokens, lostImages } from "./image-tokens";
import { isImeEvent } from "./dom";
// Reference pills in the message box (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`, `$skill`). The box stays a textarea and its text stays `$name` (so typing, the input method,
// undo, copy, cut and paste are the browser's own); while the draft has a pill, a layer behind the box draws the same text
// with the pills' boxes and colours and the box's own text is transparent. The rules (which word is a pill, the word being
// typed, the caret and Backspace at a pill) are skill-pills.ts, the same on every client.
import {
  backspaceRange,
  deleteRange,
  nextLive,
  pillRanges,
  pillTokens,
  machineScope,
  snapCaret,
  snapSelection,
  stepOver,
  type PillRange,
} from "./skill-pills";
import type { MessageRef } from "./user-refs";

export interface ComposerPillsOptions {
  /** The hub's word about a draft's reference words (`mentions.resolve`); none when the hub has no such call. */
  removeImages?: (removed: Set<number>) => void;
  resolve?: (text: string) => Promise<MessageRef[]>;
}

const MIRRORED = [
  "fontFamily", "fontSize", "fontWeight", "fontStyle", "fontVariant", "fontStretch", "letterSpacing", "wordSpacing", "lineHeight",
  "textTransform", "textIndent", "tabSize", "paddingTop", "paddingBottom", "paddingLeft", "borderTopWidth", "borderBottomWidth",
  "borderLeftWidth", "borderRightWidth",
] as const;

export class ComposerPills {
  /** The box and the layer behind it: goes where the textarea would. */
  public readonly field: HTMLElement;
  private mirror: HTMLElement;
  private cache = new Map<string, MessageRef | null>();
  private live: number | null = null;
  private lastValue = "";
  private lastCaret = 0;
  private lastSel = "";
  private composing = false;
  private shown = "";
  private redact: ((s: string) => string) | null = null;

  public setRedactor(redact: ((s: string) => string) | null): void {
    this.redact = redact;
    this.render(true);
  }
  private resolveTimer: ReturnType<typeof setTimeout> | null = null;
  private resolveSeq = 0;
  private scope = "";

  constructor(private textarea: HTMLTextAreaElement, private opts: ComposerPillsOptions = {}) {
    this.field = document.createElement("div");
    this.field.className = "bp-composer-field";
    this.mirror = document.createElement("div");
    this.mirror.className = "bp-composer-mirror";
    this.mirror.setAttribute("data-no-mask", "");
    this.mirror.setAttribute("aria-hidden", "true");
    this.field.append(this.mirror, textarea);
    this.lastValue = textarea.value;
    this.lastCaret = textarea.selectionStart ?? 0;

    // a draft the page writes itself (a restored draft, a pick, Send clearing the box) fires no input event
    const proto = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
    if (proto?.get && proto.set) {
      const self = this;
      const { get, set } = proto;
      Object.defineProperty(textarea, "value", {
        configurable: true,
        get() { return get.call(textarea); },
        set(v: string) { set.call(textarea, v); self.written(); },
      });
    }

    textarea.addEventListener("input", () => this.typed());
    textarea.addEventListener("beforeinput", (e) => this.beforeInput(e as InputEvent));
    textarea.addEventListener("keydown", (e) => this.keydown(e));
    textarea.addEventListener("compositionstart", () => { this.composing = true; });
    textarea.addEventListener("compositionend", () => { this.composing = false; this.typed(); });
    textarea.addEventListener("scroll", () => { this.mirror.scrollTop = textarea.scrollTop; });
    for (const ev of ["select", "keyup", "mouseup", "focus"]) textarea.addEventListener(ev, () => this.selected());
    document.addEventListener("selectionchange", () => {
      if (document.activeElement === textarea) this.selected();
    });
    if (typeof ResizeObserver !== "undefined") new ResizeObserver(() => this.render(true)).observe(textarea);
  }

  /** A word picked from the popup is a reference: a pill at once. */
  public know(word: string, ref: MessageRef): void {
    this.cache.set(word, ref);
    this.render();
  }

  /** Another thread's draft: what the hub said of the last one's words does not hold. */
  public reset(): void {
    this.cache.clear();
    this.live = null;
    this.resolveSeq += 1;
    this.render();
    this.askHub();
  }

  private images = 0;
  public setImages(count: number): void {
    this.images = count;
    this.render();
  }

  /** The pills drawn now, as [start, end) of the draft. */
  public ranges(): PillRange[] {
    const text = this.textarea.value;
    const words = pillRanges(text, (w) => !!this.cache.get(w), this.live);
    if (!this.images) return words;
    const images = imageTokens(text, this.images);
    const ranges = words.filter(([a, b]) => !images.some(({ start, end }) => a < end && start < b));
    for (const { start, end } of images) ranges.push([start, end]);
    return ranges.sort(([a], [b]) => a - b);
  }

  private caret(): number {
    const t = this.textarea;
    return t.selectionDirection === "backward" ? (t.selectionStart ?? 0) : (t.selectionEnd ?? t.value.length);
  }

  private written(): void {
    const v = this.textarea.value;
    this.live = nextLive(null, v, v, this.caret());
    this.note();
    this.render();
    this.askHub();
  }

  private typed(): void {
    if (this.composing) { this.render(); return; }
    const v = this.textarea.value;
    if (this.images) {
      const removed = lostImages(this.lastValue, v, this.images);
      if (removed.size) { this.opts.removeImages?.(removed); return; }
    }
    this.live = nextLive(this.live, this.lastValue, v, this.caret());
    this.note();
    this.render();
    this.askHub();
  }

  private note(): void {
    const t = this.textarea;
    this.lastValue = t.value;
    this.lastCaret = this.caret();
    this.lastSel = `${t.selectionStart}:${t.selectionEnd}`;
  }

  /** The caret or the selection moved with no change of the text: it never rests inside a pill. */
  private selected(): void {
    const t = this.textarea;
    if (this.composing || t.value !== this.lastValue) return;
    const key = `${t.selectionStart}:${t.selectionEnd}`;
    if (key === this.lastSel) return;
    const start = t.selectionStart ?? 0;
    const end = t.selectionEnd ?? start;
    const pills = this.ranges();
    if (start === end) {
      const to = snapCaret(pills, this.lastCaret, start);
      if (to !== start) t.setSelectionRange(to, to);
    } else {
      const [a, b] = snapSelection(pills, start, end);
      if (a !== start || b !== end) t.setSelectionRange(a, b, t.selectionDirection === "backward" ? "backward" : "forward");
    }
    const was = this.live;
    this.live = t.selectionStart === t.selectionEnd ? nextLive(this.live, t.value, t.value, this.caret()) : null;
    this.note();
    if (was !== this.live) this.render();
  }

  /** Left and Right cross a pill in one step. */
  private keydown(e: KeyboardEvent): void {
    if (this.composing || isImeEvent(e) || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    const t = this.textarea;
    const start = t.selectionStart ?? 0;
    const end = t.selectionEnd ?? start;
    if (!e.shiftKey && start !== end) return;
    const head = this.caret();
    const to = stepOver(this.ranges(), head, e.key === "ArrowLeft" ? -1 : 1);
    if (to === null) return;
    e.preventDefault();
    if (e.shiftKey) {
      const anchor = head === start ? end : start;
      t.setSelectionRange(Math.min(anchor, to), Math.max(anchor, to), to < anchor ? "backward" : "forward");
    } else {
      t.setSelectionRange(to, to);
    }
    this.live = null;
    this.note();
    this.render();
  }

  /** Backspace after a pill and Delete before one remove it whole (a phone's keyboard too: it sends no key, only this). */
  private beforeInput(e: InputEvent): void {
    if (this.composing || e.isComposing) return;
    const back = e.inputType === "deleteContentBackward" || e.inputType === "deleteWordBackward";
    const fwd = e.inputType === "deleteContentForward" || e.inputType === "deleteWordForward";
    if (!back && !fwd) return;
    const t = this.textarea;
    if (t.selectionStart !== t.selectionEnd) return;
    const at = t.selectionStart ?? 0;
    const r = back ? backspaceRange(this.ranges(), at) : deleteRange(this.ranges(), at);
    if (!r) return;
    e.preventDefault();
    t.setSelectionRange(r[0], r[1]);
    // the browser's own delete, so its undo takes the pill back; a page without it changes the text itself
    const before = t.value;
    let done = false;
    try { done = document.execCommand("delete"); } catch { done = false; }
    if (!done || t.value === before) {
      t.setRangeText("", r[0], r[1], "end");
      t.dispatchEvent(new Event("input", { bubbles: true }));
    }
  }

  private askHub(): void {
    if (!this.opts.resolve) return;
    const text = this.textarea.value;
    const tokens = pillTokens(text);
    const scope = machineScope(tokens);
    if (scope !== this.scope) {
      this.scope = scope;
      this.resolveSeq++;
      for (const word of this.cache.keys()) if (/^[%>]/.test(word)) this.cache.delete(word);
      this.render();
    }
    const unknown = tokens.some((tk) => !this.cache.has(tk.word));
    if (this.resolveTimer) clearTimeout(this.resolveTimer);
    this.resolveTimer = null;
    if (!unknown) return;
    const seq = ++this.resolveSeq;
    this.resolveTimer = setTimeout(() => {
      this.resolveTimer = null;
      void this.opts.resolve?.(text).then((refs) => {
        if (seq !== this.resolveSeq) return;
        const byWord = new Map<string, MessageRef>();
        for (const r of refs) if (r.word) byWord.set(r.word, r);
        for (const tk of pillTokens(text)) this.cache.set(tk.word, byWord.get(tk.word) ?? null);
        this.render();
      }).catch(() => {});
    }, 150);
  }

  /** Draw the layer: the draft's text with a box around each pill, laid out as the box lays its own text out. */
  private render(force = false): void {
    const t = this.textarea;
    // Keep the textarea, selection and IME untouched. Only its display layer
    // receives the redacted text, using the same glyph count and wrapping.
    const v = this.redact ? this.redact(t.value) : t.value;
    const pills = this.redact ? [] : this.ranges();
    if (pills.length === 0 && (!this.redact || v === t.value)) {
      if (this.shown !== "") {
        this.shown = "";
        this.field.classList.remove("has-pills");
        this.mirror.replaceChildren();
      }
      return;
    }
    const key = `${v}\u0000${pills.map((p) => `${p[0]}-${p[1]}-${this.cache.get(v.slice(p[0], p[1]))?.state ?? ""}`).join(",")}`;
    if (!force && key === this.shown) return;
    this.shown = key;
    const frag = document.createDocumentFragment();
    let at = 0;
    for (const [a, b] of pills) {
      if (a > at) frag.appendChild(document.createTextNode(v.slice(at, a)));
      const ref = this.cache.get(v.slice(a, b));
      const pill = document.createElement("span");
      pill.className = ref?.state === "missing" ? "bp-pill is-missing" : "bp-pill";
      const sigil = document.createElement("span");
      sigil.className = "bp-pill-sigil";
      sigil.textContent = v.slice(a, a + 1);
      pill.append(sigil, document.createTextNode(v.slice(a + 1, b)));
      frag.appendChild(pill);
      at = b;
    }
    // a last empty line has its height in the box: a space keeps it here too
    frag.appendChild(document.createTextNode(`${v.slice(at)}${v.endsWith("\n") ? " " : ""}`));
    this.mirror.replaceChildren(frag);
    if (typeof getComputedStyle === "function") {
      const cs = getComputedStyle(t);
      const m = this.mirror.style as unknown as Record<string, string>;
      for (const k of MIRRORED) m[k] = (cs as unknown as Record<string, string>)[k];
      // the box's scrollbar takes its width from the text: the layer gives the same room away
      const bar = t.offsetWidth - t.clientWidth - (parseFloat(cs.borderLeftWidth) || 0) - (parseFloat(cs.borderRightWidth) || 0);
      this.mirror.style.paddingRight = `${(parseFloat(cs.paddingRight) || 0) + Math.max(0, bar)}px`;
    }
    this.field.classList.add("has-pills");
    this.mirror.scrollTop = t.scrollTop;
  }
}
