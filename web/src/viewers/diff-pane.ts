// The Diff page: one column or two, hunks staged, unstaged and discarded, and comments written on lines and sent to
// the thread's agent one at a time or as a review. Drawn from the hub's page (`viewer.review`, diff-model.ts); every
// action is a request the hub decides (`viewer.hunk`, `review.code`). All text goes in as textContent.
import type { ViewerHostApi } from "../app";
import { isImeEvent } from "../dom";
import { renderMarkdown } from "../md";
import { editorButton, openEditor } from "../editor";
import {
  actLabel, commentAnchor, effectiveMode, foldContext, headerParts, hunkOf, hunkStops, lineTarget, relocateAnchor, snapshotAnchor, splitRows, statusBadge, unplaced,
  type AnchorSnapshot, type DiffComment, type DiffFile, type DiffRow, type ReviewPage,
} from "./diff-model";

export interface PaneHandle { destroy(): void }

const MODE_KEY = "bp.diff.mode";
const CONTEXTS: [number, string][] = [[3, "3 lines"], [10, "10 lines"], [25, "25 lines"], [100000, "Whole file"]];

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className?: string, text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}
function btn(label: string, cls: string, title: string, on: (e: MouseEvent) => void): HTMLButtonElement {
  const b = el("button", cls, label);
  b.type = "button";
  if (title) b.title = title;
  b.addEventListener("click", (e) => { e.stopPropagation(); on(e); });
  return b;
}
function readMode(): string {
  try { return localStorage.getItem(MODE_KEY) === "split" ? "split" : "unified"; } catch { return "unified"; }
}
function ago(at: number): string {
  const s = Math.max(0, Math.floor(Date.now() / 1000) - at);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

interface Selection { file: string; a: number; b: number }
interface Composer { file: string; a: number; b: number; text: string; reply?: string; edit?: string; anchor?: AnchorSnapshot; gone?: boolean }

export function mountDiffPane(stage: HTMLElement, api: ViewerHostApi, threadId: string): PaneHandle {
  let alive = true;
  let page: ReviewPage | null = null;
  let scope = "thread";
  let context = 3;
  let modePref = readMode();
  let width = stage.clientWidth || 1200;
  let loading = false;
  let submitting = false;
  let sel: Selection | null = null;
  let composer: Composer | null = null;
  let confirm: string | null = null;   // "<file>\n<hunk>\n<lines>" of the Discard that waits for its Yes
  let dragging = false;
  let focus = -1;                       // the hunk the keyboard is on (index into hunkStops)
  const shut = new Set<string>();       // files folded away
  const opened = new Set<string>();     // context stretches opened: "<file>:<from>"
  const shown = new Set<string>();      // resolved comments opened
  // Per-render DOM indices so j/k focus and line-drag selection update in O(|delta|) without DOM walks.
  const rowEls = new Map<string, Map<number, HTMLElement[]>>();
  const splitAnchors = new Map<string, Map<number, { after: HTMLElement; side: "is-left" | "is-right" }>>();
  const hunkEls = new Map<number, HTMLElement>();
  let pickedRange: { file: string; lo: number; hi: number } | null = null;
  let selbarEl: HTMLElement | null = null;

  function indexRow(file: string, ri: number, ...nodes: HTMLElement[]): void {
    if (ri < 0) return;
    let byRow = rowEls.get(file);
    if (!byRow) { byRow = new Map(); rowEls.set(file, byRow); }
    const list = byRow.get(ri);
    if (list) list.push(...nodes);
    else byRow.set(ri, nodes);
  }
  function indexSplitAnchor(file: string, ri: number, after: HTMLElement, side: "is-left" | "is-right"): void {
    if (ri < 0) return;
    let byRow = splitAnchors.get(file);
    if (!byRow) { byRow = new Map(); splitAnchors.set(file, byRow); }
    byRow.set(ri, { after, side });
  }

  const root = el("div", "bp-pane bp-diff-pane");
  root.setAttribute("data-testid", "pane-diff");
  root.tabIndex = 0;
  const bar = el("div", "bp-pane-bar bp-diff-bar");
  const body = el("div", "bp-diff-body");
  body.setAttribute("data-testid", "diff-body");
  const toast = el("div", "bp-diff-toast");
  toast.setAttribute("role", "status");
  toast.hidden = true;
  root.append(bar, body, toast);
  stage.replaceChildren(root);

  let toastTimer = 0;
  function say(text: string, tone: "note" | "error" = "note", undo = false): void {
    window.clearTimeout(toastTimer);
    toast.replaceChildren(el("span", "", text));
    toast.className = `bp-diff-toast is-${tone}`;
    if (undo) toast.append(btn("Undo", "bp-diff-link", "Put the discarded lines back", () => void hunk("undo", "", "")));
    toast.hidden = false;
    toastTimer = window.setTimeout(() => { toast.hidden = true; }, undo ? 12000 : 4000);
  }

  function syncComposerAfterReload(): void {
    if (!composer || composer.edit || composer.reply || !composer.anchor) return;
    const f = page?.files.find((x) => x.name === composer!.file);
    const found = f ? relocateAnchor(f.lines, composer.anchor) : null;
    if (found) {
      composer.a = found.a;
      composer.b = found.b;
      composer.anchor = { ...composer.anchor, l0: found.l0, l1: found.l1 };
      composer.gone = false;
      sel = { file: composer.file, a: found.a, b: found.b };
    } else {
      composer.gone = true;
      sel = null;
      say("Those lines are no longer in the diff.", "error");
    }
  }

  // ---- requests ----
  let loadGen = 0;
  async function load(quiet = false): Promise<void> {
    const gen = ++loadGen;
    if (!quiet) { loading = true; renderBar(); }
    try {
      const res = await api.hub.rpc<{ review?: ReviewPage; nogit?: string }>("viewer.review", { thread: threadId, scope, context });
      if (!alive || gen !== loadGen) return;
      page = res?.review ?? null;
      if (page) { scope = page.scope; context = page.context; }
    } catch (err) {
      if (!alive || gen !== loadGen) return;
      page = null;
      body.replaceChildren(el("div", "bp-pane-empty", err instanceof Error ? err.message : String(err)));
      loading = false; renderBar();
      return;
    }
    loading = false;
    syncComposerAfterReload();
    render();
  }
  async function hunk(action: string, file: string, id: string, lines?: number[]): Promise<void> {
    const reqScope = scope;
    const reqContext = context;
    confirm = null;
    try {
      const res = await api.hub.rpc<{ review?: ReviewPage; text?: string }>("viewer.hunk", { thread: threadId, scope: reqScope, context: reqContext, action, file, hunk: id, ...(lines && lines.length ? { lines } : {}) });
      if (!alive) return;
      sel = null;
      const sameView = scope === reqScope && context === reqContext;
      if (res?.review && sameView) {
        loadGen++;
        loading = false;
        page = res.review;
        syncComposerAfterReload();
        render();
      } else {
        render();
        if (!sameView) void load(true);
      }
      say(res?.text ?? "Done", "note", action === "discard" && !!res?.review?.undo);
    } catch (err) {
      if (!alive) return;
      say(err instanceof Error ? err.message : String(err), "error");
      void load(true);
    }
  }
  async function code(params: Record<string, unknown>, done: string, refresh = true): Promise<boolean> {
    try {
      await api.hub.rpc("review.code", { thread: threadId, scope, context, ...params });
      if (!alive) return false;
      if (done) say(done);
      if (refresh) await load(true);
      return true;
    } catch (err) {
      if (alive) say(err instanceof Error ? err.message : String(err), "error");
      return false;
    }
  }
  async function submit(send: boolean): Promise<void> {
    const c = composer;
    if (submitting || !c || !c.text.trim() || !page) return;
    const text = c.text.trim();
    submitting = true;
    render();
    let ok = false;
    try {
      if (c.edit) ok = await code({ op: "edit", id: c.edit, text }, "Comment edited", false);
      else if (c.reply) ok = await code({ op: "add", parent: c.reply, text }, "Reply added", false);
      else {
        const f = page.files.find((x) => x.name === c.file);
        const at = f ? (c.anchor ? relocateAnchor(f.lines, c.anchor) : commentAnchor(f.lines, c.a, c.b)) : null;
        if (!at) {
          c.gone = true;
          say("Those lines are no longer in the diff.", "error");
          return;
        }
        ok = await code({ op: "add", file: c.file, side: at.side, l0: at.l0, l1: at.l1, text, send }, send ? "Comment sent to the agent" : "Added to your review", false);
      }
      if (ok && alive) {
        submitting = false;
        composer = null;
        sel = null;
        render();
        await load(true);
      }
    } finally {
      submitting = false;
      if (alive && !ok) render();
    }
  }

  // ---- the bar ----
  function seg(items: [string, string, string][], on: string, pick: (id: string) => void, label: string): HTMLElement {
    const g = el("div", "bp-diff-seg");
    g.setAttribute("role", "group");
    g.setAttribute("aria-label", label);
    for (const [id, text, title] of items) {
      const b = btn(text, `bp-diff-seg-btn${id === on ? " is-on" : ""}`, title, () => pick(id));
      b.setAttribute("aria-pressed", String(id === on));
      b.dataset.id = id;
      g.append(b);
    }
    return g;
  }
  function renderBar(): void {
    const left = el("div", "bp-diff-bar-side");
    const right = el("div", "bp-diff-bar-side");
    const scopes: [string, string, string][] = (page?.scopes ?? [{ id: "thread", label: "Thread", n: null }, { id: "unstaged", label: "Unstaged", n: null }, { id: "staged", label: "Staged", n: null }])
      .map((s) => [s.id, s.n ? `${s.label} ${s.n}` : s.label, s.id === "thread" ? "Everything this thread changed" : s.id === "unstaged" ? "What the files hold that the index does not" : "What the next commit takes"]);
    left.append(seg(scopes, scope, (id) => { scope = id; sel = null; composer = null; confirm = null; void load(); }, "Changes shown"));
    const sum = el("span", "bp-diff-summary", loading ? "Reading the diff…" : page?.summary ?? "");
    left.append(sum);

    if (page && page.held > 0) {
      const send = btn(`Send review · ${page.held}`, "bp-v-btn bp-diff-send", "Send the comments you have written to this thread's agent (they stay on their lines)", () => void code({ op: "send" }, page && page.held === 1 ? "Comment sent to the agent" : `Review sent to the agent: ${page?.held} comments`));
      send.setAttribute("data-testid", "diff-send-review");
      right.append(send);
    } else if (page && page.open > 0) {
      right.append(el("span", "bp-diff-chip is-open", `${page.open} with the agent`));
    }
    const eff = effectiveMode(modePref, width);
    const modes = seg([["unified", "Unified", "One column (v)"], ["split", "Split", width < 720 ? "Two columns need a wider pane" : "Two columns, old beside new (v)"]], eff, (id) => setMode(id), "Layout");
    right.append(modes);
    const ctx = el("select", "bp-v-select bp-diff-ctx");
    ctx.title = "Unchanged lines shown around each change";
    ctx.setAttribute("aria-label", "Context");
    for (const [n, label] of CONTEXTS) { const o = el("option", "", label); o.value = String(n); o.selected = n === context; ctx.append(o); }
    ctx.addEventListener("change", () => { context = Number(ctx.value) || 3; opened.clear(); void load(); });
    right.append(ctx);
    if (page && page.files.length > 1) {
      const all = page.files.every((f) => shut.has(f.name));
      right.append(btn(all ? "Expand all" : "Collapse all", "bp-v-btn", "", () => { if (all) shut.clear(); else page?.files.forEach((f) => shut.add(f.name)); render(); }));
    }
    right.append(btn("Refresh", "bp-v-btn", "Read the diff again (r)", () => void load()));
    const keys = el("div", "bp-diff-keys", "j / k change · c comment · s stage · u unstage · x discard · v one or two columns · ⇧↵ send review · esc clear");
    keys.setAttribute("data-testid", "diff-keys");
    bar.replaceChildren(left, right, keys);
  }
  function setMode(id: string): void {
    modePref = id === "split" ? "split" : "unified";
    try { localStorage.setItem(MODE_KEY, modePref); } catch { /* private mode */ }
    render();
  }

  // ---- rows ----
  function codeCell(r: DiffRow, cls: string): HTMLElement {
    const c = el("span", cls);
    if (r.g) for (const [k, text] of r.g) { const s = el("span", `t${k & 7}${k & 8 ? " w" : ""}`, text); c.append(s); }
    else c.textContent = r.t;
    if (r.t === "" && !r.g) c.append(document.createTextNode("​"));
    return c;
  }
  function rowClass(r: DiffRow): string { return r.k === 1 ? " is-add" : r.k === 2 ? " is-del" : r.k === 3 ? " is-meta" : ""; }
  function picked(f: DiffFile, ri: number): boolean {
    if (!sel || sel.file !== f.name || ri < 0) return false;
    return ri >= Math.min(sel.a, sel.b) && ri <= Math.max(sel.a, sel.b);
  }
  function gutter(f: DiffFile, ri: number, text: string, cls: string): HTMLElement {
    const g = el("span", `bp-diff-no ${cls}`, text);
    g.dataset.ri = String(ri);
    g.dataset.file = f.name;
    return g;
  }
  function openNewComposer(f: DiffFile, a: number, b: number): void {
    sel = { file: f.name, a, b };
    composer = { file: f.name, a, b, text: "", anchor: snapshotAnchor(f.lines, a, b) ?? undefined };
    render();
  }
  function plus(f: DiffFile, ri: number): HTMLElement {
    const b = btn("+", "bp-diff-plus", "Comment on this line (drag the line numbers for a range)", () => openNewComposer(f, ri, ri));
    b.setAttribute("aria-label", "Comment on this line");
    return b;
  }
  function unifiedRow(f: DiffFile, r: DiffRow, ri: number): HTMLElement {
    const row = el("div", `bp-dr${rowClass(r)}${picked(f, ri) ? " is-picked" : ""}${r.s ? " is-staged" : ""}`);
    row.dataset.ri = String(ri);
    indexRow(f.name, ri, row);
    if (r.k === 3) { row.append(el("span", "bp-diff-no"), el("span", "bp-diff-no"), el("span", "bp-diff-sign"), el("span", "bp-diff-code", r.t)); return row; }
    row.append(gutter(f, ri, r.o, "is-old"), gutter(f, ri, r.n, "is-new"), el("span", "bp-diff-sign", r.k === 1 ? "+" : r.k === 2 ? "−" : ""), codeCell(r, "bp-diff-code"), plus(f, ri));
    return row;
  }
  function splitSide(f: DiffFile, r: DiffRow | null, ri: number, side: "l" | "r"): HTMLElement[] {
    if (!r) return [el("span", "bp-diff-no is-void"), el("span", `bp-diff-code is-void${side === "r" ? " is-right" : ""}`)];
    const tone = r.k === 0 ? "" : side === "l" ? " is-del" : " is-add";
    const no = gutter(f, ri, side === "l" ? r.o : r.n, `${side === "l" ? "is-old" : "is-new"}${tone}${picked(f, ri) ? " is-picked" : ""}`);
    const c = codeCell(r, `bp-diff-code${tone}${side === "r" ? " is-right" : ""}${picked(f, ri) ? " is-picked" : ""}${r.s ? " is-staged" : ""}`);
    c.dataset.ri = String(ri);
    if (r.k !== 0 || side === "r") c.append(plus(f, ri));
    indexRow(f.name, ri, no, c);
    return [no, c];
  }

  // ---- comments ----
  function commentCard(c: DiffComment, outdated: boolean): HTMLElement {
    const card = el("div", `bp-dc is-${c.state}${outdated ? " is-outdated" : ""}`);
    card.setAttribute("data-testid", "diff-comment");
    card.dataset.id = c.id;
    const head = el("div", "bp-dc-head");
    const chip = el("span", `bp-diff-chip is-${c.state}`, c.state === "held" ? "Pending" : c.state === "open" ? "Sent" : "Resolved");
    chip.title = c.state === "held" ? "In the review you are writing: the agent has not seen it" : c.state === "open" ? "The agent has it, and gets it again with each message until it is resolved" : "Resolved";
    head.append(chip, el("span", "bp-dc-place", c.place), el("span", "bp-dc-by", `${c.by || "you"} · ${ago(c.at)}`));
    if (outdated) head.append(el("span", "bp-diff-chip is-outdated", "Outdated"));
    const acts = el("span", "bp-dc-acts");
    if (c.state === "resolved") {
      const open = shown.has(c.id);
      acts.append(btn(open ? "Hide" : "Show", "bp-diff-link", "", () => { if (open) shown.delete(c.id); else shown.add(c.id); render(); }));
      acts.append(btn("Reopen", "bp-diff-link", "", () => void code({ op: "reopen", id: c.id }, "Reopened")));
    } else {
      if (c.state === "held") {
        acts.append(btn("Send now", "bp-diff-link", "Send this one comment to the agent", () => void code({ op: "send", ids: [c.id] }, "Comment sent to the agent")));
        acts.append(btn("Edit", "bp-diff-link", "", () => { composer = { file: c.file, a: -1, b: -1, text: c.text, edit: c.id }; render(); }));
      }
      acts.append(btn("Reply", "bp-diff-link", "", () => { composer = { file: c.file, a: -1, b: -1, text: "", reply: c.id }; render(); }));
      acts.append(btn("Resolve", "bp-diff-link", "", () => void code({ op: "resolve", id: c.id }, "Resolved")));
      acts.append(btn("Delete", "bp-diff-link is-bad", "", () => void code({ op: "drop", id: c.id }, "Comment deleted")));
    }
    head.append(acts);
    card.append(head);
    if (c.state === "resolved" && !shown.has(c.id)) return card;
    if (outdated && c.snip) card.append(el("pre", "bp-dc-snip", c.snip));
    if (composer?.edit === c.id) card.append(composerBox());
    else { const md = el("div", "bp-dc-text bp-md"); md.append(renderMarkdown(c.text)); card.append(md); }
    for (const r of c.replies) {
      const rep = el("div", "bp-dc-reply");
      rep.append(el("span", "bp-dc-by", `${r.by || "you"} · ${ago(r.at)}`));
      const md = el("div", "bp-dc-text bp-md"); md.append(renderMarkdown(r.text)); rep.append(md);
      card.append(rep);
    }
    if (composer?.reply === c.id) card.append(composerBox());
    return card;
  }
  function composerBox(): HTMLElement {
    const c = composer as Composer;
    const box = el("div", "bp-dc-compose");
    box.setAttribute("data-testid", "diff-composer");
    const ta = el("textarea", "bp-dc-input");
    ta.rows = 3;
    ta.value = c.text;
    ta.placeholder = c.reply ? "Reply…" : c.edit ? "Edit the comment…" : "Leave a comment for the agent. Markdown works.";
    ta.addEventListener("input", () => { c.text = ta.value; primary.disabled = !ta.value.trim(); if (now) now.disabled = primary.disabled; });
    ta.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (isImeEvent(e)) return;
      if (e.key === "Escape") { composer = null; render(); root.focus(); }
      else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); void submit(e.shiftKey && !c.reply && !c.edit); }
    });
    const row = el("div", "bp-dc-compose-row");
    const plain = !c.reply && !c.edit;
    row.append(el("span", "bp-dc-hint", plain ? "⌘↵ add to review · ⌘⇧↵ send now · esc" : "⌘↵ save · esc"));
    const cancel = btn("Cancel", "bp-v-btn", "", () => { composer = null; render(); });
    const now = plain ? btn("Send now", "bp-v-btn", "Send this one comment to the agent at once", () => void submit(true)) : null;
    const primary = btn(c.edit ? "Save" : c.reply ? "Reply" : (page?.held ?? 0) > 0 ? "Add to review" : "Start a review", "bp-v-btn is-primary", plain ? "Keep it with your other comments and send them together" : "", () => void submit(false));
    cancel.disabled = submitting;
    primary.disabled = submitting || !c.text.trim();
    if (now) { now.disabled = primary.disabled; now.setAttribute("data-testid", "diff-send-now"); }
    primary.setAttribute("data-testid", "diff-add-review");
    row.append(cancel); if (now) row.append(now); row.append(primary);
    if (c.gone) box.append(el("div", "bp-diff-note", "Those lines are no longer in the diff. Your text is kept below."));
    box.append(ta, row);
    queueMicrotask(() => { if (ta.isConnected && document.activeElement !== ta) { ta.focus(); ta.setSelectionRange(ta.value.length, ta.value.length); } });
    return box;
  }
  /** What sits under row `ri`: its comments, the selection's actions, the composer. */
  function under(f: DiffFile, r: DiffRow, ri: number): HTMLElement | null {
    const items: HTMLElement[] = [];
    for (const id of r.c ?? []) { const c = page?.comments.find((x) => x.id === id); if (c) items.push(commentCard(c, false)); }
    const last = sel && sel.file === f.name ? Math.max(sel.a, sel.b) : -1;
    if (last === ri && sel) {
      if (composer && !composer.gone && !composer.reply && !composer.edit && composer.file === f.name) items.push(composerBox());
      else if (!composer) items.push(selectionBar(f));
    }
    if (items.length === 0) return null;
    const wrap = el("div", "bp-diff-under");
    wrap.append(...items);
    return wrap;
  }
  function selectionBar(f: DiffFile): HTMLElement {
    const s = sel as Selection;
    const barEl = el("div", "bp-diff-selbar");
    barEl.setAttribute("data-testid", "diff-selection");
    const at = commentAnchor(f.lines, s.a, s.b);
    const n = Math.abs(s.a - s.b) + 1;
    barEl.append(el("span", "bp-dc-place", at ? `${f.name}:${at.l0 === at.l1 ? at.l1 : `${at.l0}-${at.l1}`}${at.side === "old" ? " (old)" : ""}` : `${n} rows`));
    if (at) barEl.append(btn("Comment", "bp-v-btn is-primary", "Comment on these lines (c)", () => openNewComposer(f, s.a, s.b)));
    const t = lineTarget(f.lines, s.a, s.b);
    if (t) for (const a of t.acts) {
      const key = `${f.name}\n${t.hunk}\n${t.lines.join(",")}`;
      if (a === "discard" && confirm === key) {
        barEl.append(el("span", "bp-diff-ask", scope === "thread" ? "Discard these lines? They go back to how the thread began." : "Discard these lines? The file on disk loses them."));
        barEl.append(btn(actLabel("discard", scope), "bp-v-btn is-danger", "", () => void hunk("discard", f.name, t.hunk, t.lines)));
        barEl.append(btn("Cancel", "bp-v-btn", "", () => { confirm = null; render(); }));
      } else {
        barEl.append(btn(actLabel(a, scope, "lines"), `bp-v-btn${a === "discard" ? " is-danger-quiet" : ""}`, "", () => { if (a === "discard") { confirm = key; render(); } else void hunk(a, f.name, t.hunk, t.lines); }));
      }
    }
    barEl.append(btn("✕", "bp-diff-link", "Clear the selection (esc)", () => { sel = null; confirm = null; render(); }));
    selbarEl = barEl;
    return barEl;
  }

  // ---- a file ----
  function hunkHead(f: DiffFile, r: DiffRow, stop: number): HTMLElement {
    const h = el("div", `bp-dh${stop === focus ? " is-focus" : ""}`);
    h.setAttribute("data-testid", "diff-hunk");
    h.dataset.stop = String(stop);
    if (stop >= 0) hunkEls.set(stop, h);
    const parts = headerParts(r.t);
    h.append(el("span", "bp-dh-range", parts.range), el("span", "bp-dh-ctx", parts.context));
    if (r.st === "all") h.append(el("span", "bp-diff-chip is-staged", "Staged"));
    else if (r.st === "some") h.append(el("span", "bp-diff-chip is-staged", "Partly staged"));
    const acts = el("span", "bp-dh-acts");
    const key = `${f.name}\n${r.h ?? ""}\n`;
    if (confirm === key) {
      acts.append(el("span", "bp-diff-ask", scope === "thread" ? "Discard this change? It goes back to how the thread began." : "Discard this change? The file on disk loses it."));
      acts.append(btn(actLabel("discard", scope), "bp-v-btn is-danger", "", () => void hunk("discard", f.name, r.h ?? "")));
      acts.append(btn("Cancel", "bp-v-btn", "", () => { confirm = null; render(); }));
    } else for (const a of r.a ?? []) {
      const b = btn(actLabel(a, scope), `bp-v-btn${a === "discard" ? " is-danger-quiet" : ""}`, a === "stage" ? "Stage this change (s)" : a === "unstage" ? "Unstage this change (u)" : "Asks first (x)", () => { if (a === "discard") { confirm = key; render(); } else void hunk(a, f.name, r.h ?? ""); });
      b.dataset.act = a;
      acts.append(b);
    }
    h.append(acts);
    return h;
  }
  function fileBlock(f: DiffFile, fi: number, stops: [number, number][], mode: "split" | "unified"): HTMLElement {
    const block = el("section", `bp-diff-file${shut.has(f.name) ? " is-shut" : ""}`);
    block.setAttribute("data-testid", "diff-file");
    block.dataset.file = f.name;
    const head = el("header", "bp-diff-file-head");
    const badge = statusBadge(f.status);
    const tog = btn(shut.has(f.name) ? "▸" : "▾", "bp-diff-tog", shut.has(f.name) ? "Show this file" : "Hide this file", () => { if (shut.has(f.name)) shut.delete(f.name); else shut.add(f.name); render(); });
    head.append(tog, el("span", `bp-diff-status is-${badge.tone}`, badge.letter));
    const name = el("span", "bp-diff-name");
    const cut = f.name.lastIndexOf("/");
    if (cut >= 0) name.append(el("span", "bp-diff-dir", f.name.slice(0, cut + 1)));
    name.append(el("span", "bp-diff-base", f.name.slice(cut + 1)));
    if (f.from) name.append(el("span", "bp-diff-from", ` ← ${f.from}`));
    name.title = f.name;
    head.append(name, el("span", "bp-diff-add", `+${f.add}`), el("span", "bp-diff-del", `−${f.del}`));
    if (f.st === "all") head.append(el("span", "bp-diff-chip is-staged", "Staged"));
    else if (f.st === "some") head.append(el("span", "bp-diff-chip is-staged", "Partly staged"));
    const n = (page?.comments ?? []).filter((c) => c.file === f.name && c.state !== "resolved").length;
    if (n > 0) head.append(el("span", "bp-diff-chip is-open", `${n} comment${n === 1 ? "" : "s"}`));
    const acts = el("span", "bp-dh-acts");
    const key = `${f.name}\n\n`;
    if (confirm === key) {
      acts.append(el("span", "bp-diff-ask", scope === "thread" ? `Discard every change in ${f.name.slice(cut + 1)}? It goes back to how the thread began.` : `Discard every unstaged change in ${f.name.slice(cut + 1)}?`));
      acts.append(btn(actLabel("discard", scope, "file"), "bp-v-btn is-danger", "", () => void hunk("discard", f.name, "")));
      acts.append(btn("Cancel", "bp-v-btn", "", () => { confirm = null; render(); }));
    } else for (const a of f.acts) acts.append(btn(actLabel(a, scope, "file"), `bp-v-btn${a === "discard" ? " is-danger-quiet" : ""}`, "", () => { if (a === "discard") { confirm = key; render(); } else void hunk(a, f.name, ""); }));
    // the file in the person's editor, at its first changed line (a deleted file has none to open)
    if (f.status !== "deleted" && !f.binary) {
      const at = f.lines.find((r) => r.k === 1 && r.n) ?? f.lines.find((r) => r.k === 2 && r.o);
      const line = Math.max(1, Number(at ? at.n || at.o : 1) || 1);
      const open = editorButton(() => void openEditor(api.hub, threadId, f.name, line), true);
      open.title += ` · ${f.name}:${line}`; open.setAttribute("aria-label", open.title); open.setAttribute("data-testid", "diff-open-editor");
      acts.append(open);
    }
    head.append(acts);
    block.append(head);
    if (shut.has(f.name)) return block;

    const stale = page ? unplaced(page, f.name) : [];
    if (stale.length) { const o = el("div", "bp-diff-under is-stale"); o.append(...stale.map((c) => commentCard(c, true))); block.append(o); }
    if (f.binary) { block.append(el("div", "bp-diff-note", "Binary file: no lines to show.")); return block; }
    if (f.lines.length === 0) { block.append(el("div", "bp-diff-note", f.status === "renamed" ? "Moved, with no change to its lines." : "No lines changed (its mode did).")); return block; }

    const rows = el("div", `bp-diff-rows is-${mode}`);
    const folds = foldContext(f.lines).filter((x) => !opened.has(`${f.name}:${x.from}`));
    const foldAt = new Map<number, number>(folds.map((x) => [x.from, x.to]));
    let fk = 0;
    const hidden = (ri: number) => {
      while (fk < folds.length && folds[fk].to < ri) fk++;
      return fk < folds.length && ri >= folds[fk].from;
    };
    const foldRow = (from: number, to: number) => {
      const b = btn(`⋯ ${to - from + 1} unchanged lines`, "bp-diff-fold", "Show these lines", () => { opened.add(`${f.name}:${from}`); render(); });
      return b;
    };
    const stopByRow = new Map<number, number>();
    for (let si = 0; si < stops.length; si++) if (stops[si][0] === fi) stopByRow.set(stops[si][1], si);
    const stopOf = (ri: number) => stopByRow.get(ri) ?? -1;
    if (mode === "unified") {
      f.lines.forEach((r, ri) => {
        if (foldAt.has(ri)) rows.append(foldRow(ri, foldAt.get(ri) as number));
        if (hidden(ri)) return;
        if (r.k === 4) { rows.append(hunkHead(f, r, stopOf(ri))); return; }
        rows.append(unifiedRow(f, r, ri));
        const u = under(f, r, ri);
        if (u) rows.append(u);
      });
    } else {
      for (const s of splitRows(f.lines)) {
        const first = s.li >= 0 ? s.li : s.ri;
        if (foldAt.has(first)) rows.append(foldRow(first, foldAt.get(first) as number));
        if (hidden(first)) continue;
        if (s.full) {
          if (s.full.k === 4) rows.append(hunkHead(f, s.full, stopOf(s.li)));
          else rows.append(el("div", "bp-diff-wide is-meta", s.full.t));
          continue;
        }
        const leftEls = splitSide(f, s.left, s.li, "l");
        const rightEls = splitSide(f, s.right, s.ri, "r");
        rows.append(...leftEls, ...rightEls);
        const afterEl = rightEls[rightEls.length - 1];
        if (s.left && s.li !== s.ri) indexSplitAnchor(f.name, s.li, afterEl, "is-left");
        if (s.right) indexSplitAnchor(f.name, s.ri, afterEl, "is-right");
        // a comment sits under the column it was written on (context is one row on both sides: its comments are on new lines)
        const l = s.left && s.li !== s.ri ? under(f, s.left, s.li) : null, r = s.right ? under(f, s.right, s.ri) : null;
        if (l) { l.classList.add("is-left"); rows.append(l); }
        if (r) { r.classList.add("is-right"); rows.append(r); }
      }
    }
    block.append(rows);
    return block;
  }

  // ---- the page ----
  function render(): void {
    renderBar();
    if (!page) return;
    rowEls.clear();
    splitAnchors.clear();
    hunkEls.clear();
    selbarEl = null;
    pickedRange = sel ? { file: sel.file, lo: Math.min(sel.a, sel.b), hi: Math.max(sel.a, sel.b) } : null;
    const top = body.scrollTop;
    const mode = effectiveMode(modePref, width);
    const frag = document.createDocumentFragment();
    const loose = unplaced(page, null);
    if (loose.length) {
      const o = el("div", "bp-diff-under is-stale");
      o.append(el("div", "bp-diff-note", "Comments on files that are no longer in this diff"), ...loose.map((c) => commentCard(c, true)));
      frag.append(o);
    }
    if (page.files.length === 0) {
      const empty = el("div", "bp-pane-empty is-centered bp-diff-empty", page.summary);
      frag.append(empty);
    }
    const stops = hunkStops(page.files);
    if (focus >= stops.length) focus = stops.length - 1;
    page.files.forEach((f, fi) => frag.append(fileBlock(f, fi, stops, mode)));
    if (composer?.gone) {
      const wrap = el("div", "bp-diff-under is-stale");
      wrap.append(composerBox());
      frag.prepend(wrap);
    }
    if (page.more) frag.append(el("div", "bp-diff-note", `${page.more} more changed files are not shown here.`));
    body.replaceChildren(frag);
    body.scrollTop = top;
  }

  // ---- picking lines: click a number, drag over numbers, shift-click to extend ----
  function gutterOf(t: EventTarget | null): { file: string; ri: number } | null {
    const g = (t as HTMLElement | null)?.closest?.(".bp-diff-no") as HTMLElement | null;
    if (!g || g.dataset.ri === undefined || !g.dataset.file) return null;
    return { file: g.dataset.file, ri: Number(g.dataset.ri) };
  }
  function setPicked(byRow: Map<number, HTMLElement[]> | undefined, from: number, to: number, on: boolean): void {
    if (!byRow || from > to) return;
    for (let ri = from; ri <= to; ri++) {
      const nodes = byRow.get(ri);
      if (!nodes) continue;
      for (const node of nodes) {
        if (on) node.classList.add("is-picked");
        else node.classList.remove("is-picked");
      }
    }
  }
  function syncPicked(fileName: string, lo: number, hi: number): boolean {
    const byRow = rowEls.get(fileName);
    if (!byRow) return false;
    const isSplit = effectiveMode(modePref, width) === "split";
    const unifiedAnchor = !isSplit ? byRow.get(hi)?.[0] : undefined;
    const splitAnchor = isSplit ? splitAnchors.get(fileName)?.get(hi) : undefined;
    if (!composer && page && (isSplit ? !splitAnchor : !unifiedAnchor)) return false;

    const prev = pickedRange;
    if (!prev) {
      setPicked(byRow, lo, hi, true);
    } else if (prev.file !== fileName) {
      setPicked(rowEls.get(prev.file), prev.lo, prev.hi, false);
      setPicked(byRow, lo, hi, true);
    } else {
      setPicked(byRow, prev.lo, Math.min(prev.hi, lo - 1), false);
      setPicked(byRow, Math.max(prev.lo, hi + 1), prev.hi, false);
      setPicked(byRow, lo, Math.min(hi, prev.lo - 1), true);
      setPicked(byRow, Math.max(lo, prev.hi + 1), hi, true);
    }
    pickedRange = { file: fileName, lo, hi };

    if (selbarEl) {
      const wrap = selbarEl.parentElement;
      selbarEl.remove();
      if (wrap?.classList.contains("bp-diff-under") && wrap.childElementCount === 0) wrap.remove();
      selbarEl = null;
    }
    if (!composer && page) {
      const f = page.files.find((x) => x.name === fileName);
      if (f) {
        if (!isSplit && unifiedAnchor) {
          const next = unifiedAnchor.nextElementSibling as HTMLElement | null;
          if (next?.classList.contains("bp-diff-under")) next.append(selectionBar(f));
          else {
            const wrap = el("div", "bp-diff-under");
            wrap.append(selectionBar(f));
            unifiedAnchor.after(wrap);
          }
        } else if (isSplit && splitAnchor) {
          let prevEl = splitAnchor.after;
          let next = prevEl.nextElementSibling as HTMLElement | null;
          if (splitAnchor.side === "is-right" && next?.classList.contains("bp-diff-under") && next.classList.contains("is-left")) {
            prevEl = next;
            next = next.nextElementSibling as HTMLElement | null;
          }
          if (next?.classList.contains("bp-diff-under") && next.classList.contains(splitAnchor.side)) {
            next.append(selectionBar(f));
          } else {
            const wrap = el("div", "bp-diff-under");
            wrap.classList.add(splitAnchor.side);
            wrap.append(selectionBar(f));
            prevEl.after(wrap);
          }
        }
      }
    }
    return true;
  }
  body.addEventListener("mousedown", (e) => {
    const g = gutterOf(e.target);
    if (!g || e.button !== 0 || g.ri < 0) return;
    e.preventDefault();
    const hadModal = composer !== null || confirm !== null;
    if (e.shiftKey && sel && sel.file === g.file) sel = { file: g.file, a: sel.a, b: g.ri };
    else sel = { file: g.file, a: g.ri, b: g.ri };
    composer = null; confirm = null; dragging = true;
    if (hadModal || !syncPicked(sel.file, Math.min(sel.a, sel.b), Math.max(sel.a, sel.b))) render();
  });
  body.addEventListener("mouseover", (e) => {
    if (!dragging || !sel) return;
    const g = gutterOf(e.target) ?? (() => { const r = (e.target as HTMLElement).closest?.("[data-ri]") as HTMLElement | null; const f = r?.closest(".bp-diff-file"); return r && f ? { file: sel!.file, ri: Number(r.dataset.ri) } : null; })();
    if (!g || g.file !== sel.file || g.ri < 0 || g.ri === sel.b) return;
    // a selection stays inside one hunk's rows of one file
    const f = page?.files.find((x) => x.name === sel!.file);
    if (!f || f.lines[g.ri]?.k === 4 || hunkOf(f.lines, g.ri) !== hunkOf(f.lines, sel.a)) return;
    sel = { ...sel, b: g.ri };
    if (!syncPicked(sel.file, Math.min(sel.a, sel.b), Math.max(sel.a, sel.b))) render();
  });
  const endDrag = () => { dragging = false; };
  window.addEventListener("mouseup", endDrag);

  // ---- keys ----
  function step(d: number): void {
    if (!page) return;
    const stops = hunkStops(page.files);
    if (stops.length === 0) return;
    const prevFocus = focus;
    focus = Math.max(0, Math.min(stops.length - 1, focus + d));
    const [fi] = stops[focus];
    if (shut.has(page.files[fi].name)) {
      shut.delete(page.files[fi].name);
      render();
    } else if (focus !== prevFocus) {
      hunkEls.get(prevFocus)?.classList.remove("is-focus");
      hunkEls.get(focus)?.classList.add("is-focus");
    }
    hunkEls.get(focus)?.scrollIntoView({ block: "center" });
  }
  function focused(): { f: DiffFile; r: DiffRow; ri: number } | null {
    if (!page || focus < 0) return null;
    const stop = hunkStops(page.files)[focus];
    if (!stop) return null;
    const f = page.files[stop[0]];
    return { f, r: f.lines[stop[1]], ri: stop[1] };
  }
  root.addEventListener("keydown", (e) => {
    if (isImeEvent(e) || e.metaKey || e.ctrlKey || e.altKey || (e.target as HTMLElement).closest("textarea, select, input")) return;
    const at = focused();
    switch (e.key) {
      case "j": case "ArrowDown": if (e.key === "j" || e.shiftKey) { step(1); e.preventDefault(); } break;
      case "k": case "ArrowUp": if (e.key === "k" || e.shiftKey) { step(-1); e.preventDefault(); } break;
      case "v": setMode(effectiveMode(modePref, width) === "split" ? "unified" : "split"); break;
      case "r": void load(); break;
      case "s": if (at?.r.a?.includes("stage")) void hunk("stage", at.f.name, at.r.h ?? ""); break;
      case "u": if (at?.r.a?.includes("unstage")) void hunk("unstage", at.f.name, at.r.h ?? ""); break;
      case "x": if (at?.r.a?.includes("discard")) { confirm = `${at.f.name}\n${at.r.h ?? ""}\n`; render(); } break;
      case "c": {
        if (sel) {
          const f = page?.files.find((x) => x.name === sel!.file);
          if (f) openNewComposer(f, sel.a, sel.b);
          e.preventDefault(); break;
        }
        if (!at) break;
        // the hunk's first changed line
        const first = at.f.lines.findIndex((r, i) => i > at.ri && (r.k === 1 || r.k === 2));
        if (first > 0) { openNewComposer(at.f, first, first); e.preventDefault(); }
        break;
      }
      case "Enter": if (e.shiftKey && page && page.held > 0) void code({ op: "send" }, "Review sent to the agent"); break;
      case "Escape": if (sel || confirm || composer) { sel = null; confirm = null; composer = null; render(); } break;
    }
  });

  const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => {
    const w = root.clientWidth;
    if (!w || w === width) return;
    const before = effectiveMode(modePref, width);
    width = w;
    if (page && effectiveMode(modePref, width) !== before) render(); else renderBar();
  }) : null;
  ro?.observe(root);
  const onFocus = () => { if (alive && !composer && !dragging && document.visibilityState === "visible") void load(true); };
  window.addEventListener("focus", onFocus);

  void load();
  return {
    destroy() {
      alive = false;
      ro?.disconnect();
      window.clearTimeout(toastTimer);
      window.removeEventListener("mouseup", endDrag);
      window.removeEventListener("focus", onFocus);
    },
  };
}
