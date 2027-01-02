import { copyText } from "./copy-text";
import { selectionText } from "./selection-text";
import { ChatFeed } from "./chat-feed";
import { isImeEvent, pathIcon } from "./dom";
import { mediaCopyButton } from "./media-copy";
import { originalPicture, showSmallPicture } from "./small-picture";
import { editorButton } from "./editor";
// Thread timeline matching GPUI native-chat.png:
// Bottom-anchored conversation, right-aligned user bubble with Copy · Reply · time,
// left-aligned plain assistant reply with Finished time · Copy · Reply,
// hidden routine git/system notes, load-on-scroll pagination, asks, #1309 review bar, #1311 unanswered notice.
import { Pictures } from "./picture-again";
import { ImageUrlCache } from "./snapshot-cache";
import { getLocale, t, trs } from "./i18n";
import { assetUrl } from "./asset-url";
import { learnLinks, linkedText, type MessageLink } from "./ref-links";
import { pictureState } from "./picture-state";
import { renderMarkdown, type MarkdownFileLink } from "./md";
import { LiveParas, type ParaRow, type ParasPush } from "./live-paras";
import { parseProposal, ProposalCards } from "./proposal-card";
import type { NoProviderNotice } from "./provider-notice";
import { CHATS, makeProjectBadge, type ThreadItem } from "./sidebar";
import { splitUserRefs, type MessageRef } from "./user-refs";
import { makeRefPill, type SkillPillOptions } from "./skill-pill-view";
import { DeleteAsk, entryDeletable } from "./message-delete";
import {
  formatKeyedLine,
  renderTaskList,
  type PreDispatchView,
  type TaskRowView,
} from "./bot-tasks";
import {
  changeLinkLabel,
  longerButtonLabel,
  longerPresetLabel,
  longerProjectLabel,
  resolvedGrantNotice,
  sessionButtonLabel,
  toolNameFromHead,
  type ApprovalDecideParams,
} from "./approval-cards";

function formatAnsweredAsk(ask: EntryAsk): string {
  if (ask.kind === "approval") {
    const raw = (ask.answered ?? "").trim().toLowerCase();
    const loc = getLocale();
    if (raw === "accept" || raw === "once" || raw === "session" || raw === "allow" || raw.startsWith("allow")) {
      if (loc === "ja") return "許可しました。";
      if (loc === "es") return "Lo permitiste.";
      return "You allowed this.";
    }
    if (raw === "decline" || raw === "deny" || raw === "reject" || raw.startsWith("deny")) {
      if (loc === "ja") return "拒否しました。";
      if (loc === "es") return "Lo denegaste.";
      return "You denied this.";
    }
  }
  if (!(ask.answered ?? "").trim()) return t("ask.dismissed", "Dismissed");
  return t("web.chat.answered", "Answered: {answer}", { answer: ask.answered ?? "" });
}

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
  authAction?: string;
  authServer?: string;
  proposal?: unknown;
  options?: Array<{ id: string; label: string; description?: string; primary?: boolean; authAction?: string }>;
  answered?: string;
}
export interface EntryAttachment {
  id?: string;
  name?: string;
  mime?: string;
  path?: string;
  previewUrl?: string;
}
import { attachedFileUrl, isVideoAttachment } from "./video-attach";
import { mediaCard, mediaKindOf, ownLineMediaCards } from "./inline-media";

export interface EntryAttachedFile {
  name: string;
  path: string;
}
export { attachedFileUrl, isVideoAttachment };
export interface EntryPushItem {
  kind: string;
  badge: string;
  tone: string;
  title: string;
  body?: string;
  source?: string;
  project?: { id: string; title: string; icon?: string; css?: string };
  ref?: string;
  refLabel?: string;
  refUrl?: string;
  checks?: string;
  next?: string;
  at?: number;
  /** the hub's Markdown of the same words, every mark closed (present/mailpush.rs); `previewMd` only when the body folds */
  titleMd?: string;
  bodyMd?: string;
  previewMd?: string;
  nextMd?: string;
  /** the card's buttons: what it is about, then the pull requests and threads its words link */
  links?: Array<{ label: string; url: string }>;
}
/**
 * Where a card's button goes: "web" for an address outside Backplane (a pull request, a release: the browser opens it), "hub" for everything the
 * hub resolves (`backplane://thread/…`, `backplane://room/…`, a path, `file://…`: its `link.resolve`). The hub knows only its own addresses, so a
 * pull request sent there answered "That link does not open here."
 */
export function pushLinkTarget(url: string): "web" | "hub" {
  return /^(https?:\/\/|mailto:)/i.test(url.trim()) ? "web" : "hub";
}
/** A card's buttons as the hub lists them; an older hub's one (`refLabel`, `refUrl`). */
export function pushLinks(item: EntryPushItem): Array<{ label: string; url: string }> {
  const listed = (item.links ?? []).filter((l) => l && l.label && l.url);
  if (listed.length > 0) return listed;
  return item.refLabel && item.refUrl ? [{ label: item.refLabel, url: item.refUrl }] : [];
}
export interface EntryPush {
  v?: number;
  urgent?: boolean;
  acked?: boolean;
  summary?: string;
  items: EntryPushItem[];
}
export interface EntryHandoffRef {
  kind: string;
  label: string;
  url?: string;
  path?: string;
  thread?: string;
  msg?: string;
  role?: string;
}
export interface EntryHandoff {
  from: string;
  title: string;
  note?: string;
  summary: string;
  refs?: EntryHandoffRef[];
  from_machine?: string;
  to_machine?: string;
  git_branch?: string;
  git_status?: string;
  patch_path?: string;
}
import { dedupeLaunchedThreads, type LaunchedThread } from "./launched";
export { dedupeLaunchedThreads, launchedThreadLabel, type LaunchedThread } from "./launched";
/** What a message answers: the other message, and its first words. */
export interface EntryReply { id: string; quote: string }
/** What an entry answers, the first and then the others. */
export const answeredBy = (e: { replyTo?: EntryReply; replyAlso?: EntryReply[] }): EntryReply[] => [...(e.replyTo ? [e.replyTo] : []), ...(e.replyAlso ?? [])];

export interface EntryItem {
  id: string;
  h?: string;
  kind: string;
  text: string;
  handoff?: EntryHandoff;
  label?: string;
  /** "review": the person's code review from the Diff page; its label is its heading ("Code review · 2 comments on 1 file") */
  card?: string;
  tone?: string;
  folds?: boolean;
  at: number;
  clientId?: string;
  localState?: "uploading" | "sending" | "queued" | "failed";
  localWhy?: string;
  /** "uploading": how far it is. */
  localNote?: string;
  live?: boolean;
  queued?: boolean;
  agentOnly?: boolean;
  tool?: EntryTool;
  ask?: EntryAsk;
  push?: EntryPush;
  launched?: LaunchedThread[];
  replyTo?: EntryReply;
  /** The others a bot's message answers, after `replyTo`. */
  replyAlso?: EntryReply[];
  refs?: MessageRef[];
  /** What `message.image` is asked with for a message of a linked machine. */
  imageEntry?: string;
  /** What the hub calls the Backplane references of `text` (docs/links.md). */
  links?: MessageLink[];
  images?: string[];
  attachments?: EntryAttachment[];
  attached?: EntryAttachedFile[];
  files?: MarkdownFileLink[];
  /** `kind === "term"`: the terminal card, as docs/PHONE-DATA.md has it. */
  term?: { key: string; title?: string; cols?: number; rows?: number };
}
/** Not for a thread of another machine: this hub has no screen of its cards, and the row with the title stays. */
function hasTermCard(e: EntryItem): e is EntryItem & Required<Pick<EntryItem, "term">> {
  return e.kind === "term" && !!e.term?.key && !e.term.key.includes("~");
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
  onEditor?: (path: string) => void;
  onLoadOlder: () => void;
  onAnswerAsk: (askId: string, answer: string) => void;
  /** The page a waiting question is about: shown on its card while `setBrowserOffered` says so. */
  onOpenBrowser?: () => void;
  /** The words typed at a question of the thread on show, kept until the hub has them (ask-words.ts). */
  askWords?: { get(askId: string): string; set(askId: string, text: string): void };
  onToggleReview: (nextOn: boolean) => void;
  onUnansweredAction: (action: string, value: string) => void;
  onReplyEntry: (entry: EntryItem) => void;
  /** Durable outbox bubble actions (`localState === "failed" | "queued"`). */
  onRetryLocal?: (clientId: string) => void;
  onEditLocal?: (clientId: string) => void;
  onDismissLocal?: (clientId: string) => void;
  /** feature `delete`: the confirmed Delete of a message (the hub's `message.delete`); absent or false from `canDeleteEntries`: no trash is drawn */
  onDeleteEntry?: (entry: EntryItem) => void;
  /** Time-boxed / project-scoped approval decision (`approval.cards.act`). */
  onDecideApproval?: (params: ApprovalDecideParams) => void | boolean | Promise<void | boolean>;
  /** Open Settings › Permissions from a resolved approval grant banner (`Change`). */
  onOpenPermissions?: () => void;
  /** Resolve a project's display name from its id so raw project ids never appear in UI controls. */
  onGetProjectName?: (projectId: string) => string;
  /** Remote bot task row button press (`bot.tasks.act`). */
  onBotTaskAction?: (row: TaskRowView, actionId: string) => void | Promise<void>;
  canDeleteEntries?: () => boolean;
  onOpenAccounts?: () => void;
  /** a reply's quote: go to the message it answers, reading older pages until it is loaded */
  onGoToEntry?: (entryId: string) => void;
  onOpenLink?: (href: string, project?: string) => void;
  /** A pill's Open: goes to a thread, project, bot or room by its id (`canOpenRef` says whether this page can). */
  canOpenRef?: (kind: string, id: string) => boolean;
  onOpenRef?: (kind: string, id: string) => void;
  onAckPush?: (id: string, acked: boolean) => void | Promise<void>;
  onAckAllPush?: (threadId: string) => void | Promise<void>;
  onLoadImage: (entryId: string, path: string) => Promise<{ url?: string; mime?: string; data?: string } | null>;
  /** Hub client for live inline terminal cards (`kind === "term"`). */
  hub?: import("./ws").HubClient;
  /** Open the right-side Terminal viewer (already targeted by `bp-term-focus-key`). */
  onOpenSideTerminal?: (key: string, title: string) => void;
  /** Return keyboard focus to the composer (e.g. Shift+Esc from an inline terminal). */
  onFocusComposer?: () => void;
  /** Actionable empty-workspace & empty-thread affordances (1:1 parity with GPUI). */
  onAddProject?: () => void;
  onNewChat?: () => void;
  onStarterPrompt?: (text: string) => void;
  onOpenPalette?: () => void;
  hasProjects?: () => boolean;
}

const makeTinyIcon = (paths: string[]) => pathIcon(paths, 12);

function toMs(ts: number): number {
  return ts < 10_000_000_000 ? ts * 1000 : ts;
}

export function formatTime24(ms: number): string {
  if (!ms) return "";
  const d = new Date(toMs(ms));
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

export const FOLD_DETAIL_MAX = 4000;

// Same bounded wrap estimate as the native clients, without forcing layout.
function detailLines(text: string): number {
  let lines = 1, column = 0;
  for (const c of text) {
    if (c === "\n") { lines++; column = 0; }
    else {
      if (column === 64) { lines++; column = 0; }
      column++;
    }
    if (lines >= 8) break;
  }
  return lines;
}

/** Whether an entry is a mid-turn steer note (PR #1807 / present/thread.rs `is_steer`). */
export function isSteerEntry(entry: EntryItem): boolean {
  if (entry.kind !== "note") return false;
  if (entry.label === "steer") return true;
  return /^Steered:\s*/i.test(entry.text || "");
}

function isThought(entry: EntryItem): boolean {
  return entry.kind === "note" && (entry.tone === "thinking" || (!entry.tone && entry.folds === true));
}

function hasContent(entry: EntryItem): boolean {
  return Boolean(entry.ask || entry.card || entry.push || entry.handoff || entry.images?.length ||
    entry.attachments?.length || entry.attached?.length || entry.files?.length || entry.refs?.length);
}

/** Only activity goes in a drawer. A visible card, file or error always breaks the run. */
export function isFoldableEntry(entry: EntryItem): boolean {
  if (entry.tone === "error" || entry.tone === "warn" || hasContent(entry)) return false;
  return entry.kind === "tool" || entry.kind === "step" || isThought(entry) || isSteerEntry(entry);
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

interface FoldSummary {
  thinking: boolean;
  calls: number;
  steps: number;
  steers: number;
  kinds: string[];
}

function addToFold(summary: FoldSummary, e: EntryItem): void {
  if (isThought(e)) summary.thinking = true;
  else if (isSteerEntry(e)) summary.steers++;
  else if (e.kind === "step") summary.steps++;
  else {
    summary.calls++;
    const name = (e.tool?.name || e.label || "").trim();
    if (name && name !== "To-do" && summary.kinds.length < 4 && !summary.kinds.includes(name)) summary.kinds.push(name);
  }
}

function summarizeFold(run: EntryItem[]): FoldSummary {
  const summary: FoldSummary = { thinking: false, calls: 0, steps: 0, steers: 0, kinds: [] };
  for (const e of run) addToFold(summary, e);
  return summary;
}

function foldLabel({ thinking, calls, steps, steers, kinds }: FoldSummary): string {
  const parts: string[] = thinking ? ["thinking"] : [];
  if (calls > 0) {
    parts.push(`${calls} ${calls === 1 ? "tool call" : "tool calls"}`);
    if (kinds.length > 0) parts.push(kinds.slice(0, 3).join(", ") + (kinds.length > 3 ? ", …" : ""));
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

// A quiet thread need not have finished. The hub distinguishes waiting, failure and completion.
function noticeOf(thread: ThreadItem): string {
  return thread.state === "asking" ? "asking" : thread.status === "finished" && thread.state === "idle" ? "finished" : "";
}

function machineOf(thread: ThreadItem | null): string {
  const id = thread?.id ?? "";
  const i = id.indexOf("~");
  return i < 0 ? "" : id.slice(0, i);
}

function renderUserBody(machine: string, text: string, refs: MessageRef[] | undefined, links: MessageLink[] | undefined, openLink: ((href: string) => void) | undefined, opts: SkillPillOptions): DocumentFragment {
  const frag = document.createDocumentFragment();
  for (const seg of splitUserRefs(text, refs)) {
    // a reference word (`@bot >thread %project #room &model ~machine $skill`): a pill in its place (its card says what it is and opens it)
    frag.appendChild(seg.kind === "text" ? linkedText(seg.text, links, openLink, machine) : makeRefPill(seg.word, seg.ref, opts));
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
      const said = selectionText(range);
      if (said === null) return;
      textOut = said;
    }
    if (e.clipboardData) {
      e.preventDefault();
      e.clipboardData.setData("text/plain", textOut);
    }
  });
}

function isHiddenEntry(e: EntryItem): boolean {
  // Older hubs may include a provisional assistant entry on open or subscribe.
  if (e.agentOnly || (e.kind === "assistant" && e.live)) return true;
  if (hasContent(e) || e.tone === "error" || e.tone === "warn") return false;
  if (e.kind === "assistant" && !e.text?.trim()) return true;
  // Match desktop GPUI: routine git snapshot/repo-init notes are not drawn in the chat timeline.
  if (e.kind === "note" && !isThought(e)) {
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

export interface VirtualWindow {
  start: number;
  end: number;
  topPx: number;
  bottomPx: number;
  totalPx: number;
}

export const VIRTUAL_OVERSCAN_PX = 800;
export const VIRTUAL_FALLBACK_WINDOW = 60;
export const WEB_PREFETCH_RUNWAY_PX = 1600;
export { shouldShowLatestPill, WEB_LATEST_FAR_PX } from "./chat-feed";
export const WEB_SLOW_OLDER_MS = 250;
const ROW_CACHE_MAX = 256;

/** Pure decision for proactive older-history prefetching on scroll-up. */
export function shouldPrefetchOlder(
  scrollTop: number,
  viewportHeight: number,
  hasMore: boolean,
  loadingOlder: boolean,
  hasError: boolean,
): boolean {
  if (!hasMore || loadingOlder || hasError) return false;
  const runway = Math.max(WEB_PREFETCH_RUNWAY_PX, viewportHeight * 2);
  return scrollTop < runway;
}

/** Fenwick tree of row heights including the flex gap. Rebuild on edits,
 * update only the measured rows while scrolling through a stable history. */
export class RowHeights {
  private readonly tree: Float64Array;
  constructor(readonly values: number[]) {
    this.tree = new Float64Array(values.length + 1);
    for (let i = 1; i < this.tree.length; i++) {
      this.tree[i] += values[i - 1];
      const parent = i + (i & -i);
      if (parent < this.tree.length) this.tree[parent] += this.tree[i];
    }
  }

  prefix(count: number): number {
    let sum = 0;
    for (let i = count; i > 0; i -= i & -i) sum += this.tree[i];
    return sum;
  }

  measure(index: number, height: number): number {
    const delta = height - this.values[index];
    if (!delta) return 0;
    this.values[index] = height;
    for (let i = index + 1; i < this.tree.length; i += i & -i) this.tree[i] += delta;
    return delta;
  }
}

interface ViewportAnchor {
  key: string;
  fallbackKeys: string[];
  mode: "dom" | "virtual";
  viewportOffset: number;
  offsetInRow: number;
}

/**
 * Pure windowed-range calculator for virtualized chat timelines.
 * Given per-row heights, computes the `[start, end]` inclusive slice covering
 * `[scrollTop - overscanPx, scrollTop + viewportHeight + overscanPx]`, plus
 * top/bottom spacer heights. When `viewportHeight <= 0` (e.g. headless DOM or
 * hidden tab), bounds mounted rows to `fallbackWindow` around the tail (or
 * `forceIncludeIdx` when jumping to an earlier entry).
 */
export function computeVirtualWindow(
  heights: readonly number[] | RowHeights,
  scrollTop: number,
  viewportHeight: number,
  overscanPx = VIRTUAL_OVERSCAN_PX,
  fallbackWindow = VIRTUAL_FALLBACK_WINDOW,
  forceIncludeIdx = -1,
): VirtualWindow {
  const index = heights instanceof RowHeights ? heights : new RowHeights(heights.map(h => h > 0 ? h : 80));
  const n = index.values.length;
  if (n === 0) return { start: 0, end: -1, topPx: 0, bottomPx: 0, totalPx: 0 };
  const totalPx = index.prefix(n);

  if (viewportHeight <= 0) {
    const win = Math.max(1, fallbackWindow);
    let start: number;
    let end: number;
    if (forceIncludeIdx >= 0 && forceIncludeIdx < n) {
      const half = Math.floor(win / 2);
      start = Math.max(0, Math.min(n - win, forceIncludeIdx - half));
      end = Math.min(n - 1, start + win - 1);
    } else {
      start = Math.max(0, n - win);
      end = n - 1;
    }
    return {
      start,
      end,
      topPx: index.prefix(start),
      bottomPx: Math.max(0, totalPx - index.prefix(end + 1)),
      totalPx,
    };
  }

  const loPx = Math.max(0, scrollTop - overscanPx);
  const hiPx = Math.max(loPx, scrollTop + viewportHeight + overscanPx);

  // Binary search first i where index.prefix(i + 1) > loPx
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (index.prefix(mid + 1) <= loPx) lo = mid + 1;
    else hi = mid;
  }
  let start = lo;

  // Binary search last i where index.prefix(i) < hiPx
  lo = start;
  hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >>> 1;
    if (index.prefix(mid) < hiPx) lo = mid;
    else hi = mid - 1;
  }
  let end = lo;

  if (forceIncludeIdx >= 0 && forceIncludeIdx < n) {
    if (forceIncludeIdx < start) start = forceIncludeIdx;
    if (forceIncludeIdx > end) end = forceIncludeIdx;
  }

  return {
    start,
    end,
    topPx: index.prefix(start),
    bottomPx: Math.max(0, totalPx - index.prefix(end + 1)),
    totalPx,
  };
}

type DisplayRow =
  | { kind: "fold"; key: string; firstId: string; run: EntryItem[]; summary: FoldSummary; revision: number }
  | { kind: "entry"; key: string; entry: EntryItem; prevUserAt?: number };

interface CachedRow {
  fp: string;
  el: HTMLElement;
  dispose?: () => void;
}

function fnv1a32(s: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}

const entryTextHashCache = new WeakMap<EntryItem, string>();
function entryTextDigest(entry: EntryItem): string {
  if (entry.h && !entry.live) return entry.h;
  if (!entry.live) {
    const cached = entryTextHashCache.get(entry);
    if (cached !== undefined) return cached;
  }
  const txt = entry.text || "";
  const digest = `${txt.length}:${fnv1a32(txt).toString(36)}`;
  if (!entry.live) entryTextHashCache.set(entry, digest);
  return digest;
}

function estimateRowHeight(row: DisplayRow, isOpenFold: boolean): number {
  if (row.kind === "fold") {
    return isOpenFold ? Math.min(600, 44 + row.run.length * 28) : 40;
  }
  const e = row.entry;
  if (e.kind === "ask") return 180;
  const len = (e.text || "").length;
  const imgExtra = ((e.images?.length ?? 0) + (e.attachments?.length ?? 0) + (e.attached?.length ?? 0)) * 180;
  if (e.kind === "user") {
    return Math.min(480, Math.max(64, 48 + Math.ceil(len / 60) * 20)) + imgExtra;
  }
  return Math.min(720, Math.max(84, 56 + Math.ceil(len / 72) * 20)) + imgExtra;
}

export class ChatView {
  private bannerEl: HTMLElement;
  private pushBannerEl: HTMLElement;
  private scrollEl: HTMLElement;
  private listEl: HTMLElement;
  private taskHost: HTMLElement;
  private taskRows: TaskRowView[] = [];
  private taskPreDispatch: PreDispatchView | null = null;
  private busyTaskActionId: string | null = null;
  private grantNoticeHost: HTMLElement;
  private live = new LiveParas((text) => renderMarkdown(text, { linkMachine: machineOf(this.thread), onEditor: this.cb.onEditor, onOpenLink: this.cb.onOpenLink, allowRelativePaths: this.allowsRelativePaths() }));
  private grantNotice: { threadId: string; text: string; stale?: boolean } | null = null;
  private topSpacerEl: HTMLElement;
  private bottomSpacerEl: HTMLElement;
  private olderStatusEl: HTMLElement;
  private notice = document.createElement("div");
  private lastNotice: string | null = null;
  private feed: ChatFeed;
  private cb: ChatCallbacks;
  private thread: ThreadItem | null = null;
  private entries: EntryItem[] = [];
  private displayRows: DisplayRow[] = [];
  private heightIndex?: RowHeights;
  private rowIndices = new Map<string, number>();
  private entryIndices = new Map<string, number>();
  private displayCount = 0;
  private foldRevision = 0;
  private rowHeights = new Map<string, number>();
  private rowCache = new Map<string, CachedRow>();
  private askSelected = new Map<string, Set<string>>();
  private lastWindow: VirtualWindow = { start: 0, end: -1, topPx: 0, bottomPx: 0, totalPx: 0 };
  private scrollRafId = 0;
  // Coordinates in scroll content space survive native momentum between frames.
  private mountedBounds: { el: HTMLElement; top: number; bottom: number }[] = [];
  private rowObserver?: ResizeObserver;
  private rowGap = 0;
  private slowOlderTimer: ReturnType<typeof setTimeout> | null = null;
  private hasMore = false;
  private loadingOlder = false;
  private olderSlowVisible = false;
  private olderError = "";
  private prefetchChainCount = 0;
  private review: ReviewBar | null = null;
  private unanswered: UnansweredNotice | null = null;
  private noProvider: NoProviderNotice | null = null;
  private btwNote: { q: string; a: string } | null = null;
  private pictures = new Pictures(new ImageUrlCache(), showSmallPicture, pictureState);

  private openFolds = new Set<string>();
  private planExpanded = new Set<string>();
  private browserOffered = false;
  private expandedPush = new Set<string>();
  private planRevisingId = "";
  private proposals: ProposalCards;

  constructor(container: HTMLElement, cb: ChatCallbacks) {
    this.cb = cb;
    this.proposals = new ProposalCards((askId, answer) => this.cb.onAnswerAsk(askId, answer));

    this.bannerEl = document.createElement("div");
    this.bannerEl.className = "bp-thread-banners";

    this.pushBannerEl = document.createElement("div");
    this.pushBannerEl.className = "bp-push-summary-bar bp-hidden";


    this.scrollEl = document.createElement("div");
    this.scrollEl.className = "bp-timeline-scroll";
    this.scrollEl.setAttribute("data-testid", "timeline");
    this.scrollEl.tabIndex = -1;

    // Non-blocking top status strip: hidden during normal scrolling; shows subtle "Loading earlier…"
    // only if a fetch exceeds WEB_SLOW_OLDER_MS, compact Retry on actual fetch error, or a quiet
    // "Beginning of thread" marker at the true start of long threads. Zero manual load-earlier button.
    this.olderStatusEl = document.createElement("div");
    this.olderStatusEl.className = "bp-older-status bp-hidden";
    this.olderStatusEl.setAttribute("data-testid", "older-status");
    this.olderStatusEl.setAttribute("aria-live", "polite");

    this.feed = new ChatFeed(this.scrollEl, () => this.reconcileWindow(true));

    // Proactive runway prefetch on scroll-up, coalesced 1/frame virtual-window reconciliation,
    // and stick-to-bottom + jump-to-latest pill tracking.
    this.scrollEl.addEventListener("scroll", () => {
      this.updateLatestPill();
      this.prefetchChainCount = 0;
      this.maybeTriggerOlderPrefetch();
      if (!this.viewportCovered()) this.scheduleScrollReconcile();
    }, { passive: true });

    if (typeof ResizeObserver !== "undefined") {
      this.rowObserver = new ResizeObserver(() => this.rowsResized());
      let lastHeight = 0;
      const ro = new ResizeObserver(() => {
        const h = this.scrollEl.clientHeight;
        if (lastHeight > 0 && h !== lastHeight) {
          if (this.feed.pinned) {
            this.reconcileWindow(true);
          } else {
            this.scheduleScrollReconcile();
          }
        }
        lastHeight = h;
      });
      ro.observe(this.scrollEl);
    }

    this.listEl = document.createElement("div");
    this.listEl.className = "bp-timeline-list";
    // When inline images finish decoding, keep bottom-follow pinned to the true end
    // (or preserve the current viewport anchor if scrolled up).
    this.listEl.addEventListener("load", () => {
      if (this.rowObserver) return;
      if (this.feed.pinned) {
        this.scrollToBottom();
      } else {
        this.scheduleScrollReconcile();
      }
    }, true);

    this.topSpacerEl = document.createElement("div");
    this.topSpacerEl.className = "bp-virtual-spacer";
    this.topSpacerEl.setAttribute("aria-hidden", "true");
    this.topSpacerEl.style.height = "0px";
    this.topSpacerEl.style.flexShrink = "0";

    this.bottomSpacerEl = document.createElement("div");
    this.bottomSpacerEl.className = "bp-virtual-spacer";
    this.bottomSpacerEl.setAttribute("aria-hidden", "true");
    this.bottomSpacerEl.style.height = "0px";
    this.bottomSpacerEl.style.flexShrink = "0";

    this.taskHost = document.createElement("div");
    this.taskHost.className = "bp-chat-tasks";
    this.grantNoticeHost = document.createElement("div");
    this.grantNoticeHost.className = "bp-chat-grant-notice";
    attachTimelineCopyHandler(this.scrollEl);
    this.scrollEl.append(this.olderStatusEl, this.listEl, this.live.el, this.taskHost, this.grantNoticeHost);
    this.notice.setAttribute("role", "status");
    this.notice.setAttribute("aria-live", "polite");
    this.notice.style.cssText = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)";
    container.append(this.notice, this.bannerEl, this.pushBannerEl, this.scrollEl, this.feed.bar);
  }

  private renderGrantNotice(): void {
    this.grantNoticeHost.replaceChildren();
    const cur = this.grantNotice;
    if (!cur || cur.threadId !== (this.thread?.id || "")) return;
    const bar = document.createElement("div");
    bar.className = "bp-ask-card";
    bar.setAttribute("data-testid", "grant-notice-banner");
    bar.style.display = "flex";
    bar.style.flexDirection = "row";
    bar.style.alignItems = "center";
    bar.style.justifyContent = "space-between";
    bar.style.gap = "12px";
    const msg = document.createElement("span");
    msg.className = cur.stale ? "bp-approval-stale" : "bp-approval-outcome";
    msg.textContent = cur.text;
    const actions = document.createElement("div");
    actions.style.display = "flex";
    actions.style.alignItems = "center";
    actions.style.gap = "8px";
    if (cur.stale) {
      bar.setAttribute("data-stale", "true");
    } else {
      const changeBtn = document.createElement("button");
      changeBtn.type = "button";
      changeBtn.className = "bp-task-btn";
      changeBtn.textContent = changeLinkLabel();
      changeBtn.addEventListener("click", () => this.cb.onOpenPermissions?.());
      actions.appendChild(changeBtn);
    }
    const dismissBtn = document.createElement("button");
    dismissBtn.type = "button";
    dismissBtn.className = "bp-task-btn";
    dismissBtn.setAttribute("aria-label", "Dismiss");
    dismissBtn.textContent = "×";
    dismissBtn.addEventListener("click", () => {
      this.grantNotice = null;
      this.renderGrantNotice();
    });
    actions.appendChild(dismissBtn);
    bar.append(msg, actions);
    this.grantNoticeHost.appendChild(bar);
    if (this.feed.pinned) this.scrollToBottom();
  }

  /** Show the calm stale-approval notice when an approval card was already decided elsewhere. */
  showStaleApprovalBanner(labelKey = "approval.stale"): void {
    const text = formatKeyedLine(labelKey) || "This was already decided. Here is how it stands now.";
    this.grantNotice = { threadId: this.thread?.id || "", text, stale: true };
    this.renderGrantNotice();
  }

  /** Render remote bot task rows + optional pre-dispatch sentence inside the conversation timeline. */
  setBotTasks(rows: TaskRowView[], preDispatch?: PreDispatchView | null): void {
    this.taskRows = rows;
    this.taskPreDispatch = preDispatch ?? null;
    this.renderBotTasks();
  }

  private renderBotTasks(): void {
    this.taskHost.innerHTML = "";
    if (this.taskRows.length === 0 && !this.taskPreDispatch) return;
    this.taskHost.appendChild(
      renderTaskList(
        this.taskRows,
        {
          busyActionId: this.busyTaskActionId,
          onAction: async (row, actionId) => {
            if (this.busyTaskActionId === row.action_id) return;
            const tid = this.thread?.id ?? "";
            this.busyTaskActionId = row.action_id;
            this.renderBotTasks();
            try {
              await this.cb.onBotTaskAction?.(row, actionId);
            } catch {
              // caller handles/displays errors
            } finally {
              if (this.busyTaskActionId === row.action_id) {
                this.busyTaskActionId = null;
                if ((this.thread?.id ?? "") === tid) this.renderBotTasks();
              }
            }
          },
        },
        this.taskPreDispatch,
      ),
    );
  }

  private resetRowCaches(): void {
    if (this.scrollRafId && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.scrollRafId);
    }
    this.scrollRafId = 0;
    this.clearSlowOlderTimer();
    this.olderSlowVisible = false;
    this.olderError = "";
    this.prefetchChainCount = 0;
    this.rowObserver?.disconnect();
    this.mountedBounds = [];
    this.displayRows = [];
    this.heightIndex = undefined;
    this.rowIndices.clear();
    this.entryIndices.clear();
    this.displayCount = 0;
    this.rowHeights.clear();
    for (const c of this.rowCache.values()) c.dispose?.();
    this.rowCache.clear();
    this.lastWindow = { start: 0, end: -1, topPx: 0, bottomPx: 0, totalPx: 0 };
  }

  private clearSlowOlderTimer(): void {
    if (this.slowOlderTimer !== null) {
      clearTimeout(this.slowOlderTimer);
      this.slowOlderTimer = null;
    }
  }

  private renderOlderStatus(): void {
    this.olderStatusEl.replaceChildren();
    if (this.olderError) {
      this.olderStatusEl.className = "bp-older-status is-error";
      const msg = document.createElement("span");
      msg.textContent = this.olderError;
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "bp-older-retry";
      retry.setAttribute("data-testid", "older-retry-btn");
      retry.textContent = t("tools.retry", "Retry");
      retry.addEventListener("click", () => {
        this.olderError = "";
        this.prefetchChainCount = 0;
        this.startOlderPrefetch();
      });
      this.olderStatusEl.append(msg, retry);
      return;
    }
    if (this.loadingOlder && this.olderSlowVisible) {
      this.olderStatusEl.className = "bp-older-status is-loading";
      const lbl = document.createElement("span");
      lbl.textContent = t("web.chat.loading.earlier", "Loading earlier…");
      this.olderStatusEl.append(lbl);
      return;
    }
    if (!this.hasMore && this.displayCount >= 40) {
      this.olderStatusEl.className = "bp-older-status is-start";
      this.olderStatusEl.setAttribute("data-boundary", "start");
      const lbl = document.createElement("span");
      lbl.textContent = t("web.chat.beginning", "Beginning of thread");
      this.olderStatusEl.append(lbl);
      return;
    }
    this.olderStatusEl.className = "bp-older-status bp-hidden";
  }

  private updateLatestPill(): void {
    this.feed.update(this.entries);
  }

  private startOlderPrefetch(): void {
    if (!this.hasMore || this.loadingOlder || this.olderError) return;
    this.loadingOlder = true;
    this.olderSlowVisible = false;
    this.clearSlowOlderTimer();
    this.slowOlderTimer = setTimeout(() => {
      this.slowOlderTimer = null;
      if (this.loadingOlder && !this.olderError) {
        this.olderSlowVisible = true;
        this.renderOlderStatus();
      }
    }, WEB_SLOW_OLDER_MS);
    this.renderOlderStatus();
    this.cb.onLoadOlder();
  }

  private maybeTriggerOlderPrefetch(): void {
    if (shouldPrefetchOlder(
      this.scrollEl.scrollTop,
      this.scrollEl.clientHeight,
      this.hasMore,
      this.loadingOlder,
      Boolean(this.olderError),
    )) {
      this.startOlderPrefetch();
    }
  }

  public setOlderError(message: string): void {
    this.clearSlowOlderTimer();
    this.loadingOlder = false;
    this.olderSlowVisible = false;
    this.olderError = message || t("web.chat.older.error", "Could not load earlier messages");
    this.renderOlderStatus();
  }

  public setNoMoreOlder(): void {
    this.clearSlowOlderTimer();
    this.loadingOlder = false;
    this.olderSlowVisible = false;
    this.olderError = "";
    this.hasMore = false;
    this.renderOlderStatus();
  }

  private captureViewportAnchor(): ViewportAnchor | null {
    const vh = this.scrollEl.clientHeight;
    if (vh <= 0 || this.displayRows.length === 0) return null;

    // Real browser layout: capture exact pixel offset of the first visible mounted row relative to scrollEl top.
    if (typeof this.scrollEl.getBoundingClientRect === "function") {
      const scrollRect = this.scrollEl.getBoundingClientRect();
      if (scrollRect && scrollRect.height > 0) {
        const children = this.listEl.children;
        for (let i = 0; i < children.length; i++) {
          const el = children[i] as HTMLElement;
          const key = el.getAttribute?.("data-entry-id");
          if (!key) continue;
          const r = el.getBoundingClientRect();
          if (r.bottom > scrollRect.top + 0.5 && r.top < scrollRect.bottom) {
            const idx = this.rowIndices.get(key) ?? -1;
            const fallbackKeys: string[] = [];
            if (idx >= 0) {
              for (let k = idx + 1; k < Math.min(this.displayRows.length, idx + 5); k++) {
                fallbackKeys.push(this.displayRows[k].key);
              }
            }
            return {
              key,
              fallbackKeys,
              mode: "dom",
              viewportOffset: r.top - scrollRect.top,
              offsetInRow: Math.max(0, scrollRect.top - r.top),
            };
          }
        }
      }
    }

    // Virtual/headless fallback: resolve anchor row + offset from exact prefix sum at current scrollTop.
    const scrollTop = Math.max(0, this.scrollEl.scrollTop);
    const index = this.heightIndex ??= new RowHeights(
      this.displayRows.map(row => this.heightOf(row) + this.rowGap),
    );
    const { start, topPx } = computeVirtualWindow(index, scrollTop, vh, 0);
    return {
      key: this.displayRows[start].key,
      fallbackKeys: this.displayRows.slice(start + 1, start + 5).map(row => row.key),
      mode: "virtual",
      viewportOffset: topPx - scrollTop,
      offsetInRow: Math.max(0, scrollTop - topPx),
    };
  }

  private resolveAnchorRowIndex(anchor: ViewportAnchor): number {
    let idx = this.rowIndices.get(anchor.key) ?? -1;
    if (idx >= 0) return idx;
    for (const fb of anchor.fallbackKeys) {
      idx = this.rowIndices.get(fb) ?? -1;
      if (idx >= 0) return idx;
    }
    return -1;
  }

  private viewportCovered(): boolean {
    const rows = this.mountedBounds;
    if (!rows.length) return false;
    const top = this.scrollEl.scrollTop;
    const margin = VIRTUAL_OVERSCAN_PX / 3;
    return (this.lastWindow.start === 0 || top >= rows[0].top + margin) &&
      (this.lastWindow.end === this.displayRows.length - 1 ||
        top + this.scrollEl.clientHeight <= rows[rows.length - 1].bottom - margin);
  }

  private rowsResized(): void {
    const top = this.scrollEl.scrollTop;
    let drift = 0;
    let changed = false;
    for (const row of this.mountedBounds) {
      const delta = row.el.getBoundingClientRect().height - (row.bottom - row.top);
      if (Math.abs(delta) < 0.01) continue;
      changed = true;
      if (row.bottom <= top) drift += delta;
    }
    if (!changed || !this.scrollEl.clientHeight) return;
    if (!this.feed.pinned && drift) this.scrollEl.scrollTop = top + drift;
    this.reconcileWindow(this.feed.pinned);
  }

  private scheduleScrollReconcile(): void {
    if (this.displayRows.length === 0) return;
    if (typeof requestAnimationFrame !== "function") {
      this.reconcileWindow(false);
      return;
    }
    if (this.scrollRafId) return;
    this.scrollRafId = requestAnimationFrame(() => {
      this.scrollRafId = 0;
      if (this.displayRows.length > 0) this.reconcileWindow(false);
    });
  }

  /** Diagnostic stats for tests and performance benchmarks. */
  public getVirtualStats(): {
    totalEntries: number;
    displayCount: number;
    totalRows: number;
    mountedRows: number;
    cacheSize: number;
    windowStart: number;
    windowEnd: number;
  } {
    const mounted = this.lastWindow.end >= this.lastWindow.start
      ? this.lastWindow.end - this.lastWindow.start + 1
      : 0;
    return {
      totalEntries: this.entries.length,
      displayCount: this.displayCount,
      totalRows: this.displayRows.length,
      mountedRows: mounted,
      cacheSize: this.rowCache.size,
      windowStart: this.lastWindow.start,
      windowEnd: this.lastWindow.end,
    };
  }

  private allowsRelativePaths(): boolean {
    const p = this.thread?.project ?? "";
    return Boolean(p && p !== CHATS && p !== "scratch");
  }

  public showProposalError(askId: string, msg: string): boolean {
    return this.proposals.setError(askId, msg);
  }

  /** The paragraphs of a reply being written, as an open or a subscription answers them; none when the socket closes. */
  public setParas(rows: ParaRow[]): void { this.changeLive(() => this.live.set(rows)); }
  public applyParas(push: ParasPush): void { this.changeLive(() => this.live.apply(push)); }
  /** A reader at the end stays there; one who scrolled up does not move (the rows stand under everything else). */
  private changeLive(change: () => void): void {
    const follow = this.isNearBottom();
    change();
    if (follow) this.scrollToBottom();
    this.updateLatestPill();
  }

  public setLoading(thread: ThreadItem | null): void {
    this.live.set([]);
    this.resetNotice(null);
    this.thread = thread;
    this.entries = [];
    this.hasMore = false;
    this.loadingOlder = false;
    this.review = null;
    this.unanswered = null;
    this.btwNote = null;
    this.resetRowCaches();
    this.openFolds.clear();
    this.planExpanded.clear();
    this.planRevisingId = "";
    this.proposals.prune(new Set());
    this.renderBanners();
    this.renderOlderStatus();
    this.feed.reset();
    const el = document.createElement("div");
    el.className = "bp-empty-state";
    el.textContent = t("web.chat.loading", "Loading messages…");
    this.listEl.replaceChildren(el);
  }

  public setError(thread: ThreadItem | null, message: string, onRetry: () => void): void {
    this.live.set([]);
    this.resetNotice(null);
    this.thread = thread;
    this.entries = [];
    this.hasMore = false;
    this.loadingOlder = false;
    this.review = null;
    this.unanswered = null;
    this.btwNote = null;
    this.resetRowCaches();
    this.openFolds.clear();
    this.planExpanded.clear();
    this.planRevisingId = "";
    this.proposals.prune(new Set());
    this.renderBanners();
    this.renderOlderStatus();
    this.feed.reset();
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

  /** A new connection to the hub is up: pictures that failed are asked for again. */
  public connected(): void {
    this.resetNotice(null);
    this.pictures.connected();
  }

  public refreshLocale(): void {
    this.feed.localize();
    this.renderOlderStatus();
    this.renderBanners();
    for (const c of this.rowCache.values()) c.dispose?.();
    this.rowCache.clear();
    if (this.thread && this.entries.length > 0) {
      this.renderEntries(this.feed.pinned);
    }
  }

  public setThread(
    thread: ThreadItem | null,
    entries: EntryItem[],
    hasMore: boolean,
    review: ReviewBar | null,
    unanswered: UnansweredNotice | null,
  ): void {
    this.resetNotice(thread);
    const switching = (this.thread?.id ?? "") !== (thread?.id ?? "");
    if (switching && this.grantNotice && this.grantNotice.threadId !== (thread?.id ?? "")) {
      this.grantNotice = null;
      this.renderGrantNotice();
    }
    if (switching) {
      this.feed.reset();
      this.live.set([]);
      this.resetRowCaches();
      this.openFolds.clear();
      this.planExpanded.clear();
      this.planRevisingId = "";
      this.busyTaskActionId = null;
    }
    const opened = switching || this.entries.length === 0;
    this.thread = thread;
    this.entries = entries.filter((e) => !isHiddenEntry(e));
    // a plan with words kept is shown with its drawer open
    if (opened && !this.planRevisingId) {
      this.planRevisingId = this.entries.find((e) => e.ask?.kind === "plan" && e.ask.state === "open" && this.cb.askWords?.get(e.ask.id))?.ask?.id ?? "";
    }
    this.hasMore = hasMore;
    this.loadingOlder = false;
    this.review = review;
    this.unanswered = unanswered;
    this.btwNote = null;
    this.renderBanners();
    this.renderEntries(this.feed.pinned);
  }

  // Opening or reconnecting sets a baseline. Only the open subscription speaks, never list copies or paragraphs.
  private resetNotice(thread: ThreadItem | null): void {
    this.lastNotice = thread ? noticeOf(thread) : null;
    this.notice.textContent = "";
  }

  public updateThreadMeta(thread: ThreadItem, fromOpenThread = false): void {
    if (!this.thread || this.thread.id !== thread.id) return;
    if (fromOpenThread && this.lastNotice !== null) {
      const next = noticeOf(thread);
      if (next !== this.lastNotice) {
        this.lastNotice = next;
        this.notice.textContent = next === "asking" ? t("ask.input", "The agent asks")
          : next === "finished" ? t("notify.finished", "Finished") : "";
      }
    }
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

  /** A page is open in this thread's Browser, which is not on show: a waiting question's card has Open Browser. */
  public setBrowserOffered(on: boolean): void {
    if (this.browserOffered === on) return;
    this.browserOffered = on;
    // by a class: a card drawn anew would lose an answer being written in it
    const anchor = this.feed.pinned ? null : this.captureViewportAnchor();
    this.listEl.classList.toggle("bp-browser-offered", on);
    this.reconcileWindow(this.feed.pinned, -1, anchor ?? undefined);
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
    this.clearSlowOlderTimer();
    this.loadingOlder = false;
    this.olderSlowVisible = false;
    this.olderError = "";
    const follow = this.feed.pinned && this.isNearBottom();
    const prevScrollHeight = this.scrollEl.scrollHeight;
    const prevScrollTop = this.scrollEl.scrollTop;
    const prevRowCount = this.displayRows.length;
    const prevFirstKey = this.displayRows[0]?.key ?? "";
    const anchor = follow ? null : this.captureViewportAnchor();
    const add = older.filter((e) => !isHiddenEntry(e) && !this.entryIndices.has(e.id));
    this.entries = [...add, ...this.entries];
    this.hasMore = hasMore;

    if (add.length === 0) {
      this.renderOlderStatus();
      if (this.hasMore && this.prefetchChainCount < 4) {
        this.prefetchChainCount++;
        this.maybeTriggerOlderPrefetch();
      }
      return;
    }

    this.rebuildDisplayRows(add.length);
    this.renderPushSummaryBar();
    this.renderOlderStatus();
    // A leading tool fold can acquire a new key when an earlier run joins
    // it. The row-count difference still gives the exact prefix in that case.
    const addedRows = this.rowIndices.get(prevFirstKey) ??
      Math.max(0, this.displayRows.length - prevRowCount);

    if (anchor?.key === prevFirstKey && !this.rowIndices.has(prevFirstKey) && this.displayRows[addedRows]?.kind === "fold") {
      anchor.key = this.displayRows[addedRows].key;
    }
    const anchorIdx = anchor ? this.resolveAnchorRowIndex(anchor) : -1;
    let addedPx = 0;
    for (let i = 0; i < addedRows; i++) {
      addedPx += this.heightOf(this.displayRows[i]) + this.rowGap;
    }

    // Choose the new window before writing scrollTop. A browser would clamp
    // a large prepend against the old, shorter scrollHeight.
    const target = this.scrollEl.clientHeight > 0 ? prevScrollTop + addedPx : undefined;
    // Latest may have been pressed while this page was in flight. Mount the tail
    // and follow its real end instead of adding an estimated prefix to the old end.
    if (follow) this.reconcileWindow(true);
    else this.reconcileWindow(false, anchorIdx, anchor ?? undefined, target);
    if (!follow && target === undefined) {
      const delta = this.scrollEl.scrollHeight - prevScrollHeight;
      if (delta > 0) this.scrollEl.scrollTop = prevScrollTop + delta;
    }

    // Keep runway topped up automatically if the reader is still within the prefetch zone.
    if (this.hasMore && !this.olderError && this.prefetchChainCount < 4) {
      this.prefetchChainCount++;
      this.maybeTriggerOlderPrefetch();
    }
  }

  public clearLoadingOlder(): void {
    this.clearSlowOlderTimer();
    this.loadingOlder = false;
    this.olderSlowVisible = false;
    this.renderOlderStatus();
  }

  /** `still`: the paragraphs that show beside this message (the push's `paras`); the others are in it, and go in the same step. */
  public upsertEntry(entry: EntryItem, still?: string[]): void {
    if (!still || this.live.empty) { this.putEntry(entry); return; }
    const follow = this.isNearBottom();
    this.putEntry(entry);
    const top = this.scrollEl.scrollTop;
    this.live.keep(still);
    if (follow) this.scrollToBottom();
    else this.scrollEl.scrollTop = top;
    this.updateLatestPill();
  }

  private putEntry(entry: EntryItem): void {
    if (isHiddenEntry(entry)) return;
    let idx = this.entryIndices.get(entry.id) ?? -1;
    const tail = this.displayRows[this.displayRows.length - 1];
    // Streaming text replaces one row without changing the fold boundaries,
    // indices or ask cards. An offscreen reply needs no DOM work at all.
    if (tail?.kind === "entry" && tail.key === entry.id && idx === this.entries.length - 1 &&
        tail.entry.kind === "assistant" && entry.kind === "assistant" &&
        entry.text.trim() && !entry.push && !tail.entry.push) {
      this.entries[idx] = tail.entry = entry;
      if (this.lastWindow.end === this.displayRows.length - 1) this.reconcileWindow(this.isNearBottom());
      return;
    }
    // A closed tail drawer has a fixed single-line height.
    if (tail?.kind === "fold" && isFoldableEntry(entry) && !entry.clientId &&
        !this.openFolds.has(tail.firstId) && tail.run.at(-1) === this.entries.at(-1)) {
      const offset = idx - (this.entries.length - tail.run.length);
      if (idx === -1 || offset >= 0) {
        if (idx === -1) {
          this.entryIndices.set(entry.id, this.entries.length);
          this.entries.push(entry);
          tail.run.push(entry);
          addToFold(tail.summary, entry);
        } else {
          const old = tail.run[offset];
          this.entries[idx] = tail.run[offset] = entry;
          if (old.kind !== entry.kind || old.label !== entry.label ||
              old.tool?.name !== entry.tool?.name || isThought(old) !== isThought(entry) || isSteerEntry(old) !== isSteerEntry(entry)) {
            tail.summary = summarizeFold(tail.run);
          }
        }
        tail.revision = ++this.foldRevision;
        if (this.rowCache.has(tail.key)) this.getOrBuildRow(tail);
        return;
      }
    }
    const atBottom = this.isNearBottom() || (entry.kind === "user" && Boolean(entry.clientId));
    if (idx < 0 && entry.clientId) {
      idx = this.entries.findIndex((e) => e.clientId && e.clientId === entry.clientId);
    }
    if (idx < 0 && entry.id && !entry.id.startsWith("local-")) {
      idx = this.entries.findIndex((e) => e.clientId && e.clientId === entry.id);
    }
    if (idx >= 0) this.entries[idx] = entry;
    else this.entries.push(entry);
    this.renderEntries(atBottom);
  }

  /** Replace all local outbox entries (`local-*`) while preserving real hub entries and scroll position. */
  public syncLocalEntries(locals: EntryItem[], scrollToBottom = false): void {
    const atBottom = scrollToBottom || this.isNearBottom();
    const real = this.entries.filter((e) => !e.id.startsWith("local-"));
    const localIds = new Set(locals.map((l) => l.id));
    const kept = real.filter((e) => !localIds.has(e.id));
    this.entries = [...kept, ...locals];
    this.renderEntries(atBottom);
  }

  /** A message still on its way: how far it is, without drawing its pictures again. */
  public setLocalNote(entryId: string, note: string): void {
    const entry = this.entries.find((e) => e.id === entryId);
    if (!entry || entry.localState !== "uploading") return;
    entry.localNote = note;
    const el = this.rowCache.get(entryId)?.el.querySelector<HTMLElement>(".bp-entry-time");
    if (el) el.textContent = note;
  }

  /** The address of a picture this page sent itself, so it is not brought back from the hub. */
  public ownPicture(id: string, url: string): void {
    this.pictures.own("attachment:" + id, url);
  }

  /** Scroll to a message (a reply's quote) and flash it; false when it is not loaded. */
  public goTo(entryId: string): boolean {
    const idx = this.displayRows.findIndex(
      (r) => r.key === entryId || (r.kind === "fold" && r.run.some((e) => e.id === entryId)),
    );
    if (idx < 0) return false;

    this.feed.resume();
    const targetRow = this.displayRows[idx];
    let el = this.scrollEl.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(entryId)}"]`)
      ?? this.scrollEl.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(targetRow.key)}"]`);

    if (!el) {
      let offsetPx = 0;
      for (let i = 0; i < idx; i++) offsetPx += this.heightOf(this.displayRows[i]) + this.rowGap;
      const vh = this.scrollEl.clientHeight || 600;
      this.scrollEl.scrollTop = Math.max(0, offsetPx - Math.floor(vh / 3));
      this.reconcileWindow(false, idx);
      el = this.scrollEl.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(entryId)}"]`)
        ?? this.scrollEl.querySelector<HTMLElement>(`[data-entry-id="${CSS.escape(targetRow.key)}"]`);
    }
    if (!el) return false;
    el.scrollIntoView({ block: "center", behavior: "smooth" });
    el.classList.remove("bp-entry-flash");
    void el.offsetWidth;
    el.classList.add("bp-entry-flash");
    window.setTimeout(() => el.classList.remove("bp-entry-flash"), 1200);
    return true;
  }

  /** Scroll to a pending approval/ask card (or bottom of thread when askId is empty or not found). */
  public scrollToAsk(askId?: string): boolean {
    this.feed.resume();
    if (askId) {
      if (this.goTo(`ask:${askId}`)) return true;
      const card = this.scrollEl.querySelector<HTMLElement>(`[data-testid="ask-${CSS.escape(askId)}"]`);
      if (card) {
        card.scrollIntoView({ block: "center", behavior: "smooth" });
        return true;
      }
    }
    const cards = this.scrollEl.querySelectorAll<HTMLElement>(".bp-ask-card");
    if (cards.length > 0) {
      cards[cards.length - 1].scrollIntoView({ block: "center", behavior: "smooth" });
      return true;
    }
    this.scrollToBottom();
    return false;
  }

  public removeEntry(entryId: string): void {
    if (this.deleteAsk.asking === entryId) this.deleteAsk.clear();
    const next = this.entries.filter((e) => e.id !== entryId);
    if (next.length !== this.entries.length) {
      this.entries = next;
      this.rowCache.get(entryId)?.dispose?.();
      this.rowCache.delete(entryId);
      this.rowHeights.delete(entryId);
      this.renderEntries(false);
    }
  }

  private isNearBottom(): boolean { return this.feed.following(); }
  private scrollToBottom(): void { this.feed.end(); }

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
      close.setAttribute("aria-label", t("common.close", "Close"));
      close.addEventListener("click", () => { this.btwNote = null; this.renderBanners(); });
      box.append(body, close);
      frag.appendChild(box);
    }
    this.bannerEl.replaceChildren(frag);
  }

  /** The message whose Delete was pressed once (message-delete.ts): Delete and Cancel show in its slot. */
  private readonly deleteAsk = new DeleteAsk();

  /** Delete under a message: shown on keyboard focus or hover (always laid out, so nothing moves), then Delete / Cancel in place. */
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
    btn.addEventListener("click", (e) => {
      this.deleteAsk.press(entry.id);
      this.renderEntries(false);
      if (!e.detail) this.scrollEl.querySelector<HTMLButtonElement>(".bp-entry-del-ask button:last-child")?.focus();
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
      copyText(entry.text || "").then(() => {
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
    const localState = entry.localState ?? (entry.id.startsWith("local-") ? "sending" : undefined);
    const ts = formatTime24(entry.at);
    if (isUser && localState) {
      const cid = entry.clientId ?? entry.id.replace(/^local-/, "");
      const localActs: HTMLElement[] = [copyBtn];
      if (localState === "failed" && cid) {
        const retryBtn = document.createElement("button");
        retryBtn.type = "button";
        retryBtn.className = "bp-entry-act bp-entry-retry";
        retryBtn.setAttribute("data-testid", "local-retry");
        retryBtn.textContent = t("tools.retry", "Retry");
        retryBtn.addEventListener("click", () => this.cb.onRetryLocal?.(cid));
        localActs.push(retryBtn);
      }
      if (localState !== "sending" && cid) {
        const editBtn = document.createElement("button");
        editBtn.type = "button";
        editBtn.className = "bp-entry-act";
        editBtn.setAttribute("data-testid", "local-edit");
        editBtn.textContent = t("queue.edit", "Edit");
        editBtn.addEventListener("click", () => this.cb.onEditLocal?.(cid));
        const dismissBtn = document.createElement("button");
        dismissBtn.type = "button";
        dismissBtn.className = "bp-entry-act bp-entry-dismiss";
        dismissBtn.setAttribute("data-testid", "local-dismiss");
        dismissBtn.textContent = t("approval.dismiss", "Dismiss");
        dismissBtn.addEventListener("click", () => this.cb.onDismissLocal?.(cid));
        localActs.push(editBtn, dismissBtn);
      }
      if (localState === "failed") {
        timeEl.classList.add("is-failed");
        timeEl.textContent = entry.localWhy
          ? t("send.failed.why", "Not sent: {why}", { why: trs(entry.localWhy) })
          : t("send.failed", "Not sent");
      } else if (localState === "queued") {
        timeEl.classList.add("is-queued");
        timeEl.textContent = entry.localWhy || t("send.queued.retrying", "Queued — retrying");
      } else {
        timeEl.textContent = entry.localNote || t("native.thread.sending", "Sending…");
      }
      foot.append(...localActs, timeEl);
    } else if (isUser) {
      timeEl.textContent = ts;
      foot.append(...(delEl ? [delEl] : []), copyBtn, ...(replyable ? [replyBtn] : []), timeEl);
    } else {
      const dur = prevUserAt && entry.at ? formatDuration(toMs(entry.at) - toMs(prevUserAt)) : "";
      const finished = ts
        ? (dur
            ? t("web.chat.finished.dur", "Finished {time} · {dur}", { time: ts, dur })
            : t("web.chat.finished", "Finished {time}", { time: ts }))
        : "";
      timeEl.textContent = entry.kind === "note" ? ts : finished;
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

  private rebuildDisplayRows(prepended = 0): void {
    // A prepend can merge the first tool fold and change reply durations
    // up to the first existing user message. Everything from that user
    // onward has the same context and can keep its rows and measurements.
    const boundary = prepended ? this.displayRows.findIndex(row =>
      row.kind === "entry" && row.entry.kind === "user" && row.entry.at) : -1;
    const resume = boundary >= 0 ? this.entryIndices.get(this.displayRows[boundary].key) : undefined;
    const end = resume === undefined ? this.entries.length : prepended + resume;
    const rows: DisplayRow[] = [];
    if (resume === undefined) this.entryIndices.clear();
    this.displayCount = 0;
    let lastUserAt = 0;
    for (let i = 0; i < end; i++) {
      const entry = this.entries[i];
      this.entryIndices.set(entry.id, i);
      if (entry.kind === "user" && entry.at) lastUserAt = entry.at;

      if (isFoldableEntry(entry)) {
        const run: EntryItem[] = [entry];
        while (i + 1 < this.entries.length && isFoldableEntry(this.entries[i + 1])) {
          run.push(this.entries[++i]);
          this.entryIndices.set(this.entries[i].id, i);
        }
        const firstId = run[0]?.id || "fold";
        // Prepending history can extend an already open run to an earlier anchor.
        if (this.openFolds.size) {
          for (const e of run) {
            if (e.id !== firstId && this.openFolds.delete(e.id)) this.openFolds.add(firstId);
          }
        }
        rows.push({ kind: "fold", key: `fold:${firstId}`, firstId, run, summary: summarizeFold(run), revision: ++this.foldRevision });
        continue;
      }

      this.displayCount++;
      if (hasTermCard(entry)) {
        rows.push({ kind: "entry", key: entry.id, entry });
        continue;
      }

      if (entry.kind === "handoff" && entry.handoff) {
        rows.push({ kind: "entry", key: entry.id, entry });
        continue;
      }

      if (entry.kind === "ask" && entry.ask) {
        rows.push({ kind: "entry", key: entry.id, entry });
        continue;
      }

      // Hub visibility rule: never draw an empty message bubble with no text, images, or attachments.
      const hasBody = Boolean(entry.text && entry.text.trim().length > 0);
      const hasImages = Boolean(entry.images && entry.images.length > 0);
      const hasAtts = Boolean(entry.attachments && entry.attachments.length > 0);
      const hasAttached = Boolean(entry.attached && entry.attached.length > 0);
      if (!hasBody && !hasImages && !hasAtts && !hasAttached) continue;

      rows.push({
        kind: "entry",
        key: entry.id,
        entry,
        prevUserAt: entry.kind === "assistant" ? lastUserAt : undefined,
      });
    }
    if (resume !== undefined) {
      for (let i = end; i < this.entries.length; i++) {
        this.entryIndices.set(this.entries[i].id, i);
        if (!isFoldableEntry(this.entries[i])) this.displayCount++;
      }
      for (let i = boundary; i < this.displayRows.length; i++) rows.push(this.displayRows[i]);
      for (let i = 0; i < boundary; i++) this.rowIndices.delete(this.displayRows[i].key);
      const old = this.heightIndex;
      if (old) {
        const prefix = rows.length - (this.displayRows.length - boundary);
        this.heightIndex = new RowHeights(rows.slice(0, prefix).map(row => this.heightOf(row) + this.rowGap)
          .concat(old.values.slice(boundary)));
      }
    } else {
      this.heightIndex = undefined;
      this.rowIndices.clear();
    }
    this.displayRows = rows;
    rows.forEach((row, i) => this.rowIndices.set(row.key, i));
  }

  private heightOf(row: DisplayRow): number {
    const measured = this.rowHeights.get(row.key);
    if (measured !== undefined && measured > 0) return measured;
    const isOpen = row.kind === "fold" ? this.openFolds.has(row.firstId) : false;
    return estimateRowHeight(row, isOpen);
  }

  private rowFingerprint(row: DisplayRow): string {
    if (row.kind === "fold") {
      const isOpen = this.openFolds.has(row.firstId);
      return isOpen ? `open|${row.revision}` : `closed|${foldLabel(row.summary)}`;
    }
    const e = row.entry;
    const delState = this.deleteAsk.asking === e.id ? 1 : 0;
    const canDel = this.cb.canDeleteEntries?.() === false ? 0 : 1;
    if (e.kind === "ask" && e.ask) {
      const ask = e.ask;
      const exp = this.planExpanded.has(ask.id) ? 1 : 0;
      const rev = this.planRevisingId === ask.id ? 1 : 0;
      return `ask|${e.id}|${ask.state}|${ask.kind ?? ""}|${ask.answered ?? ""}|${exp}|${rev}|${ask.question.length}|${ask.proposal ? JSON.stringify(ask.proposal) : ""}`;
    }
    return [
      e.kind,
      e.id,
      entryTextDigest(e),
      e.live ? 1 : 0,
      e.localState ?? "",
      e.localWhy ?? "",
      e.at,
      row.prevUserAt ?? 0,
      e.images?.length ?? 0,
      e.links ? JSON.stringify(e.links) : "",
      e.attachments?.length ?? 0,
      e.attached?.length ?? 0,
      e.files?.length ?? 0,
      e.refs?.length ?? 0,
      answeredBy(e).map((r) => r.id).join(","),
      e.launched?.map((l) => `${l.threadId}:${l.label ?? l.title}`).join(",") ?? "",
      e.push ? `push:${JSON.stringify(e.push.items.map(i => i.project))}:${e.push.acked ? 1 : 0}:${this.expandedPush.has(e.id) ? 1 : 0}:${this.expandedPush.has(`acked:${e.id}`) ? 1 : 0}:${Array.from(this.expandedPush).filter((k) => k.startsWith(`${e.id}:`)).length}` : "",
      delState,
      canDel,
      this.allowsRelativePaths() ? 1 : 0,
    ].join("|");
  }

  private getOrBuildRow(row: DisplayRow): CachedRow {
    const fp = this.rowFingerprint(row);
    const existing = this.rowCache.get(row.key);
    if (existing && existing.fp === fp) {
      // Refresh LRU recency
      this.rowCache.delete(row.key);
      this.rowCache.set(row.key, existing);
      return existing;
    }

    const built = row.kind === "fold"
      ? { fp, el: this.renderFoldRun(row, existing?.el) }
      : this.buildEntryRow(row.entry, row.prevUserAt, fp);

    if (existing) existing.dispose?.();
    this.rowCache.delete(row.key);
    this.rowCache.set(row.key, built);
    while (this.rowCache.size > ROW_CACHE_MAX) {
      const oldestKey = this.rowCache.keys().next().value;
      if (oldestKey === undefined || oldestKey === row.key) break;
      this.rowCache.get(oldestKey)?.dispose?.();
      this.rowCache.delete(oldestKey);
    }
    return built;
  }

  private renderEntries(scrollToBottom: boolean): void {
    if (this.thread && this.entries.length) this.rebuildDisplayRows();
    else this.displayCount = 0;
    this.renderOlderStatus();
    if (!this.thread) {
      this.resetRowCaches();
      this.feed.reset();
      this.listEl.replaceChildren(this.buildNoThreadEmpty());
      return;
    }
    if (this.entries.length === 0) {
      this.resetRowCaches();
      this.listEl.replaceChildren(this.buildEmptyThread());
      this.proposals.prune(new Set());
      return;
    }
    this.renderPushSummaryBar();
    if (this.displayRows.length === 0) {
      this.lastWindow = { start: 0, end: -1, topPx: 0, bottomPx: 0, totalPx: 0 };
      this.listEl.replaceChildren(this.buildEmptyThread());
      return;
    }
    this.reconcileWindow(scrollToBottom);
    this.proposals.prune(new Set(this.entries.filter((e) => e.kind === "ask" && e.ask?.state === "open").map((e) => e.ask!.id)));
  }

  private workspaceStatus = "";

  public setWorkspaceStatus(text: string): void {
    if (this.workspaceStatus === text) return;
    this.workspaceStatus = text;
    if (!this.thread) this.renderEntries(false);
  }

  private buildNoThreadEmpty(): HTMLElement {
    if (this.workspaceStatus) {
      const el = document.createElement("div");
      el.className = "bp-empty-state bp-empty-workspace bp-empty-card-title";
      el.setAttribute("role", "status");
      el.textContent = this.workspaceStatus;
      return el;
    }
    const hasProj = this.cb.hasProjects ? this.cb.hasProjects() : false;
    if (!this.cb.onAddProject && !this.cb.onNewChat) {
      const empty = document.createElement("div");
      empty.className = "bp-empty-state";
      empty.textContent = t("web.chat.choose", "Choose a project thread on the left to begin.");
      return empty;
    }
    const wrap = document.createElement("div");
    wrap.className = "bp-empty-state bp-empty-workspace";
    const card = document.createElement("div");
    card.className = "bp-empty-card";
    card.setAttribute("data-testid", "empty-workspace-card");
    const title = document.createElement("div");
    title.className = "bp-empty-card-title";
    title.textContent = trs(hasProj ? "Pick a thread or start one" : "Start your first project");
    const sub = document.createElement("div");
    sub.className = "bp-empty-card-sub";
    sub.textContent = trs(
      hasProj
        ? "Select a thread on the left, or start a new chat or project."
        : "Open an existing folder or create a new hardware project.",
    );
    const acts = document.createElement("div");
    acts.className = "bp-empty-card-acts";
    if (this.cb.onAddProject) {
      const addBtn = document.createElement("button");
      addBtn.type = "button";
      addBtn.className = `bp-ob-btn${!hasProj ? " is-primary" : ""}`;
      addBtn.setAttribute("data-testid", "empty-add-project");
      addBtn.textContent = trs("New project");
      addBtn.addEventListener("click", () => this.cb.onAddProject?.());
      acts.append(addBtn);
    }
    if (this.cb.onNewChat) {
      const chatBtn = document.createElement("button");
      chatBtn.type = "button";
      chatBtn.className = `bp-ob-btn${hasProj ? " is-primary" : ""}`;
      chatBtn.setAttribute("data-testid", "empty-new-chat");
      chatBtn.textContent = trs("New chat (no project)");
      chatBtn.addEventListener("click", () => this.cb.onNewChat?.());
      acts.append(chatBtn);
    }
    if (this.cb.onOpenPalette) {
      const palBtn = document.createElement("button");
      palBtn.type = "button";
      palBtn.className = "bp-ob-btn";
      palBtn.setAttribute("data-testid", "empty-commands");
      palBtn.textContent = trs("Commands");
      palBtn.addEventListener("click", () => this.cb.onOpenPalette?.());
      acts.append(palBtn);
    }
    card.append(title, sub, acts);
    wrap.append(card);
    return wrap;
  }

  private buildEmptyThread(): HTMLElement {
    const empty = document.createElement("div");
    empty.className = "bp-empty-state bp-empty-thread";
    const head = document.createElement("div");
    head.className = "bp-empty-thread-head";
    head.textContent = t("web.chat.empty", "No messages yet. Type below to start a turn.");
    empty.append(head);

    if (this.cb.onStarterPrompt) {
      const tAny = this.thread as unknown as { isBot?: boolean; bot?: string } | null;
      const isBot = Boolean(tAny?.isBot || tAny?.bot);
      const prompts = isBot
        ? [
            "What can you help me with?",
            "Set up a daily reminder",
            "Help me start a new hardware project",
          ]
        : [
            "Create a 2-layer USB-C blinky board",
            "Review this project and list next steps",
            "Model a snap-fit enclosure in SolidCraft",
          ];
      const chips = document.createElement("div");
      chips.className = "bp-empty-starters";
      chips.setAttribute("data-testid", "empty-thread-starters");
      for (let i = 0; i < prompts.length; i++) {
        const prompt = prompts[i];
        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "bp-ob-starter-chip";
        chip.setAttribute("data-testid", `empty-starter-${i}`);
        chip.textContent = trs(prompt);
        chip.addEventListener("click", () => this.cb.onStarterPrompt?.(prompt));
        chips.append(chip);
      }
      empty.append(chips);
    }
    if (this.cb.onOpenPalette) {
      const hints = document.createElement("div");
      hints.className = "bp-empty-hints";
      const pal = document.createElement("button");
      pal.type = "button";
      pal.className = "bp-ob-quiet-link";
      pal.textContent = trs("Commands");
      pal.addEventListener("click", () => this.cb.onOpenPalette?.());
      hints.append(pal);
      empty.append(hints);
    }
    return empty;
  }

  private reconcileWindow(scrollToBottom: boolean, forceIncludeIdx = -1, anchorOverride?: ViewportAnchor, targetTop?: number): void {
    let savedRevise: {
      askId: string;
      start: number | null;
      end: number | null;
      dir: "forward" | "backward" | "none" | null;
    } | null = null;
    const active = typeof document !== "undefined" ? document.activeElement : null;
    if (
      typeof HTMLTextAreaElement !== "undefined" &&
      active instanceof HTMLTextAreaElement &&
      active.classList.contains("bp-plan-revise-input") &&
      this.listEl.contains(active) &&
      this.planRevisingId
    ) {
      this.cb.askWords?.set(this.planRevisingId, active.value);
      savedRevise = {
        askId: this.planRevisingId,
        start: active.selectionStart,
        end: active.selectionEnd,
        dir: active.selectionDirection,
      };
    }

    const n = this.displayRows.length;
    if (n === 0) return;

    // A spacer replaces both a row and its flex gap. Keep one gap per
    // virtual row so mounting a batch never changes the scroll extent by N gaps.
    if (typeof getComputedStyle === "function") {
      const gap = parseFloat(getComputedStyle(this.listEl).rowGap) || 0;
      if (gap !== this.rowGap) this.heightIndex = undefined;
      this.rowGap = gap;
    }
    const heights = this.heightIndex ??= new RowHeights(
      this.displayRows.map(row => this.heightOf(row) + this.rowGap),
    );
    const totalEst = heights.prefix(n);
    const vh = this.scrollEl.clientHeight;
    const anchor = !scrollToBottom && vh > 0
      ? (anchorOverride ?? this.captureViewportAnchor())
      : null;
    const effectiveScrollTop = scrollToBottom && vh > 0
      ? Math.max(0, totalEst - vh)
      : targetTop ?? this.scrollEl.scrollTop;

    const win = computeVirtualWindow(
      heights,
      effectiveScrollTop,
      vh,
      VIRTUAL_OVERSCAN_PX,
      VIRTUAL_FALLBACK_WINDOW,
      forceIncludeIdx,
    );
    this.lastWindow = win;

    this.topSpacerEl.style.height = `${win.topPx}px`;
    this.bottomSpacerEl.style.height = `${win.bottomPx}px`;

    const desired: HTMLElement[] = [this.topSpacerEl];
    const mountedRows: Array<{ key: string; el: HTMLElement; idx: number }> = [];
    for (let i = win.start; i <= win.end; i++) {
      const row = this.displayRows[i];
      const cached = this.getOrBuildRow(row);
      desired.push(cached.el);
      mountedRows.push({ key: row.key, el: cached.el, idx: i });
    }
    desired.push(this.bottomSpacerEl);

    // Reconcile listEl children in-place so unchanged DOM nodes are never detached or rebuilt.
    const desiredSet = new Set<Node>(desired);
    let child = this.listEl.firstChild;
    while (child) {
      const next = child.nextSibling;
      if (!desiredSet.has(child)) {
        this.listEl.removeChild(child);
      }
      child = next;
    }
    for (let i = 0; i < desired.length; i++) {
      const want = desired[i];
      const cur = this.listEl.children[i] ?? null;
      if (cur !== want) {
        this.listEl.insertBefore(want, cur);
      }
    }

    if (targetTop !== undefined) this.scrollEl.scrollTop = targetTop;

    // Record exact rendered heights (subpixel when layout available) and preserve 0-px visual anchor.
    let heightDeltaAboveAnchor = 0;
    const anchorIdx = anchor ? this.resolveAnchorRowIndex(anchor) : -1;
    if (vh > 0) {
      for (const m of mountedRows) {
        const rectH = typeof m.el.getBoundingClientRect === "function" ? m.el.getBoundingClientRect().height : 0;
        const oh = rectH > 0 ? rectH : m.el.offsetHeight;
        if (oh > 0) {
          const delta = heights.measure(m.idx, oh + this.rowGap);
          this.rowHeights.set(m.key, oh);
          if (anchorIdx >= 0 && m.idx < anchorIdx) {
            heightDeltaAboveAnchor += delta;
          }
        }
      }
    }

    if (anchor && anchorIdx >= 0 && !scrollToBottom && vh > 0) {
      const anchorMounted = mountedRows.find((m) => m.idx === anchorIdx);
      if (anchor.mode === "dom" && anchorMounted && typeof this.scrollEl.getBoundingClientRect === "function") {
        const scrollRect = this.scrollEl.getBoundingClientRect();
        const elRect = anchorMounted.el.getBoundingClientRect();
        if (scrollRect.height > 0 && elRect.height > 0) {
          const newOffset = elRect.top - scrollRect.top;
          const drift = newOffset - anchor.viewportOffset;
          if (Math.abs(drift) > 0.01) {
            this.scrollEl.scrollTop = Math.max(0, this.scrollEl.scrollTop + drift);
            // Absorb any sub-pixel scrollTop rounding remainder into topSpacerEl so anchor top is 0.000 px bit-identical.
            const rem = (anchorMounted.el.getBoundingClientRect().top - this.scrollEl.getBoundingClientRect().top) - anchor.viewportOffset;
            if (Math.abs(rem) > 0.01 && Math.abs(rem) < 2.0 && win.topPx - rem >= 0) {
              this.topSpacerEl.style.height = `${win.topPx - rem}px`;
            }
          }
        } else if (heightDeltaAboveAnchor !== 0) {
          this.scrollEl.scrollTop = Math.max(0, this.scrollEl.scrollTop + heightDeltaAboveAnchor);
        }
      } else if (heightDeltaAboveAnchor !== 0) {
        this.scrollEl.scrollTop = Math.max(0, this.scrollEl.scrollTop + heightDeltaAboveAnchor);
      }
    }

    if (savedRevise && this.planRevisingId === savedRevise.askId) {
      const nextInp = this.listEl.querySelector<HTMLTextAreaElement>(
        `[data-testid="ask-${CSS.escape(savedRevise.askId)}"] .bp-plan-revise-input`,
      );
      if (nextInp && document.activeElement !== nextInp) {
        nextInp.focus({ preventScroll: true });
        if (savedRevise.start !== null && savedRevise.end !== null) {
          nextInp.setSelectionRange(savedRevise.start, savedRevise.end, savedRevise.dir ?? undefined);
        }
      }
    }
    // Restoring editor focus with preventScroll leaves a pinned reader at
    // the old pixel offset when history or the editor changes height.
    if (scrollToBottom && (!savedRevise || this.feed.pinned)) this.scrollToBottom();
    const observed = new Set(this.mountedBounds.map(row => row.el));
    this.mountedBounds = [];
    if (this.rowObserver && vh > 0) {
      const origin = this.scrollEl.scrollTop - this.scrollEl.getBoundingClientRect().top;
      for (const { el } of mountedRows) {
        const rect = el.getBoundingClientRect();
        this.mountedBounds.push({ el, top: origin + rect.top, bottom: origin + rect.bottom });
        if (!observed.delete(el)) this.rowObserver.observe(el, { box: "border-box" });
      }
    }
    for (const el of observed) this.rowObserver?.unobserve(el);
    this.updateLatestPill();
  }

  private buildEntryRow(entry: EntryItem, prevUserAt: number | undefined, fp: string): CachedRow {
    const row = document.createElement("article");
    const localState = entry.localState ?? (entry.id.startsWith("local-") ? "sending" : undefined);
    row.className = `bp-entry bp-entry-${entry.kind}`
      + (localState === "failed" ? " is-failed" : "")
      + (localState === "queued" ? " is-queued" : "");
    row.setAttribute("data-entry-id", entry.id);

    if (hasTermCard(entry) && this.cb.hub) {
      const info = entry.term;
      const slot = document.createElement("div");
      slot.className = "bp-inline-term-slot";
      slot.setAttribute("data-testid", `term-slot-${entry.id}`);
      slot.textContent = `Loading terminal ${info.title || info.key}…`;
      row.appendChild(slot);

      let disposed = false;
      let handle: { destroy(): void } | null = null;
      const hub = this.cb.hub;
      const termUrl = assetUrl("terminal.js");
      void import(/* @vite-ignore */ termUrl).then(
        (mod: {
          mountInlineTerminalCard?: (
            el: HTMLElement,
            opts: import("./viewers/inline-terminal").InlineTerminalOptions
          ) => { destroy(): void };
        }) => {
          if (disposed || !mod?.mountInlineTerminalCard) return;
          handle = mod.mountInlineTerminalCard(slot, {
            id: entry.id,
            key: info.key,
            title: info.title || info.key,
            cols: info.cols,
            rows: info.rows,
            hub,
            initialLight: document.documentElement.dataset.theme === "light",
            onPopOut: (k, title) => this.cb.onOpenSideTerminal?.(k, title),
            onReturnFocus: () => this.cb.onFocusComposer?.(),
          });
        },
        () => {
          if (!disposed) slot.textContent = "Terminal unavailable";
        }
      );

      return {
        fp,
        el: row,
        dispose: () => {
          disposed = true;
          handle?.destroy();
          handle = null;
        },
      };
    }

    if (entry.kind === "handoff" && entry.handoff) {
      const h = entry.handoff;
      const card = document.createElement("div");
      card.className = "bp-handoff-card";
      card.setAttribute("data-testid", "handoff-card");
      card.style.cssText = "max-width:640px;padding:10px 12px;border:1px solid var(--line, #2a2f3a);background:var(--raise, #181c24);display:flex;flex-direction:column;gap:6px;";

      const head = document.createElement("div");
      head.style.cssText = "display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;";
      const back = document.createElement("button");
      back.type = "button";
      back.className = "bp-handoff-back";
      back.setAttribute("data-testid", "handoff-back");
      back.style.cssText = "background:none;border:none;padding:0;color:var(--accent, #60a5fa);font-family:var(--mono, monospace);font-size:11px;cursor:pointer;text-align:left;";
      back.textContent = h.from_machine
        ? `‹ Moved from ${h.from_machine} · ${h.title}`
        : `‹ Handed over from ${h.title}`;
      back.addEventListener("click", () => {
        if (h.from) this.cb.onOpenLink?.(`backplane://thread/${h.from}`);
      });
      head.appendChild(back);

      const gitParts: string[] = [];
      if (h.git_branch) gitParts.push(h.git_branch);
      if (h.git_status === "applied") gitParts.push("patch applied");
      else if (h.git_status === "saved_patch") gitParts.push("patch saved");
      else if (h.git_status && h.git_status !== "clean") gitParts.push(h.git_status);
      if (gitParts.length > 0) {
        const badge = document.createElement("span");
        badge.className = "bp-handoff-git";
        badge.setAttribute("data-testid", "handoff-git");
        badge.style.cssText = "padding:1px 6px;border:1px solid var(--line, #2a2f3a);background:var(--panel, #11151d);color:var(--accent, #60a5fa);font-family:var(--mono, monospace);font-size:11px;";
        badge.textContent = gitParts.join(" · ");
        head.appendChild(badge);
      }
      card.appendChild(head);

      const summary = document.createElement("div");
      summary.className = "bp-handoff-summary";
      summary.setAttribute("data-testid", "handoff-summary");
      summary.style.cssText = "font-size:13px;line-height:1.45;color:var(--text, #e5e7eb);";
      summary.textContent = h.summary || entry.text;
      card.appendChild(summary);

      if (h.note) {
        const note = document.createElement("div");
        note.className = "bp-handoff-note";
        note.style.cssText = "font-size:12px;color:var(--dim, #9ca3af);";
        note.textContent = `Note: ${h.note}`;
        card.appendChild(note);
      }

      if (h.patch_path) {
        const patchEl = document.createElement("div");
        patchEl.className = "bp-handoff-patch";
        patchEl.style.cssText = "font-family:var(--mono, monospace);font-size:11px;color:var(--dim, #9ca3af);";
        patchEl.textContent = `Saved patch: ${h.patch_path}`;
        card.appendChild(patchEl);
      }

      if (Array.isArray(h.refs) && h.refs.length > 0) {
        const refs = document.createElement("div");
        refs.style.cssText = "display:flex;flex-wrap:wrap;gap:6px;margin-top:2px;";
        h.refs.forEach((r, idx) => {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.setAttribute("data-testid", `handoff-ref-${idx}`);
          btn.title = r.label || "";
          btn.style.cssText = "display:inline-flex;align-items:center;gap:5px;padding:3px 8px;border:1px solid var(--line, #2a2f3a);background:var(--panel, #11151d);color:var(--text, #e5e7eb);font-size:12px;cursor:pointer;max-width:280px;min-width:0;";
          const mark = r.kind === "thread" ? "▸" : r.kind === "message" ? "“" : r.kind === "board" ? "▦" : "·";
          const markSpan = document.createElement("span");
          markSpan.style.cssText = "color:var(--accent, #60a5fa);flex-shrink:0;";
          markSpan.textContent = mark;
          const labelSpan = document.createElement("span");
          labelSpan.style.cssText = "overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0;";
          labelSpan.textContent = r.label || "";
          btn.append(markSpan, labelSpan);
          btn.addEventListener("click", () => {
            if (r.url) this.cb.onOpenLink?.(r.url);
          });
          refs.appendChild(btn);
        });
        card.appendChild(refs);
      }

      row.appendChild(card);
      return { fp, el: row };
    }

    if (entry.kind === "ask" && entry.ask) {
      const ask = entry.ask;
      if (ask.kind === "plan") {
        row.appendChild(this.renderPlanAsk(ask));
        return { fp, el: row };
      }
      const proposal = parseProposal(ask);
      if (proposal) {
        row.appendChild(this.proposals.card(proposal));
        return { fp, el: row };
      }
      const card = document.createElement("div");
      card.className = "bp-ask-card";
      card.setAttribute("data-testid", `ask-${ask.id}`);
      const top = document.createElement("div");
      top.className = "bp-ask-top";
      if (ask.head) {
        const head = document.createElement("div");
        head.className = "bp-ask-head";
        head.textContent = trs(ask.head);
        top.appendChild(head);
      }
      const q = document.createElement("div");
      q.className = "bp-ask-q";
      q.textContent = ask.question;
      if (ask.head) card.append(top, q);
      else { top.appendChild(q); card.appendChild(top); }
      // a sign-in card has its own Cancel; an approval's Deny is its way out
      if (ask.state === "open" && ask.kind === "input" && !ask.authServer) {
        const dismiss = document.createElement("button");
        dismiss.type = "button";
        dismiss.className = "bp-ask-dismiss";
        dismiss.setAttribute("data-testid", `ask-dismiss-${ask.id}`);
        dismiss.textContent = "×";
        dismiss.title = t("approval.dismiss", "Dismiss");
        dismiss.setAttribute("aria-label", dismiss.title);
        dismiss.addEventListener("click", () => this.cb.onAnswerAsk(ask.id, ""));
        top.appendChild(dismiss);
        // Escape inside the card dismisses it too, but never throws typed words away: with some, it only gives the keyboard back
        card.addEventListener("keydown", (e) => {
          if (e.key !== "Escape" || isImeEvent(e)) return;
          e.preventDefault();
          e.stopPropagation();
          const typed = card.querySelector<HTMLInputElement>(".bp-ask-other input")?.value.trim();
          if (typed) (document.activeElement as HTMLElement | null)?.blur();
          else this.cb.onAnswerAsk(ask.id, "");
        });
      }
      if (ask.state === "open" && ask.kind !== "approval" && this.cb.onOpenBrowser) {
        const open = document.createElement("button");
        open.type = "button";
        open.className = "bp-ask-browser";
        open.setAttribute("data-testid", `ask-browser-${ask.id}`);
        open.textContent = t("gpui.ask.open.browser", "Open Browser");
        open.addEventListener("click", () => this.cb.onOpenBrowser?.());
        card.appendChild(open);
      }
      if (ask.state === "open") {
        const opts = document.createElement("div");
        opts.className = "bp-ask-opts";
        const hasOptions = Boolean(ask.options && ask.options.length > 0);
        const isMulti = Boolean(ask.multi && hasOptions);
        const showOther = !hasOptions || ask.allowOther === true;
        let selected = this.askSelected.get(ask.id);
        if (!selected) {
          selected = new Set<string>();
          if (isMulti) this.askSelected.set(ask.id, selected);
        }
        let otherInput: HTMLInputElement | null = null;
        let longerMenu: HTMLElement | null = null;

        if (ask.kind === "approval" && hasOptions && ask.options) {
          const tool = toolNameFromHead(ask.head || ask.question || "");
          const projectName = this.thread?.project
            ? (this.cb.onGetProjectName?.(this.thread.project) || "").trim()
            : "";
          const nonDeny = ask.options.filter((o) => o.id !== "decline");
          const denyOpts = ask.options.filter((o) => o.id === "decline");
          for (const opt of nonDeny) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "bp-ask-opt-btn";
            const lbl = document.createElement("span");
            lbl.className = "bp-ask-opt-label";
            lbl.textContent = opt.id === "session" ? sessionButtonLabel(tool) : trs(opt.label);
            btn.appendChild(lbl);
            btn.addEventListener("click", () => this.cb.onAnswerAsk(ask.id, opt.id));
            opts.appendChild(btn);
          }
          if (this.cb.onDecideApproval) {
            const longerBtn = document.createElement("button");
            longerBtn.type = "button";
            longerBtn.className = "bp-ask-opt-btn";
            longerBtn.setAttribute("aria-expanded", "false");
            longerBtn.textContent = longerButtonLabel(false);

            const menu = document.createElement("div");
            menu.className = "bp-ask-longer-menu";
            menu.style.display = "none";
            menu.style.flexDirection = "column";
            menu.style.border = "1px solid var(--line, #2a2f3a)";
            menu.style.background = "var(--view, #0d1016)";
            menu.style.marginTop = "6px";

            let deciding = false;
            const menuButtons: HTMLButtonElement[] = [];
            const applyChoice = async (
              params: ApprovalDecideParams,
              noticeText: string,
            ) => {
              if (deciding) return;
              deciding = true;
              const threadId = this.thread?.id || "";
              for (const b of menuButtons) b.disabled = true;
              try {
                const ok = await this.cb.onDecideApproval?.(params);
                if (ok !== false && this.thread?.id === threadId) {
                  this.grantNotice = { threadId, text: noticeText };
                  this.renderGrantNotice();
                } else if (ok === false) {
                  deciding = false;
                  for (const b of menuButtons) b.disabled = false;
                }
              } catch {
                deciding = false;
                for (const b of menuButtons) b.disabled = false;
              }
            };

            const nowMs = Date.now();
            for (const hours of [24, 168, 720]) {
              const untilMs = nowMs + hours * 3_600_000;
              const item = document.createElement("button");
              item.type = "button";
              item.className = "bp-ask-opt-btn";
              item.style.width = "100%";
              item.style.textAlign = "left";
              item.style.border = "0";
              item.style.borderBottom = "1px solid var(--line, #2a2f3a)";
              item.textContent = longerPresetLabel(tool, hours, untilMs);
              item.addEventListener("click", () => {
                void applyChoice(
                  { id: ask.id, scope: "until_time", until_ms: untilMs, deny: false },
                  resolvedGrantNotice(tool, "until_time", hours, untilMs),
                );
              });
              menuButtons.push(item);
              menu.appendChild(item);
            }
            if (projectName) {
              const projItem = document.createElement("button");
              projItem.type = "button";
              projItem.className = "bp-ask-opt-btn";
              projItem.style.width = "100%";
              projItem.style.textAlign = "left";
              projItem.style.border = "0";
              projItem.textContent = longerProjectLabel(tool, projectName);
              projItem.addEventListener("click", () => {
                void applyChoice(
                  { id: ask.id, scope: "this_project", deny: false },
                  resolvedGrantNotice(tool, "this_project", undefined, undefined, projectName),
                );
              });
              menuButtons.push(projItem);
              menu.appendChild(projItem);
            }

            longerBtn.addEventListener("click", () => {
              const open = menu.style.display === "none";
              menu.style.display = open ? "flex" : "none";
              longerBtn.setAttribute("aria-expanded", open ? "true" : "false");
              longerBtn.textContent = longerButtonLabel(open);
              if (open) this.scrollToBottom();
            });
            opts.appendChild(longerBtn);
            longerMenu = menu;
          }
          for (const opt of denyOpts) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "bp-ask-opt-btn";
            const lbl = document.createElement("span");
            lbl.className = "bp-ask-opt-label";
            lbl.textContent = opt.id === "decline" ? trs("Deny") : trs(opt.label);
            btn.appendChild(lbl);
            btn.addEventListener("click", () => this.cb.onAnswerAsk(ask.id, opt.id));
            opts.appendChild(btn);
          }
        } else if (hasOptions && ask.options) {
          for (const opt of ask.options) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "bp-ask-opt-btn";
            const lbl = document.createElement("span");
            lbl.className = "bp-ask-opt-label";
            const isOn = isMulti && selected.has(opt.id);
            lbl.textContent = isMulti ? `${isOn ? "✓" : "○"} ${opt.label}` : opt.label;
            btn.appendChild(lbl);
            if (opt.primary) {
              btn.classList.add("primary");
            }
            if (opt.description) {
              const desc = document.createElement("span");
              desc.className = "bp-ask-opt-desc";
              desc.textContent = opt.description;
              btn.appendChild(desc);
            }
            if (isMulti) {
              if (isOn) btn.classList.add("selected");
              btn.setAttribute("aria-pressed", isOn ? "true" : "false");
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
              btn.addEventListener("click", () => {
                if (opt.authAction && ask.authServer) {
                  this.cb.onAnswerAsk(ask.id, `__oauth__:${opt.authAction}:${ask.authServer}`);
                } else {
                  this.cb.onAnswerAsk(ask.id, opt.id);
                }
              });
            }
            opts.appendChild(btn);
          }
        }
        if (opts.childNodes.length > 0) card.appendChild(opts);
        if (longerMenu) card.appendChild(longerMenu);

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
            inp.value = this.cb.askWords?.get(ask.id) ?? "";
            inp.addEventListener("input", () => this.cb.askWords?.set(ask.id, inp.value));
            inp.addEventListener("keydown", (e) => {
              if (isImeEvent(e)) return;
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
          card.appendChild(otherRow);
        }
      } else {
        this.askSelected.delete(ask.id);
        const ans = document.createElement("div");
        ans.className = "bp-ask-answered" + (ask.kind !== "approval" && !(ask.answered ?? "").trim() ? " is-dismissed" : "");
        ans.textContent = formatAnsweredAsk(ask);
        card.appendChild(ans);
      }
      row.appendChild(card);
      return { fp, el: row };
    }

    if (entry.kind === "assistant" && entry.push && entry.push.items.length > 0) {
      row.className = "bp-entry bp-entry-push" + (entry.push.urgent ? " is-urgent" : "");
      row.appendChild(this.renderPushCard(entry, entry.push));
      return { fp, el: row };
    }

    const hasBody = Boolean(entry.text && entry.text.trim().length > 0);
    const hasAtts = Boolean(entry.attachments && entry.attachments.length > 0);
    const hasAttached = Boolean(entry.attached && entry.attached.length > 0);

    row.append(...this.replyQuotes(entry));

    if (entry.card === "review" && entry.label) {
      row.classList.add("bp-entry-review");
      const head = document.createElement("div");
      head.className = "bp-entry-card-head";
      head.setAttribute("data-testid", "entry-review-head");
      const [what, ...rest] = entry.label.split(" · ");
      const name = document.createElement("b");
      name.textContent = what;
      head.append(name, rest.length ? " · " + rest.join(" · ") : "");
      row.appendChild(head);
    }

    if (hasBody) {
      const body = document.createElement("div");
      body.className = "bp-entry-body";
      const machine = machineOf(this.thread);
      learnLinks(machine, entry.links);
      if (entry.kind === "user") {
        body.appendChild(renderUserBody(machine, (entry.text || "").trimEnd(), entry.refs, entry.links, this.cb.onOpenLink, {
          onOpen: this.cb.onOpenLink ? (path) => this.cb.onOpenLink?.(path) : undefined,
          canOpenRef: this.cb.canOpenRef,
          onOpenRef: this.cb.onOpenRef,
        }));
      } else {
        body.appendChild(renderMarkdown(entry.kind === "note" && entry.tone === "warn" ? trs(entry.text || "") : entry.text || "", { onEditor: this.cb.onEditor, onOpenLink: this.cb.onOpenLink, files: entry.files, links: entry.links, linkMachine: machine, allowRelativePaths: this.allowsRelativePaths() }));
      }
      row.appendChild(body);
    }

    const openPath = this.cb.onOpenLink ? (path: string) => this.cb.onOpenLink?.(path) : undefined;
    const mediaThread = this.thread?.id;
    if (hasAtts && entry.attachments) {
      const atts = document.createElement("div");
      atts.className = "bp-entry-images";
      let number = 0;
      for (const a of entry.attachments) {
        const media = mediaKindOf(a.mime, a.name || a.path);
        const src = a.previewUrl || (media && a.path ? attachedFileUrl(a.path, true, mediaThread) : "");
        if (media && src) {
          atts.appendChild(mediaCard({ thread: mediaThread, kind: media, src, name: a.name || a.path || media, path: a.path, onOpen: openPath }).el);
        } else if (media) {
          const pill = document.createElement("span");
          pill.className = "bp-tool-pill bp-video-pill";
          pill.textContent = `${media === "video" ? "▶" : "♪"} ${a.name || a.path || media}`;
          atts.appendChild(pill);
        } else if (a.previewUrl || (a.id && a.mime?.startsWith("image/"))) {
          const img = document.createElement("img");
          img.className = "bp-reply-img";
          img.loading = "lazy";
          img.decoding = "async";
          if (a.previewUrl) img.src = a.previewUrl;
          else if (a.id && this.cb.hub) {
            const hub = this.cb.hub, id = a.id;
            this.pictures.show(img, "attachment:" + id, async () => {
              const { blob, mime, data } = await hub.rpc<{ blob?: string; mime?: string; data?: string }>("attachment.get", { id, metaOnly: hub.hasFeature("blobs") });
              return blob?.startsWith("/blob/") ? blob : mime && data ? `data:${mime};base64,${data}` : "";
            });
          }
          img.alt = a.name || "attachment";
          if (a.path && openPath) this.makeImageOpenable(img, a.path, openPath);
          const frame = document.createElement("div");
          frame.className = "bp-entry-picture";
          const badge = document.createElement("span");
          badge.className = "bp-image-number";
          badge.textContent = String(++number);
          frame.append(img, badge, mediaCopyButton("bp-tool-pill", () => originalPicture(img), img.alt, true));
          atts.appendChild(frame);
        } else if (a.path || a.name) {
          const pill = document.createElement("span");
          pill.className = "bp-tool-pill";
          pill.textContent = a.name || a.path || "image";
          atts.appendChild(pill);
          if (a.path) atts.append(mediaCopyButton("bp-tool-pill", () => attachedFileUrl(a.path!, false, mediaThread), a.name || a.path));
        }
      }
      if (atts.childElementCount > 0) row.appendChild(atts);
    }

    if (hasAttached && entry.attached) {
      const filesWrap = document.createElement("div");
      filesWrap.className = "bp-entry-images";
      for (const f of entry.attached) {
        const media = mediaKindOf(undefined, f.path || f.name);
        if (media) {
          filesWrap.appendChild(mediaCard({ thread: mediaThread, kind: media, src: attachedFileUrl(f.path, true, mediaThread), name: f.name || f.path, path: f.path, onOpen: openPath }).el);
        } else {
          const link = document.createElement("a");
          link.className = "bp-tool-pill";
          link.href = attachedFileUrl(f.path, false, mediaThread);
          link.download = f.name || "";
          link.textContent = f.name || f.path;
          filesWrap.append(link, mediaCopyButton("bp-tool-pill", () => link.href, link.download));
        }
      }
      if (filesWrap.childElementCount > 0) row.appendChild(filesWrap);
    }

    // a video or sound an agent names by its absolute path on a line of its own plays in place
    if (hasBody && !entry.live && entry.kind !== "user") {
      const attachedPaths = new Set((entry.attached ?? []).map((f) => f.path));
      const cards = ownLineMediaCards(entry.text || "", openPath, attachedPaths, mediaThread);
      if (cards) row.appendChild(cards);
    }

    if (entry.images && entry.images.length > 0) {
      const imgs = document.createElement("div");
      imgs.className = "bp-entry-images";
      for (const p of entry.images) {
        const img = document.createElement("img");
        img.className = "bp-reply-img";
        img.loading = "lazy";
        img.decoding = "async";
        img.alt = p;
        if (openPath) this.makeImageOpenable(img, p, openPath);
        this.pictures.show(img, `${entry.id}|${p}`, async () => {
          const res = await this.cb.onLoadImage(entry.imageEntry ?? entry.id, p);
          return res?.url ?? (res?.mime && res.data ? `data:${res.mime};base64,${res.data}` : "");
        });
        const frame = document.createElement("div");
        frame.className = "bp-entry-picture";
        frame.append(img, mediaCopyButton("bp-tool-pill", () => originalPicture(img), p, true));
        imgs.appendChild(frame);
      }
      row.appendChild(imgs);
    }

    const launched = dedupeLaunchedThreads(entry.launched);
    if (launched.length > 0) {
      const wrap = document.createElement("div");
      wrap.className = "bp-launched-row" + (entry.kind === "user" ? " is-user" : "");
      wrap.setAttribute("data-testid", "entry-launched-row");
      for (const item of launched) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-push-pill bp-launched-pill";
        btn.setAttribute("data-testid", "entry-launched-pill");
        btn.setAttribute("data-thread-id", item.threadId);
        btn.title = item.label;
        const branch = makeTinyIcon(["M6 3v12", "M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6z", "M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6z", "M18 9a9 9 0 0 1-9 9"]);
        branch.classList.add("bp-launched-branch");
        const word = document.createElement("span");
        word.className = "bp-push-link-word";
        word.textContent = item.label;
        const arrow = makeTinyIcon(["M7 17 17 7", "M7 7h10v10"]);
        btn.append(branch, word, arrow);
        btn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          this.cb.onOpenLink?.(item.url);
        });
        wrap.appendChild(btn);
      }
      row.appendChild(wrap);
    }

    row.appendChild(this.makeEntryActions(entry, entry.kind === "user", prevUserAt));
    return { fp, el: row, dispose: () => this.pictures.release(row) };
  }

  /** A picture in the timeline opens in the right viewer on a press (Enter or Space from the keyboard). */
  private makeImageOpenable(img: HTMLImageElement, path: string, open: (path: string) => void): void {
    img.classList.add("is-openable");
    img.tabIndex = 0;
    img.setAttribute("role", "button");
    img.title = t("viewer.open.in.viewer", "Open in the viewer");
    img.addEventListener("click", () => open(path));
    img.addEventListener("keydown", (e) => { if (!isImeEvent(e) && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); open(path); } });
  }

  private renderFoldRun({ run, firstId, summary }: Extract<DisplayRow, { kind: "fold" }>, existing?: HTMLElement): HTMLElement {
    const isOpen = this.openFolds.has(firstId);
    const art = existing ?? document.createElement("article");
    const box = existing?.querySelector<HTMLElement>(".bp-tool-fold") ?? document.createElement("div");
    const headBtn = existing?.querySelector<HTMLButtonElement>(".bp-tool-fold-head") ?? document.createElement("button");
    const caret = existing?.querySelector<HTMLElement>(".bp-tool-fold-caret") ?? document.createElement("span");
    const lbl = existing?.querySelector<HTMLElement>(".bp-tool-fold-lbl") ?? document.createElement("span");
    const toggle = (fromBottom: boolean) => {
      const key = `fold:${firstId}`;
      const index = this.rowIndices.get(key) ?? -1;
      const top = this.scrollEl.scrollTop;
      if (this.openFolds.has(firstId)) this.openFolds.delete(firstId);
      else this.openFolds.add(firstId);
      this.rowHeights.delete(key);
      this.heightIndex = undefined;
      if (fromBottom) {
        // Recompute the virtual window around the summary, not a stale
        // scrollTop that may now be thousands of rows past the drawer.
        const offset = (art.getBoundingClientRect?.().top ?? 0) - (this.scrollEl.getBoundingClientRect?.().top ?? 0);
        this.reconcileWindow(false, index, {
          key, mode: "dom", fallbackKeys: [], viewportOffset: Math.max(0, offset), offsetInRow: 0,
        }, Math.max(0, top + Math.min(0, offset)));
        headBtn.focus?.({ preventScroll: true });
      } else {
        this.reconcileWindow(false);
        this.scrollEl.scrollTop = top;
      }
    };
    if (!existing) {
      art.className = "bp-entry bp-entry-fold";
      art.setAttribute("data-entry-id", `fold:${firstId}`);
      box.className = "bp-tool-fold";
      headBtn.type = "button";
      headBtn.className = "bp-tool-fold-head";
      headBtn.setAttribute("data-testid", `tool-fold-${firstId}`);
      caret.className = "bp-tool-fold-caret";
      lbl.className = "bp-tool-fold-lbl";
      headBtn.append(caret, lbl);
      headBtn.addEventListener("click", () => toggle(false));
      box.appendChild(headBtn);
      art.appendChild(box);
    }
    headBtn.setAttribute("aria-expanded", String(isOpen));
    caret.textContent = isOpen ? "▾" : "▸";
    lbl.textContent = foldLabel(summary);
    const previous = box.querySelector<HTMLElement>(".bp-tool-fold-list");
    const footer = box.querySelector<HTMLButtonElement>(".bp-tool-fold-collapse");
    if (!isOpen) { previous?.remove(); footer?.remove(); }

    // Lazily mount the run's full rows only when expanded (PR #1807 parity)
    if (isOpen) {
      const list = previous ?? document.createElement("div");
      list.className = "bp-tool-fold-list";
      list.setAttribute("data-testid", `tool-fold-list-${firstId}`);
      let lines = 0;
      for (const [index, item] of run.entries()) {
        const thought = isThought(item);
        const steer = !thought && isSteerEntry(item);
        const old = list.childNodes[index] as HTMLElement | undefined;
        const row = old ?? document.createElement("div");
        row.className = "bp-tool-fold-row" + (steer ? " is-steer" : "");
        row.setAttribute("data-entry-id", item.id);

        const tag = old?.querySelector<HTMLElement>(".bp-tool-fold-tag") ?? document.createElement("span");
        tag.className = "bp-tool-fold-tag";
        const name = thought ? trs("thinking") : steer
          ? "steer"
          : item.kind === "step"
            ? "step"
            : item.tool?.name || item.label || "tool";

        if (tag.textContent !== name) tag.textContent = name;
        const rawDetail = steer
          ? steerBody(item.text || "")
          : item.kind === "step"
            ? item.label || item.text || ""
            : item.text || item.tool?.summary || "";
        if (run.length < 5 && lines < 8) lines += detailLines(rawDetail);
        const detail = old?.querySelector<HTMLElement>(".bp-tool-fold-detail") ?? document.createElement("div");
        detail.className = "bp-tool-fold-detail";
        if (thought) {
          // Keep complete Markdown and clickable links. Appending a call must
          // not rebuild already visible thoughts or disturb a text selection.
          const digest = entryTextDigest(item);
          if (detail.getAttribute("data-thought") !== digest) {
            detail.replaceChildren(renderMarkdown(rawDetail, {
              onEditor: this.cb.onEditor, onOpenLink: this.cb.onOpenLink, allowRelativePaths: this.allowsRelativePaths(),
            }));
            detail.setAttribute("data-thought", digest);
          }
        } else {
          if (detail.getAttribute("data-thought")) detail.removeAttribute("data-thought");
          const text = formatFoldDetail(rawDetail);
          if (detail.textContent !== text) detail.textContent = text;
        }

        if (!old) { row.append(tag, detail); list.appendChild(row); }
        row.querySelector(".bp-open-editor")?.remove();
        const path = item.files?.[0]?.absPath || (/^(read|write|edit|update|patch)/i.test(name) && /^[^\n]+\.[a-z0-9]+(?::\d+){0,2}$/i.test(rawDetail) ? rawDetail : "");
        if (path && this.cb.onEditor) row.append(editorButton(() => this.cb.onEditor?.(path)));
      }
      while (list.childNodes.length > run.length) list.removeChild(list.childNodes[run.length]);
      if (!previous) box.appendChild(list);
      if (run.length < 5 && lines < 8) footer?.remove();
      else if (!footer) {
        const close = document.createElement("button");
        close.type = "button";
        close.className = "bp-tool-fold-collapse";
        close.setAttribute("data-testid", `tool-collapse-${firstId}`);
        const up = document.createElement("span");
        up.className = "bp-tool-fold-caret";
        up.setAttribute("aria-hidden", "true");
        up.textContent = "▴";
        close.append(up, t("gpui.c.term.collapse", "Collapse"));
        close.addEventListener("click", () => toggle(true));
        box.appendChild(close);
      }
    }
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
      const copyWord = t("common.copy", "Copy");
      const copyLbl = document.createElement("span");
      copyLbl.textContent = copyWord;
      copyBtn.append(
        makeTinyIcon(["M9 9h11v11H9z", "M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"]),
        copyLbl,
      );
      copyBtn.addEventListener("click", () => {
        copyText(ask.question).then(() => {
          copyBtn.classList.add("copied");
          copyLbl.textContent = t("web.clone.copied", "Copied");
          window.setTimeout(() => {
            copyBtn.classList.remove("copied");
            copyLbl.textContent = copyWord;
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
        inp.value = this.cb.askWords?.get(ask.id) ?? "";

        const sendBtn = document.createElement("button");
        sendBtn.type = "button";
        sendBtn.className = "bp-plan-revise-send";
        sendBtn.setAttribute("data-testid", "plan-revise-send");
        sendBtn.textContent = t("gpui.ask.plan.sendrev", "Send revision");
        sendBtn.disabled = inp.value.trim().length === 0;

        const submitRevision = () => {
          const val = inp.value.trim();
          if (!val) return;
          // the drawer stays, with the words, until the hub closes the question
          this.cb.onAnswerAsk(ask.id, `revise:${val}`);
        };
        const closeDrawer = () => {
          this.closePlanRevise();
        };

        drawer.addEventListener("keydown", (e) => {
          if (isImeEvent(e)) return;
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            closeDrawer();
          }
        });
        inp.addEventListener("input", () => {
          this.cb.askWords?.set(ask.id, inp.value);
          sendBtn.disabled = inp.value.trim().length === 0;
        });
        inp.addEventListener("keydown", (e) => {
          if (isImeEvent(e)) return;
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

  /** The thread's unread push cards, over its timeline: how many, how many need the person, and the two things to do about them. */
  private renderPushSummaryBar(): void {
    let unread = 0;
    let needs = 0;
    let latest = "";
    for (const e of this.entries) {
      if (e.kind !== "assistant" || !e.push || e.push.acked) continue;
      unread += e.push.items.length;
      needs += e.push.items.filter((i) => i.kind === "needs_you").length;
      latest = e.id;
    }
    if (unread === 0) {
      this.pushBannerEl.classList.add("bp-hidden");
      this.pushBannerEl.replaceChildren();
      return;
    }
    this.pushBannerEl.classList.remove("bp-hidden");
    const row = document.createElement("div");
    row.className = "bp-push-summary-row";

    const dot = document.createElement("span");
    dot.className = "bp-push-dot " + (needs > 0 ? "tone-warn" : "tone-accent");
    const lbl = document.createElement("span");
    lbl.className = "bp-push-summary-lbl";
    lbl.textContent = t("push.card.unread", "{n} unread", { n: unread });
    row.append(dot, lbl);
    if (needs > 0) {
      const urg = document.createElement("span");
      urg.className = "bp-push-summary-urgent";
      urg.textContent = "· " + t("push.card.needyou", "{n} need you", { n: needs });
      row.appendChild(urg);
    }
    const gap = document.createElement("span");
    gap.className = "bp-push-gap";
    row.appendChild(gap);

    const jump = document.createElement("button");
    jump.type = "button";
    jump.className = "bp-push-word";
    jump.textContent = t("push.card.jump", "Jump to latest");
    jump.addEventListener("click", () => { if (latest) this.goTo(latest); });
    const ackAll = document.createElement("button");
    ackAll.type = "button";
    ackAll.className = "bp-push-word";
    ackAll.setAttribute("data-testid", "push-ack-all");
    ackAll.textContent = t("push.card.markallread", "Mark all read");
    ackAll.addEventListener("click", () => {
      const tid = this.thread?.id ?? "";
      const changed: string[] = [];
      for (const e of this.entries) {
        if (e.push && !e.push.acked) {
          e.push.acked = true;
          changed.push(e.id);
        }
      }
      this.renderEntries(false);
      if (!tid) return;
      Promise.resolve(this.cb.onAckAllPush?.(tid)).catch(() => {
        if (this.thread?.id !== tid) return;
        let any = false;
        for (const id of changed) {
          const cur = this.entries.find((x) => x.id === id)?.push;
          if (cur && cur.acked) { cur.acked = false; any = true; }
        }
        if (any) this.renderEntries(false);
      });
    });
    row.append(jump, ackAll);
    this.pushBannerEl.replaceChildren(row);
  }

  /** The lines over a message that say what it answers; a click goes there. */
  private replyQuotes(entry: EntryItem): HTMLElement[] {
    return answeredBy(entry).filter((r) => r.quote).map(({ id, quote }) => {
      const rq = document.createElement("div");
      rq.className = "bp-reply-quote";
      rq.textContent = t("gpui.b.in.reply.to", "↩ In reply to: {quote}", { quote });
      rq.setAttribute("role", "button");
      rq.tabIndex = 0;
      rq.setAttribute("data-testid", "entry-reply-quote");
      const go = () => { if (this.cb.onGoToEntry) this.cb.onGoToEntry(id); else this.goTo(id); };
      rq.addEventListener("click", go);
      rq.addEventListener("keydown", (e) => { if (!isImeEvent(e) && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); go(); } });
      return rq;
    });
  }

  /**
   * A mailroom push card: one update, or a burst of them in one box. Every word is the hub's: `title` is plain (a folded row, a read card's line),
   * `titleMd`, `previewMd`, `bodyMd` and `nextMd` are Markdown drawn as a reply's is, so no mark is ever shown raw and nothing is cut inside one.
   */
  private renderPushCard(entry: EntryItem, push: EntryPush): HTMLElement {
    const items = push.items;
    const acked = Boolean(push.acked);
    const ackKey = `acked:${entry.id}`;
    const ts = formatTime24(entry.at);
    const el = <K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, text?: string): HTMLElementTagNameMap[K] => {
      const n = document.createElement(tag);
      n.className = cls;
      if (text !== undefined) n.textContent = text;
      return n;
    };
    const toneClass = (tone?: string) => {
      switch (tone) {
        case "warn": return "tone-warn";
        case "ok": return "tone-ok";
        case "accent": return "tone-accent";
        case "bad": return "tone-bad";
        default: return "tone-dim";
      }
    };
    const toggle = (key: string) => {
      if (this.expandedPush.has(key)) this.expandedPush.delete(key);
      else this.expandedPush.add(key);
      this.renderEntries(false);
    };
    const md = (text: string): DocumentFragment =>
      renderMarkdown(text, { onEditor: this.cb.onEditor, onOpenLink: this.cb.onOpenLink, files: entry.files, links: entry.links, linkMachine: machineOf(this.thread), allowRelativePaths: false });
    /** A field's Markdown, or its plain words from a hub that sends none. */
    const rich = (cls: string, mdText: string | undefined, plain: string | undefined): HTMLElement => {
      const box = el("div", cls);
      if (mdText && mdText.trim()) box.appendChild(md(mdText));
      else box.textContent = plain ?? "";
      return box;
    };
    const kind = (tone: string | undefined, label: string, lit: boolean): HTMLElement => {
      const k = el("span", `bp-push-kind ${lit ? toneClass(tone) : "is-read"}`);
      k.append(el("span", "bp-push-dot"), el("span", "bp-push-kind-word", label));
      return k;
    };
    const projectLabel = ({ project }: EntryPushItem): HTMLElement[] => {
      if (!project?.title?.trim()) return [];
      const owner = el("span", "bp-push-project");
      owner.title = project.title;
      owner.append(makeProjectBadge(project.icon, project.css, 14), el("span", "bp-push-project-name", project.title));
      return [owner];
    };
    const arrow = (): SVGSVGElement => makeTinyIcon(["M15 3h6v6", "M10 14 21 3", "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"]);
    const linkBtn = (cls: string, label: string, url: string): HTMLElement => {
      // an address outside Backplane is a real link (a new tab, as a web link in a reply is); the rest is the hub's to resolve
      if (pushLinkTarget(url) === "web") {
        const a = el("a", cls);
        a.href = url.trim();
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        a.append(el("span", "bp-push-link-word", label), arrow());
        a.addEventListener("click", (ev) => ev.stopPropagation());
        return a;
      }
      const btn = el("button", cls);
      btn.type = "button";
      btn.append(el("span", "bp-push-link-word", label), arrow());
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        this.cb.onOpenLink?.(url.trim(), this.thread?.project);
      });
      return btn;
    };

    // A card that was read: one line, opened again by a click.
    if (acked && !this.expandedPush.has(ackKey)) {
      const first = items[0];
      const rcpt = el("div", "bp-push-receipt");
      rcpt.setAttribute("data-testid", `push-rcpt-${entry.id}`);
      rcpt.setAttribute("role", "button");
      rcpt.tabIndex = 0;
      const open = () => { this.expandedPush.add(ackKey); this.renderEntries(false); };
      rcpt.addEventListener("click", open);
      rcpt.addEventListener("keydown", (e) => { if (!isImeEvent(e) && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); open(); } });
      const ok = el("span", "bp-push-receipt-ok");
      ok.appendChild(makeTinyIcon(["M20 6 9 17l-5-5"]));
      rcpt.append(
        ok,
        el("span", "bp-push-receipt-kind", items.length === 1 ? (first.badge || "UPDATE") : t("push.card.updates", "{n} UPDATES", { n: items.length })),
        ...projectLabel(first),
        el("span", "bp-push-receipt-title", first.title),
      );
      const link = pushLinks(first)[0];
      if (link) rcpt.appendChild(linkBtn("bp-push-textlink", link.label, link.url));
      if (ts) rcpt.appendChild(el("span", "bp-push-time", ts));
      return rcpt;
    }

    const makeAckBtn = (): HTMLButtonElement => {
      const btn = el("button", acked ? "bp-push-word" : "bp-push-ack");
      btn.type = "button";
      btn.setAttribute("data-testid", `push-ack-${entry.id}`);
      if (acked) btn.textContent = t("push.card.markunread", "Mark unread");
      else { btn.title = t("push.card.markread", "Mark read"); btn.setAttribute("aria-label", btn.title); btn.appendChild(makeTinyIcon(["M20 6 9 17l-5-5"])); }
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        const prev = acked;
        const next = !acked;
        const tid = this.thread?.id ?? "";
        const wasExpanded = this.expandedPush.has(ackKey);
        push.acked = next;
        if (next) this.expandedPush.delete(ackKey);
        this.renderEntries(false);
        Promise.resolve(this.cb.onAckPush?.(entry.id, next)).catch(() => {
          if (this.thread?.id !== tid) return;
          const cur = this.entries.find((x) => x.id === entry.id)?.push;
          if (!cur || cur.acked !== next) return;
          cur.acked = prev;
          if (wasExpanded) this.expandedPush.add(ackKey);
          this.renderEntries(false);
        });
      });
      return btn;
    };
    /** Copy and Reply (and Delete), shown while the pointer or the keyboard is on the card. */
    const makeTools = (): HTMLElement => {
      const foot = el("div", "bp-entry-foot bp-push-tools");
      const copyBtn = el("button", "bp-entry-act");
      copyBtn.type = "button";
      const copyLbl = t("common.copy", "Copy");
      const copySpan = el("span", "", copyLbl);
      copyBtn.append(makeTinyIcon(["M9 9h11v11H9z", "M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"]), copySpan);
      copyBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        copyText(entry.text || "").then(() => {
          copySpan.textContent = "✓";
          window.setTimeout(() => { copySpan.textContent = copyLbl; }, 1000);
        }).catch(() => {});
      });
      const replyBtn = el("button", "bp-entry-act");
      replyBtn.type = "button";
      replyBtn.append(makeTinyIcon(["M9 17l-5-5 5-5", "M20 18v-2a4 4 0 0 0-4-4H4"]), el("span", "", t("reply.action", "Reply")));
      replyBtn.addEventListener("click", (ev) => { ev.stopPropagation(); this.cb.onReplyEntry(entry); });
      const delEl = this.makeDeleteSlot(entry);
      foot.append(copyBtn, replyBtn, ...(delEl ? [delEl] : []));
      return foot;
    };
    const makeNext = (item: EntryPushItem): HTMLElement | null => {
      if (!item.next) return null;
      const row = el("div", "bp-push-next");
      row.append(el("span", "bp-push-next-lbl", t("push.card.next", "NEXT")), rich("bp-push-next-text bp-push-md", item.nextMd, item.next));
      return row;
    };
    const makeActions = (item: EntryPushItem): HTMLElement | null => {
      const links = pushLinks(item);
      const checked = item.checks === "passed" || item.checks === "failed";
      if (links.length === 0 && !checked) return null;
      const row = el("div", "bp-push-actions");
      links.forEach((l, i) => row.appendChild(linkBtn("bp-push-pill" + (item.kind === "needs_you" && i === 0 ? " is-primary" : ""), l.label, l.url)));
      if (checked) {
        const ok = item.checks === "passed";
        const chk = el("span", "bp-push-checks " + (ok ? "ok" : "bad"));
        chk.append(makeTinyIcon(ok ? ["M20 6 9 17l-5-5"] : ["M18 6 6 18", "m6 6 12 12"]), el("span", "", ok ? t("push.card.checks.passed", "checks passed") : t("push.card.checks.failed", "checks failed")));
        row.appendChild(chk);
      }
      return row;
    };
    /** An item's body: its preview while folded (with Show more), all of it when open, or when it is short (no `previewMd`). */
    const makeBody = (item: EntryPushItem, foldKey: string | null): HTMLElement[] => {
      const whole = (item.bodyMd ?? item.body ?? "").trim();
      if (!whole) return [];
      const folds = foldKey !== null && Boolean(item.previewMd && item.previewMd.trim());
      const open = !folds || this.expandedPush.has(foldKey!);
      const out: HTMLElement[] = [open ? rich("bp-push-body bp-push-md", item.bodyMd, item.body) : rich("bp-push-body bp-push-md", item.previewMd, item.body)];
      if (folds) {
        const more = el("button", "bp-push-word bp-push-more", open ? t("push.card.less", "Show less") : t("push.card.more", "Show more"));
        more.type = "button";
        more.setAttribute("aria-expanded", String(open));
        more.addEventListener("click", (ev) => { ev.stopPropagation(); toggle(foldKey!); });
        out.push(more);
      }
      return out;
    };

    const urgentNow = Boolean(push.urgent) && !acked;
    const card = el("div", "bp-push" + (urgentNow ? " is-urgent" : "") + (acked ? " is-read" : ""));
    card.setAttribute("data-testid", `push-${entry.id}`);
    card.append(...this.replyQuotes(entry));

    if (items.length === 1) {
      const item = items[0];
      const head = el("div", "bp-push-head");
      head.append(kind(item.tone, item.badge || "UPDATE", !acked), ...projectLabel(item), el("span", "bp-push-src", item.source ?? ""), makeTools());
      if (ts) head.appendChild(el("span", "bp-push-time", ts));
      head.appendChild(makeAckBtn());
      card.append(head, rich("bp-push-title bp-push-md", item.titleMd, item.title), ...makeBody(item, entry.id));
      const next = makeNext(item);
      if (next) card.appendChild(next);
      const actions = makeActions(item);
      if (actions) card.appendChild(actions);
      return card;
    }

    // A burst: several updates in one box, each a row that opens.
    card.classList.add("bp-push-burst");
    const needsCount = items.filter((i) => i.kind === "needs_you").length;
    const allOpen = this.expandedPush.has(entry.id);
    const head = el("div", "bp-push-head");
    head.appendChild(kind(push.urgent ? "warn" : items[0].tone, t("push.card.updates", "{n} UPDATES", { n: items.length }), !acked));
    if (needsCount > 0) head.appendChild(el("span", "bp-push-needs", "· " + t("push.card.needyou.caps", "{n} NEED YOU", { n: needsCount })));
    head.append(el("span", "bp-push-src"), makeTools());
    const all = el("button", "bp-push-word", allOpen ? t("push.card.collapse", "Collapse all") : t("push.card.expand", "Expand all"));
    all.type = "button";
    all.setAttribute("aria-expanded", String(allOpen));
    all.addEventListener("click", () => toggle(entry.id));
    head.appendChild(all);
    if (ts) head.appendChild(el("span", "bp-push-time", ts));
    head.appendChild(makeAckBtn());
    card.appendChild(head);

    items.forEach((item, idx) => {
      const isUrg = item.kind === "needs_you";
      const rowKey = `${entry.id}:${idx}`;
      const links = pushLinks(item);
      const hasDetail = Boolean((item.body && item.body.trim()) || item.checks || item.next || links.length > 1 || (item.title ?? "").length > 80);
      const rowOpen = allOpen || isUrg || this.expandedPush.has(rowKey);
      const opens = hasDetail && !isUrg && !allOpen;

      const row = el("div", "bp-push-row" + (opens ? " expandable" : "") + (rowOpen ? " is-open" : ""));
      if (opens) {
        row.setAttribute("role", "button");
        row.tabIndex = 0;
        row.setAttribute("aria-expanded", String(rowOpen));
        row.addEventListener("click", (ev) => {
          // a click on a link, or one that ends a selection of the words, is not a press on the row
          if ((ev.target as HTMLElement).closest("a, button") || (window.getSelection()?.toString() ?? "") !== "") return;
          toggle(rowKey);
        });
        row.addEventListener("keydown", (e) => { if (!isImeEvent(e) && e.target === row && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); toggle(rowKey); } });
      }
      const top = el("div", "bp-push-row-top");
      top.append(kind(item.tone, item.badge || "UPDATE", !acked), ...projectLabel(item));
      top.appendChild(rowOpen ? rich("bp-push-row-title bp-push-md", item.titleMd, item.title) : el("span", "bp-push-row-title is-line", item.title));
      if (!rowOpen && links[0]) top.appendChild(linkBtn("bp-push-textlink", links[0].label, links[0].url));
      if (opens) top.appendChild(el("span", "bp-push-chev" + (rowOpen ? " open" : "")));
      row.appendChild(top);

      if (rowOpen) {
        const detail = el("div", "bp-push-row-detail");
        detail.append(...makeBody(item, null));
        const next = makeNext(item);
        if (next) detail.appendChild(next);
        const actions = makeActions(item);
        if (actions) detail.appendChild(actions);
        if (detail.childElementCount > 0) row.appendChild(detail);
      }
      card.appendChild(row);
    });
    return card;
  }
}
