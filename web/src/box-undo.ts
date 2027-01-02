// The message box's own undo. The browser's ends at every text the page writes itself (a picked mention, dictation, an edited message put back), and Chrome's
// redo then puts words of a sent message or of another thread into the box. Typing goes back word by word.
export interface BoxText { text: string; caret: number }

const STEPS = 200;
/** Of all steps together: a long draft keeps fewer of them. */
const CHARS = 4 << 20;

export class BoxUndo {
  /** Where the caret stood before the edit on its way. */
  at = 0;
  private back: BoxText[] = [];
  private fore: BoxText[] = [];
  private now: BoxText = { text: "", caret: 0 };
  private run = "";

  /** Another text altogether (a thread opened, a message sent, a picture put in or taken out): nothing before it comes back. */
  clear(text: string): void {
    this.back = [];
    this.fore = [];
    this.now = { text, caret: this.at };
    this.run = "";
  }

  /** The box after an edit. Edits of one `kind` that follow each other are one step; "" always is a step of its own. */
  note(text: string, caret: number, kind = ""): void {
    if (text !== this.now.text) {
      const word = kind === "type" && /\s\S$/.test(text.slice(Math.max(0, caret - 2), caret));
      if (!kind || kind !== this.run || word || (kind !== "say" && this.at !== this.now.caret)) {
        this.back.push({ text: this.now.text, caret: this.at });
        let held = 0, from = this.back.length;
        while (from > 0 && this.back.length - from < STEPS && (held += this.back[from - 1].text.length) <= CHARS) from--;
        this.back.splice(0, Math.min(from, this.back.length - 1));
      }
      this.fore = [];
      this.run = kind;
    }
    this.now = { text, caret: this.at = caret };
  }

  step(redo: boolean): BoxText | undefined {
    const to = (redo ? this.fore : this.back).pop();
    if (!to) return undefined;
    (redo ? this.back : this.fore).push(this.now);
    this.run = "";
    this.at = to.caret;
    return this.now = to;
  }
}
