/** The keys a phone's keyboard does not have, in a row under the terminal: the ones the Android and iPhone apps show, in their order (TermViews.kt, TermSurface.swift).
 *  Shown on a touch screen only (responsive.css, `pointer: coarse`). */
export const TERM_KEYS: ReadonlyArray<readonly [id: string, label: string, name: string]> = [
  ["esc", "Esc", "Escape"], ["tab", "Tab", "Tab"], ["ctrl", "Ctrl", "Control, for the next key"],
  ["left", "←", "Left"], ["up", "↑", "Up"], ["right", "→", "Right"], ["down", "↓", "Down"],
  ["|", "|", "Pipe"], ["~", "~", "Tilde"], ["/", "/", "Slash"], ["-", "-", "Minus"],
];
const ARROWS: Record<string, string> = { up: "A", down: "B", right: "C", left: "D" };

/** What a character is with Ctrl held (the hub's `ctrl_cp`, term/vt.rs). */
export function withCtrl(ch: string): string {
  const c = ch.codePointAt(0) ?? 0;
  if (c >= 97 && c <= 122) return String.fromCharCode(c - 96);
  if (c >= 65 && c <= 90) return String.fromCharCode(c - 64);
  const to: Record<string, number> = { " ": 0, "@": 0, 2: 0, "[": 27, 3: 27, "\\": 28, 4: 28, "]": 29, 5: 29, "^": 30, 6: 30, _: 31, 7: 31, "/": 31, "?": 127, 8: 127, "\x7f": 8 };
  return ch in to ? String.fromCharCode(to[ch]!) : ch;
}
/** What a key of the row sends. `app`: the program asked for application cursor keys. */
export function keyBytes(id: string, ctrl: boolean, app: boolean): string {
  if (id === "esc") return "\x1b";
  if (id === "tab") return "\t";
  const arrow = ARROWS[id];
  if (arrow) return ctrl ? `\x1b[1;5${arrow}` : app ? `\x1bO${arrow}` : `\x1b[${arrow}`;
  return ctrl ? withCtrl(id) : id;
}

interface KeyedTerm {
  readonly modes?: { readonly applicationCursorKeysMode?: boolean };
  input?(data: string, user?: boolean): void;
}
export interface TermKeys {
  readonly el: HTMLElement;
  /** What was typed, on its way to the shell: with Ctrl pressed, the next key is that one with Ctrl. */
  typed(data: string): string;
  destroy(): void;
}

/** @param root the terminal's box: it ends where the phone's keyboard begins. @param host the terminal in it. */
export function termKeys(root: HTMLElement, host: HTMLElement, term: KeyedTerm): TermKeys {
  const el = document.createElement("div");
  el.className = "bp-term-keys";
  el.setAttribute("role", "toolbar");
  el.setAttribute("aria-label", "Terminal keys");
  el.setAttribute("data-testid", "term-keys");
  let ctrl = false, composing = false, letterwise = false;
  let ctrlBtn: HTMLButtonElement | null = null;
  const setCtrl = (on: boolean): void => { ctrl = on; ctrlBtn?.setAttribute("aria-pressed", String(on)); };

  // A phone's keyboard holds a word back until it is finished, and xterm sends it then. While Ctrl waits for its key xterm does not hear of the word: it then
  // sends each letter as it is typed.
  const word = (e: Event): void => {
    if (e.type === "compositionstart") { composing = true; letterwise = ctrl; }
    if (letterwise) e.stopPropagation();
    if (e.type === "compositionend") composing = letterwise = false;
  };
  const kinds = ["compositionstart", "compositionupdate", "compositionend"];
  for (const k of kinds) host.addEventListener(k, word, true);
  /** The word begun goes to the shell before the key does. */
  const wordFirst = (then: () => void): void => {
    const field = document.activeElement as HTMLTextAreaElement | null;
    if (!composing || letterwise || !field || !host.contains(field)) { then(); return; }
    const text = field.value;
    field.blur();
    field.value = text; // xterm empties it at once, and reads the word from it a moment later
    field.focus();
    window.setTimeout(then, 30);
  };

  const stay = (e: Event): void => e.preventDefault(); // the terminal keeps the focus, and the phone its keyboard
  for (const [id, label, name] of TERM_KEYS) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = label;
    b.tabIndex = -1;
    b.setAttribute("aria-label", name);
    b.setAttribute("data-testid", `term-key-${id}`);
    b.addEventListener("pointerdown", stay);
    b.addEventListener("mousedown", stay);
    if (id === "ctrl") { ctrlBtn = b; b.setAttribute("aria-pressed", "false"); }
    b.addEventListener("click", () => wordFirst(() => {
      if (id === "ctrl") { setCtrl(!ctrl); return; }
      const bytes = keyBytes(id, ctrl, Boolean(term.modes?.applicationCursorKeysMode));
      setCtrl(false);
      term.input?.(bytes, true);
    }));
    el.append(b);
  }

  // The keyboard lies over the page: the terminal's box ends above it, so the row and the prompt are in sight. Zoomed in, the smaller view is no keyboard.
  const view = window.visualViewport ?? null;
  let frame = 0;
  const fit = (): void => {
    frame = 0;
    if (!view) return;
    const over = root.getBoundingClientRect().bottom - (view.offsetTop + view.height);
    const up = window.matchMedia("(pointer: coarse)").matches && Math.abs(view.scale - 1) < 0.05 && window.innerHeight - view.height > 80 && root.contains(document.activeElement);
    const room = up && over > 0 ? `${Math.round(over)}px` : "";
    if (root.style.paddingBottom === room) return;
    root.style.boxSizing = room ? "border-box" : "";
    root.style.paddingBottom = room;
  };
  const soon = (): void => { if (!frame) frame = requestAnimationFrame(fit); };
  view?.addEventListener("resize", soon);
  view?.addEventListener("scroll", soon);

  return {
    el,
    typed(data) {
      // one character; anything longer is a paste, a word or an answer of the emulator
      if (!ctrl || [...data].length !== 1) return data;
      setCtrl(false);
      return withCtrl(data);
    },
    destroy() {
      for (const k of kinds) host.removeEventListener(k, word, true);
      view?.removeEventListener("resize", soon);
      view?.removeEventListener("scroll", soon);
      if (frame) cancelAnimationFrame(frame);
    },
  };
}
