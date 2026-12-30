// What a terminal says at its cursor while the page has no connection: keys go nowhere then, and the eye is there and not at the page's edge.
export const NO_LINE = "No connection to the hub. Keys typed now are not sent.";
export const SHELL_ENDED = "This shell ended while the connection was gone.";

interface Screen { rows: number; buffer: { active: { cursorY: number; baseY: number; viewportY: number } } }

/** The row beside the cursor's: below it, above it on the last row. */
export function rowBesideCursor(rows: number, cursor: number): number {
  const at = Math.max(0, Math.min(rows - 1, cursor));
  return at + 1 < rows ? at + 1 : Math.max(0, at - 1);
}

export class TerminalNotice {
  private readonly el = document.createElement("div");
  constructor(private readonly host: HTMLElement, private readonly term: Screen) {
    this.el.className = "bp-term-line";
    this.el.setAttribute("role", "status");
    this.el.hidden = true;
    host.after(this.el); // beside the host: xterm's own children stay alone in it
  }

  show(text: string, act?: { label: string; run: () => void }): void {
    const words = document.createElement("span");
    words.textContent = text;
    this.el.replaceChildren(words);
    if (act) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "bp-v-btn";
      b.textContent = act.label;
      b.addEventListener("click", act.run);
      this.el.append(b);
    }
    const { cursorY, baseY, viewportY } = this.term.buffer.active;
    const screen = this.host.querySelector<HTMLElement>(".xterm-screen");
    const row = (screen?.clientHeight ?? 0) / Math.max(1, this.term.rows);
    this.el.hidden = false;
    const top = this.host.offsetTop + 6 + Math.round(row * rowBesideCursor(this.term.rows, baseY + cursorY - viewportY));
    this.el.style.top = `${Math.max(this.host.offsetTop, Math.min(top, this.host.offsetTop + this.host.clientHeight - this.el.offsetHeight))}px`;
  }

  hide(): void { this.el.hidden = true; }
}
