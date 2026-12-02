// Thread timeline matching GPUI native-chat.png:
// Bottom-anchored conversation, right-aligned user bubble with Copy · Reply · time,
// left-aligned plain assistant reply with Finished time · Copy · Reply,
// hidden routine git/system notes, load-on-scroll pagination, asks, #1309 review bar, #1311 unanswered notice.
import { t, trs } from "./i18n";
import { renderMarkdown, type MarkdownFileLink } from "./md";
import { parseProposal, ProposalModalController } from "./proposal-modal";
import type { NoProviderNotice } from "./provider-notice";
import { CHATS, type ThreadItem } from "./sidebar";
import { splitUserModelRefs, type MessageRef } from "./user-refs";
import { DeleteAsk, entryDeletable } from "./message-delete";

export interface EntryTool { name: string; summary?: string; state?: string; }
export interface EntryAsk {
  id: string;
  state: "open" | "answered";
  question: string;
  kind?: string;
  head?: string | null;
  revise?: boolean;
  multi?: boolean;
  allowOther?: boolean;
  proposal?: unknown;
  options?: Array<{ id: string; label: string; description?: string }>;
  answered?: string;
}
export interface EntryAttachment {
  name?: string;
  mime?: string;
  path?: string;
  previewUrl?: string;
}
export interface EntryItem {
  id: string;
  h?: string;
  kind: string;
  text: string;
  label?: string;
  tone?: string;
  at: number;
  clientId?: string;
  live?: boolean;
  queued?: boolean;
  agentOnly?: boolean;
  tool?: EntryTool;
  ask?: EntryAsk;
  replyTo?: { id: string; quote: string };
  refs?: MessageRef[];
  images?: string[];
  attachments?: EntryAttachment[];
  files?: MarkdownFileLink[];
}
export interface ReviewBar { on?: boolean; text?: string; button?: string; }
export interface UnansweredNotice {
  head?: string;
  text?: string;
  since?: string;
  msgs?: number;
  buttons?: Array<{ label: string; action: string; value: string; primary?: boolean }>;
}
export interface ChatCallbacks {
  onLoadOlder: () => void;
  onAnswerAsk: (askId: string, answer: string) => void;
  onToggleReview: (nextOn: boolean) => void;
  onUnansweredAction: (action: string, value: string) => void;
  onReplyEntry: (entry: EntryItem) => void;
  /** feature `delete`: the confirmed Delete of a message (the hub's `message.delete`); absent or false from `canDeleteEntries`: no trash is drawn */
  onDeleteEntry?: (entry: EntryItem) => void;
  canDeleteEntries?: () => boolean;
  onOpenAccounts?: () => void;
  /** a reply's quote: go to the message it answers, reading older pages until it is loaded */
  onGoToEntry?: (entryId: string) => void;
  onOpenLink?: (href: string, project?: string) => void;
  onLoadImage: (entryId: string, path: string) => Promise<{ url?: string; mime?: string; data?: string } | null>;
}

const SVG_NS = "http://www.w3.org/2000/svg";

function makeTinyIcon(paths: string[]): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "12");
  svg.setAttribute("height", "12");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.8");
  svg.setAttribute("aria-hidden", "true");
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

function toMs(ts: number): number {
  return ts < 10_000_000_000 ? ts * 1000 : ts;
}

function formatTime24(ms: number): string {
  if (!ms) return "";
  const d = new Date(toMs(ms));
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}

export const FOLD_DETAIL_MAX = 4000;

/** Whether an entry is a mid-turn steer note (PR #1807 / present/thread.rs `is_steer`). */
export function isSteerEntry(entry: EntryItem): boolean {
  if (entry.kind !== "note") return false;
  if (entry.label === "steer") return true;
  return /^Steered:\s*/i.test(entry.text || "");
}

/** Whether an entry folds into a collapsible tool-call / steer drawer. */
export function isFoldableEntry(entry: EntryItem): boolean {
  return entry.kind === "tool" || entry.kind === "step" || isSteerEntry(entry);
}

/** Strip the leading "Steered: " prefix for an open steer row (matching present/thread.rs). */
export function steerBody(text: string): string {
  return (text || "").replace(/^Steered:\s*/i, "");
}

/** Bound an open fold row's detail text to `maxChars` code points (matching present/thread.rs `detail`). */
export function formatFoldDetail(text: string, maxChars = FOLD_DETAIL_MAX): string {
  const s = text || "";
  if (s.length <= maxChars) return s;
  const chars = Array.from(s);
  if (chars.length <= maxChars) return s;
  const head = chars.slice(0, maxChars).join("").trimEnd();
  const rest = chars.length - maxChars;
  return `${head}\n… (${rest} more characters)`;
}

/** Format the fold drawer header label (matching present/thread.rs `label`: tool calls, design changes, steers). */
export function formatFoldLabel(run: EntryItem[]): string {
  let calls = 0;
  let steps = 0;
  let steers = 0;
  const kinds: string[] = [];
  for (const e of run) {
    if (isSteerEntry(e)) {
      steers += 1;
    } else if (e.kind === "step") {
      steps += 1;
    } else {
      calls += 1;
      const nm = (e.tool?.name || e.label || "").trim();
      if (nm && !kinds.includes(nm) && kinds.length < 3) {
        kinds.push(nm);
      }
    }
  }
  const parts: string[] = [];
  if (calls > 0) {
    parts.push(`${calls} ${calls === 1 ? "tool call" : "tool calls"}`);
    if (kinds.length > 0) parts.push(kinds.join(", "));
  }
  if (steps > 0) {
    parts.push(`${steps} ${steps === 1 ? "design change" : "design changes"}`);
  }
  if (steers > 0) {
    parts.push(`${steers} ${steers === 1 ? "steer" : "steers"}`);
  }
  return parts.join(" · ");
}

function formatDuration(deltaMs: number): string {
  if (!Number.isFinite(deltaMs) || deltaMs <= 0 || deltaMs > 3600_000) return "";
  const secs = Math.max(1, Math.round(deltaMs / 1000));
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return s > 0 ? `${m}m ${s}s` : `${m}m`;
}

function renderUserBody(text: string, refs?: MessageRef[]): DocumentFragment {
  const frag = document.createDocumentFragment();
  const segs = splitUserModelRefs(text, refs);
  const modelLbl = t("native.thread.model", "Model").toLowerCase();
  for (const seg of segs) {
    if (seg.kind === "text") {
      frag.appendChild(document.createTextNode(seg.text));
      continue;
    }
    const chip = document.createElement("span");
    chip.className = "bp-ref-chip bp-ref-model";
    chip.title = seg.word;
    chip.setAttribute("data-ref-word", seg.word);

    const sigil = document.createElement("span");
    sigil.className = "bp-ref-sigil";
    sigil.textContent = "&";

    const label = document.createElement("span");
    label.className = "bp-ref-label";
    label.textContent = seg.label;

    const kind = document.createElement("span");
    kind.className = "bp-ref-kind";
    kind.textContent = modelLbl;

    chip.append(sigil, label, kind);
    frag.appendChild(chip);
  }
  return frag;
}

function attachTimelineCopyHandler(scrollEl: HTMLElement): void {
  scrollEl.addEventListener("copy", (e) => {
    const sel = typeof window !== "undefined" ? window.getSelection() : null;
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return;
    const range = sel.getRangeAt(0);
    if (!scrollEl.contains(range.commonAncestorContainer)) return;
    const ancestor = range.commonAncestorContainer;
    const el = ancestor.nodeType === Node.ELEMENT_NODE ? (ancestor as Element) : ancestor.parentElement;
    const singleChip = el?.closest(".bp-ref-chip[data-ref-word]");
    const singleWord = singleChip?.getAttribute("data-ref-word");
    let textOut: string;
    if (singleWord) {
      textOut = singleWord;
    } else {
      const frag = range.cloneContents();
      const chips = frag.querySelectorAll(".bp-ref-chip[data-ref-word]");
      const noCopy = frag.querySelectorAll("[data-bp-no-copy]");
      if (chips.length === 0 && noCopy.length === 0) return;
      for (const el of noCopy) {
        el.remove();
      }
      for (const chip of chips) {
        const raw = chip.getAttribute("data-ref-word") || chip.textContent || "";
        chip.replaceWith(document.createTextNode(raw));
      }
      const entries = frag.querySelectorAll(".bp-entry");
      for (let i = 1; i < entries.length; i++) {
        entries[i].before(document.createTextNode("\n"));
      }
      textOut = frag.textContent ?? "";
    }
    if (e.clipboardData) {
      e.preventDefault();
      e.clipboardData.setData("text/plain", textOut);
    }
  });
}

function isHiddenSystemNote(e: EntryItem): boolean {
  if (e.agentOnly) return true;
  // Match desktop GPUI: routine git snapshot/repo-init notes are not drawn in the chat timeline.
  if (e.kind === "note") {
    const txt = (e.text || "").trim();
    if (
      txt.startsWith("Made this folder a git repository") ||
      txt.startsWith("Backplane: snapshot") ||
      txt.includes("snapshot of existing work before first use")
    ) {
      return true;
    }
  }
  return false;
}

export class ChatView {
  private bannerEl: HTMLElement;
  private scrollEl: HTMLElement;
  private listEl: HTMLElement;
  private olderBtn: HTMLButtonElement;
  private cb: ChatCallbacks;
  private thread: ThreadItem | null = null;
  private entries: EntryItem[] = [];
  private hasMore = false;
  private loadingOlder = false;
  private review: ReviewBar | null = null;
  private unanswered: UnansweredNotice | null = null;
  private noProvider: NoProviderNotice | null = null;
  private btwNote: { q: string; a: string } | null = null;
  private liveNodes = new Map<string, HTMLElement>();
  private imageCache = new Map<string, string>();
  private pinnedToBottom = true;
  private openFolds = new Set<string>();
  private planExpanded = new Set<string>();
  private planRevisingId = "";
  private planReviseDrafts = new Map<string, string>();
  private proposalModal: ProposalModalController;

  constructor(container: HTMLElement, cb: ChatCallbacks) {
    this.cb = cb;
    this.proposalModal = new ProposalModalController((askId, answer) => this.cb.onAnswerAsk(askId, answer));

    this.bannerEl = document.createElement("div");
    this.bannerEl.className = "bp-thread-banners";

    this.scrollEl = document.createElement("div");
    this.scrollEl.className = "bp-timeline-scroll";
    this.scrollEl.setAttribute("data-testid", "timeline");

    this.olderBtn = document.createElement("button");
    this.olderBtn.type = "button";
    this.olderBtn.className = "bp-older-btn bp-hidden";
    this.olderBtn.textContent = t("android.load.earlier", "Load earlier");
    this.olderBtn.setAttribute("data-testid", "load-older-btn");
    this.olderBtn.addEventListener("click", () => {
      if (!this.loadingOlder && this.hasMore) {
        this.loadingOlder = true;
        this.cb.onLoadOlder();
      }
    });

    // Load older messages automatically on scroll near top (matching desktop paging)
    // and track whether the viewport is pinned to the latest message so resizes
    // (e.g. narrow 390px layout or composer wrap) never clip the last entry under the composer.
    this.scrollEl.addEventListener("scroll", () => {
      this.pinnedToBottom = this.isNearBottom();
      if (this.hasMore && !this.loadingOlder && this.scrollEl.scrollTop < 48) {
        this.loadingOlder = true;
        this.cb.onLoadOlder();
      }
    });

    if (typeof ResizeObserver !== "undefined") {
      let lastHeight = 0;
      const ro = new ResizeObserver(() => {
        const h = this.scrollEl.clientHeight;
        if (lastHeight > 0 && h !== lastHeight && this.pinnedToBottom) {
          this.scrollToBottom();
        }
        lastHeight = h;
      });
      ro.observe(this.scrollEl);
    }

    this.listEl = document.createElement("div");
    this.listEl.className = "bp-timeline-list";

    attachTimelineCopyHandler(this.scrollEl);
    this.scrollEl.append(this.olderBtn, this.listEl);
    container.append(this.bannerEl, this.scrollEl);
  }

  private allowsRelativePaths(): boolean {
    const p = this.thread?.project ?? "";
    return Boolean(p && p !== CHATS && p !== "scratch");
  }

  public showProposalError(askId: string, msg: string): boolean {
    return this.proposalModal.setError(askId, msg);
  }

  public setLoading(thread: ThreadItem | null): void {
    this.thread = thread;
    this.entries = [];
    this.hasMore = false;
    this.loadingOlder = false;
    this.review = null;
    this.unanswered = null;
    this.btwNote = null;
    this.liveNodes.clear();
    this.openFolds.clear();
    this.planExpanded.clear();
    this.planRevisingId = "";
    this.planReviseDrafts.clear();
    this.proposalModal.sync([]);
    this.renderBanners();
    this.olderBtn.classList.add("bp-hidden");
    const el = document.createElement("div");
    el.className = "bp-empty-state";
    el.textContent = t("web.chat.loading", "Loading messages…");
    this.listEl.replaceChildren(el);
  }

  public setError(thread: ThreadItem | null, message: string, onRetry: () => void): void {
    this.thread = thread;
    this.entries = [];
    this.hasMore = false;
    this.loadingOlder = false;
    this.review = null;
    this.unanswered = null;
    this.btwNote = null;
    this.liveNodes.clear();
    this.openFolds.clear();
    this.planExpanded.clear();
    this.planRevisingId = "";
    this.planReviseDrafts.clear();
    this.proposalModal.sync([]);
    this.renderBanners();
    this.olderBtn.classList.add("bp-hidden");
    const box = document.createElement("div");
    box.className = "bp-empty-state";
    const msg = document.createElement("div");
    msg.className = "bp-bad";
    msg.textContent = message;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = t("tools.retry", "Retry");
    btn.addEventListener("click", onRetry);
    box.append(msg, btn);
    this.listEl.replaceChildren(box);
  }

  public getEntries(): EntryItem[] {
    return this.entries.slice();
  }

  public refreshLocale(): void {
    const savedScroll = this.scrollEl.scrollTop;
    this.olderBtn.textContent = t("android.load.earlier", "Load earlier");
    this.renderBanners();
    if (this.thread && this.entries.length > 0) {
      this.renderEntries(false);
    }
    this.scrollEl.scrollTop = savedScroll;
  }

  public setThread(
    thread: ThreadItem | null,
    entries: EntryItem[],
    hasMore: boolean,
    review: ReviewBar | null,
    unanswered: UnansweredNotice | null,
  ): void {
    if ((this.thread?.id ?? "") !== (thread?.id ?? "")) {
      this.planExpanded.clear();
      this.planRevisingId = "";
      this.planReviseDrafts.clear();
    }
    this.thread = thread;
    this.entries = entries.filter((e) => !isHiddenSystemNote(e));
    this.hasMore = hasMore;
    this.loadingOlder = false;
    this.review = review;
    this.unanswered = unanswered;
    this.btwNote = null;
    this.renderBanners();
    this.renderEntries(true);
  }

  public updateThreadMeta(thread: ThreadItem): void {
    if (!this.thread || this.thread.id !== thread.id) return;
    this.thread = thread;
  }

  public setReview(review: ReviewBar | null): void {
    this.review = review;
    this.renderBanners();
  }

  public setUnanswered(unanswered: UnansweredNotice | null): void {
    this.unanswered = unanswered;
    this.renderBanners();
  }

  public setNoProvider(noProvider: NoProviderNotice | null): void {
    this.noProvider = noProvider;
    this.renderBanners();
  }

  public showBtw(q: string, a: string): void {
    this.btwNote = { q, a };
    this.renderBanners();
  }

  public prependEntries(older: EntryItem[], hasMore: boolean): void {
    this.loadingOlder = false;
    const prevHeight = this.scrollEl.scrollHeight;
    const seen = new Set(this.entries.map((e) => e.id));
    const add = older.filter((e) => !isHiddenSystemNote(e) && !seen.has(e.id));
    this.entries = [...add, ...this.entries];
    this.hasMore = hasMore;
    this.renderEntries(false);
    this.scrollEl.scrollTop += this.scrollEl.scrollHeight - prevHeight;
  }

  public clearLoadingOlder(): void {
    this.loadingOlder = false;
  }

  public upsertEntry(entry: EntryItem): void {
    if (isHiddenSystemNote(entry)) return;
    const atBottom = this.isNearBottom() || (entry.kind === "user" && Boolean(entry.clientId));
    let idx = this.entries.findIndex((e) => e.id === entry.id);
    if (idx < 0 && entry.clientId) {
      idx = this.entries.findIndex((e) => e.clientId && e.clientId === entry.clientId);
    }
    if (idx >= 0) this.entries[idx] = entry;
    else this.entries.push(entry);
    this.renderEntries(atBottom);
  }

  /** Scroll to a message (a reply's quote) and flash it; false when it is not loaded. */
  public goTo(entryId: string): boolean {
    const el = this.scrollEl.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(entryId)}"]`);
    if (!el) return false;
    el.scrollIntoView({ block: "center", behavior: "smooth" });
    el.classList.remove("bp-entry-flash");
    void el.offsetWidth;
    el.classList.add("bp-entry-flash");
    window.setTimeout(() => el.classList.remove("bp-entry-flash"), 1200);
    return true;
  }

  public removeEntry(entryId: string): void {
    if (this.deleteAsk.asking === entryId) this.deleteAsk.clear();
    const next = this.entries.filter((e) => e.id !== entryId);
    if (next.length !== this.entries.length) {
      this.entries = next;
      this.renderEntries(false);
    }
  }

  public appendLiveText(entryId: string, append: string, at: number): void {
    const atBottom = this.isNearBottom();
    let entry = this.entries.find((e) => e.id === entryId);
    if (!entry) {
      entry = { id: entryId, kind: "assistant", text: append, at, live: true };
      this.entries.push(entry);
      this.renderEntries(atBottom);
      return;
    }
    entry.text += append;
    entry.live = true;
    const node = this.liveNodes.get(entryId);
    if (node) {
      node.replaceChildren(renderMarkdown(entry.text, { onOpenLink: this.cb.onOpenLink, files: entry.files, allowRelativePaths: this.allowsRelativePaths() }));
      if (atBottom) this.scrollToBottom();
    } else {
      this.renderEntries(atBottom);
    }
  }

  private isNearBottom(): boolean {
    const el = this.scrollEl;
    return el.scrollHeight - el.scrollTop - el.clientHeight < 80;
  }

  private scrollToBottom(): void {
    this.pinnedToBottom = true;
    this.scrollEl.scrollTop = this.scrollEl.scrollHeight;
  }

  private renderBanners(): void {
    const frag = document.createDocumentFragment();
    if (this.noProvider && !(this.thread?.id.includes("~"))) {
      const card = document.createElement("div");
      card.className = "bp-banner bp-no-provider";
      card.setAttribute("data-testid", "no-provider-banner");
      const body = document.createElement("div");
      body.className = "bp-no-provider-body";
      const h = document.createElement("strong");
      h.textContent = trs(this.noProvider.head);
      body.appendChild(h);
      if (this.noProvider.text) {
        const p = document.createElement("span");
        p.className = "bp-dim";
        p.textContent = trs(this.noProvider.text);
        body.appendChild(p);
      }
      const acts = document.createElement("div");
      acts.className = "bp-banner-actions";
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "primary";
      btn.setAttribute("data-testid", "no-provider-accounts-btn");
      btn.textContent = trs(this.noProvider.button);
      btn.addEventListener("click", () => this.cb.onOpenAccounts?.());
      acts.appendChild(btn);
      card.append(body, acts);
      frag.appendChild(card);
    }
    if (this.review && (this.review.text || this.review.button)) {
      const bar = document.createElement("div");
      bar.className = "bp-banner bp-review-bar";
      bar.setAttribute("data-testid", "review-bar");
      const txt = document.createElement("span");
      txt.textContent = this.review.text || t("web.chat.review.mode", "Review mode");
      bar.appendChild(txt);
      if (this.review.button) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.textContent = this.review.button;
        btn.addEventListener("click", () => this.cb.onToggleReview(!(this.review?.on ?? true)));
        bar.appendChild(btn);
      }
      frag.appendChild(bar);
    }
    if (this.unanswered && (this.unanswered.head || this.unanswered.text)) {
      const card = document.createElement("div");
      card.className = "bp-banner bp-unanswered";
      card.setAttribute("data-testid", "unanswered-notice");
      const body = document.createElement("div");
      body.className = "bp-unanswered-body";
      if (this.unanswered.head) {
        const h = document.createElement("strong");
        h.textContent = this.unanswered.head;
        body.appendChild(h);
      }
      if (this.unanswered.text) {
        const p = document.createElement("span");
        p.textContent = this.unanswered.text;
        body.appendChild(p);
      }
      card.appendChild(body);
      if (this.unanswered.buttons?.length) {
        const btns = document.createElement("div");
        btns.className = "bp-banner-actions";
        for (const b of this.unanswered.buttons) {
          const btn = document.createElement("button");
          btn.type = "button";
          if (b.primary) btn.className = "primary";
          btn.textContent = b.label;
          btn.addEventListener("click", () => this.cb.onUnansweredAction(b.action, b.value));
          btns.appendChild(btn);
        }
        card.appendChild(btns);
      }
      frag.appendChild(card);
    }
    if (this.btwNote) {
      const box = document.createElement("div");
      box.className = "bp-banner bp-btw-banner";
      const body = document.createElement("div");
      const q = document.createElement("div");
      q.className = "bp-dim";
      q.textContent = `/btw ${this.btwNote.q}`;
      const a = document.createElement("div");
      a.appendChild(renderMarkdown(this.btwNote.a, { onOpenLink: this.cb.onOpenLink, allowRelativePaths: this.allowsRelativePaths() }));
      body.append(q, a);
      const close = document.createElement("button");
      close.type = "button";
      close.className = "icon";
      close.textContent = "×";
      close.addEventListener("click", () => { this.btwNote = null; this.renderBanners(); });
      box.append(body, close);
      frag.appendChild(box);
    }
    this.bannerEl.replaceChildren(frag);
  }

  /** The message whose Delete was pressed once (message-delete.ts): Delete and Cancel show in its slot. */
  private readonly deleteAsk = new DeleteAsk();

  /** Delete under a message: a trash shown while the pointer is on the row (always laid out, so nothing moves), then Delete / Cancel in place. */
  private makeDeleteSlot(entry: EntryItem): HTMLElement | null {
    if (!this.cb.onDeleteEntry || this.cb.canDeleteEntries?.() === false || !entryDeletable(entry)) return null;
    if (this.deleteAsk.slot(entry.id) === "confirm") {
      const box = document.createElement("span");
      box.className = "bp-entry-del-ask";
      box.setAttribute("data-testid", `entry-delete-ask-${entry.id}`);
      const go = document.createElement("button");
      go.type = "button";
      go.className = "bp-entry-act bp-entry-del-go";
      go.textContent = t("common.delete", "Delete");
      go.addEventListener("click", () => {
        this.deleteAsk.clear();
        this.renderEntries(false);
        this.cb.onDeleteEntry?.(entry);
      });
      const no = document.createElement("button");
      no.type = "button";
      no.className = "bp-entry-act";
      no.textContent = t("common.cancel", "Cancel");
      no.addEventListener("click", () => {
        this.deleteAsk.clear();
        this.renderEntries(false);
      });
      box.append(go, no);
      return box;
    }
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "bp-entry-act bp-entry-del";
    const label = t("thread.msg.delete", "Delete message");
    btn.title = label;
    btn.setAttribute("aria-label", label);
    btn.setAttribute("data-testid", `entry-delete-${entry.id}`);
    btn.append(makeTinyIcon(["M3 6h18", "M8 6V4h8v2", "M19 6l-1 14H6L5 6", "M10 11v6", "M14 11v6"]));
    btn.addEventListener("click", () => {
      this.deleteAsk.press(entry.id);
      this.renderEntries(false);
    });
    return btn;
  }

  private makeEntryActions(entry: EntryItem, isUser: boolean, prevUserAt?: number): HTMLElement {
    const foot = document.createElement("div");
    foot.className = "bp-entry-foot" + (isUser ? " user" : "");

    const copyBtn = document.createElement("button");
    copyBtn.type = "button";
    copyBtn.className = "bp-entry-act";
    const copyLbl = t("common.copy", "Copy");
    const copySpan = document.createElement("span");
    copySpan.textContent = copyLbl;
    copyBtn.append(
      makeTinyIcon(["M9 9h11v11H9z", "M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"]),
      copySpan,
    );
    copyBtn.addEventListener("click", () => {
      navigator.clipboard?.writeText(entry.text || "").then(() => {
        copySpan.textContent = "✓";
        window.setTimeout(() => { copySpan.textContent = copyLbl; }, 1000);
      }).catch(() => {});
    });

    const replyBtn = document.createElement("button");
    replyBtn.type = "button";
    replyBtn.className = "bp-entry-act";
    const replySpan = document.createElement("span");
    replySpan.textContent = t("reply.action", "Reply");
    replyBtn.append(
      makeTinyIcon(["M9 17l-5-5 5-5", "M20 18v-2a4 4 0 0 0-4-4H4"]),
      replySpan,
    );
    replyBtn.addEventListener("click", () => this.cb.onReplyEntry(entry));
    // not yet on the hub (still sending, or streaming): nothing a reply could name
    const replyable = !entry.live && !entry.id.startsWith("local-") && !entry.id.startsWith("live:");

    const delEl = this.makeDeleteSlot(entry);

    const timeEl = document.createElement("span");
    timeEl.className = "bp-entry-time";
    const ts = formatTime24(entry.at);
    if (isUser) {
      timeEl.textContent = ts;
      foot.append(...(delEl ? [delEl] : []), copyBtn, ...(replyable ? [replyBtn] : []), timeEl);
    } else {
      const dur = prevUserAt && entry.at ? formatDuration(toMs(entry.at) - toMs(prevUserAt)) : "";
      const finished = ts
        ? (dur
            ? t("web.chat.finished.dur", "Finished {time} · {dur}", { time: ts, dur })
            : t("web.chat.finished", "Finished {time}", { time: ts }))
        : "";
      timeEl.textContent = entry.live ? t("web.chat.streaming", "Streaming…") : finished;
      foot.append(timeEl, copyBtn, ...(replyable ? [replyBtn] : []), ...(delEl ? [delEl] : []));
    }
    return foot;
  }

  /** Close any open inline Plan Revise drawer and return focus to its Revise trigger. */
  public closePlanRevise(): boolean {
    const prev = this.planRevisingId;
    if (!prev) return false;
    this.planRevisingId = "";
    const top = this.scrollEl.scrollTop;
    this.renderEntries(false);
    this.scrollEl.scrollTop = top;
    const revBtn = this.listEl.querySelector<HTMLButtonElement>(
      `[data-testid="ask-${CSS.escape(prev)}"] [data-testid="plan-revise"]`,
    );
    revBtn?.focus();
    return true;
  }

  private renderEntries(scrollToBottom: boolean): void {
    let savedRevise: {
      askId: string;
      start: number | null;
      end: number | null;
      dir: "forward" | "backward" | "none" | null;
    } | null = null;
    const active = typeof document !== "undefined" ? document.activeElement : null;
    if (
      active instanceof HTMLTextAreaElement &&
      active.classList.contains("bp-plan-revise-input") &&
      this.listEl.contains(active) &&
      this.planRevisingId
    ) {
      this.planReviseDrafts.set(this.planRevisingId, active.value);
      savedRevise = {
        askId: this.planRevisingId,
        start: active.selectionStart,
        end: active.selectionEnd,
        dir: active.selectionDirection,
      };
    }

    this.olderBtn.classList.toggle("bp-hidden", !this.hasMore);
    this.liveNodes.clear();
    const frag = document.createDocumentFragment();
    if (!this.thread) {
      const empty = document.createElement("div");
      empty.className = "bp-empty-state";
      empty.textContent = t("web.chat.choose", "Choose a project thread on the left to begin.");
      frag.appendChild(empty);
      this.listEl.replaceChildren(frag);
      return;
    }
    if (this.entries.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-empty-state";
      empty.textContent = t("web.chat.empty", "No messages yet. Type below to start a turn.");
      frag.appendChild(empty);
      this.listEl.replaceChildren(frag);
      return;
    }
    let lastUserAt = 0;
    for (let i = 0; i < this.entries.length; i++) {
      const entry = this.entries[i];
      if (entry.kind === "user" && entry.at) lastUserAt = entry.at;

      if (isFoldableEntry(entry)) {
        const run: EntryItem[] = [entry];
        while (i + 1 < this.entries.length && isFoldableEntry(this.entries[i + 1])) {
          run.push(this.entries[++i]);
        }
        frag.appendChild(this.renderFoldRun(run));
        continue;
      }

      const row = document.createElement("article");
      row.className = `bp-entry bp-entry-${entry.kind}` + (entry.live ? " is-live" : "");
      row.setAttribute("data-entry-id", entry.id);

      if (entry.kind === "ask" && entry.ask) {
        const ask = entry.ask;
        if (ask.state === "open" && parseProposal(ask)) {
          continue;
        }
        if (ask.kind === "plan") {
          row.appendChild(this.renderPlanAsk(ask));
          frag.appendChild(row);
          continue;
        }
        const card = document.createElement("div");
        card.className = "bp-ask-card";
        card.setAttribute("data-testid", `ask-${ask.id}`);
        if (ask.head) {
          const head = document.createElement("div");
          head.className = "bp-ask-head";
          head.textContent = trs(ask.head);
          card.appendChild(head);
        }
        const q = document.createElement("div");
        q.className = "bp-ask-q";
        q.textContent = ask.question;
        card.appendChild(q);
        if (ask.state === "open") {
          const opts = document.createElement("div");
          opts.className = "bp-ask-opts";
          const hasOptions = Boolean(ask.options && ask.options.length > 0);
          const isMulti = Boolean(ask.multi && hasOptions);
          const showOther = !hasOptions || ask.allowOther === true;
          const selected = new Set<string>();
          let otherInput: HTMLInputElement | null = null;

          if (hasOptions && ask.options) {
            for (const opt of ask.options) {
              const btn = document.createElement("button");
              btn.type = "button";
              btn.className = "bp-ask-opt-btn";
              const lbl = document.createElement("span");
              lbl.className = "bp-ask-opt-label";
              lbl.textContent = isMulti ? `○ ${opt.label}` : opt.label;
              btn.appendChild(lbl);
              if (opt.description) {
                const desc = document.createElement("span");
                desc.className = "bp-ask-opt-desc";
                desc.textContent = opt.description;
                btn.appendChild(desc);
              }
              if (isMulti) {
                btn.setAttribute("aria-pressed", "false");
                btn.addEventListener("click", () => {
                  if (selected.has(opt.id)) {
                    selected.delete(opt.id);
                    btn.classList.remove("selected");
                    btn.setAttribute("aria-pressed", "false");
                    lbl.textContent = `○ ${opt.label}`;
                  } else {
                    selected.add(opt.id);
                    btn.classList.add("selected");
                    btn.setAttribute("aria-pressed", "true");
                    lbl.textContent = `✓ ${opt.label}`;
                  }
                });
              } else {
                btn.addEventListener("click", () => this.cb.onAnswerAsk(ask.id, opt.id));
              }
              opts.appendChild(btn);
            }
          }
          if (opts.childNodes.length > 0) card.appendChild(opts);

          const submitMulti = () => {
            const parts: string[] = [];
            for (const opt of ask.options ?? []) {
              if (selected.has(opt.id)) parts.push(opt.id);
            }
            const extra = otherInput?.value.trim() ?? "";
            if (extra && !parts.includes(extra)) parts.push(extra);
            if (parts.length > 0) this.cb.onAnswerAsk(ask.id, parts.join(", "));
          };

          if (showOther || isMulti) {
            const otherRow = document.createElement("div");
            otherRow.className = "bp-ask-other";
            if (showOther) {
              const inp = document.createElement("input");
              inp.type = "text";
              inp.className = "bp-input";
              inp.placeholder = hasOptions
                ? (isMulti ? trs("Or type another answer") : trs("Or type an answer"))
                : t("web.chat.answer.placeholder", "Type answer…");
              inp.addEventListener("keydown", (e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  if (isMulti) submitMulti();
                  else if (inp.value.trim()) this.cb.onAnswerAsk(ask.id, inp.value.trim());
                }
              });
              otherInput = inp;
              otherRow.appendChild(inp);
            }
            const send = document.createElement("button");
            send.type = "button";
            send.className = "primary";
            send.textContent = isMulti ? trs("Submit") : t("web.chat.answer.btn", "Answer");
            send.addEventListener("click", () => {
              if (isMulti) submitMulti();
              else if (otherInput?.value.trim()) this.cb.onAnswerAsk(ask.id, otherInput.value.trim());
            });
            otherRow.appendChild(send);
            if (ask.kind === "input") {
              const dismiss = document.createElement("button");
              dismiss.type = "button";
              dismiss.textContent = trs("Dismiss");
              dismiss.addEventListener("click", () => this.cb.onAnswerAsk(ask.id, ""));
              otherRow.appendChild(dismiss);
            }
            card.appendChild(otherRow);
          }
        } else {
          const ans = document.createElement("div");
          ans.className = "bp-ask-answered";
          ans.textContent = t("web.chat.answered", "Answered: {answer}", { answer: ask.answered ?? "" });
          card.appendChild(ans);
        }
        row.appendChild(card);
        frag.appendChild(row);
        continue;
      }

      // Hub visibility rule: never draw an empty message bubble with no text, images, or attachments.
      const hasBody = Boolean(entry.text && entry.text.trim().length > 0);
      const hasImages = Boolean(entry.images && entry.images.length > 0);
      const hasAtts = Boolean(entry.attachments && entry.attachments.length > 0);
      if (!hasBody && !hasImages && !hasAtts && !entry.live) continue;

      if (entry.replyTo?.quote) {
        const rq = document.createElement("div");
        rq.className = "bp-reply-quote";
        rq.textContent = t("gpui.b.in.reply.to", "↩ In reply to: {quote}", { quote: entry.replyTo.quote });
        // a tap goes to the message it answers (when it is loaded)
        const to = entry.replyTo.id;
        rq.setAttribute("role", "button");
        rq.tabIndex = 0;
        rq.setAttribute("data-testid", "entry-reply-quote");
        const go = () => { if (this.cb.onGoToEntry) this.cb.onGoToEntry(to); else this.goTo(to); };
        rq.addEventListener("click", go);
        rq.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); go(); } });
        row.appendChild(rq);
      }

      if (hasBody || entry.live) {
        const body = document.createElement("div");
        body.className = "bp-entry-body";
        if (entry.kind === "user") {
          body.appendChild(renderUserBody(entry.text || "", entry.refs));
        } else {
          body.appendChild(renderMarkdown(entry.text || "", { onOpenLink: this.cb.onOpenLink, files: entry.files, allowRelativePaths: this.allowsRelativePaths() }));
        }
        if (entry.live) this.liveNodes.set(entry.id, body);
        row.appendChild(body);
      }

      if (hasAtts && entry.attachments) {
        const atts = document.createElement("div");
        atts.className = "bp-entry-images";
        for (const a of entry.attachments) {
          if (a.previewUrl) {
            const img = document.createElement("img");
            img.className = "bp-reply-img";
            img.src = a.previewUrl;
            img.alt = a.name || "attachment";
            atts.appendChild(img);
          } else if (a.path || a.name) {
            const pill = document.createElement("span");
            pill.className = "bp-tool-pill";
            pill.textContent = a.name || a.path || "image";
            atts.appendChild(pill);
          }
        }
        if (atts.childElementCount > 0) row.appendChild(atts);
      }

      if (entry.images && entry.images.length > 0) {
        const imgs = document.createElement("div");
        imgs.className = "bp-entry-images";
        for (const p of entry.images) {
          const img = document.createElement("img");
          img.className = "bp-reply-img";
          img.alt = p;
          const cacheKey = `${entry.id}|${p}`;
          const cached = this.imageCache.get(cacheKey);
          if (cached) img.src = cached;
          else {
            void this.cb.onLoadImage(entry.id, p).then((res) => {
              if (!res) return;
              const url = res.url ?? (res.mime && res.data ? `data:${res.mime};base64,${res.data}` : "");
              if (!url) return;
              this.imageCache.set(cacheKey, url);
              img.src = url;
            });
          }
          imgs.appendChild(img);
        }
        row.appendChild(imgs);
      }

      row.appendChild(this.makeEntryActions(entry, entry.kind === "user", entry.kind === "assistant" ? lastUserAt : undefined));
      frag.appendChild(row);
    }
    this.listEl.replaceChildren(frag);
    this.proposalModal.sync(
      this.entries.filter((e) => e.kind === "ask" && e.ask).map((e) => e.ask!),
    );
    if (savedRevise && this.planRevisingId === savedRevise.askId) {
      const nextInp = this.listEl.querySelector<HTMLTextAreaElement>(
        `[data-testid="ask-${CSS.escape(savedRevise.askId)}"] .bp-plan-revise-input`,
      );
      if (nextInp) {
        nextInp.focus({ preventScroll: true });
        if (savedRevise.start !== null && savedRevise.end !== null) {
          nextInp.setSelectionRange(savedRevise.start, savedRevise.end, savedRevise.dir ?? undefined);
        }
      }
    }
    if (scrollToBottom && !savedRevise) this.scrollToBottom();
  }

  private renderFoldRun(run: EntryItem[]): HTMLElement {
    const firstId = run[0]?.id || "fold";
    const isOpen = this.openFolds.has(firstId);
    const art = document.createElement("article");
    art.className = "bp-entry bp-entry-fold";
    art.setAttribute("data-entry-id", `fold:${firstId}`);

    const box = document.createElement("div");
    box.className = "bp-tool-fold";

    const headBtn = document.createElement("button");
    headBtn.type = "button";
    headBtn.className = "bp-tool-fold-head";
    headBtn.setAttribute("data-testid", `tool-fold-${firstId}`);
    headBtn.setAttribute("aria-expanded", isOpen ? "true" : "false");

    const caret = document.createElement("span");
    caret.className = "bp-tool-fold-caret";
    caret.textContent = isOpen ? "▾" : "▸";

    const lbl = document.createElement("span");
    lbl.className = "bp-tool-fold-lbl";
    lbl.textContent = formatFoldLabel(run);

    headBtn.append(caret, lbl);
    headBtn.addEventListener("click", () => {
      if (this.openFolds.has(firstId)) {
        this.openFolds.delete(firstId);
      } else {
        this.openFolds.add(firstId);
      }
      // drawn again where the reader is: opening a drawer must not jump the timeline
      const top = this.scrollEl.scrollTop;
      this.renderEntries(false);
      this.scrollEl.scrollTop = top;
    });
    box.appendChild(headBtn);

    // Lazily mount the run's full rows only when expanded (PR #1807 parity)
    if (isOpen) {
      const list = document.createElement("div");
      list.className = "bp-tool-fold-list";
      list.setAttribute("data-testid", `tool-fold-list-${firstId}`);
      for (const item of run) {
        const steer = isSteerEntry(item);
        const row = document.createElement("div");
        row.className = "bp-tool-fold-row" + (steer ? " is-steer" : "");
        row.setAttribute("data-entry-id", item.id);

        const tag = document.createElement("span");
        tag.className = "bp-tool-fold-tag";
        tag.textContent = steer
          ? "steer"
          : item.kind === "step"
            ? "step"
            : item.tool?.name || item.label || "tool";

        const rawDetail = steer
          ? steerBody(item.text || "")
          : item.kind === "step"
            ? item.label || item.text || ""
            : item.text || item.tool?.summary || "";
        const detail = document.createElement("span");
        detail.className = "bp-tool-fold-detail";
        detail.textContent = formatFoldDetail(rawDetail);

        row.append(tag, detail);
        list.appendChild(row);
      }
      box.appendChild(list);
    }

    art.appendChild(box);
    return art;
  }

  private renderPlanAsk(ask: EntryAsk): HTMLElement {
    const expanded = this.planExpanded.has(ask.id);
    const revising = ask.state === "open" && this.planRevisingId === ask.id;

    const card = document.createElement("div");
    card.className = "bp-ask-card bp-ask-plan";
    card.setAttribute("data-testid", `ask-${ask.id}`);

    const head = document.createElement("div");
    head.className = "bp-plan-head";
    const icon = makeTinyIcon([
      "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z",
      "M14 2v6h6",
      "M16 13H8",
      "M16 17H8",
      "M10 9H8",
    ]);
    icon.classList.add("bp-plan-head-ic");
    const title = document.createElement("span");
    title.className = "bp-plan-title";
    title.textContent = !ask.head || ask.head === "Proposed plan"
      ? t("ask.plan", "Proposed plan")
      : trs(ask.head);
    head.append(icon, title);

    if (ask.state === "open") {
      const badge = document.createElement("span");
      badge.className = "bp-plan-badge";
      badge.textContent = t("gpui.ask.plan.ready", "Ready for review");
      head.appendChild(badge);
    }

    const spacer = document.createElement("span");
    spacer.className = "bp-mgmt-flex1";
    head.appendChild(spacer);

    if (ask.question) {
      const copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "bp-plan-head-btn";
      const copyText = t("common.copy", "Copy");
      const copyLbl = document.createElement("span");
      copyLbl.textContent = copyText;
      copyBtn.append(
        makeTinyIcon(["M9 9h11v11H9z", "M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"]),
        copyLbl,
      );
      copyBtn.addEventListener("click", () => {
        navigator.clipboard?.writeText(ask.question).then(() => {
          copyBtn.classList.add("copied");
          copyLbl.textContent = t("web.clone.copied", "Copied");
          window.setTimeout(() => {
            copyBtn.classList.remove("copied");
            copyLbl.textContent = copyText;
          }, 1200);
        }).catch(() => {});
      });
      head.appendChild(copyBtn);
    }

    const expBtn = document.createElement("button");
    expBtn.type = "button";
    expBtn.className = "bp-plan-head-btn";
    expBtn.setAttribute("data-testid", "plan-expand");
    expBtn.textContent = expanded
      ? t("gpui.c.term.collapse", "Collapse")
      : t("gpui.c.term.expand", "Expand");
    expBtn.addEventListener("click", () => {
      if (this.planExpanded.has(ask.id)) this.planExpanded.delete(ask.id);
      else this.planExpanded.add(ask.id);
      const top = this.scrollEl.scrollTop;
      this.renderEntries(false);
      this.scrollEl.scrollTop = top;
    });
    head.appendChild(expBtn);
    card.appendChild(head);

    const body = document.createElement("div");
    body.className = "bp-plan-body" + (expanded ? " is-expanded" : "");
    body.setAttribute("data-testid", "plan-body");
    body.appendChild(renderMarkdown(ask.question || "", { onOpenLink: this.cb.onOpenLink, allowRelativePaths: this.allowsRelativePaths() }));
    card.appendChild(body);

    if (ask.state === "open") {
      const actions = document.createElement("div");
      actions.className = "bp-plan-actions";

      const implOpt = ask.options?.find((o) => o.id === "implement" || o.id.endsWith("|implement"));
      const implBtn = document.createElement("button");
      implBtn.type = "button";
      implBtn.className = "primary";
      implBtn.setAttribute("data-testid", "plan-implement");
      implBtn.textContent = implOpt?.label && implOpt.label !== "Implement"
        ? trs(implOpt.label)
        : t("approval.implement", "Implement");
      implBtn.addEventListener("click", () => {
        this.planRevisingId = "";
        this.planReviseDrafts.delete(ask.id);
        this.cb.onAnswerAsk(ask.id, implOpt?.id ?? "implement");
      });
      actions.appendChild(implBtn);

      if (ask.revise !== false) {
        const revBtn = document.createElement("button");
        revBtn.type = "button";
        revBtn.className = "bp-plan-revise-btn" + (revising ? " active" : "");
        revBtn.setAttribute("data-testid", "plan-revise");
        revBtn.append(
          makeTinyIcon([
            "M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7",
            "M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z",
          ]),
          document.createTextNode(t("gpui.ask.plan.revise", "Revise")),
        );
        revBtn.addEventListener("click", () => {
          const opening = this.planRevisingId !== ask.id;
          this.planRevisingId = opening ? ask.id : "";
          const top = this.scrollEl.scrollTop;
          this.renderEntries(false);
          this.scrollEl.scrollTop = top;
          if (opening) {
            const inp = this.listEl.querySelector<HTMLTextAreaElement>(
              `[data-testid="ask-${CSS.escape(ask.id)}"] .bp-plan-revise-input`,
            );
            inp?.focus();
          }
        });
        actions.appendChild(revBtn);
      }

      const dismissOpt = ask.options?.find((o) => o.id === "dismiss" || o.id.endsWith("|dismiss"));
      const disBtn = document.createElement("button");
      disBtn.type = "button";
      disBtn.className = "bp-plan-dismiss-btn";
      disBtn.setAttribute("data-testid", "plan-dismiss");
      disBtn.textContent = dismissOpt?.label && dismissOpt.label !== "Dismiss"
        ? trs(dismissOpt.label)
        : t("approval.dismiss", "Dismiss");
      disBtn.addEventListener("click", () => {
        this.planRevisingId = "";
        this.planReviseDrafts.delete(ask.id);
        this.cb.onAnswerAsk(ask.id, dismissOpt?.id ?? "dismiss");
      });
      actions.appendChild(disBtn);
      card.appendChild(actions);

      if (revising) {
        const drawer = document.createElement("div");
        drawer.className = "bp-plan-revise";
        drawer.setAttribute("data-testid", "plan-revise-drawer");

        const inp = document.createElement("textarea");
        inp.rows = 2;
        inp.className = "bp-input bp-plan-revise-input";
        inp.placeholder = t("gpui.ask.plan.reviseph", "What should change in the plan?");
        inp.value = this.planReviseDrafts.get(ask.id) ?? "";

        const sendBtn = document.createElement("button");
        sendBtn.type = "button";
        sendBtn.className = "bp-plan-revise-send";
        sendBtn.setAttribute("data-testid", "plan-revise-send");
        sendBtn.textContent = t("gpui.ask.plan.sendrev", "Send revision");
        sendBtn.disabled = inp.value.trim().length === 0;

        const submitRevision = () => {
          const val = inp.value.trim();
          if (!val) return;
          this.planRevisingId = "";
          this.planReviseDrafts.delete(ask.id);
          this.cb.onAnswerAsk(ask.id, `revise:${val}`);
        };
        const closeDrawer = () => {
          this.closePlanRevise();
        };

        drawer.addEventListener("keydown", (e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            closeDrawer();
          }
        });
        inp.addEventListener("input", () => {
          this.planReviseDrafts.set(ask.id, inp.value);
          sendBtn.disabled = inp.value.trim().length === 0;
        });
        inp.addEventListener("keydown", (e) => {
          if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            submitRevision();
          }
        });
        sendBtn.addEventListener("click", submitRevision);

        const cancelBtn = document.createElement("button");
        cancelBtn.type = "button";
        cancelBtn.className = "bp-btn-ghost";
        cancelBtn.textContent = t("common.cancel", "Cancel");
        cancelBtn.addEventListener("click", closeDrawer);

        drawer.append(inp, sendBtn, cancelBtn);
        card.appendChild(drawer);
      }
    } else {
      const ans = document.createElement("div");
      ans.className = "bp-ask-answered";
      ans.textContent = t("web.chat.answered", "Answered: {answer}", { answer: ask.answered ?? "" });
      card.appendChild(ans);
    }

    return card;
  }
}
