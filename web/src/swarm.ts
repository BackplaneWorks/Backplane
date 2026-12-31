import { ChatFeed } from "./chat-feed";
// Swarm board view: full parity with GPUI desktop and mobile swarm rooms.
// Uses the shared DOM-only markdown renderer (`md.ts`), incremental post DOM
// reconciliation (so native text selection across posts is preserved across
// updates), sticky-bottom scroll with a "Latest" jump button, member chips,
// synthesis cards, claim file chips, and image previews.
// A swarm across linked machines (the hub's bots/xswarm.rs) draws what the hub
// says of them, in the hub's own words: a member elsewhere carries its machine's
// badge (`@Desk`) on its chip, its posts and its claims, a member here none;
// `room.sync` is the strip under the bar (where the swarm runs; what is wrong
// or was just put right); Add member offers the linked machines (`room.machines`).
import { el, isImeEvent } from "./dom";
import { preparePostImage, type PostImage } from "./image-upload";
import { Pictures } from "./picture-again";
import { showSmallPicture } from "./small-picture";
import { ImageUrlCache } from "./snapshot-cache";
import { t, trs } from "./i18n";
import type { MessageLink } from "./ref-links";
import { pictureState } from "./picture-state";
import { DeleteAsk, postDeletable, withoutEntry } from "./message-delete";
import { renderMarkdown } from "./md";
import { formatAge } from "./sidebar";
import { compactModelLabel, matchesModelQuery, parsePickerResponse, type PickerProviderGroup } from "./model-picker-model";

export interface SwarmRoom {
  id: string;
  name: string;
  kind: string;
  project: string;
  goal: string;
  state: string;
  reason: string;
  by: string;
  /** a swarm across machines (absent for one that is not): where it runs, how its machines answer, what waits */
  sync: SwarmSync | null;
  /** where a member may be added, as the hub words it: This machine, then each linked one (none linked: empty, and no choice is shown) */
  places: SwarmPlace[];
}

export interface SwarmSync {
  /** "home": this machine orders the board; "replica": a copy of another machine's swarm */
  role: string;
  /** live | reconnecting | offline */
  state: string;
  title: string;
  /** what is wrong, or was just put right ("" when nothing is) */
  say: string;
  /** warn | ok | "" */
  tone: string;
  pending: number;
}

export interface SwarmPlace {
  /** the machine's link, "" for this machine */
  value: string;
  label: string;
  /** "" | "reconnecting…" | "offline" */
  note: string;
  /** false: it does not answer and cannot be picked */
  ok: boolean;
}

export interface SwarmMember {
  member: string;
  thread: string;
  name: string;
  color: string;
  role: string;
  provider: string;
  model: string;
  state: string;
  title: string;
  /** the machine it runs on, as this one names it ("" for a member here) */
  machine: string;
  /** `name@machine` ("name" here) */
  label: string;
  /** "" while its machine answers, else "reconnecting…" / "offline since 5m ago" */
  reachSay: string;
  /** one elsewhere: its machine, the link's state and when it was last heard, in a sentence */
  about: string;
}

export interface SwarmPost {
  id: string;
  from: string;
  thread: string;
  color: string;
  text: string;
  tags: string[];
  reply: string;
  mentions: string[];
  files: string[];
  images: string[];
  /** What the hub calls the Backplane references of `text`. */
  links: MessageLink[];
  guard: boolean;
  held: string;
  at: number;
  /** its author's machine ("" for one here) */
  machine: string;
  /** made on a copy while the swarm's home is away: it waits to be sent, and says for which machine */
  pending: boolean;
  pendingSay: string;
}

export interface SwarmClaim {
  post: string;
  thread: string;
  files: string[];
  state: string;
  /** a swarm across machines: the claim in one line ("held by critic@Desk", "waiting for builder") */
  line: string;
  /** its holder's machine is out of reach: what that means for the claim ("" otherwise) */
  say: string;
}

export interface SwarmBoardData {
  room: SwarmRoom;
  members: SwarmMember[];
  posts: SwarmPost[];
  claims: SwarmClaim[];
}

const draftKey = (room: string): string => `@room:${room}`;

export interface SwarmViewCallbacks {
  onLoad: (roomId: string, since?: string) => Promise<SwarmBoardData>;
  onPost: (roomId: string, text: string, attachments: PostImage[]) => Promise<void>;
  /** Where an unsent post is kept while its room is not on show. */
  drafts?: { get(key: string): string; set(key: string, text: string): void; clear(key: string): void };
  /** feature `delete`: the confirmed Delete of a post (the hub's `room.post.delete`); it rejects when the hub refuses */
  onDeletePost?: (roomId: string, postId: string) => Promise<void>;
  canDeletePosts?: () => boolean;
  onAct: (roomId: string, action: string, thread?: string) => Promise<void>;
  /** Add member: an agent like `provider`'s, with a role, on a linked machine (`machine`: its link, "" for this one); it rejects with the hub's refusal */
  onAdd?: (roomId: string, member: { provider: string; model: string; role: string; machine: string }) => Promise<void>;
  /** the agents and models a member may be (the hub's `thread.picker` for a member's thread), for Add member's choices */
  onLoadPicker?: (thread: string) => Promise<unknown>;
  onOpenThread: (threadId: string) => void;
  onOpenLink?: (href: string) => void;
  onLoadImage: (entryId: string, path: string) => Promise<{ url?: string; mime?: string; data?: string } | null>;
}

function str(o: Record<string, unknown>, k: string): string {
  const v = o[k];
  return typeof v === "string" ? v : "";
}

function strList(v: unknown): string[] {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.length > 0) : [];
}

function normMs(at: unknown): number {
  const n = typeof at === "number" ? at : 0;
  return n > 0 && n < 1e12 ? n * 1000 : n;
}

function safeHex(c: string): string {
  return /^#[0-9a-fA-F]{3,8}$/.test(c.trim()) ? c.trim() : "";
}

export function swarmEnded(state: string): boolean {
  return state === "done" || state === "stopped";
}

export function swarmPostLabels(p: SwarmPost): string[] {
  return p.guard ? [] : p.tags.filter((x) => x !== "synthesis");
}

/** Whether a swarm post renders as the person's right-aligned user bubble (matching regular thread user messages). */
export function isSwarmUserPost(p: SwarmPost): boolean {
  return !p.guard && !p.tags.includes("synthesis") && (p.from === "" || (p.from === "you" && p.thread === ""));
}

export function parseSwarmBoard(raw: unknown): SwarmBoardData {
  const o = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const r = (o.room && typeof o.room === "object" ? o.room : {}) as Record<string, unknown>;
  const room: SwarmRoom = {
    id: str(r, "id"),
    name: str(r, "name"),
    kind: str(r, "kind"),
    project: str(r, "project"),
    goal: str(r, "goal"),
    state: str(r, "state"),
    reason: str(r, "reason"),
    by: str(r, "by"),
    sync: parseSync(r.sync),
    places: Array.isArray(r.places)
      ? r.places
          .filter((m): m is Record<string, unknown> => Boolean(m && typeof m === "object"))
          .map((m) => ({ value: str(m, "value"), label: str(m, "label") || str(m, "value"), note: str(m, "note"), ok: m.ok !== false }))
      : [],
  };
  const members: SwarmMember[] = Array.isArray(o.members)
    ? o.members
        .filter((m): m is Record<string, unknown> => Boolean(m && typeof m === "object"))
        .map((m) => ({
          member: str(m, "member"),
          thread: str(m, "thread"),
          name: str(m, "name"),
          color: str(m, "color"),
          role: str(m, "role"),
          provider: str(m, "provider"),
          model: str(m, "model"),
          state: str(m, "state"),
          title: str(m, "title"),
          machine: str(m, "machine"),
          label: str(m, "label") || str(m, "name"),
          reachSay: str(m, "reachSay"),
          about: str(m, "about"),
        }))
    : [];
  const posts: SwarmPost[] = Array.isArray(o.posts)
    ? o.posts
        .filter((p): p is Record<string, unknown> => Boolean(p && typeof p === "object"))
        .map((p) => ({
          id: str(p, "id"),
          from: str(p, "from"),
          thread: str(p, "thread"),
          color: str(p, "color"),
          text: str(p, "text"),
          tags: strList(p.tags),
          reply: str(p, "reply"),
          mentions: strList(p.mentions),
          files: strList(p.files),
          images: strList(p.images),
          links: Array.isArray(p.links) ? p.links as MessageLink[] : [],
          guard: Boolean(p.guard),
          held: typeof p.held === "string" ? p.held : p.held === true ? "held" : "",
          at: normMs(p.at),
          machine: str(p, "machine"),
          pending: p.pending === true,
          pendingSay: str(p, "pendingSay"),
        }))
    : [];
  const claims: SwarmClaim[] = Array.isArray(o.claims)
    ? o.claims
        .filter((c): c is Record<string, unknown> => Boolean(c && typeof c === "object"))
        .map((c) => ({
          post: str(c, "post"),
          thread: str(c, "thread"),
          files: strList(c.files),
          state: str(c, "state"),
          line: str(c, "line"),
          say: str(c, "say"),
        }))
    : [];
  return { room, members, posts, claims };
}

function parseSync(v: unknown): SwarmSync | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  return {
    role: str(o, "role"),
    state: str(o, "state"),
    title: str(o, "title"),
    say: str(o, "say"),
    tone: str(o, "tone"),
    pending: typeof o.pending === "number" ? o.pending : 0,
  };
}

/** The badge of a member that runs on another machine: `@<machine>`; null for a member here. `off`: its machine does not answer. */
export function swarmMachineBadge(machine: string, off: boolean): HTMLElement | null {
  if (!machine) return null;
  const b = el("span", "bp-swarm-machine" + (off ? " off" : ""), `@${machine}`);
  b.setAttribute("data-testid", "swarm-machine-badge");
  // a long name is cut with an ellipsis: the whole of it is in the tooltip
  b.title = machine;
  return b;
}

/** Add member's machine choices as drawn: each place's label with its note ("Desk · offline"); one that is not ok cannot be picked. */
export function swarmMachineChoices(places: SwarmPlace[]): { value: string; label: string; ok: boolean }[] {
  return places.map((p) => ({ value: p.value, label: p.note ? `${p.label} · ${p.note}` : p.label, ok: p.ok }));
}

export function mergeSwarmBoard(prev: SwarmBoardData | null, incoming: SwarmBoardData, since: string): SwarmBoardData {
  if (!prev || !since || prev.room.id !== incoming.room.id) return incoming;
  const map = new Map<string, number>();
  // a post that waited for the swarm's home is listed again while it waits, and under its board id once it was sent
  const posts = prev.posts.filter((p) => !p.pending);
  for (let i = 0; i < posts.length; i++) map.set(posts[i].id, i);
  for (const p of incoming.posts) {
    const idx = map.get(p.id);
    if (idx !== undefined) posts[idx] = p;
    else {
      map.set(p.id, posts.length);
      posts.push(p);
    }
  }
  return { room: incoming.room, members: incoming.members, posts, claims: incoming.claims };
}

/** Bolds `@name` mentions in text nodes without touching `<code>`, `<pre>`, or `<a>`. */
export function highlightSwarmMentions(root: HTMLElement, mentions: string[], memberMap: Map<string, string>): void {
  if (mentions.length === 0) return;
  const names = new Set<string>();
  for (const m of mentions) {
    const mapped = memberMap.get(m) ?? memberMap.get(m.toLowerCase()) ?? m;
    const n = mapped.trim().toLowerCase();
    if (n) names.add(n);
  }
  if (names.size === 0) return;

  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const textNodes: Text[] = [];
  let node: Node | null;
  while ((node = walker.nextNode())) {
    const p = node.parentElement;
    if (!p || p.closest("code, pre, a")) continue;
    textNodes.push(node as Text);
  }
  const re = /@([A-Za-z0-9._-]+)/g;
  for (const tn of textNodes) {
    const raw = tn.nodeValue ?? "";
    if (!raw.includes("@")) continue;
    re.lastIndex = 0;
    let last = 0;
    let m: RegExpExecArray | null;
    let changed = false;
    const frag = document.createDocumentFragment();
    while ((m = re.exec(raw)) !== null) {
      if (!names.has(m[1].toLowerCase())) continue;
      changed = true;
      if (m.index > last) frag.appendChild(document.createTextNode(raw.slice(last, m.index)));
      const strong = document.createElement("strong");
      strong.className = "bp-swarm-mention";
      strong.textContent = m[0];
      frag.appendChild(strong);
      last = re.lastIndex;
    }
    if (changed) {
      if (last < raw.length) frag.appendChild(document.createTextNode(raw.slice(last)));
      tn.parentNode?.replaceChild(frag, tn);
    }
  }
}

function postSignature(p: SwarmPost, claimState: string, off: boolean): string {
  const links = p.links.length ? JSON.stringify(p.links) : "";
  return `${links}|${p.from}|${p.thread}|${p.color}|${p.held}|${p.guard ? 1 : 0}|${p.tags.join(",")}|${p.files.join(",")}|${p.images.join(",")}|${claimState}|${p.machine}|${off ? 1 : 0}|${p.pending ? p.pendingSay : ""}|${p.text}`;
}

export class SwarmView {
  private root: HTMLElement;
  private barEl: HTMLElement;
  private syncEl: HTMLElement;
  private addEl: HTMLElement;
  private addOpen = false;
  private addSubmitting = false;
  private addGen = 0;
  private addKey = "";
  /** Add member's form as filled so far: it is drawn again when its choices arrive or one is picked */
  private addForm = { provider: "", model: "", machine: "", role: "", modelQuery: "" };
  private addAgents: PickerProviderGroup[] | null = null;
  private addAgentsFor = "";
  private membersEl: HTMLElement;
  private scrollEl: HTMLElement;
  private feedEl: HTMLElement;
  private follow: ChatFeed;
  private composerEl: HTMLElement;
  private inputEl: HTMLTextAreaElement;
  private postBtn: HTMLButtonElement;
  private strip = el("div", "bp-swarm-pictures");
  private pictures: Array<PostImage & { preview: string }> = [];
  private posting = false;
  private errEl: HTMLElement;
  private cb: SwarmViewCallbacks;

  private roomId = "";
  /** The rooms with a post on its way. */
  private readonly going = new Set<string>();
  private gen = 0;
  private board: SwarmBoardData | null = null;
  private readonly deleteAsk = new DeleteAsk();
  /** puts the post whose Delete was pressed once back to its trash state (its row is drawn in place) */
  private deleteAskReset: (() => void) | null = null;

  /** The hub deleted a post of this room (`room.post.removed`, or this view's own delete answered): it leaves the board. */
  public removePost(roomId: string, postId: string): void {
    const b = this.board;
    if (!b || b.room?.id !== roomId) return;
    const posts = withoutEntry(b.posts, postId);
    if (posts === b.posts) return;
    this.board = { ...b, posts };
    this.renderBoard();
  }
  private postEls = new Map<string, { sig: string; el: HTMLElement }>();
  private postPictures = new Pictures(new ImageUrlCache(), showSmallPicture, pictureState);

  private pollTimer: number | null = null;
  private loadingGen = -1;

  constructor(container: HTMLElement, cb: SwarmViewCallbacks) {
    this.cb = cb;
    this.root = el("section", "bp-swarm-view bp-hidden");
    this.root.setAttribute("data-testid", "swarm-view");

    this.barEl = el("div", "bp-swarm-bar");
    this.syncEl = el("div", "bp-swarm-sync bp-hidden");
    this.syncEl.setAttribute("data-testid", "swarm-sync");
    this.addEl = el("div", "bp-swarm-add bp-hidden");
    this.addEl.setAttribute("data-testid", "swarm-add");
    this.membersEl = el("div", "bp-swarm-members");
    this.errEl = el("div", "bp-swarm-err bp-hidden");

    this.scrollEl = el("div", "bp-swarm-scroll");
    this.scrollEl.setAttribute("data-testid", "swarm-feed-scroll");
    this.feedEl = el("div", "bp-swarm-feed");
    this.scrollEl.appendChild(this.feedEl);

    this.follow = new ChatFeed(this.scrollEl);

    // Drag selection copy: strip hover Copy buttons and insert newlines between multiple posts.
    this.feedEl.addEventListener("copy", (e) => {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || sel.rangeCount === 0) return;
      const range = sel.getRangeAt(0);
      if (!this.feedEl.contains(range.commonAncestorContainer)) return;
      const frag = range.cloneContents();
      for (const btn of frag.querySelectorAll(".bp-swarm-copy, .bp-swarm-del, [data-bp-no-copy]")) btn.remove();
      const posts = frag.querySelectorAll("[data-swarm-post-id]");
      for (let i = 1; i < posts.length; i++) {
        posts[i].before(document.createTextNode("\n"));
      }
      if (e.clipboardData) {
        e.preventDefault();
        e.clipboardData.setData("text/plain", frag.textContent ?? "");
      }
    });

    this.composerEl = el("div", "bp-swarm-composer");
    this.inputEl = document.createElement("textarea");
    this.inputEl.className = "bp-swarm-input";
    this.inputEl.rows = 2;
    this.inputEl.placeholder = t("android.swarm.post.hint", "Post to the board…");
    this.inputEl.setAttribute("data-testid", "swarm-input");
    this.postBtn = el("button", "primary", t("android.post", "Post"));
    this.postBtn.type = "button";
    this.postBtn.setAttribute("data-testid", "swarm-post-btn");
    this.postBtn.disabled = true;

    this.inputEl.addEventListener("input", () => {
      this.cb.drafts?.set(draftKey(this.roomId), this.inputEl.value);
      this.updatePostButton();
    });
    const pick = document.createElement("input");
    pick.type = "file";
    pick.multiple = true;
    pick.accept = "image/png,image/jpeg,image/gif,image/webp,image/bmp,image/tiff";
    pick.hidden = true;
    pick.setAttribute("data-testid", "swarm-picker");
    pick.addEventListener("change", () => {
      if (pick.files) this.addPictures(Array.from(pick.files));
      pick.value = "";
    });
    const attach = el("button", "icon", "+");
    attach.type = "button";
    attach.title = t("composer.attach.tip", "Attach files or images (or paste an image)");
    attach.setAttribute("aria-label", attach.title);
    attach.addEventListener("click", () => pick.click());
    this.inputEl.addEventListener("paste", e => {
      const files = Array.from(e.clipboardData?.files ?? []);
      if (files.some(f => f.type.startsWith("image/"))) {
        e.preventDefault();
        this.addPictures(files);
      }
    });
    this.composerEl.addEventListener("dragover", e => e.preventDefault());
    this.composerEl.addEventListener("drop", e => {
      e.preventDefault();
      this.addPictures(Array.from(e.dataTransfer?.files ?? []));
    });
    this.composerEl.append(this.strip, pick, attach);
    this.inputEl.addEventListener("keydown", (e) => {
      if (isImeEvent(e)) return;
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        void this.submit();
      }
    });
    this.postBtn.addEventListener("click", () => { void this.submit(); });
    this.composerEl.append(this.inputEl, this.postBtn);

    const wrap = el("div", "bp-swarm-scroll-wrap");
    wrap.append(this.scrollEl, this.follow.bar);

    this.root.append(this.barEl, this.syncEl, this.membersEl, this.addEl, this.errEl, wrap, this.composerEl);
    container.appendChild(this.root);
  }

  public currentRoomId(): string { return this.roomId; }
  public currentRoom(): SwarmRoom | null { return this.board?.room ?? null; }

  /** A new connection to the hub is up: pictures that failed are asked for again. */
  public connected(): void {
    this.postPictures.connected();
  }

  public open(roomId: string): void {
    const changed = this.roomId !== roomId;
    this.roomId = roomId;
    const g = ++this.gen;
    // Reopening invalidates the pending picker reply too. Ask again on the new connection.
    if (!this.addAgents) { this.addAgentsFor = ""; this.addKey = ""; }
    if (changed) {
      this.resetComposer();
      this.inputEl.value = this.cb.drafts?.get(draftKey(roomId)) ?? "";
      this.posting = this.inputEl.disabled = this.going.has(roomId);
      this.updatePostButton();
      this.board = null;
      this.postEls.clear();
      this.postPictures.clear();
      this.feedEl.replaceChildren(el("div", "bp-dim bp-swarm-empty", t("common.loading", "Loading…")));
      this.barEl.replaceChildren();
      this.membersEl.replaceChildren();
      this.syncEl.classList.add("bp-hidden");
      this.addOpen = false;
      this.addSubmitting = false;
      this.addGen++;
      this.addKey = "";
      this.addEl.replaceChildren();
      this.addEl.classList.add("bp-hidden");
      this.follow.reset();
    }
    this.setError("");
    this.root.classList.remove("bp-hidden");
    this.follow.observe();
    this.stopPoll();
    void this.refresh(false, g).then(() => {
      if (g === this.gen && this.roomId === roomId) this.startPoll(g);
    });
  }

  public hide(): void {
    this.follow.disconnect();
    this.gen++;
    this.addGen++;
    this.addSubmitting = false;
    this.addKey = "";
    this.roomId = "";
    this.resetComposer();
    this.stopPoll();
    this.root.classList.add("bp-hidden");
  }

  public async refresh(incremental = true, expectedGen = this.gen): Promise<void> {
    if (!this.roomId || expectedGen !== this.gen || this.loadingGen === expectedGen) return;
    this.loadingGen = expectedGen;
    const id = this.roomId;
    const hasHeld = Boolean(this.board?.posts.some((p) => p.held !== ""));
    const since = incremental && !hasHeld && this.board && this.board.posts.length > 0
      ? this.board.posts[this.board.posts.length - 1].id
      : "";
    try {
      const next = await this.cb.onLoad(id, since || undefined);
      if (expectedGen !== this.gen || this.roomId !== id) return;
      this.setError("");
      this.board = mergeSwarmBoard(this.board, next, since);
      this.renderBoard();
    } catch (e) {
      if (expectedGen === this.gen && this.roomId === id && !this.board) {
        this.setError(e instanceof Error ? e.message : "Could not load swarm.");
      }
    } finally {
      if (this.loadingGen === expectedGen) this.loadingGen = -1;
    }
  }

  private pollGen = -1;
  private onVisibility = (): void => {
    if (this.pollGen !== this.gen || !this.roomId || (this.board && swarmEnded(this.board.room.state))) {
      this.stopPoll();
      return;
    }
    if (typeof document !== "undefined" && document.hidden) {
      this.clearPollTimer();
    } else {
      void this.refresh(true, this.pollGen);
      this.armPollTimer(this.pollGen);
    }
  };

  private armPollTimer(g: number): void {
    this.clearPollTimer();
    if (typeof document !== "undefined" && document.hidden) return;
    this.pollTimer = window.setInterval(() => {
      if (g !== this.gen || !this.roomId) { this.stopPoll(); return; }
      if (this.board && swarmEnded(this.board.room.state)) { this.stopPoll(); return; }
      if (typeof document !== "undefined" && document.hidden) { this.clearPollTimer(); return; }
      void this.refresh(true, g);
    }, 2500);
  }

  private clearPollTimer(): void {
    if (this.pollTimer !== null) {
      window.clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
  }

  private startPoll(g: number): void {
    this.stopPoll();
    if (!this.roomId || (this.board && swarmEnded(this.board.room.state))) return;
    this.pollGen = g;
    if (typeof document !== "undefined") document.addEventListener?.("visibilitychange", this.onVisibility);
    this.armPollTimer(g);
  }

  private stopPoll(): void {
    this.clearPollTimer();
    this.pollGen = -1;
    if (typeof document !== "undefined") document.removeEventListener?.("visibilitychange", this.onVisibility);
  }

  private setError(msg: string): void {
    this.errEl.textContent = msg;
    this.errEl.classList.toggle("bp-hidden", !msg);
  }

  private updatePostButton(): void {
    this.postBtn.disabled = this.posting || (!this.inputEl.value.trim() && !this.pictures.length)
      || this.pictures.some(image => !image.data);
  }

  private resetComposer(): void {
    for (const image of this.pictures) URL.revokeObjectURL(image.preview);
    this.pictures = [];
    this.strip.replaceChildren();
    this.inputEl.value = "";
    this.posting = this.inputEl.disabled = false;
    this.updatePostButton();
  }

  private addPictures(files: File[]): void {
    if (this.posting || !this.roomId) return;
    for (const file of files) {
      if (this.pictures.length >= 8) {
        this.setError(t("web.composer.maximages", "At most {max} attachments per message.", { max: 8 }));
        break;
      }
      if (!/^image\/(png|jpeg|gif|webp|bmp|tiff)$/.test(file.type)) {
        this.setError(t("android.picture.bad", "That picture could not be read."));
        continue;
      }
      const image = { name: file.name || "image", mime: file.type, data: "", preview: URL.createObjectURL(file) };
      this.pictures.push(image);
      const chip = el("button", "bp-swarm-picture");
      chip.type = "button";
      chip.title = t("common.remove", "Remove");
      const thumbnail = document.createElement("img");
      thumbnail.alt = image.name;
      thumbnail.src = image.preview;
      chip.append(thumbnail, "×");
      const remove = () => {
        if (this.posting || !this.pictures.includes(image)) return;
        this.pictures.splice(this.pictures.indexOf(image), 1);
        URL.revokeObjectURL(image.preview);
        this.strip.removeChild(chip);
        this.updatePostButton();
      };
      chip.addEventListener("click", remove);
      this.strip.appendChild(chip);
      this.updatePostButton();
      void preparePostImage(image, file).then(() => this.updatePostButton(), () => {
        if (!this.pictures.includes(image)) return;
        remove();
        this.setError(t("android.picture.bad", "That picture could not be read."));
      });
    }
  }

  private async submit(): Promise<void> {
    const text = this.inputEl.value.trim() && this.inputEl.value;
    this.updatePostButton();
    if (this.postBtn.disabled || !this.roomId) return;
    const id = this.roomId;
    const pictures = this.pictures;
    this.posting = this.inputEl.disabled = true;
    this.updatePostButton();
    this.going.add(id);
    try {
      await this.cb.onPost(id, text, pictures.map(({ name, mime, data }) => ({ name, mime, data })));
      this.going.delete(id);
      if (this.cb.drafts?.get(draftKey(id)).trim() === text.trim()) this.cb.drafts.clear(draftKey(id));
      if (this.roomId !== id) return;
      this.resetComposer();
      this.follow.end();
      await this.refresh(true, this.gen);
    } catch (e) {
      this.going.delete(id);
      if (this.roomId !== id) return;
      this.posting = this.inputEl.disabled = false;
      this.updatePostButton();
      this.setError(e instanceof Error ? e.message : "Failed to post.");
    }
  }

  private renderBoard(): void {
    const b = this.board;
    if (!b) return;

    // Status + goal + controls bar
    this.barEl.replaceChildren();
    const stateCls = b.room.state === "active" ? "bp-dot-work"
      : b.room.state === "paused" ? "bp-dot-need"
      : b.room.state === "done" ? "bp-dot-done"
      : "bp-dot-idle";
    const stWrap = el("div", "bp-swarm-state");
    stWrap.append(el("span", `bp-dot ${stateCls}`), el("span", "bp-swarm-state-word",
      b.room.reason ? `${b.room.state} (${b.room.reason})` : b.room.state || "idle"));
    this.barEl.appendChild(stWrap);

    if (b.room.goal) {
      this.barEl.appendChild(el("div", "bp-swarm-goal", b.room.goal));
    } else {
      this.barEl.appendChild(el("div", "bp-swarm-spacer"));
    }

    const acts = el("div", "bp-swarm-acts");
    const controls = b.room.state === "active" ? ["pause", "stop"]
      : b.room.state === "paused" ? ["resume", "stop"]
      : [];
    for (const act of controls) {
      const btn = el("button", act === "stop" ? "bp-btn-ghost bp-danger-text" : "bp-btn-ghost",
        act === "pause" ? t("gpui.swarm.pause", "Pause")
          : act === "resume" ? t("gpui.swarm.resume", "Resume")
          : t("gpui.swarm.stop", "Stop"));
      btn.type = "button";
      btn.addEventListener("click", () => {
        void this.cb.onAct(b.room.id, act).then(() => this.refresh(false, this.gen)).catch((e) => {
          this.setError(e instanceof Error ? e.message : `Could not ${act}`);
        });
      });
      acts.appendChild(btn);
    }
    const ended = swarmEnded(b.room.state);
    if (!ended && this.cb.onAdd && b.members.filter((m) => m.state !== "removed").length < 128) {
      const addBtn = el("button", "bp-btn-ghost", trs("Add member"));
      addBtn.type = "button";
      addBtn.setAttribute("data-testid", "swarm-add-open");
      addBtn.addEventListener("click", () => { this.addOpen = !this.addOpen; this.renderAdd(); });
      acts.appendChild(addBtn);
    } else {
      this.addOpen = false;
    }
    this.barEl.appendChild(acts);
    const wantAddKey = !this.addOpen
      ? ""
      : `${b.room.id}|${this.addAgentsFor === b.room.id ? (this.addAgents?.length ?? -1) : -2}|${JSON.stringify(b.room.places)}`;
    if (wantAddKey !== this.addKey) this.renderAdd();

    // A swarm across machines: where it runs and how each machine answers, then what is wrong or was just put right (the hub's words)
    const sync = b.room.sync;
    this.syncEl.classList.toggle("bp-hidden", !sync);
    this.syncEl.replaceChildren();
    if (sync) {
      this.syncEl.className = "bp-swarm-sync" + (sync.tone ? ` ${sync.tone}` : "");
      this.syncEl.setAttribute("data-state", sync.state);
      const dotCls = sync.state === "live" ? "bp-dot-done" : sync.state === "reconnecting" ? "bp-dot-need" : "bp-dot-need bp-dot-sq";
      this.syncEl.append(el("span", `bp-dot ${dotCls}`), el("span", "bp-swarm-sync-title", sync.title));
      if (sync.say) this.syncEl.appendChild(el("span", "bp-swarm-sync-say", sync.say));
    }

    // Members
    this.membersEl.replaceChildren();
    const memberMap = new Map<string, string>();
    for (const m of b.members) {
      if (m.member && m.name) memberMap.set(m.member, m.name);
      if (m.name) memberMap.set(m.name.toLowerCase(), m.name);
    }
    for (const m of b.members) {
      const col = safeHex(m.color);
      const gone = m.state === "removed";
      const chip = el("div", "bp-swarm-chip" + (gone ? " gone" : "") + (m.thread && !gone ? " clickable" : ""));
      const bar = el("span", "bp-swarm-chip-bar");
      if (col) bar.style.backgroundColor = col;
      const mCls = m.state === "working" ? "bp-dot-work" : m.state === "waiting" || m.state === "reconnecting" || m.state === "connecting" ? "bp-dot-need"
        : m.state === "offline" ? "bp-dot-need bp-dot-sq" : "bp-dot-idle";
      const nameEl = el("span", "bp-swarm-chip-name", m.name);
      if (col) nameEl.style.color = col;
      chip.append(bar, el("span", `bp-dot ${mCls}`), nameEl);
      // one on another machine: that machine's badge, and what is wrong with reaching it
      const badge = swarmMachineBadge(m.machine, m.reachSay !== "");
      if (badge) chip.appendChild(badge);
      if (m.role && m.role !== m.name) chip.appendChild(el("span", "bp-swarm-chip-role", m.role));
      if (m.reachSay) chip.appendChild(el("span", "bp-swarm-chip-reach", m.reachSay));
      chip.setAttribute("data-testid", `swarm-member-${m.label}`);
      if (m.thread && !gone) {
        chip.title = [m.title, [m.provider, m.model].filter(Boolean).join(" / "), m.state, m.about].filter(Boolean).join(" · ");
        chip.addEventListener("click", () => this.cb.onOpenThread(m.thread));
        if (!ended) {
          const rm = el("button", "bp-swarm-chip-rm", "×");
          rm.type = "button";
          rm.title = t("gpui.swarm.remove", "Remove");
          rm.setAttribute("aria-label", rm.title);
          rm.addEventListener("click", (e) => {
            e.stopPropagation();
            void this.cb.onAct(b.room.id, "remove", m.thread).then(() => this.refresh(false, this.gen)).catch(() => {});
          });
          chip.appendChild(rm);
        }
      }
      this.membersEl.appendChild(chip);
    }

    // Composer visibility
    this.composerEl.classList.toggle("bp-hidden", ended);

    // Posts (reconcile incrementally so selection is kept)
    if (b.posts.length === 0) {
      this.postEls.clear();
      this.postPictures.clear();
      this.feedEl.replaceChildren(el("div", "bp-dim bp-swarm-empty", t("android.swarm.none", "No posts yet.")));
      return;
    }

    // a claim's state; in a swarm across machines its line as the hub words it, after a tab ("\t!" ends one whose holder is out of reach)
    const claimStateByPost = new Map<string, string>();
    for (const c of b.claims) {
      if (c.post && !claimStateByPost.has(c.post)) claimStateByPost.set(c.post, c.line ? `${c.state}\t${c.line}${c.say ? "\t!" : ""}` : c.state);
    }
    const offThreads = new Set(b.members.filter((m) => m.reachSay !== "" && m.thread).map((m) => m.thread));


    const prevNodes = new Set(b.posts.map((p) => p.id));
    for (const [id, rec] of this.postEls) {
      if (!prevNodes.has(id)) {
        rec.el.remove();
        this.postPictures.release(rec.el);
        this.postEls.delete(id);
      }
    }
    const emptyEl = this.feedEl.querySelector(".bp-swarm-empty");
    if (emptyEl) emptyEl.remove();

    let cursor: Node | null = this.feedEl.firstChild;
    for (const p of b.posts) {
      const claimState = claimStateByPost.get(p.id) ?? "";
      const off = offThreads.has(p.thread);
      const sig = postSignature(p, claimState, off);
      let rec = this.postEls.get(p.id);
      if (!rec) {
        const node = this.buildPostEl(p, claimState, memberMap, off);
        rec = { sig, el: node };
        this.postEls.set(p.id, rec);
      } else if (rec.sig !== sig) {
        const node = this.buildPostEl(p, claimState, memberMap, off);
        if (rec.el === cursor) cursor = node;
        rec.el.replaceWith(node);
        this.postPictures.release(rec.el);
        rec.sig = sig;
        rec.el = node;
      }
      if (rec.el !== cursor) {
        this.feedEl.insertBefore(rec.el, cursor);
      } else {
        cursor = cursor.nextSibling;
      }
    }

    this.follow.update(b.posts);
    if (this.follow.pinned) this.follow.end();
  }

  /** Add member: an agent like the swarm's first member's, a role, and (with machines linked) where it runs. The hub's refusal is shown as it words it. */
  private renderAdd(): void {
    const b = this.board;
    this.addEl.classList.toggle("bp-hidden", !this.addOpen || !b);
    this.addEl.replaceChildren();
    if (!this.addOpen || !b) { this.addKey = ""; return; }
    this.addKey = `${b.room.id}|${this.addAgentsFor === b.room.id ? (this.addAgents?.length ?? -1) : -2}|${JSON.stringify(b.room.places)}`;
    const f = this.addForm;
    const like = b.members.find((m) => m.provider);
    if (!f.provider) { f.provider = like?.provider ?? "claude"; f.model = ""; }
    // the agents and models there are, as the composer's picker has them: asked once a board, for a member's thread here
    if (this.addAgentsFor !== b.room.id && this.cb.onLoadPicker) {
      this.addAgentsFor = b.room.id; this.addAgents = null;
      const room = b.room.id; const gen = this.gen;
      const mine = b.members.find((m) => m.thread && !m.machine)?.thread ?? "";
      void this.cb.onLoadPicker(mine).then((raw) => {
        if (gen !== this.gen || this.addAgentsFor !== room) return;
        this.addAgents = parsePickerResponse(raw).providers.filter((g) => g.provider);
        this.renderAdd();
      }).catch(() => { /* no choices: a member like the swarm's first */ });
    }
    const role = document.createElement("input");
    role.className = "bp-swarm-add-role";
    role.placeholder = trs("Role (optional)");
    role.value = f.role;
    role.setAttribute("data-testid", "swarm-add-role");
    role.addEventListener("input", () => { f.role = role.value; });
    const pickRow = (cls: string, testid: string, items: { value: string; label: string; ok: boolean; why: string }[], on: string, set: (v: string) => void): HTMLElement => {
      const rowEl = el("div", "bp-swarm-add-machines " + cls);
      for (const c of items) {
        const btn = el("button", "bp-swarm-pick" + (c.value === on ? " on" : ""), c.label);
        btn.type = "button";
        btn.disabled = !c.ok;
        if (c.why) btn.title = c.why;
        btn.setAttribute("data-testid", `${testid}-${c.value || "default"}`);
        btn.addEventListener("click", () => { set(c.value); this.renderAdd(); });
        rowEl.appendChild(btn);
      }
      return rowEl;
    };
    const agents = this.addAgents ?? [];
    const group = agents.find((g) => g.provider === f.provider);
    const provRow = agents.length > 0 ? pickRow("bp-swarm-add-agents", "swarm-add-provider", agents.map((g) => ({ value: g.provider, label: g.label || g.provider, ok: g.ok, why: g.why })), f.provider, (v) => { f.provider = v; f.model = ""; f.modelQuery = ""; }) : null;
    const hubDefault = group?.models.find((m) => m.value === "");
    const models = [
      { value: "", label: trs("default"), ok: hubDefault ? hubDefault.ok : true, why: hubDefault?.why ?? "", note: hubDefault?.note ?? "" },
      ...(group?.models ?? []).filter((m) => m.value).map((m) => ({ value: m.value, label: m.label || m.value, ok: m.ok, why: m.why, note: m.note || "" })),
    ];
    let modelSection: HTMLElement | null = null;
    if (group && models.length > 1) {
      modelSection = el("div", "bp-swarm-add-model-section");
      const listEl = el("div", "bp-swarm-add-machines bp-swarm-add-models");
      const renderModels = () => {
        listEl.replaceChildren();
        const filtered = !f.modelQuery.trim()
          ? models
          : models.filter((c) => matchesModelQuery(f.modelQuery, `${c.value} ${c.label} ${c.note}`));
        if (filtered.length === 0) {
          listEl.appendChild(el("span", "bp-swarm-add-empty", t("gpui.nothing.matches", "Nothing matches")));
          return;
        }
        for (const c of filtered) {
          const chipLabel = c.value ? compactModelLabel(c.value, c.label, c.note) : c.label;
          const btn = el("button", "bp-swarm-pick" + (c.value === f.model ? " on" : ""), chipLabel);
          btn.type = "button";
          btn.disabled = !c.ok;
          if (c.why) btn.title = c.why;
          else if (c.note && c.note !== c.label) btn.title = c.note;
          btn.setAttribute("data-testid", `swarm-add-model-${c.value || "default"}`);
          btn.addEventListener("click", () => { f.model = c.value; renderModels(); });
          listEl.appendChild(btn);
        }
      };
      if (models.filter((m) => m.value !== "").length > 8) {
        const search = document.createElement("input");
        search.type = "search";
        search.className = "bp-swarm-add-model-search";
        search.placeholder = t("gpui.search.models", "Search models");
        search.value = f.modelQuery;
        search.setAttribute("data-testid", "swarm-add-model-search");
        search.addEventListener("input", () => { f.modelQuery = search.value; renderModels(); });
        modelSection.appendChild(search);
      }
      renderModels();
      modelSection.appendChild(listEl);
    }
    const choices = swarmMachineChoices(b.room.places);
    if (!choices.some((c) => c.value === f.machine && c.ok)) f.machine = "";
    const picks = choices.length > 0 ? pickRow("", "swarm-add-machine", choices.map((c) => ({ value: c.value, label: c.label, ok: c.ok, why: "" })), f.machine, (v) => { f.machine = v; }) : null;
    if (picks) for (const btn of Array.from(picks.children)) { const id = btn.getAttribute("data-testid") ?? ""; if (id === "swarm-add-machine-default") btn.setAttribute("data-testid", "swarm-add-machine-here"); }
    const cancel = el("button", "bp-btn-ghost", t("common.cancel", "Cancel"));
    cancel.type = "button";
    cancel.addEventListener("click", () => { this.addOpen = false; this.addForm = { provider: "", model: "", machine: "", role: "", modelQuery: "" }; this.renderAdd(); });
    const go = el("button", "primary", trs("Add"));
    go.type = "button";
    go.disabled = this.addSubmitting;
    go.setAttribute("data-testid", "swarm-add-go");
    go.addEventListener("click", () => {
      if (this.addSubmitting) return;
      const addGen = this.addGen;
      const room = b.room.id;
      this.addSubmitting = true;
      go.disabled = true;
      void this.cb.onAdd?.(room, { provider: f.provider, model: f.model, role: role.value.trim(), machine: f.machine }).then(() => {
        if (addGen !== this.addGen || this.roomId !== room) return;
        this.addSubmitting = false;
        this.addOpen = false;
        this.addForm = { provider: "", model: "", machine: "", role: "", modelQuery: "" };
        this.setError("");
        return this.refresh(false, this.gen);
      }).catch((e) => {
        if (addGen !== this.addGen || this.roomId !== room) return;
        this.addSubmitting = false;
        const curGo = this.addEl.querySelector<HTMLButtonElement>('[data-testid="swarm-add-go"]');
        if (curGo) curGo.disabled = false;
        go.disabled = false;
        this.setError(e instanceof Error ? e.message : "Could not add the member.");
      });
    });
    const row = el("div", "bp-swarm-add-row");
    row.append(role, cancel, go);
    if (provRow) this.addEl.appendChild(provRow);
    if (modelSection) this.addEl.appendChild(modelSection);
    if (picks) this.addEl.appendChild(picks);
    this.addEl.appendChild(row);
  }

  private buildPostEl(p: SwarmPost, claimStateLine: string, memberMap: Map<string, string>, off = false): HTMLElement {
    const [claimState, claimLine = "", claimOff = ""] = claimStateLine.split("\t");
    if (p.guard) {
      const row = el("div", "bp-swarm-guard", p.text);
      row.setAttribute("data-swarm-post-id", p.id);
      row.setAttribute("data-testid", "swarm-guard");
      return row;
    }

    const syn = p.tags.includes("synthesis");
    const mine = isSwarmUserPost(p);
    const col = safeHex(p.color) || (p.thread ? "" : "var(--accent)");
    const post = el("article", "bp-swarm-post" + (mine ? " mine" : "") + (syn ? " synthesis" : "") + (p.held || p.pending ? " held" : ""));
    post.setAttribute("data-swarm-post-id", p.id);
    post.setAttribute("data-testid", syn ? "swarm-synthesis" : `swarm-post-${p.id}`);
    if (mine) post.setAttribute("data-mine", "true");

    const copyBtn = el("button", "bp-btn-ghost bp-swarm-copy", t("common.copy", "Copy"));
    copyBtn.type = "button";
    copyBtn.setAttribute("data-bp-no-copy", "1");
    copyBtn.addEventListener("click", () => {
      navigator.clipboard?.writeText(p.text).then(() => {
        copyBtn.textContent = "✓";
        window.setTimeout(() => { copyBtn.textContent = t("common.copy", "Copy"); }, 1200);
      }).catch(() => {});
    });

    // Delete post (message-delete.ts): shown on the post's hover like Copy; one press asks in place (Delete, Cancel: as under a thread's
    // message and on the desktop, one post at a time), the second sends
    const room = this.board?.room?.id ?? "";
    let delNodes: HTMLElement[] = [];
    if (this.cb.onDeletePost && this.cb.canDeletePosts?.() !== false && postDeletable(room, { id: p.id, from: p.from, guard: p.guard })) {
      const asking = this.deleteAsk.slot(p.id) === "confirm";
      const delBtn = el("button", "bp-btn-ghost bp-swarm-del", t("common.delete", "Delete"));
      delBtn.type = "button";
      delBtn.setAttribute("data-bp-no-copy", "1");
      delBtn.setAttribute("data-testid", `swarm-post-delete-${p.id}`);
      const noBtn = el("button", "bp-btn-ghost bp-swarm-del asking", t("common.cancel", "Cancel"));
      noBtn.type = "button";
      noBtn.setAttribute("data-bp-no-copy", "1");
      noBtn.style.color = "inherit";
      noBtn.setAttribute("data-testid", `swarm-post-delete-cancel-${p.id}`);
      const show = (ask: boolean): void => {
        delBtn.classList.toggle("asking", ask);
        delBtn.title = ask ? t("room.post.delete.ask", "Delete this post?") : "";
        noBtn.style.display = ask ? "" : "none";
      };
      show(asking);
      if (asking) this.deleteAskReset = () => show(false);
      delBtn.addEventListener("click", () => {
        if (this.deleteAsk.slot(p.id) !== "confirm") {
          // asking about this one drops the confirm of another
          this.deleteAskReset?.();
          this.deleteAsk.press(p.id);
          this.deleteAskReset = () => show(false);
          show(true);
          return;
        }
        this.deleteAsk.clear();
        this.deleteAskReset = null;
        show(false);
        void this.cb.onDeletePost?.(room, p.id).then(() => this.removePost(room, p.id)).catch(() => {});
      });
      noBtn.addEventListener("click", () => {
        if (this.deleteAsk.slot(p.id) === "confirm") { this.deleteAsk.clear(); this.deleteAskReset = null; }
        show(false);
      });
      delNodes = [delBtn, noBtn];
    }

    const body = el("div", "bp-swarm-post-body bp-msg-md");
    body.appendChild(renderMarkdown(p.text, { links: p.links, onOpenLink: this.cb.onOpenLink, allowRelativePaths: Boolean(this.board?.room?.project) }));
    highlightSwarmMentions(body, p.mentions, memberMap);

    let imgsEl: HTMLElement | null = null;
    if (p.images.length > 0) {
      imgsEl = el("div", "bp-reply-images");
      for (const path of p.images) {
        const img = document.createElement("img");
        img.className = "bp-reply-img";
        img.alt = path;
        this.postPictures.show(img, `${p.id}|${path}`, async () => {
          const res = await this.cb.onLoadImage(p.id, path);
          return res?.url ?? (res?.mime && res.data ? `data:${res.mime};base64,${res.data}` : "");
        });
        imgsEl.appendChild(img);
      }
    }

    let filesEl: HTMLElement | null = null;
    if (p.files.length > 0) {
      filesEl = el("div", "bp-swarm-files");
      for (const f of p.files) filesEl.appendChild(el("span", "bp-swarm-file", f));
      // a swarm across machines words the claim itself: whose it is, whom it waits for, a holder that is out of reach
      if (claimLine) {
        const line = el("span", "bp-swarm-claim" + (claimOff ? " off" : claimState === "waiting" ? " waiting" : ""), claimLine);
        line.setAttribute("data-testid", "swarm-claim-line");
        filesEl.appendChild(line);
      } else if (claimState === "waiting") filesEl.appendChild(el("span", "bp-swarm-wait", t("waiting", "waiting")));
    }

    if (mine) {
      post.appendChild(body);
      if (imgsEl) post.appendChild(imgsEl);
      if (filesEl) post.appendChild(filesEl);
      const foot = el("div", "bp-swarm-post-foot");
      foot.setAttribute("data-bp-no-copy", "1");
      for (const tag of swarmPostLabels(p)) {
        foot.appendChild(el("span", "bp-swarm-tag", tag));
      }
      if (p.held) {
        foot.appendChild(el("span", "bp-swarm-post-held", `held: ${p.held}`));
      }
      if (p.pending && p.pendingSay) foot.appendChild(el("span", "bp-swarm-post-pending", p.pendingSay));
      if (delNodes.length > 0) foot.append(...delNodes);
      foot.appendChild(copyBtn);
      if (p.at) {
        foot.appendChild(el("span", "bp-swarm-post-ago", formatAge(p.at)));
      }
      post.appendChild(foot);
      return post;
    }

    const bar = el("div", "bp-swarm-post-bar");
    if (col) bar.style.backgroundColor = col;

    const inner = el("div", "bp-swarm-post-inner");
    const head = el("div", "bp-swarm-post-head");
    const author = el("span", "bp-swarm-post-author", p.from || t("secret.you", "You"));
    if (col) author.style.color = col;
    head.appendChild(author);
    const badge = swarmMachineBadge(p.machine, off);
    if (badge) head.appendChild(badge);

    if (syn) {
      const sTag = el("span", "bp-swarm-tag synthesis", t("synthesis", "SYNTHESIS"));
      if (col) { sTag.style.borderColor = col; sTag.style.color = col; }
      head.appendChild(sTag);
    }
    for (const tag of swarmPostLabels(p)) {
      head.appendChild(el("span", "bp-swarm-tag", tag));
    }
    if (p.at) {
      head.appendChild(el("span", "bp-swarm-post-ago", formatAge(p.at)));
    }
    if (p.held) {
      head.appendChild(el("span", "bp-swarm-post-held", `held: ${p.held}`));
    }
    if (p.pending && p.pendingSay) head.appendChild(el("span", "bp-swarm-post-pending", p.pendingSay));
    head.appendChild(el("span", "bp-swarm-spacer"));
    head.appendChild(copyBtn);
    if (delNodes.length > 0) head.append(...delNodes);

    inner.append(head, body);
    if (imgsEl) inner.appendChild(imgsEl);
    if (filesEl) inner.appendChild(filesEl);

    post.append(bar, inner);
    return post;
  }
}
