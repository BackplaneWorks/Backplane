// A thread's Background work over the composer (hub feature `work`; the desktop's panel, the phones' "Background work" strip): the subagents,
// background tasks, locks and watches the hub lists for the thread (present/panels.rs `subs_at`), each with the hub's own button (Stop, Release).
// `thread.open` carries it as `work` and the `work` push renews it; a button is `work.act {thread, act, value}`. The words are the hub's, shown
// through the catalog (trs) like its other labels. Model first (tested: test/work-strip.test.ts), the view below.
import { t, trs } from "./i18n";

export interface WorkRow {
  title: string;
  kind: string;
  state: string;
  doing: string;
  meta: string;
  act: string;
  value: string;
  label: string;
  /** a subagent with a view of its own (the hub gives its row a `key` and a `detail`): "" for every other row */
  sub: string;
}
export interface Work {
  word: string;
  live: number;
  rows: WorkRow[];
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");

/** The hub's `subs` (`thread.work`'s reply, the `work` part of `thread.open`, the `work` push): null when the thread has none. */
export function parseWork(v: unknown): Work | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  // a reply or a push wraps it as {thread, subs}
  if ("subs" in o) return parseWork(o.subs);
  if (!Array.isArray(o.rows)) return null;
  const rows = o.rows.filter((r): r is Record<string, unknown> => Boolean(r) && typeof r === "object").map((r) => ({
    title: str(r.title), kind: str(r.kind), state: str(r.state), doing: str(r.doing), meta: str(r.meta), act: str(r.act), value: str(r.value), label: str(r.label),
    sub: r.detail && typeof r.detail === "object" ? str(r.key) : "",
  }));
  if (!rows.length) return null;
  return { word: str(o.word), live: typeof o.live === "number" ? o.live : 0, rows };
}

/** A row's second line: what it is doing, else its kind and state ("subagent · working"). */
export function workRowLine(r: WorkRow, tr: (s: string) => string = (s) => s): string {
  return r.doing ? tr(r.doing) : [r.kind, r.state].filter(Boolean).map(tr).join(" · ");
}

/** What a row's button does: open the thread it names, or send the hub its act; null when the row has no button. */
export function workRowAct(thread: string, r: WorkRow): { open: string } | { thread: string; act: string; value: string } | null {
  if (!r.label || !r.act) return null;
  if (r.act === "open-thread") return r.value ? { open: r.value } : null;
  return { thread, act: r.act, value: r.value };
}

/** Open while something is at work, shut once all is done, until the person chooses. */
export function workOpen(work: Work, chosen: boolean | null): boolean {
  return chosen ?? work.live > 0;
}

export class WorkStrip {
  private el: HTMLElement;
  private work: Work | null = null;
  private thread = "";
  private chosen: boolean | null = null;
  private said = "";

  constructor(container: HTMLElement, private onAct: (a: { thread: string; act: string; value: string }) => Promise<void>, private onOpen: (thread: string) => void,
    private onSub?: (thread: string, key: string) => void) {
    this.el = document.createElement("div");
    this.el.className = "bp-work bp-hidden";
    this.el.setAttribute("data-testid", "work-strip");
    container.appendChild(this.el);
  }

  /** The thread on show and its work; another thread forgets the person's fold and the last error. */
  set(thread: string, work: Work | null): void {
    if (thread !== this.thread) { this.chosen = null; this.said = ""; }
    this.thread = thread;
    this.work = work;
    this.render();
  }

  private render(): void {
    const w = this.work;
    this.el.replaceChildren();
    this.el.classList.toggle("bp-hidden", !w);
    if (!w) return;
    const open = workOpen(w, this.chosen);
    const head = document.createElement("button");
    head.type = "button";
    head.className = "bp-work-head";
    head.setAttribute("data-testid", "work-head");
    head.setAttribute("aria-expanded", String(open));
    head.textContent = t("android.work.head", "Background work · {word}", { word: trs(w.word) });
    head.addEventListener("click", () => { this.chosen = !open; this.render(); });
    this.el.appendChild(head);
    if (!open) return;
    const list = document.createElement("div");
    list.className = "bp-work-rows";
    for (const r of w.rows) {
      const row = document.createElement("div");
      row.className = "bp-work-row";
      row.setAttribute("data-testid", "work-row");
      // a subagent's row opens its own view (sub-view.ts)
      const opens = Boolean(r.sub && this.onSub);
      const text = document.createElement(opens ? "button" : "div");
      text.className = "bp-work-text" + (opens ? " bp-work-open" : "");
      if (opens) {
        (text as HTMLButtonElement).type = "button";
        text.setAttribute("data-testid", "work-sub");
        const thread = this.thread;
        text.addEventListener("click", () => this.onSub?.(thread, r.sub));
      }
      const title = document.createElement("div");
      title.className = "bp-work-title";
      title.textContent = r.title;
      text.appendChild(title);
      if (r.meta) { const m = document.createElement("div"); m.className = "bp-work-meta"; m.textContent = r.meta; text.appendChild(m); }
      const line = document.createElement("div");
      line.className = "bp-work-line";
      line.textContent = workRowLine(r, trs);
      text.appendChild(line);
      row.appendChild(text);
      const act = workRowAct(this.thread, r);
      if (act) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-btn bp-btn-ghost bp-work-act";
        b.setAttribute("data-testid", `work-act-${r.act}`);
        b.textContent = trs(r.label);
        b.addEventListener("click", () => {
          if ("open" in act) { this.onOpen(act.open); return; }
          const thread = this.thread;
          b.disabled = true;
          this.said = "";
          this.onAct(act).then(
            () => { if (this.thread === thread) b.disabled = false; },
            (e) => {
              if (this.thread !== thread) return;
              this.said = e instanceof Error && e.message ? trs(e.message) : "";
              this.render();
            },
          );
        });
        row.appendChild(b);
      }
      list.appendChild(row);
    }
    if (this.said) {
      const e = document.createElement("div");
      e.className = "bp-work-error";
      e.setAttribute("role", "alert");
      e.textContent = this.said;
      list.appendChild(e);
    }
    this.el.appendChild(list);
  }
}
