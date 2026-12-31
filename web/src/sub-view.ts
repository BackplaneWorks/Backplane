import { ChatFeed } from "./chat-feed";
import { isImeEvent } from "./dom";
// One subagent's own view (hub feature `subview`; the desktop's and the phones' drill-down), opened from its row in the Background work
// strip: its head as the row says it (state, how long, harness and model, where it runs), what it was asked, its steps oldest first (what it
// said, each tool call with its state, what it reported, how it ended) and the hub's Stop while it works. `thread.sub {thread, key}` →
// `{view}` (present/panels.rs `sub_view`; null once its steps are no longer kept). Read again while it is on show: on the thread's `work`
// push and, while the subagent works, every few seconds. Model first (tested: test/sub-view.test.ts), the view below.
import { t, trs } from "./i18n";

export interface SubEntry { id: string; kind: string; text: string; label: string; tone: string; tool: { name: string; summary: string; state: string; result: string } | null }
export interface SubView {
  key: string; thread: string; title: string; state: string; live: boolean; meta: string; took: string; where: string; ask: string; outcome: string;
  act: string; value: string; label: string; more: number; entries: SubEntry[];
}

const str = (v: unknown): string => (typeof v === "string" ? v : "");

/** `thread.sub`'s answer (`{view}` or the view itself): null when the hub no longer keeps the subagent's steps. */
export function parseSubView(v: unknown): SubView | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  if ("view" in o) return parseSubView(o.view);
  if (!str(o.key)) return null;
  const entries = (Array.isArray(o.entries) ? o.entries : []).filter((e): e is Record<string, unknown> => Boolean(e) && typeof e === "object").map((e) => {
    const tool = e.tool && typeof e.tool === "object" ? e.tool as Record<string, unknown> : null;
    return { id: str(e.id), kind: str(e.kind), text: str(e.text), label: str(e.label), tone: str(e.tone),
      tool: tool ? { name: str(tool.name), summary: str(tool.summary), state: str(tool.state), result: str(tool.result) } : null };
  });
  return {
    key: str(o.key), thread: str(o.thread), title: str(o.title), state: str(o.state), live: o.live === true, meta: str(o.meta), took: str(o.took),
    where: str(o.where), ask: str(o.ask), outcome: str(o.outcome), act: str(o.act), value: str(o.value), label: str(o.label),
    more: typeof o.more === "number" ? o.more : 0, entries,
  };
}

/** The line under the title: its state and how long, then harness, type, model, steps and tokens as the hub words them. */
export function subHeadLine(v: SubView, tr: (s: string) => string = (s) => s): string {
  return [[tr(v.state), v.took].filter(Boolean).join(" "), v.meta].filter(Boolean).join(" · ");
}

/** What a step shows: who or what (a class for its look, a small label) and its words. A tool call: its name, summary and state. */
export function subEntryLine(e: SubEntry): { role: "asked" | "said" | "tool" | "note"; label: string; text: string; state: string; bad: boolean } {
  if (e.kind === "user") return { role: "asked", label: "", text: e.text, state: "", bad: false };
  if (e.kind === "tool") return { role: "tool", label: e.tool?.name || e.text, text: e.tool?.summary ?? "", state: e.tool?.state ?? "", bad: e.tool?.state === "failed" };
  if (e.kind === "note") return { role: "note", label: e.label, text: e.text, state: "", bad: e.tone === "error" };
  return { role: "said", label: "", text: e.text, state: "", bad: false };
}

/** The hub's Stop for a subagent at work, as `work.act` takes it; null once it ended. */
export function subAct(v: SubView): { thread: string; act: string; value: string } | null {
  return v.live && v.act && v.label ? { thread: v.thread, act: v.act, value: v.value } : null;
}

export class SubViewPane {
  private el: HTMLElement;
  private body = document.createElement("div");
  private feed = new ChatFeed(this.body);
  private open: { thread: string; key: string } | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;
  private live = false;
  private listening = false;
  private gen = 0;

  private onVisibility = (): void => {
    if (!this.open || !this.live) { this.stopPoll(); return; }
    if (typeof document !== "undefined" && document.hidden) {
      this.clearTimer();
    } else {
      void this.refresh();
      this.armTimer();
    }
  };

  private clearTimer(): void {
    if (this.timer) { clearInterval(this.timer); this.timer = null; }
  }

  private armTimer(): void {
    if (this.timer || (typeof document !== "undefined" && document.hidden)) return;
    this.timer = setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) { this.clearTimer(); return; }
      void this.refresh();
    }, 3000);
  }

  private startPoll(): void {
    if (!this.listening && typeof document !== "undefined" && typeof document.addEventListener === "function") {
      document.addEventListener("visibilitychange", this.onVisibility);
      this.listening = true;
    }
    this.armTimer();
  }

  private stopPoll(): void {
    this.clearTimer();
    if (this.listening && typeof document !== "undefined") {
      document.removeEventListener?.("visibilitychange", this.onVisibility);
      this.listening = false;
    }
  }

  constructor(container: HTMLElement, private fetch: (thread: string, key: string) => Promise<unknown>, private onAct: (a: { thread: string; act: string; value: string }) => Promise<void>) {
    this.el = document.createElement("section");
    this.el.className = "bp-sub bp-hidden";
    this.el.setAttribute("data-testid", "sub-view");
    this.el.setAttribute("role", "dialog");
    container.appendChild(this.el);
    this.el.addEventListener("keydown", (e) => { if (!isImeEvent(e) && e.key === "Escape") this.close(); });
  }

  show(thread: string, key: string): void {
    this.close();
    this.open = { thread, key };
    this.feed.reset();
    this.feed.observe();
    this.el.classList.remove("bp-hidden");
    this.el.replaceChildren(this.head(t("ios.sub.title", "Subagent"), ""));
    void this.refresh();
  }

  close(): void {
    this.feed.disconnect();
    this.open = null;
    this.live = false;
    this.gen++;
    this.stopPoll();
    this.el.classList.add("bp-hidden");
    this.el.replaceChildren();
  }

  /** The thread on show changed, or its work moved: another thread shuts the view, the same one reads it again. */
  moved(thread: string): void {
    if (!this.open) return;
    if (this.open.thread !== thread) this.close(); else void this.refresh();
  }

  private async refresh(): Promise<void> {
    const at = this.open; const gen = this.gen;
    if (!at) return;
    let v: SubView | null = null; let said = "";
    try { v = parseSubView(await this.fetch(at.thread, at.key)); } catch (e) { said = e instanceof Error && e.message ? trs(e.message) : ""; }
    if (gen !== this.gen) return;
    this.live = Boolean(v && v.live);
    if (this.live) this.startPoll();
    else this.stopPoll();
    this.render(v, said);
  }

  private head(title: string, line: string): HTMLElement {
    const head = document.createElement("header");
    head.className = "bp-sub-head";
    const text = document.createElement("div");
    text.className = "bp-sub-head-text";
    const h = document.createElement("div");
    h.className = "bp-sub-title";
    h.setAttribute("data-testid", "sub-title");
    h.textContent = title;
    text.appendChild(h);
    if (line) { const l = document.createElement("div"); l.className = "bp-sub-line"; l.setAttribute("data-testid", "sub-state"); l.textContent = line; text.appendChild(l); }
    const close = document.createElement("button");
    close.type = "button";
    close.className = "bp-btn bp-btn-ghost bp-sub-close";
    close.setAttribute("data-testid", "sub-close");
    close.textContent = t("common.close", "Close");
    close.addEventListener("click", () => this.close());
    head.append(text, close);
    return head;
  }

  private render(v: SubView | null, said: string): void {
    const keepScroll = this.el.querySelector(".bp-sub-body")?.scrollTop ?? -1;
    if (!v) {
      const gone = document.createElement("div");
      gone.className = "bp-sub-note";
      gone.setAttribute("data-testid", "sub-gone");
      gone.textContent = said || t("android.sub.gone", "This subagent's steps are no longer kept.");
      this.el.replaceChildren(this.head(t("ios.sub.title", "Subagent"), ""), gone);
      return;
    }
    const head = this.head(v.title || t("ios.sub.title", "Subagent"), subHeadLine(v, trs));
    const act = subAct(v);
    if (act) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "bp-btn bp-btn-ghost";
      b.setAttribute("data-testid", "sub-act");
      b.textContent = trs(v.label);
      b.addEventListener("click", () => { b.disabled = true; this.onAct(act).then(() => this.refresh(), () => this.refresh()); });
      head.insertBefore(b, head.lastChild);
    }
    const body = this.body;
    body.replaceChildren();
    body.className = "bp-sub-body";
    if (v.where) { const w = document.createElement("div"); w.className = "bp-sub-where"; w.textContent = trs(v.where); body.appendChild(w); }
    if (v.more > 0) { const m = document.createElement("div"); m.className = "bp-sub-note"; m.textContent = t("android.sub.more", "{n} earlier steps not shown", { n: v.more }); body.appendChild(m); }
    if (!v.entries.length) { const n = document.createElement("div"); n.className = "bp-sub-note"; n.textContent = t("android.sub.none", "No steps reported yet."); body.appendChild(n); }
    for (const e of v.entries) {
      const l = subEntryLine(e);
      const row = document.createElement("div");
      row.className = `bp-sub-entry bp-sub-${l.role}` + (l.bad ? " bp-sub-bad" : "");
      row.setAttribute("data-testid", `sub-entry-${l.role}`);
      const label = l.role === "asked" ? t("android.sub.asked", "Asked") : l.role === "note" ? trs(l.label) : l.label;
      if (label) { const s = document.createElement("span"); s.className = "bp-sub-label"; s.textContent = label; row.appendChild(s); }
      const text = document.createElement("span");
      text.className = "bp-sub-text";
      text.textContent = l.text;
      row.appendChild(text);
      if (l.state) { const s = document.createElement("span"); s.className = "bp-sub-state"; s.textContent = trs(l.state); row.appendChild(s); }
      body.appendChild(row);
    }
    this.el.replaceChildren(head, body, this.feed.bar);
    this.feed.update(v.entries);
    if (this.feed.pinned) this.feed.end();
    else body.scrollTop = Math.max(0, keepScroll);
  }
}
