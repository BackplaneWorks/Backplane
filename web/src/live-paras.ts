/** The finished paragraphs of a reply still being written (hub feature `paras`, docs/PHONE-DATA.md). They stand under the timeline's rows and are
 * no entries: the thread cache, reply, copy, delete, go-to and older pages know the posted message alone. */

export interface ParaRow { id: string; text: string }
/** A `k:"paras"` push: more of row `id` (`append`) or all of it (`text`), and every row that still shows (`ids`). */
export interface ParasPush { id?: unknown; append?: unknown; text?: unknown; ids?: unknown; [key: string]: unknown }

export function parseParas(v: unknown): ParaRow[] {
  return Array.isArray(v) ? v.filter((r): r is ParaRow => typeof r?.id === "string" && typeof r?.text === "string") : [];
}
export function parseIds(v: unknown): string[] | undefined {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : undefined;
}

export class LiveParas {
  readonly el = document.createElement("div");
  private rows = new Map<string, { row: HTMLElement; body: HTMLElement; text: string }>();

  /** `render` draws Markdown as the message will be. */
  constructor(private readonly render: (text: string) => Node) {
    this.el.className = "bp-live-paras bp-hidden";
    this.el.setAttribute("data-testid", "live-paras");
  }

  get empty(): boolean { return this.rows.size === 0; }
  texts(): string[] { return [...this.rows.values()].map((r) => r.text); }

  /** Everything that shows, as an open or a subscription answers it. */
  set(rows: ParaRow[]): void {
    this.keep(rows.map((r) => r.id));
    for (const r of rows) this.put(r.id, r.text);
    this.settle();
  }

  apply(p: ParasPush): void {
    const ids = parseIds(p.ids);
    if (ids) this.keep(ids);
    if (typeof p.id === "string") {
      if (typeof p.text === "string") this.put(p.id, p.text);
      else if (typeof p.append === "string") this.more(p.id, p.append);
    }
    this.settle();
  }

  keep(ids: string[]): void {
    for (const [id, r] of this.rows) if (!ids.includes(id)) { r.row.remove(); this.rows.delete(id); }
    this.settle();
  }

  private put(id: string, text: string): void {
    let r = this.rows.get(id);
    if (r?.text === text) return;
    if (!r) {
      const row = document.createElement("article"), body = document.createElement("div");
      row.className = "bp-entry bp-entry-assistant";
      body.className = "bp-entry-body";
      row.appendChild(body);
      this.el.appendChild(row);
      this.rows.set(id, (r = { row, body, text }));
    }
    r.text = text;
    r.body.replaceChildren(this.render(text));
  }

  /** The hub cuts only between blocks, so what is new is drawn by itself and what stands is not touched: a selection in it stays. */
  private more(id: string, append: string): void {
    const r = this.rows.get(id);
    if (!r) return; // the start of it never came: nothing until the message, not half a reply
    r.text += append;
    r.body.appendChild(this.render(append));
  }

  private settle(): void { this.el.classList.toggle("bp-hidden", this.empty); }
}
