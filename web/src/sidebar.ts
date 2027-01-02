// Left sidebar: Mode-tabbed Focus / Projects / Crew layout matching GPUI:
// - Compact top chrome: host + actions row, full-width search, 30px worded mode tabs (Focus | Projects | Crew)
// - Focus tab: Needs you (2-line), Running (1-line), Waiting (1-line), New results (1-line, capped 3 + N more),
//   Agenda, and out-of-the-box Idle (`stale` note) with 1-click Settle — fits 1 screen, zero bordered status pills
// - Projects tab: Pinned, Recent, Groups, All projects (All/Boards/Code filter), Quiet, Chats
// - Crew tab: Uberbot (Bub), full Bots list with status words, Rooms list with `+` in each small head
// - Foot Crew dock: 1-row Bub cat + name + status word + named/worded crew summary above Connected footer
import { t, trs } from "./i18n";
import { isImeEvent } from "./dom";
import { MachineSwitch } from "./machine-switch";
import { needPress, parseNeed, type NeedAction } from "./swarm-need";
import type { FleetInfo, HomeInfo, PresenceArg, PresenceInfo } from "./ws";

/** The place of the chats that belong to no project (the hub's `sidebar::CHATS`): `thread.create {project: CHATS}` starts one. */
export const CHATS = "chats";

export const SIDEBAR_CACHE_KEY = "bp.sidebar.cache.v1";

export interface SidebarCache {
  v: 1;
  hostName?: string;
  /** The machine chips the switcher drew. */
  machines?: unknown;
  sections: SidebarSection[] | null;
  projects: ProjectItem[];
  threads: ThreadItem[];
  bots: BotItem[];
  rooms: RoomItem[];
  shellHashes: Record<string, string>;
  openSectionFolds: string[];
}

export function loadSidebarCache(storage: Pick<Storage, "getItem"> | null | undefined): SidebarCache | null {
  try {
    const raw = storage?.getItem(SIDEBAR_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<SidebarCache> | null;
    if (!parsed || parsed.v !== 1) return null;
    const projects = Array.isArray(parsed.projects) ? parsed.projects : [];
    const threads = Array.isArray(parsed.threads) ? parsed.threads : [];
    const sections = parsed.sections === null ? null : Array.isArray(parsed.sections) ? parsed.sections : null;
    const bots = Array.isArray(parsed.bots) ? parsed.bots : [];
    const rooms = Array.isArray(parsed.rooms) ? parsed.rooms : [];
    const shellHashes = parsed.shellHashes && typeof parsed.shellHashes === "object" && !Array.isArray(parsed.shellHashes)
      ? parsed.shellHashes
      : {};
    const openSectionFolds = Array.isArray(parsed.openSectionFolds)
      ? parsed.openSectionFolds.filter((x): x is string => typeof x === "string")
      : [];
    if (projects.length === 0 && threads.length === 0 && (!sections || sections.length === 0)) return null;
    return {
      v: 1,
      hostName: typeof parsed.hostName === "string" ? parsed.hostName : undefined,
      machines: parsed.machines,
      sections,
      projects,
      threads,
      bots,
      rooms,
      shellHashes,
      openSectionFolds,
    };
  } catch {
    return null;
  }
}

export function saveSidebarCache(
  storage: Pick<Storage, "setItem"> | null | undefined,
  cache: Omit<SidebarCache, "v">,
): boolean {
  try {
    storage?.setItem(SIDEBAR_CACHE_KEY, JSON.stringify({ v: 1, ...cache }));
    return true;
  } catch { return false; /* quota / private mode */ }
}

export function clearSidebarCache(storage: Pick<Storage, "removeItem"> | null | undefined): void {
  try {
    storage?.removeItem(SIDEBAR_CACHE_KEY);
  } catch { /* ignore */ }
}

/** The projects a chat may move to: this hub's own, by name (a linked machine's copy, `<link>~<id>`, is not offered). */
export function moveTargets(projects: ProjectItem[]): ProjectItem[] {
  return projects
    .filter((p) => p.id && p.id !== CHATS && p.id !== "scratch" && !p.id.includes("~"))
    .slice()
    .sort((a, b) => (a.title || a.id).toLowerCase().localeCompare((b.title || b.id).toLowerCase()));
}

export interface ProjectItem {
  id: string;
  title: string;
  root?: string;
  threadCount?: number;
  settledCount?: number;
  updatedAt?: number;
  waiting?: number;
  color?: string;
  css?: string;
  icon?: string;
}

export interface PlanModeInfo {
  phase: "off" | "armed" | "planning" | "pending" | "executing";
  interaction: string;
  once: boolean;
  pending?: boolean;
}

export interface ThreadItem {
  id: string;
  project: string;
  title: string;
  state: string;
  status?: string;
  updatedAt: number;
  pinned?: boolean;
  pinOrder?: number;
  settled?: boolean;
  archived?: boolean;
  provider?: string;
  model?: string;
  runtime?: string;
  chip?: string;
  chipResetAt?: number;
  preview?: string;
  waiting?: number;
  parent?: string;
  /** The bot whose own thread it is ("" for a project's or a chat). */
  bot?: string;
  swarm?: string;
  memory?: import("./composer").MemoryProgress | null;
  planMode?: PlanModeInfo | null;
  /** The next prompt its agent predicted, for the empty message box (suggest.ts). */
  suggest?: string;
  /** The machine it is on when that is another one: the hub's mark. */
  mark?: MachineMark | null;
}

/** A bot's own threads, as the hub lists them under it (the hub's present/botwork.rs): rows like any thread's, no cats. */
export interface BotWork {
  rows: SectionThreadRow[];
  /** how many of the rows show before "n more" */
  few: number;
  more: number;
  /** the fold's key (`project-fold`), kept by the hub */
  key: string;
  folded: boolean;
  running: number;
  needs: number;
  failed?: number;
}

export interface BotItem {
  id: string;
  name: string;
  thread: string;
  color?: string;
  /** which of the cats it is (the hub's bots/cat.rs) */
  look?: number;
  uber?: boolean;
  mood?: string;
  note?: string;
  about?: string;
  delete?: boolean;
  ask?: string;
  /** The machine a bot lives on when it is not this one (the hub's mark: its short name for a chip, its full name, whether it answers). */
  mark?: MachineMark | null;
  work?: BotWork | null;
  /** who does its long work: "coordinator" hands it to threads of its own (this hub's bots) */
  mode?: string;
}

export interface RoomItem {
  id: string;
  name: string;
  members?: number;
  delete?: boolean;
  ask?: string;
  /** The one project it belongs to, whose row lists it (the hub's `State::room_project`); "" or none: the Crew list has it. */
  project?: string;
}

export interface SnoozeOption {
  label: string;
  value: string;
}

export interface SectionRef {
  label: string;
  url?: string;
}

export interface SectionAgendaRow {
  id: string;
  kind: "reminder" | "task" | string;
  title: string;
  when?: string;
  status?: string;
  project?: string;
  nav?: string;
}

export interface SectionHeadAction {
  label: string;
  action: string;
  value: string;
  hint?: string;
  names?: string;
  icon?: string;
}

export interface RowAction {
  label: string;
  action: string;
  value: string;
}

export interface SectionMenuItem {
  id: string;
  label: string;
  action?: string;
  value?: string;
  confirm?: boolean;
  sub?: SectionMenuItem[];
}

/** The hub's mark of another machine: the label no two machines share, its full name, whether it answers. */
export interface MachineMark { short?: string; name?: string; away?: boolean; /** "on cloud-hub" */ label?: string }

export interface SectionThreadRow {
  /** The machine it is on when that is another one: the hub's mark. */
  mark?: MachineMark | null;
  id: string;
  title: string;
  /** The hub's status glyph (present/sections.rs `glyph`): asks, works, finished, failed, waits. */
  glyph?: string;
  /** What a finished row did, under the pointer (Recently finished's rows are two lines). */
  tip?: string;
  word?: string;
  say?: string;
  want?: string;
  /** Explicit status pill word from hub (Approve, Input, Sign in, Failed, Stopped, Working, Background, Limit, Done). */
  label?: string;
  /** Explicit status pill tone from hub (bad | run | wait | ok | ""). */
  tone?: string;
  status?: string;
  state?: string;
  ago?: string;
  activity?: number;
  pinned?: boolean;
  project?: string;
  projectKey?: string;
  folder?: string;
  faded?: boolean;
  off?: boolean;
  nav?: string;
  /** Project id to open when clicking a due-wait row in Needs you (`kind === "wait"`). */
  page?: string;
  kind?: string;
  /** Unread finished result in `recent` (hub `unread` field). */
  unread?: boolean;
  /** Inline action buttons on a due-wait row (e.g. Resume, +3 days). */
  actions?: RowAction[];
  waitOn?: string;
  waitTag?: string;
  waitWhen?: string;
  waitOver?: boolean;
  /** A chat that belongs to no project (hub `chat` field): it can move to a project. */
  chat?: boolean;
  /** a bot's own thread, listed under it */
  owned?: boolean;
  /** Thread id for 1-click settle when eligible (hub `settle` field). */
  settle?: string;
  /** Snooze duration choices when eligible (hub `snooze` field; send `row-snooze` with `value`). */
  snooze?: SnoozeOption[];
  /** Wake value for a snoozed row (`<qid>|off`, send `row-snooze`). */
  wake?: string;
  /** a swarm row's need (swarm-need.ts): null when nothing waits on the person */
  need?: unknown;
  working?: number;
  members?: number;
  monitoring?: boolean;
  settled?: boolean;
  /** Concrete 1-line detail: ask/failure reason (needs), active step (running), or what changed (recent/done). */
  detail?: string;
  /** PR/commit reference chips pulled from the latest reply. */
  refs?: SectionRef[];
  /** Verification check state (`"" | "passed" | "failed"`). */
  checks?: string;
  /** Explicit follow-up decision needed from the person. */
  next?: string;
  /** Model label for running/recent threads. */
  model?: string;
  /** Project badge on Focus rows (hub `icon`, `color`, `css`, `projectId`). */
  icon?: string;
  color?: string;
  css?: string;
  projectId?: string;
  /** Hub-driven thread menu items (including `move_machine` targets for paired machines). */
  menu?: Array<{ id?: string; label?: string; action?: string; value?: string; note?: string; sub?: Array<{ id?: string; label?: string; action?: string; value?: string; note?: string }> }>;
}

/** Pure metadata parts for an Inbox thread/swarm row (project, swarm active/total, model). */
export function inboxMetaParts(row: SectionThreadRow): string[] {
  const parts: string[] = [];
  if (row.project && !row.chat) parts.push(row.project);
  if (row.kind === "swarm" && typeof row.members === "number" && row.members > 0) {
    const w = typeof row.working === "number" ? row.working : 0;
    parts.push(w > 0 ? `${w}/${row.members}` : `${row.members}`);
  }
  if (row.model) parts.push(row.model);
  return parts;
}

/** Pure subtitle line for an Agenda (reminder/task) row. */
export function agendaMetaText(row: SectionAgendaRow): string {
  return [row.status, row.project].filter((s): s is string => Boolean(s && s.trim())).join(" · ");
}

export interface SectionFolderRow {
  id: string;
  title: string;
  project: string;
  count: number;
  open: boolean;
  toggle?: string;
  threads?: SectionThreadRow[];
}

export interface SectionProjectRow {
  /** The machine it is on when that is another one: the hub's mark. */
  mark?: MachineMark | null;
  icon?: string;
  id: string;
  title: string;
  kind?: string;
  key?: string;
  nav?: string;
  css?: string;
  color?: string;
  pinned?: boolean;
  hasBoard?: boolean;
  hasSchematic?: boolean;
  threads?: SectionThreadRow[];
  folders?: SectionFolderRow[];
  done?: SectionThreadRow[];
  doneCount?: number;
  doneOpen?: boolean;
  doneToggle?: string;
  swarms?: SectionThreadRow[];
  /** Its plain rooms (none while folded). Ids carry the hub's prefix, as threads' do. */
  rooms?: RoomItem[];
  more?: number;
  running?: number;
  needsCount?: number;
  fold?: string;
  folded?: boolean;
  under?: number;
  off?: boolean;
  /** Hub-formatted age when >= 3d (e.g. "9d", "5w"), empty otherwise. */
  age?: string;
  /** Hardware/external wait state (`Fab`, `Parts`, `Print`, `Review`, `Bench`, `Waiting`). */
  waitTag?: string;
  /** Hub-formatted check-back timing (`in 3d`, `today`, `due`, `""`). */
  waitWhen?: string;
  waitOver?: boolean;
  /** Value for `project-wait` action to resume a waiting project (`<key>\x1f`). */
  wake?: string;
  /** Idle >= 7d with nothing live/needing/waiting: eligible for 1-click Make quiet. */
  settleReady?: boolean;
  settle?: string;
  settleAction?: string;
  menu?: SectionMenuItem[];
}

export type SidebarTabId = "focus" | "projects" | "crew";

export interface SideTab {
  id: SidebarTabId;
  title: string;
  count: number;
  tone?: string;
  /** Whether this stacked pane is open (hub `open`, default true). */
  open?: boolean;
  /** Relative vertical height weight of this stacked pane (hub `size`, defaults: crew 20, focus 40, projects 40). */
  size?: number;
}

/** Default vertical height weight per stacked sidebar pane. */
export function defaultPaneSize(id: string): number {
  return id === "crew" ? 20 : 40;
}

/** Format pane weights for the hub's `pane-size` action, normalised to a sum of 1000 with all three ids (e.g. `crew=200,focus=400,projects=400`). */
export function formatPaneSizes(sizes: Record<string, number>, order: string[] = ["crew", "focus", "projects"]): string {
  const ids = ["crew", "focus", "projects"];
  const ordered = [...order.filter((id) => ids.includes(id)), ...ids.filter((id) => !order.includes(id))];
  const raw = ordered.map((id) => Math.max(1, Number(sizes[id]) || defaultPaneSize(id)));
  const sum = raw.reduce((a, b) => a + b, 0) || 1;
  const scaled = raw.map((v) => Math.max(1, Math.round((v / sum) * 1000)));
  const diff = 1000 - scaled.reduce((a, b) => a + b, 0);
  if (diff !== 0 && scaled.length > 0) {
    let maxIdx = 0;
    for (let i = 1; i < scaled.length; i++) if (scaled[i] > scaled[maxIdx]) maxIdx = i;
    scaled[maxIdx] = Math.max(1, scaled[maxIdx] + diff);
  }
  return ordered.map((id, i) => `${id}=${scaled[i]}`).join(",");
}

/** Adjust two adjacent open panes' weights by `deltaRatio` of their combined height, preserving their sum and enforcing a minimum share. */
export function resizePanePair(wA: number, wB: number, deltaRatio: number, minFrac = 0.12): [number, number] {
  const total = Math.max(2, wA + wB);
  const minW = Math.max(1, total * minFrac);
  const nextA = Math.min(total - minW, Math.max(minW, wA + total * deltaRatio));
  return [Math.round(nextA * 10) / 10, Math.round(Math.max(minW, total - nextA) * 10) / 10];
}

export interface SidebarSection {
  id: string;
  kind: string;
  tab?: string;
  /** The head's glyph (present/sections.rs `section_glyph`). */
  glyph?: string;
  title: string;
  count?: number;
  more?: number;
  fold?: boolean;
  open?: boolean;
  toggle?: string;
  hint?: string;
  summary?: string;
  summaryTone?: string;
  headAction?: SectionHeadAction;
  rows: Array<SectionProjectRow | SectionThreadRow | SectionAgendaRow>;
}

/** Which sidebar mode tab owns a hub section (matches hub `present/sections.rs` `tab_of`). */
export function sectionTabOf(sec: Pick<SidebarSection, "id" | "tab">): "focus" | "projects" | "" {
  if (sec.tab === "focus" || sec.tab === "projects") return sec.tab;
  if (sec.id === "bub") return "";
  if (
    sec.id === "needs" ||
    sec.id === "running" ||
    sec.id === "waiting" ||
    sec.id === "recent" ||
    sec.id === "agenda" ||
    sec.id === "stale"
  ) {
    return "focus";
  }
  return "projects";
}

/** Resolve the 3 worded sidebar tabs (Focus | Projects | Crew) from hub `tabs` or local sections + bots. */
export function deriveSideTabs(
  sections: SidebarSection[] | null,
  bots: BotItem[],
  hubTabs?: SideTab[] | null,
): SideTab[] {
  const crewAsks = bots.filter((b) => b.mood === "wait" || b.mood === "error").length;
  if (Array.isArray(hubTabs) && hubTabs.length > 0) {
    return hubTabs.map((tb) => {
      const open = tb.open !== false;
      const size = typeof tb.size === "number" && tb.size > 0 ? tb.size : defaultPaneSize(tb.id);
      if (tb.id === "crew") {
        const c = Math.max(tb.count || 0, crewAsks);
        return {
          id: "crew",
          title: tb.title || t("sidebar.tab.crew", "Crew"),
          count: c,
          tone: c > 0 ? "bad" : (tb.tone ?? ""),
          open,
          size,
        };
      }
      return {
        id: tb.id,
        title: tb.title || (tb.id === "focus" ? t("sidebar.tab.focus", "Focus") : t("sidebar.tab.projects", "Projects")),
        count: tb.count || 0,
        tone: tb.tone ?? "",
        open,
        size,
      };
    });
  }
  const list = sections ?? [];
  const countOf = (id: string): number => {
    const s = list.find((x) => x.id === id);
    return s ? (typeof s.count === "number" ? s.count : s.rows.length) : 0;
  };
  const needs = countOf("needs");
  const running = countOf("running");
  let projCount = 0;
  for (const s of list) {
    if (s.kind === "projects") {
      projCount += typeof s.count === "number" ? s.count : s.rows.length;
    } else if (s.kind === "waiting") {
      for (const r of s.rows) {
        if ((r as SectionProjectRow).kind === "project" || Boolean((r as SectionProjectRow).key)) projCount += 1;
      }
    }
  }
  return [
    {
      id: "crew",
      title: t("sidebar.tab.crew", "Crew"),
      count: crewAsks,
      tone: crewAsks > 0 ? "bad" : "",
      open: true,
      size: defaultPaneSize("crew"),
    },
    {
      id: "focus",
      title: t("sidebar.tab.focus", "Focus"),
      count: needs > 0 ? needs : running,
      tone: needs > 0 ? "bad" : running > 0 ? "run" : "",
      open: true,
      size: defaultPaneSize("focus"),
    },
    {
      id: "projects",
      title: t("sidebar.tab.projects", "Projects"),
      count: projCount,
      tone: "",
      open: true,
      size: defaultPaneSize("projects"),
    },
  ];
}

/** Resolve a bot's live mood from its own `mood` field, falling back to its thread's attention/running state and the hub's `needs` section. */
export function botEffectiveMood(
  bot: Pick<BotItem, "thread" | "mood">,
  threads?: ThreadItem[],
  sections?: SidebarSection[] | null,
): string {
  const needsRow = sections?.some((s) => s.id === "needs" && s.rows.some((r) => r.id === bot.thread)) ?? false;
  if (needsRow) return "wait";
  const th = bot.thread && threads ? threads.find((t) => t.id === bot.thread) : undefined;
  if (th) {
    if ((th.waiting ?? 0) > 0 || th.state === "needs" || th.state === "asking" || th.status === "blocked") return "wait";
    if (th.state === "failed" || th.status === "failed") return "error";
    if (!bot.mood && (th.state === "working" || th.status === "active")) return "work";
  }
  return bot.mood ?? "";
}

/** Whether a bot needs the user's attention (open question/approval, failure, or hub `needs` section). */
export function botNeedsAttention(
  bot: Pick<BotItem, "thread" | "mood">,
  threads?: ThreadItem[],
  sections?: SidebarSection[] | null,
): boolean {
  const m = botEffectiveMood(bot, threads, sections);
  return m === "wait" || m === "error";
}

/** Plain, unmistakable status word and tone for a bot's mood (prefers hub `note` verbatim, never a cryptic dot alone). */
/** The bots' mood words as the hub writes them, to their catalog keys. */
const MOOD_WORD_KEYS: Record<string, string> = {
  "resting": "bots.mood.sleep", "asleep": "bots.mood.asleep", "ready": "bots.mood.idle", "working": "bots.mood.work", "thinking": "bots.mood.think",
  "needs you": "bots.mood.wait", "talking": "bots.mood.talk", "failed": "bots.mood.error", "away": "bots.mood.away", "unreachable": "bots.mood.unreachable",
};
export function botMoodWord(mood?: string, note?: string): { word: string; tone: "bad" | "run" | "dim" } {
  const tone: "bad" | "run" | "dim" =
    mood === "wait" || mood === "error" ? "bad" :
    mood === "work" || mood === "talk" ? "run" : "dim";
  const cleanNote = (note ?? "").trim();
  // the hub's note is one of the bots' mood words in English: said from this client's catalog, as the desktop and the phones say it
  if (cleanNote) return { word: MOOD_WORD_KEYS[cleanNote] ? t(MOOD_WORD_KEYS[cleanNote], cleanNote) : cleanNote, tone };
  if (mood === "wait" || mood === "error") return { word: t("sidebar.crew.asks", "asks"), tone: "bad" };
  if (mood === "work" || mood === "talk") return { word: t("sidebar.crew.working", "working"), tone: "run" };
  if (mood === "idle") return { word: t("bots.mood.idle", "ready"), tone: "dim" };
  return { word: t("bots.mood.sleep", "resting"), tone: "dim" };
}

/** A bot row's words. With its threads folded away it counts what they do, as a folded project does; the bot's own ask or turn comes first. */
export function botRowWord(bot: Pick<BotItem, "note" | "work">, mood?: string): { word: string; tone: "bad" | "run" | "dim" } {
  const own = botMoodWord(mood, bot.note);
  if (own.tone !== "dim" || !bot.work?.folded) return own;
  if (bot.work.needs > 0) return { word: t("sidebar.needs", "Needs you"), tone: "bad" };
  if (bot.work.failed) return { word: t("notify.failed", "Failed"), tone: "bad" };
  if (bot.work.running > 0) return { word: `${bot.work.running} ${t("sidebar.running.lower", "running")}`, tone: "run" };
  return own;
}

/** Worded summary for the non-uber bots on the 1-row foot Crew dock (no cryptic unnamed icons). */
export function crewDockSummary(bots: BotItem[]): { text: string; tone: "bad" | "run" | "dim" } | null {
  const others = bots.filter((b) => !b.uber);
  if (others.length === 0) return null;
  const asking = others.find((b) => b.mood === "wait" || b.mood === "error");
  if (asking) return { text: `${asking.name} ${t("sidebar.crew.asks", "asks")}`, tone: "bad" };
  const working = others.find((b) => b.mood === "work" || b.mood === "talk");
  if (working) return { text: `${working.name} ${t("sidebar.crew.working", "working")}`, tone: "run" };
  if (others.length <= 2) {
    return { text: others.map((b) => b.name).join(", "), tone: "dim" };
  }
  return { text: `+${others.length} ${t("sidebar.crew.bots", "bots").toLowerCase()}`, tone: "dim" };
}

/** The faces the top bar's crew pill shows beside Bub, from the other bots' moods in the hub's order: whoever asks first, then whoever works,
 *  then the rest, at most `max`; how many are left for "+n"; and whether any bot left out asks (the "+n" says so in the bad colour).
 *  Matches GPUI screens/crewbar.rs `top_plan`. */
export function crewTopPlan(moods: string[], max = 3): { faces: number[]; more: number; hiddenAsks: boolean } {
  const rank = (m: string) => (m === "wait" || m === "error" ? 0 : m === "work" || m === "talk" ? 1 : 2);
  const order = moods.map((_, i) => i).sort((a, b) => rank(moods[a]) - rank(moods[b]) || a - b);
  const faces = order.slice(0, max);
  const hiddenAsks = order.slice(max).some((i) => rank(moods[i]) === 0);
  return { faces, more: Math.max(0, moods.length - max), hiddenAsks };
}

export interface SidebarCallbacks {
  onOpenSettings?: () => void;
  onSelectThread: (threadId: string) => void;
  onNewThread: (projectId: string) => void;
  /** A project's name: its home. False (or no handler): this hub has none, and the name folds the project as before. */
  onOpenProject?: (projectId: string) => boolean;
  /** Whether a project's name opens a home at all (the name's tooltip says so only then). */
  canOpenProject?: () => boolean;
  onSelectBot: (bot: BotItem) => void;
  onSelectRoom?: (room: RoomItem) => void;
  onDeleteBot?: (bot: BotItem) => Promise<void> | void;
  onDeleteRoom?: (room: RoomItem) => Promise<void> | void;
  onSelectSwarm?: (roomId: string) => void;
  onNewBot?: () => void;
  /** Create Uberbot, offered while `needsUber` says the hub has none. */
  onNewUber?: () => void;
  needsUber?: () => boolean;
  /** Show the sidebar if it is folded (the crew switcher's "Crew ›" opens the sidebar's Crew tab). */
  onShowSidebar?: () => void;
  onNewRoom?: () => void;
  onQuickOpenViewer?: (projectId: string, kind: "board" | "schematic") => void;
  onThreadAct: (threadId: string, action: string) => void;
  /** Snooze or wake a thread row (`row-snooze` action with hub-provided value). */
  onSnoozeRow?: (value: string) => void;
  onToggleSection?: (toggle: string) => void;
  onToggleProjectFold?: (projectKey: string) => Promise<boolean>;
  /** Sidebar search input changed: refresh hub-filtered sections for parity with GPUI. */
  onFilterChange?: (query: string) => void;
  /** Task folder actions (`folder-new`, `folder-rename`, `folder-delete`, `folder-fold`, `thread-file`). */
  onFolderAct?: (action: "folder-new" | "folder-rename" | "folder-delete" | "folder-fold" | "thread-file", value: string) => void;
  /** Generic hub sidebar action (`project-wait`, `projects-settle`, `project-archive`, etc.). */
  onSidebarAct?: (action: string, value: string) => void;
  onCollapseSidebar?: () => void;
  /** a press of a swarm need's button; it rejects with the hub's words when the hub refuses */
  onNeedAct?: (a: NeedAction) => Promise<void>;
  /** this client has a room view: a need's `board` opens it */
  hasRoomView?: boolean;
  /** A machine picked in the switcher ("" every one, "@here" the hub's own). */
  onPickMachine?: (value: string) => void;
  /** Settings, Machines; `add`: at the part that links one. */
  onManageMachines?: (add: boolean) => void;
  /** Settle/dismiss a swarm row (`sidebar.act` `swarm-settle`). */
  onSettleSwarm?: (roomId: string) => void;
  /** New chat: a thread in no project, started at once. */
  onNewChat?: () => void;
  /** A chat row's Move to project…: the app asks which project. */
  onMoveToProject?: (threadId: string) => void;
  /** A thread row's Move to machine…: move/continue on another paired machine (`thread.move_machine`). */
  onMoveToMachine?: (threadId: string, targets: Array<{ label: string; value: string; note?: string }>) => void;
  /** Dismiss a failed home move banner (`home.move.dismiss`). */
  onDismissHomeMove?: () => void;
}

export interface HomeBannerState {
  text: string;
  isError: boolean;
  dismissible: boolean;
}

/** The values of a presence line as the catalog takes them: a time as this browser's clock writes it (HH:MM). */
export function presenceVars(p: { args?: PresenceArg[] }): Record<string, string | number> {
  const vars: Record<string, string | number> = {};
  for (const a of p.args || []) {
    if (a.as === "time" && typeof a.v === "number") {
      const d = new Date(a.v);
      vars[a.k] = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    } else vars[a.k] = a.v;
  }
  return vars;
}

/** The sidebar banner from the hub's presence: its key said from this client's catalog. Null while there is nothing to know, or for a key
 *  this build has no words for (a newer hub's state is not drawn as a key). */
export function presenceBannerState(p: PresenceInfo | null | undefined): HomeBannerState | null {
  if (!p || !p.attention || !p.label_key) return null;
  const text = t(p.label_key, "", presenceVars(p));
  if (!text || text === p.label_key) return null;
  return { text, isError: p.tone === "bad", dismissible: (p.allowed_actions || []).some((a) => a.id === "dismiss") };
}

/** The fleet's versions as Settings, Machines says them: its catalog key with its args; null if the key is unknown or has an unfilled placeholder. */
export function fleetLineText(f: FleetInfo | null | undefined): string | null {
  if (!f || !f.label_key) return null;
  const text = t(f.label_key, "", presenceVars(f));
  if (!text || text === f.label_key || /\{[a-zA-Z0-9_.-]+\}/.test(text)) return null;
  return text;
}

/** Each machine with its version, as the hub words it ("bot-home · 0.17.3 · update waiting"), and whether it is behind the newest. */
export function fleetMachineLines(f: FleetInfo | null | undefined): { text: string; behind: boolean }[] {
  return (f?.machines ?? []).flatMap((m) => {
    const text = fleetLineText({ label_key: m.label_key ?? "", tone: "", args: [{ k: "machine", v: m.name }, { k: "version", v: m.version }] });
    return text ? [{ text, behind: m.state === "older" }] : [];
  });
}

/** Pure presentation state for the sidebar home status banner. */
export function homeBannerState(home: HomeInfo | null): HomeBannerState | null {
  if (!home) return null;
  if (home.moving?.state === "moving") {
    const step = home.moving.step ?? "";
    const hasCount = home.moving.total && home.moving.total > 0 && home.moving.done !== undefined;
    const pct = hasCount
      ? Math.round((Math.min(home.moving.done!, home.moving.total!) * 100) / home.moving.total!)
      : null;
    const countPart = hasCount
      ? ` · ${step && step !== "retrying" ? step : "files"} ${home.moving.done}/${home.moving.total} (${pct}%)`
      : "";
    if (step === "retrying") {
      const text = t("home.moving.retrying", "Reconnecting to {to}…").replace("{to}", home.moving.to) + countPart;
      return { text, isError: false, dismissible: false };
    }
    const text = hasCount
      ? t("home.moving.pct", "Moving Uberbot to {to}").replace("{to}", home.moving.to) + countPart
      : step
        ? t("home.moving.step", "Moving Uberbot to {to}: {step}").replace("{to}", home.moving.to).replace("{step}", step)
        : t("home.moving", "Moving Uberbot to {to}…").replace("{to}", home.moving.to);
    return { text, isError: false, dismissible: false };
  }
  if (home.moving?.state === "failed") {
    let raw = (home.moving.note ?? "").replace(/^home\.[a-z_.]+:\s*/i, "").trim();
    if (/enospc|no space left on device/i.test(raw)) {
      raw = `${home.moving.to || "Target machine"} is out of disk space`;
    }
    const text = raw
      ? t("home.move.failed.note", "Uberbot did not move: {note}").replace("{note}", raw)
      : t("home.move.failed", "Uberbot did not move");
    return { text, isError: true, dismissible: true };
  }
  if (!home.online) {
    const name = home.name || t("enterprise.remote.cloud.vm", "Cloud VM");
    let time = "";
    if (home.awaySince && home.awaySince > 0) {
      const d = new Date(home.awaySince);
      time = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    }
    let text = "";
    if (time && home.queuedCount > 0) {
      text = t("home.away.since.queued", "Uberbot is on {name}, which has not answered since {time} · {n} queued")
        .replace("{name}", name).replace("{time}", time).replace("{n}", String(home.queuedCount));
    } else if (time) {
      text = t("home.away.since", "Uberbot is on {name}, which has not answered since {time}")
        .replace("{name}", name).replace("{time}", time);
    } else if (home.queuedCount > 0) {
      text = t("home.away.queued", "Uberbot is on {name}, which does not answer · {n} queued")
        .replace("{name}", name).replace("{n}", String(home.queuedCount));
    } else {
      text = t("home.away", "Uberbot is on {name}, which does not answer").replace("{name}", name);
    }
    return { text, isError: false, dismissible: false };
  }
  if (home.kind !== "local" && home.name) {
    const text = t("home.remote.online", "Uberbot runs on {name}").replace("{name}", home.name);
    return { text, isError: false, dismissible: false };
  }
  return null;
}

/** Whether a swarm row under a project should be shown in the sidebar: it folds with its project, whose own row keeps the count of what runs or asks. */
export function isSwarmVisibleUnderProject(sw: SectionThreadRow, folded: boolean): boolean {
  return !folded && !sw.settled && sw.state !== "done" && sw.state !== "stopped";
}

/** The Crew list's rooms: those of no one project (a room of a project is under that project's row). */
export function crewRooms(rooms: RoomItem[]): RoomItem[] {
  return rooms.filter((r) => !r.project);
}

export interface StatusPill {
  icon: string;
  label: string;
  tone: "bad" | "bad-out" | "run" | "wait" | "ok" | "dim";
}

/** Resolve an explicit, scannable icon+word status pill from hub `label`/`tone` or `word`/`want`. */
const GLYPH_SVG_NS = "http://www.w3.org/2000/svg";
const GLYPH_CIRCLE = "M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0";
/** The hub's glyph names (present/sections.rs `glyph`, `section_glyph`) as Lucide paths, the desktop's icons (assets/icons.json). */
export const GLYPH_PATHS: Record<string, string[]> = {
  circle: [GLYPH_CIRCLE],
  "circle-alert": [GLYPH_CIRCLE, "M12 8v4", "M12 16h.01"],
  "circle-x": [GLYPH_CIRCLE, "M15 9l-6 6", "M9 9l6 6"],
  "circle-pause": [GLYPH_CIRCLE, "M10 15V9", "M14 15V9"],
  "circle-play": [GLYPH_CIRCLE, "M10 8l6 4-6 4z"],
  "circle-check": [GLYPH_CIRCLE, "M9 12l2 2 4-4"],
  user: ["M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2", "M8 7a4 4 0 1 0 8 0 4 4 0 1 0-8 0"],
  "message-square": ["M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"],
  radio: ["M4.9 19.1C1 15.2 1 8.8 4.9 4.9", "M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5", "M10 12a2 2 0 1 0 4 0 2 2 0 1 0-4 0", "M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5", "M19.1 4.9C23 8.8 23 15.1 19.1 19"],
  clock: [GLYPH_CIRCLE, "M12 6v6l4 2"],
  layers: ["M12 2L2 7l10 5 10-5-10-5z", "M2 12l10 5 10-5", "M2 17l10 5 10-5"],
  bell: ["M10.3 21a2 2 0 0 0 3.4 0", "M3.3 15.3A1 1 0 0 0 4 17h16a1 1 0 0 0 .7-1.7C19.4 14 18 12.5 18 8A6 6 0 0 0 6 8c0 4.5-1.4 6-2.7 7.3"],
  archive: ["M3 3h18v5H3z", "M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8", "M10 12h4"],
  pin: ["M12 17v5", "M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9a2 2 0 0 1-1.1-1.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"],
  history: ["M3 12a9 9 0 1 0 9-9 9.8 9.8 0 0 0-6.7 2.7L3 8", "M3 3v5h5", "M12 7v5l4 2"],
  moon: ["M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9z"],
  folder: ["M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z"],
  check: ["M20 6L9 17l-5-5"],
  "circuit-board": ["M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M11 9h4a2 2 0 0 0 2-2V3", "M9 9m-2 0a2 2 0 1 0 4 0a2 2 0 1 0-4 0", "M7 21v-4a2 2 0 0 1 2-2h4", "M15 15m-2 0a2 2 0 1 0 4 0a2 2 0 1 0-4 0"],
  cpu: ["M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z", "M9 9h6v6H9z", "M9 1v3", "M15 1v3", "M9 20v3", "M15 20v3", "M20 9h3", "M20 14h3", "M1 9h3", "M1 14h3"],
  zap: ["M13 2L3 14h9l-1 8 10-12h-9l1-8z"],
  box: ["M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z", "M3.3 7l8.7 5 8.7-5", "M12 22V12"],
  code: ["M16 18l6-6-6-6", "M8 6l-6 6 6 6"],
  terminal: ["M4 17l6-6-6-6", "M12 19h8"],
  globe: [GLYPH_CIRCLE, "M2 12h20", "M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"],
  wrench: ["M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"],
  "flask-conical": ["M10 2v7.527a2 2 0 0 1-.211.896L4.72 20.55a1 1 0 0 0 .9 1.45h12.76a1 1 0 0 0 .9-1.45l-5.069-10.127A2 2 0 0 1 14 9.527V2", "M8.5 2h7", "M7 16h10"],
  book: ["M4 19.5A2.5 2.5 0 0 1 6.5 17H20", "M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"],
  star: ["M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z"],
  usb: ["M10 7l5 5-5 5", "M4 12h16"],
  plug: ["M12 22v-5", "M9 8V2", "M15 8V2", "M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8z"],
  presentation: ["M2 3h20", "M21 3v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V3", "M7 21l5-5 5 5"],
  gauge: ["M12 14l4-4", "M3.34 19a10 10 0 1 1 17.32 0"],
  "file-text": ["M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z", "M14 2v6h6", "M16 13H8", "M16 17H8"],
  image: ["M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M8.5 8.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0", "M21 15l-5-5L5 21"],
};
/** A project's badge icon at `size` px in its `css` colour (falling back to folder + ok green). */
export function makeProjectBadge(icon?: string, css?: string, size = 18): HTMLElement {
  const name = icon && GLYPH_PATHS[icon] ? icon : "folder";
  const wrap = document.createElement("span");
  wrap.className = "bp-focus-proj-badge";
  wrap.setAttribute("aria-hidden", "true");
  wrap.setAttribute("data-project-icon", name);
  if (css && /^#[0-9a-fA-F]{6}$/.test(css)) wrap.style.color = css;
  const svg = document.createElementNS(GLYPH_SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  for (const d of GLYPH_PATHS[name]) {
    const p = document.createElementNS(GLYPH_SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  wrap.appendChild(svg);
  return wrap;
}
/** A row with no `glyph` (an older hub, or a row this window adds itself): its glyph from its status word, "" for none. */
export function glyphOfLabel(label: string): string {
  switch (label.trim().toLowerCase()) {
    case "approve": return "circle-alert"; case "input": return "message-square"; case "sign in": return "user";
    case "failed": return "circle-x"; case "stopped": return "circle-pause"; case "working": case "running": return "circle-play";
    case "background": return "radio"; case "limit": return "clock";
    default: return "";
  }
}
/** The colour tone of a row's glyph: its tone's (asks red, works blue, waits amber, finished green), else dim. */
export function glyphTone(row: Pick<SectionThreadRow, "tone" | "status">): "bad" | "run" | "wait" | "ok" | "dim" {
  const t = (row.tone ?? "").trim();
  if (t === "bad" || t === "run" || t === "wait" || t === "ok") return t;
  return "dim";
}
/** A head's glyph tone: what asks red, what works blue, what waits amber, what finished green, the rest dim (as GPUI's `head_token`). */
export function headGlyphTone(id: string): "bad" | "run" | "wait" | "ok" | "dim" {
  return id === "needs" ? "bad" : id === "running" ? "run" : id === "waiting" ? "wait" : id === "recent" ? "ok" : "dim";
}
/** A 12px glyph for the hub's name (an unknown one is the circle). */
export function makeGlyph(name: string, tone: string, cls = "bp-row-glyph"): HTMLElement {
  const wrap = document.createElement("span");
  wrap.className = `${cls} bp-glyph-tone-${tone}`;
  wrap.setAttribute("aria-hidden", "true");
  wrap.setAttribute("data-glyph", GLYPH_PATHS[name] ? name : "circle");
  const svg = document.createElementNS(GLYPH_SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "12");
  svg.setAttribute("height", "12");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  for (const d of GLYPH_PATHS[name] ?? GLYPH_PATHS.circle) {
    const p = document.createElementNS(GLYPH_SVG_NS, "path");
    p.setAttribute("d", d);
    if (name === "circle-play" && d.endsWith("z") && d.startsWith("M10")) p.setAttribute("fill", "currentColor");
    svg.appendChild(p);
  }
  wrap.appendChild(svg);
  return wrap;
}

const SIDE_TAB_KEY = "bp.sidebar.tab";
/** The tab the person left the sidebar on (Focus first). */
/** Move tab `from` onto `to`'s slot in `order`; returns comma-separated new order for `tabs-order`, or null if unchanged. */
export function reorderTabs(order: string[], from: string, to: string): string | null {
  if (!from || !to || from === to) return null;
  const fi = order.indexOf(from);
  const ti = order.indexOf(to);
  if (fi < 0 || ti < 0) return null;
  const next = order.slice();
  const [item] = next.splice(fi, 1);
  next.splice(ti, 0, item);
  return next.join(",");
}

export function loadSideTab(): SidebarTabId {
  try { const v = globalThis.localStorage?.getItem(SIDE_TAB_KEY); if (v === "focus" || v === "projects" || v === "crew") return v; } catch { /* no storage */ }
  return "focus";
}
function saveSideTab(tab: SidebarTabId): void { try { globalThis.localStorage?.setItem(SIDE_TAB_KEY, tab); } catch { /* no storage */ } }

export function statusPillOf(row: Pick<SectionThreadRow, "label" | "tone" | "word" | "want" | "status" | "state" | "wake">): StatusPill | null {
  if (row.wake) return { icon: "◷", label: "Snoozed", tone: "dim" };

  const rawLabel = (row.label ?? "").trim();
  const rawTone = (row.tone ?? "").trim();
  if (rawLabel) {
    const low = rawLabel.toLowerCase();
    const icon =
      low === "approve" || low === "sign in" ? "!" :
      low === "input" ? "?" :
      low === "failed" || low === "stopped" ? "×" :
      low === "working" || low === "running" ? "▸" :
      low === "waiting" || low === "background" || low === "limit" ? "◌" :
      low === "fab" || low === "parts" || low === "print" || low === "review" || low === "bench" || low === "other" ? "◷" :
      low === "new" ? "●" :
      low === "done" ? "✓" : "•";
    const tone: StatusPill["tone"] =
      rawTone === "bad" ? (low === "failed" || low === "stopped" ? "bad-out" : "bad") :
      rawTone === "run" ? "run" :
      rawTone === "wait" ? "wait" :
      rawTone === "ok" ? "ok" : "dim";
    return { icon, label: rawLabel, tone };
  }

  const w = row.word || "";
  if (w === "needs") {
    if (row.want === "approval") return { icon: "!", label: "Approve", tone: "bad" };
    if (row.want === "sign-in") return { icon: "!", label: "Sign in", tone: "bad" };
    return { icon: "?", label: "Input", tone: "bad" };
  }
  if (w === "failed" || row.status === "failed" || row.state === "fail") return { icon: "×", label: "Failed", tone: "bad-out" };
  if (w === "cut" || w === "interrupted") return { icon: "×", label: "Stopped", tone: "bad-out" };
  if (w === "running" || row.status === "active" || row.status === "working" || row.state === "run") return { icon: "▸", label: "Working", tone: "run" };
  if (w === "monitoring" || w === "limit" || row.status === "waiting") return { icon: "◌", label: "Waiting", tone: "wait" };
  if (w === "done" || row.status === "finished") return { icon: "✓", label: "Done", tone: "ok" };
  return null;
}

const SVG_NS = "http://www.w3.org/2000/svg";

export function makeSvgIcon(paths: string[], size = 14, className = ""): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.75");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("stroke-linejoin", "miter");
  svg.setAttribute("aria-hidden", "true");
  if (className) svg.classList.add(...className.split(" "));
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

function makeFolderIcon(): SVGSVGElement {
  return makeSvgIcon(["M3 6h6l2 2h10v11H3z"], 14, "bp-folder-icon");
}

function makeBoardIcon(size = 14, className = "bp-folder-icon bp-hw-icon"): SVGSVGElement {
  return makeSvgIcon(
    [
      "M3 3h18v18H3z",
      "M9 3v6h6",
      "M9 21v-6",
      "M15 9a2 2 0 1 0 0-4 2 2 0 0 0 0 4z",
      "M9 15a2 2 0 1 0 0-4 2 2 0 0 0 0 4z",
    ],
    size,
    className,
  );
}

function makeSchematicIcon(size = 13): SVGSVGElement {
  return makeSvgIcon(
    [
      "M6 6h12v12H6z",
      "M9 2v4",
      "M15 2v4",
      "M9 18v4",
      "M15 18v4",
      "M2 9h4",
      "M2 15h4",
      "M18 9h4",
      "M18 15h4",
    ],
    size,
  );
}

const CAT_PALETTE = [
  "#9b82f3", // lavender
  "#f0a150", // ginger
  "#5ac18e", // mint
  "#e66b8c", // rose
  "#5bb8d8", // sky
  "#d98a5f", // cinnamon
];

function catColorFor(bot: Pick<BotItem, "name" | "color" | "uber">): string {
  if (bot.color && bot.color.trim()) return bot.color.trim();
  if (bot.uber) return "#464158";
  let h = 0;
  for (let i = 0; i < bot.name.length; i++) h = (h * 31 + bot.name.charCodeAt(i)) >>> 0;
  return CAT_PALETTE[h % CAT_PALETTE.length];
}

/** Real Backplane sitting cat sprite (64x64 rig geometry from assets/cat-rigs) rendered crisp at 20px–26px. */
export function makeCatSprite(size: number, bot: Pick<BotItem, "name" | "color" | "uber" | "mood">): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 64 64");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("bp-cat-sprite");

  const fur = catColorFor(bot);
  // the uberbot's own coat is dark; in a colour it is drawn as any cat is
  const dark = bot.uber && !bot.color?.trim();
  const stroke = dark ? "#7b7590" : "#2e283a";
  const earIn = "#f2a7b8";
  const belly = dark ? "#635d78" : "rgba(255,255,255,0.28)";
  const sleeping = bot.mood === "sleep" || (!bot.mood && bot.uber);

  const addPath = (d: string, fill: string, st?: string, sw = "1.8"): void => {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    p.setAttribute("fill", fill);
    if (st) {
      p.setAttribute("stroke", st);
      p.setAttribute("stroke-width", sw);
      p.setAttribute("stroke-linecap", "round");
      p.setAttribute("stroke-linejoin", "round");
    }
    svg.appendChild(p);
  };

  // Tail
  addPath("M 41 58 C 49 60 55 57 56 50 C 56 46 55 43 57 41 C 59 40 61 42 60 45 C 59 49 59 52 58 55 C 56 61 49 63 40 61 Z", fur, stroke, "1.6");
  // Body
  addPath("M 32 36 C 41 36 45 43 46 51 C 47 57 44 61 38 61 L 26 61 C 20 61 17 57 18 51 C 19 43 23 36 32 36 Z", fur, stroke, "1.8");
  // Chest patch
  addPath("M 32 42 C 36 42 38 46 37.5 51 C 37 56 35 58.5 32 58.5 C 29 58.5 27 56 26.5 51 C 26 46 28 42 32 42 Z", belly);
  // Collar & golden bell for Bub
  if (bot.uber) {
    addPath("M 23 40.5 Q 32 45.5 41 40.5 L 41.3 43 Q 32 48.2 22.7 43 Z", "#d65a4f", stroke, "1.1");
    addPath("M 30 46.5 A 2 2 0 1 0 34 46.5 A 2 2 0 1 0 30 46.5 Z", "#f5c242", stroke, "0.9");
  }
  // Ears
  addPath("M 15.5 23 C 14.4 16.5 14.6 10.8 16 7.6 Q 17 5.8 18.6 6.9 C 21.8 9.2 25.2 12.3 28 15.8 Z", fur, stroke, "1.8");
  addPath("M 18.2 19.5 C 17.7 15.5 17.8 12 18.7 10 Q 19.2 9.1 20 9.7 C 22 11.3 24 13.5 25.6 15.9 Z", earIn);
  addPath("M 48.5 23 C 49.6 16.5 49.4 10.8 48 7.6 Q 47 5.8 45.4 6.9 C 42.2 9.2 38.8 12.3 36 15.8 Z", fur, stroke, "1.8");
  addPath("M 45.8 19.5 C 46.3 15.5 46.2 12 45.3 10 Q 44.8 9.1 44 9.7 C 42 11.3 40 13.5 38.4 15.9 Z", earIn);
  // Head
  addPath("M 32 13.5 C 41 13.5 47.5 17 49 24 C 50.5 31 49 36.5 45 39 C 41.5 41.3 37 42 32 42 C 27 42 22.5 41.3 19 39 C 15 36.5 13.5 31 15 24 C 16.5 17 23 13.5 32 13.5 Z", fur, stroke, "1.8");
  // Eyes
  if (sleeping) {
    addPath("M 20.5 28.5 Q 24.5 31.5 28.5 28.5", "none", "#17141f", "2.1");
    addPath("M 35.5 28.5 Q 39.5 31.5 43.5 28.5", "none", "#17141f", "2.1");
  } else {
    addPath("M 20.8 28 A 3.7 4.2 0 1 0 28.2 28 A 3.7 4.2 0 1 0 20.8 28 Z", "#17141f");
    addPath("M 35.8 28 A 3.7 4.2 0 1 0 43.2 28 A 3.7 4.2 0 1 0 35.8 28 Z", "#17141f");
    addPath("M 24.7 26.2 A 1.3 1.3 0 1 0 27.3 26.2 A 1.3 1.3 0 1 0 24.7 26.2 Z", "#ffffff");
    addPath("M 39.7 26.2 A 1.3 1.3 0 1 0 42.3 26.2 A 1.3 1.3 0 1 0 39.7 26.2 Z", "#ffffff");
  }
  // Nose & mouth
  addPath("M 30 32.8 Q 32 32 34 32.8 Q 33.4 34.4 32 35 Q 30.6 34.4 30 32.8 Z", earIn);
  addPath("M 29.2 35.6 Q 30.6 37.3 32 35.6 Q 33.4 37.3 34.8 35.6", "none", "#17141f", "1.3");
  // Paws
  addPath("M 22.5 60.2 A 4 2.6 0 1 0 30.5 60.2 A 4 2.6 0 1 0 22.5 60.2 Z", fur, stroke, "1.4");
  addPath("M 33.5 60.2 A 4 2.6 0 1 0 41.5 60.2 A 4 2.6 0 1 0 33.5 60.2 Z", fur, stroke, "1.4");
  return svg;
}

function makeCheckIcon(size = 11): SVGSVGElement {
  return makeSvgIcon(["M4 12l5 5 11-11"], size);
}

/** Lucide message-square: the New chat glyph (as GPUI's). */
/** Lucide folder-input: Move to project. */
function makeMoveIcon(size = 11): SVGSVGElement {
  return makeSvgIcon(["M2 9V5a2 2 0 0 1 2-2h4l2 3h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H2", "M2 13h10", "M9 16l3-3-3-3"], size);
}

/** Another machine's mark on a row: its short label, quiet; the full name (and that it is offline) under the pointer. Nothing for this machine's. */
export function machineMark(mark: MachineMark | null | undefined): HTMLElement | null {
  if (!mark?.short) return null;
  const el = document.createElement("span");
  el.className = "bp-row-machine" + (mark.away ? " bp-away" : "");
  el.textContent = mark.short;
  el.title = (mark.name || mark.short) + (mark.away ? ` · ${t("fleet.offline", "Offline")}` : "");
  return el;
}

/** New chat's key as the person reads it. A browser keeps Ctrl+Shift+N for itself, so the web's is Alt+Shift+N. */
export function newChatKeyHint(): string {
  const mac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || "");
  return mac ? "⌥⇧N" : "Alt+Shift+N";
}

function makeClockIcon(size = 11): SVGSVGElement {
  return makeSvgIcon(["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M12 6v6l4 2"], size);
}

function makePinIcon(size = 11): SVGSVGElement {
  return makeSvgIcon(["M12 17v5", "M8 4h8l-1 5 3 3v2H6v-2l3-3z"], size, "bp-pin-icon");
}

export function formatAge(ts: number): string {
  if (!ts) return "";
  const ms = ts < 10_000_000_000 ? ts * 1000 : ts;
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return "now";
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h`;
  return `${Math.floor(diffSec / 86400)}d`;
}

/** Tooltip for a bot tag: full name + status note, plus purpose (`about`) on its own line (matches GPUI ui.rs `bot_tag_tip`). */
export function botTagTip(name: string, note?: string, about?: string): string {
  const n = (note || "").trim();
  const top = n ? `${name} · ${n}` : name;
  const a = (about || "").trim();
  return a ? `${top}\n${a}` : top;
}

function moodClass(mood?: string): string {
  if (mood === "wait" || mood === "error") return "bp-mood-wait";
  if (mood === "work" || mood === "talk") return "bp-mood-work";
  if (mood === "sleep") return "bp-mood-sleep";
  return "bp-mood-idle";
}

export function rawThreadId(qid: string): string {
  const idx = qid.lastIndexOf("|");
  return idx >= 0 ? qid.slice(idx + 1) : qid;
}

/** A row's place, as `renderSectionThreadRow` is told it. */
type RowPlace = [showTreeBranch: boolean, isInbox?: boolean, sectionId?: string, compact?: boolean];
/** All the list is drawn from: its thread rows, each with its content, and the rest in one string (with the rows' ids and order). */
type Drawn = { rest: string; rows: { row: SectionThreadRow; said: string }[] };

const isProjectRow = (r: SectionProjectRow | SectionThreadRow | SectionAgendaRow): boolean => (r as SectionProjectRow).kind === "project" || Boolean((r as SectionProjectRow).key);

const titleGroups = ".bp-proj-group, .bp-side-inbox";
const titles = ".bp-thread-title[role=button], .bp-agenda-title[role=button]";

// One Tab stop per list, even for a project with hundreds of threads.
function startTitles(group: Element): void {
  const first = group.querySelector<HTMLElement>(titles);
  if (first) first.tabIndex = 0;
}

// Only the title is a button. Links and actions in the same row stay independent.
function titleButton(title: HTMLElement): void {
  title.tabIndex = -1;
  // A pointer click must not leave hover actions covering the timestamp.
  title.addEventListener("click", (e) => { if (e.detail) title.blur(); });
  title.setAttribute("role", "button");
  title.addEventListener("keydown", (e) => {
    if (isImeEvent(e)) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (!e.repeat) title.click();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const group = title.closest(titleGroups);
      if (!group) return;
      e.preventDefault();
      const items = Array.from(group.querySelectorAll<HTMLElement>(titles));
      items[items.indexOf(title) + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
    }
  });
}

export class SidebarView {
  private el: HTMLElement;
  /** Which machines' work the list shows (machine-switch.ts); the one control that does. */
  private machines: MachineSwitch;
  /** Where the one create control sits while the sidebar shows (app.ts moves it to the top bar when it does not). */
  public readonly createSlot: HTMLElement;
  private tabsEl: HTMLElement;
  private homeBanner: HTMLElement;
  private crewEl: HTMLElement;
  private filterInput: HTMLInputElement;
  private listEl: HTMLElement;
  private cards: HTMLElement | null = null;
  private connEl: HTMLElement;
  private filterText = "";
  private activeTab: SidebarTabId = loadSideTab();
  private crewOpen = false;
  private hubTabs: SideTab[] | null = null;
  private paneOpenLocal = new Map<string, boolean>();
  private paneSizeLocal = new Map<string, number>();
  private paneScrollTop = new Map<string, number>();
  private paneObserver?: ResizeObserver;
  private pendingScroll = new Map<HTMLElement, string>();
  private focusObserver: MutationObserver | null = null;
  private allFilter: "all" | "hw" | "sw" = "all";
  private snoozeMenuRowId = "";
  private draggingThread: { id: string; projectKey: string; folder: string } | null = null;
  private creatingFolderForProject = "";
  private renamingFolderId = "";
  private collapsedProjects = new Set<string>();

  private sections: SidebarSection[] | null = null;
  private sectionsQuery = "";
  private projects: ProjectItem[] = [];
  private selectedProjectId = "";
  private threads: ThreadItem[] = [];
  private bots: BotItem[] = [];
  private rooms: RoomItem[] = [];
  private selectedThreadId = "";
  private cb: SidebarCallbacks;
  /** a need's refusal, by row, until its next press */
  private needErr = new Map<string, string>();
  private needBusy = new Set<string>();
  /** What the list shows now; null: not known, so the next `draw` draws it all. */
  private drawn: Drawn | null = null;
  // One expanded group can stay mounted behind its chevron through a fold acknowledgement.
  private foldedGroup?: { row: SectionProjectRow; acknowledged: boolean };
  private rowEls = new Map<SectionThreadRow, { el: HTMLElement; how: RowPlace }>();
  private execFocusEnabled = false;
  private execFocusPending = 0;
  private onOpenExecFocus?: () => void;

  public setExecutiveFocus(enabled: boolean, pending: number, onOpen?: () => void): void {
    if (onOpen) this.onOpenExecFocus = onOpen;
    if (this.execFocusEnabled === enabled && this.execFocusPending === pending) return;
    this.execFocusEnabled = enabled;
    this.execFocusPending = pending;
    this.render();
  }

  /** `crewHost`: where the top bar keeps the crew pill (Bub and the switcher); without one the pill is drawn into a detached element. */
  constructor(container: HTMLElement, cb: SidebarCallbacks, crewHost?: HTMLElement) {
    this.el = container;
    this.cb = cb;

    const hostRow = document.createElement("div");
    hostRow.className = "bp-side-host";
    const collapseBtn = document.createElement("button");
    collapseBtn.type = "button";
    collapseBtn.className = "icon bp-side-collapse";
    collapseBtn.textContent = "‹";
    collapseBtn.title = "Collapse sidebar";
    collapseBtn.setAttribute("aria-label", "Collapse sidebar");
    collapseBtn.setAttribute("data-testid", "sidebar-collapse");
    collapseBtn.addEventListener("click", () => this.cb.onCollapseSidebar?.());

    const hostLeft = document.createElement("div");
    hostLeft.className = "bp-side-host-left";
    this.machines = new MachineSwitch({
      onPick: (value) => this.cb.onPickMachine?.(value),
      onManage: (add) => this.cb.onManageMachines?.(add),
    });
    hostLeft.append(collapseBtn, this.machines.button, this.machines.menu);

    this.createSlot = document.createElement("div");
    this.createSlot.className = "bp-side-host-acts";
    hostRow.append(hostLeft, this.createSlot);

    const head = document.createElement("div");
    head.className = "bp-side-head";

    this.filterInput = document.createElement("input");
    this.filterInput.type = "search";
    this.filterInput.className = "bp-input bp-side-search";
    const ph = t("sidebar.search.hint", "Search…");
    this.filterInput.placeholder = ph;
    this.filterInput.setAttribute("aria-label", ph);
    this.filterInput.setAttribute("data-testid", "sidebar-filter");
    this.filterInput.addEventListener("input", () => {
      this.filterText = this.filterInput.value.trim().toLowerCase();
      this.render();
      this.cb.onFilterChange?.(this.filterText);
    });

    head.append(this.filterInput);

    // 30px worded mode tabs row: Focus | Projects | Crew
    this.tabsEl = document.createElement("div");
    this.tabsEl.className = "bp-side-tabs";
    this.tabsEl.setAttribute("role", "tablist");
    this.tabsEl.setAttribute("data-testid", "sidebar-tabs");

    this.homeBanner = document.createElement("div");
    this.homeBanner.className = "bp-side-home bp-hidden";
    this.homeBanner.setAttribute("data-testid", "home-away-banner");

    this.listEl = document.createElement("div");
    this.listEl.className = "bp-side-list bp-side-panes";
    this.listEl.setAttribute("data-testid", "sidebar-list");

    // the crew lives in the top bar (Bub and the switcher), not at the sidebar's foot
    this.crewEl = crewHost ?? document.createElement("div");
    this.crewEl.className = "bp-crew-top bp-hidden";
    this.crewEl.setAttribute("data-testid", "topbar-crew");
    // a press outside the open switcher, or Escape, shuts it
    window.addEventListener("mousedown", (e) => {
      if (this.crewOpen && !this.crewEl.contains(e.target as Node)) { this.crewOpen = false; this.renderCrewTop(); }
    });
    window.addEventListener("keydown", (e) => {
      if (this.crewOpen && !isImeEvent(e) && e.key === "Escape") { this.crewOpen = false; this.renderCrewTop(); }
    });

    const footer = document.createElement("div");
    footer.className = "bp-side-footer";
    this.connEl = document.createElement("span");
    this.connEl.className = "bp-conn-status";
    this.connEl.textContent = "Connecting…";
    this.connEl.setAttribute("data-testid", "conn-status");
    footer.appendChild(this.connEl);

    // No horizontal tab bar: Crew, Focus, and Projects stack vertically as independently scrollable panes inside listEl.
    this.el.append(hostRow, head, this.homeBanner, this.listEl, footer);
  }

  /** The banner under the sidebar's head: the bot's presence line when the hub sends one, else (a hub from before it) the home's. */
  public setHome(home: HomeInfo | null, presence?: PresenceInfo | null): void {
    let st = home?.moving?.state === "failed" && home.moving.note
      ? homeBannerState(home)
      : (presence ? presenceBannerState(presence) : homeBannerState(home));
    if (!st && home?.moving) st = homeBannerState(home);
    if (!st && home && home.kind !== "local" && home.online && home.name) {
      st = {
        text: t("home.remote.online", "Uberbot runs on {name}").replace("{name}", home.name),
        isError: false,
        dismissible: false,
      };
    }
    if (!st) {
      this.homeBanner.className = "bp-side-home bp-hidden";
      this.homeBanner.replaceChildren();
      return;
    }
    const retrying = presence?.tone === "warn" || home?.moving?.step === "retrying";
    this.homeBanner.className = st.isError ? "bp-side-home bp-bad" : retrying ? "bp-side-home bp-warn" : "bp-side-home bp-dim";
    this.homeBanner.style.color = retrying && !st.isError ? "var(--warn, #d29922)" : "";
    const textEl = document.createElement("span");
    textEl.className = "bp-side-home-text";
    textEl.textContent = st.text;
    const makeProgress = (): HTMLElement | null => {
      const mv = home?.moving;
      if (mv?.state !== "moving" || !mv.total || mv.total <= 0) return null;
      const pct = Math.max(0, Math.min(100, Math.round((Math.min(mv.done ?? 0, mv.total) * 100) / mv.total)));
      const track = document.createElement("div");
      track.className = "bp-side-home-progress";
      track.style.cssText = "margin-top:4px;height:2px;width:100%;background:var(--line,#2a2d35);overflow:hidden;";
      const fill = document.createElement("div");
      fill.style.cssText = `height:100%;width:${pct}%;background:${retrying ? "var(--warn,#d29922)" : "var(--accent,#58a6ff)"};`;
      track.append(fill);
      return track;
    };
    if (!st.dismissible) {
      const bar = makeProgress();
      if (bar) {
        const wrap = document.createElement("div");
        wrap.style.cssText = "display:flex;flex-direction:column;width:100%;";
        wrap.append(textEl, bar);
        this.homeBanner.replaceChildren(wrap);
      } else {
        this.homeBanner.replaceChildren(textEl);
      }
      return;
    }
    const dismissBtn = document.createElement("button");
    dismissBtn.type = "button";
    dismissBtn.className = "icon bp-side-home-dismiss";
    dismissBtn.textContent = "×";
    dismissBtn.setAttribute("data-testid", "home-move-dismiss");
    const label = t("approval.dismiss", "Dismiss");
    dismissBtn.title = label;
    dismissBtn.setAttribute("aria-label", label);
    dismissBtn.addEventListener("click", () => this.cb.onDismissHomeMove?.());
    if (st.isError) {
      // a browser may not move it (webpolicy.rs `home.move`): the Machines page says where that is done
      const openBtn = document.createElement("button");
      openBtn.type = "button";
      openBtn.className = "bp-side-home-retry";
      openBtn.textContent = t("web.open.machines", "Open Machines");
      openBtn.style.cssText = "background:none;border:none;color:var(--accent,#58a6ff);cursor:pointer;font:inherit;padding:0 4px;flex-shrink:0;";
      openBtn.addEventListener("click", () => this.cb.onOpenSettings?.());
      this.homeBanner.replaceChildren(textEl, openBtn, dismissBtn);
      return;
    }
    this.homeBanner.replaceChildren(textEl, dismissBtn);
  }

  /** The hub's machine chips (`sidebar.sections` `machines`). */
  public setMachines(chips: unknown): void { this.machines.setMachines(chips); }

  /** Cards that wait for the person (app.ts refreshM7Live), or null. They stand over the list, in place of "Nothing needs you", and come back
   * with every draw. */
  public setCards(cards: HTMLElement | null): void {
    if (cards !== this.cards) this.cards?.remove();
    this.cards = cards;
    this.mountCards();
  }

  private mountCards(): void {
    if (this.workspaceStatus) return;
    const cards = this.filterText ? null : this.cards;
    const clear = this.listEl.querySelector<HTMLElement>(".bp-focus-clear");
    if (clear) clear.style.display = cards ? "none" : "";
    if (!cards) return;
    if (clear?.parentElement) clear.parentElement.insertBefore(cards, clear);
    else this.listEl.prepend(cards);
  }

  public setHostName(name: string): void {
    this.machines.setHostName(name);
  }

  public setConnStatus(text: string, toneClass: string): void {
    this.connEl.textContent = text;
    this.connEl.className = `bp-conn-status ${toneClass}`.trim();
  }

  /** `draw` false: the caller hands over the sections next, and they draw both. */
  public setData(projects: ProjectItem[], threads: ThreadItem[], bots: BotItem[], rooms: RoomItem[], draw = true): void {
    this.projects = projects;
    this.threads = threads;
    this.bots = bots;
    this.rooms = rooms;
    if (draw) this.draw();
  }

  public setSections(sections: SidebarSection[] | null, bots: BotItem[], rooms: RoomItem[], tabs?: SideTab[] | null, query = ""): void {
    const kept = this.foldedGroup;
    if (kept) {
      const row = sections?.filter((s) => s.kind === "projects")
        .flatMap((s) => s.rows as SectionProjectRow[]).find((p) => p.id === kept.row.id && p.nav === kept.row.nav);
      if (row?.folded) kept.acknowledged = true;
      else if (kept.acknowledged) this.drawn = null; // reopened on another client
    }
    this.sections = sections;
    this.sectionsQuery = query.trim().toLowerCase();
    this.bots = bots;
    this.rooms = rooms;
    if (tabs !== undefined) {
      this.hubTabs = tabs;
      this.paneOpenLocal.clear();
      this.paneSizeLocal.clear();
    }
    this.draw();
  }

  public setActiveTab(tab: SidebarTabId): void {
    this.pickTab(tab);
  }

  /** Reveal/unfold a pane (e.g. from the top bar's "Crew ›" button) and scroll it to top. */
  private pickTab(tab: SidebarTabId): void {
    if (this.filterText) {
      this.filterText = "";
      this.filterInput.value = "";
    }
    this.activeTab = tab;
    saveSideTab(tab);
    const tabs = deriveSideTabs(this.sections, this.bots, this.hubTabs);
    const cur = tabs.find((x) => x.id === tab);
    const isOpen = this.paneOpenLocal.has(tab) ? this.paneOpenLocal.get(tab)! : (cur?.open !== false);
    if (!isOpen) {
      this.paneOpenLocal.set(tab, true);
      this.cb.onSidebarAct?.("pane-fold", tab);
    }
    this.render();
    this.paneScrollTop.set(tab, 0);
    const body = this.listEl.querySelector<HTMLElement>(`[data-testid="sidebar-pane-body-${tab}"]`);
    if (body) body.scrollTop = 0;
    this.listEl.scrollTop = 0;
  }

  public getActiveTab(): SidebarTabId {
    return this.activeTab;
  }

  public setSelected(threadId: string): void {
    this.selectedThreadId = threadId;
    this.render();
  }

  /** The project whose home is on show ("" for none): its head is marked, and no thread row is. */
  public setSelectedProject(projectId: string): void {
    if (this.selectedProjectId === projectId) return;
    this.selectedProjectId = projectId;
    this.render();
  }

  /** The chevron beside a project's name: it folds and unfolds the project's threads. */
  /** The quiet "n more" under a list cut short. */
  private moreButton(text: string, testid: string, press: () => void): HTMLButtonElement {
    const more = document.createElement("button");
    more.type = "button";
    more.className = "bp-recent-more";
    more.textContent = text;
    more.setAttribute("data-testid", testid);
    more.addEventListener("click", press);
    return more;
  }

  private makeFoldChevron(folded: boolean, projectId: string): HTMLButtonElement {
    const chev = document.createElement("button");
    chev.type = "button";
    this.setFoldChevron(chev, folded);
    chev.setAttribute("data-testid", `project-fold-${projectId}`);
    return chev;
  }

  private setFoldChevron(chev: HTMLButtonElement, folded: boolean): void {
    chev.className = "bp-proj-chev" + (folded ? " folded" : "");
    chev.textContent = folded ? "▸" : "▾";
    const label = folded ? t("web.home.unfold", "Show threads") : t("web.home.fold", "Hide threads");
    chev.title = label;
    chev.setAttribute("aria-label", label);
    chev.setAttribute("aria-expanded", folded ? "false" : "true");
  }

  public focusFilter(): void {
    this.filterInput.focus();
  }

  public newThreadTarget(): string {
    const active = this.selectedProjectId || this.threads.find(t => t.id === this.selectedThreadId)?.project;
    if (active && active !== CHATS) return active;
    if (this.sections) {
      for (const sec of this.sections) {
        if (sec.kind === "projects" && sec.rows.length > 0) {
          const p = sec.rows[0] as SectionProjectRow;
          if (p.id && p.id !== CHATS && !p.off) return p.id;
        }
      }
    }
    return this.projects.find(p => p.id !== CHATS)?.id ?? "";
  }

  public refreshLocale(): void {
    this.machines.refreshLocale();
    const ph = t("sidebar.search.hint", "Search…");
    this.filterInput.placeholder = ph;
    this.filterInput.setAttribute("aria-label", ph);
    this.render();
  }

  private draggingTab: string | null = null;

  private renderTabs(q: string): void {
    const tabs = deriveSideTabs(this.sections, this.bots, this.hubTabs);
    const order = tabs.map((t) => t.id);
    const frag = document.createDocumentFragment();
    this.tabsEl.classList.toggle("bp-side-tabs-searching", Boolean(q));
    for (const tb of tabs) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.draggable = true;
      const isActive = !q && this.activeTab === tb.id;
      btn.className = "bp-side-tab" + (isActive ? " active" : "");
      btn.setAttribute("role", "tab");
      btn.setAttribute("aria-selected", isActive ? "true" : "false");
      btn.setAttribute("data-tab", tb.id);
      btn.setAttribute("data-testid", `sidebar-tab-${tb.id}`);
      const lbl = document.createElement("span");
      lbl.className = "bp-side-tab-lbl";
      lbl.textContent = tb.title;
      btn.appendChild(lbl);
      if (tb.count > 0) {
        const cnt = document.createElement("span");
        cnt.className =
          "bp-side-tab-cnt" +
          (tb.tone === "bad" ? " bp-tab-cnt-bad" : tb.tone === "run" ? " bp-tab-cnt-run" : "");
        cnt.textContent = String(tb.count);
        btn.appendChild(cnt);
      }
      // on the press itself, not its release: the tab changes the moment it is pressed (no preventDefault so HTML5 drag still starts)
      btn.addEventListener("mousedown", (e) => { if (e.button === 0) { this.pickTab(tb.id); } });
      btn.addEventListener("click", () => { if (this.activeTab !== tb.id) this.pickTab(tb.id); });
      btn.addEventListener("dragstart", (e) => {
        this.draggingTab = tb.id;
        btn.classList.add("bp-tab-dragging");
        if (e.dataTransfer) {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", tb.id);
        }
      });
      btn.addEventListener("dragover", (e) => {
        if (!this.draggingTab || this.draggingTab === tb.id) return;
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
        btn.classList.add("bp-tab-drop-over");
      });
      btn.addEventListener("dragleave", () => { btn.classList.remove("bp-tab-drop-over"); });
      btn.addEventListener("dragend", () => {
        this.draggingTab = null;
        btn.classList.remove("bp-tab-dragging", "bp-tab-drop-over");
      });
      btn.addEventListener("drop", (e) => {
        e.preventDefault();
        btn.classList.remove("bp-tab-drop-over");
        const from = this.draggingTab || e.dataTransfer?.getData("text/plain") || "";
        this.draggingTab = null;
        const next = reorderTabs(order, from, tb.id);
        if (!next) return;
        const nextIds = next.split(",");
        if (this.hubTabs && this.hubTabs.length > 0) {
          const byId = new Map<string, SideTab>(this.hubTabs.map((x) => [x.id, x]));
          this.hubTabs = nextIds.map((id) => byId.get(id)).filter((x): x is SideTab => Boolean(x));
          this.renderTabs(this.filterText);
        }
        this.cb.onSidebarAct?.("tabs-order", next);
      });
      frag.appendChild(btn);
    }
    this.tabsEl.replaceChildren(frag);
  }

  /** The top bar's crew pill: Bub (its cat, which hops while Bub needs the person, and its name; a press opens Bub) and the switcher
   *  (the other bots' faces, whoever asks first, "+n" and a chevron; a press drops every bot with its cat, name and status, New bot and Crew ›). */
  private renderCrewTop(): void {
    const uber = this.bots.find((b) => b.uber);
    const others = this.bots.filter((b) => !b.uber);
    const make = this.uberButton("bp-crew-pill-uber", "crew-pill-create-uber");
    if (!uber && others.length === 0 && !make) {
      this.crewOpen = false;
      this.crewEl.classList.add("bp-hidden");
      this.crewEl.replaceChildren();
      return;
    }
    const allBots = uber ? [uber, ...others] : others;
    const open = this.crewOpen;
    const moodOf = (b: BotItem) => botEffectiveMood(b, this.threads, this.sections);
    const needs = (b: BotItem) => botNeedsAttention(b, this.threads, this.sections);
    const catOf = (b: BotItem, size: number, cls: string) => {
      const cat = document.createElement("span");
      cat.className = `${cls} ${moodClass(moodOf(b))}` + (needs(b) ? " bp-cat-bounce" : "");
      cat.appendChild(makeCatSprite(size, { ...b, mood: moodOf(b) }));
      return cat;
    };

    const pill = document.createElement("div");
    pill.className = "bp-crew-pill" + (open ? " open" : "");
    pill.setAttribute("data-testid", "crew-pill");

    if (uber) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-crew-pill-uber" + (uber.thread === this.selectedThreadId ? " active" : "") + (needs(uber) ? " bp-mood-tone-bad" : "");
      btn.setAttribute("data-testid", "crew-pill-uber");
      btn.title = botTagTip(uber.name, uber.note, uber.about);
      const name = document.createElement("span");
      name.className = "bp-crew-pill-name";
      name.textContent = uber.name;
      btn.append(catOf(uber, 20, "bp-crew-pill-cat"), name);
      btn.addEventListener("click", () => { this.crewOpen = false; this.renderCrewTop(); this.cb.onSelectBot(uber); });
      pill.appendChild(btn);
    }

    if (make) pill.appendChild(make);
    if (make && others.length === 0) {
      this.crewOpen = false;
      this.crewEl.classList.remove("bp-hidden");
      this.crewEl.replaceChildren(pill);
      return;
    }

    const plan = crewTopPlan(others.map(moodOf));
    const toggle = document.createElement("button");
    toggle.type = "button";
    toggle.className = "bp-crew-pill-switch" + (uber || make ? " split" : "");
    toggle.setAttribute("data-testid", "crew-pill-toggle");
    toggle.setAttribute("aria-haspopup", "true");
    toggle.setAttribute("aria-expanded", String(open));
    const tip = open ? t("sidebar.crew.dock.collapse", "Collapse crew") : t("sidebar.crew.dock.expand", "Expand crew");
    toggle.title = tip;
    toggle.setAttribute("aria-label", tip);
    for (const i of plan.faces) toggle.appendChild(catOf(others[i], 16, "bp-crew-pill-face"));
    if (plan.more > 0) {
      const more = document.createElement("span");
      more.className = "bp-crew-pill-more " + (plan.hiddenAsks ? "bp-mood-tone-bad" : "bp-mood-tone-dim");
      more.textContent = `+${plan.more}`;
      toggle.appendChild(more);
    }
    const chev = document.createElement("span");
    chev.className = "bp-crew-pill-chev";
    chev.setAttribute("aria-hidden", "true");
    chev.textContent = "▾";
    toggle.appendChild(chev);
    toggle.addEventListener("click", () => { this.crewOpen = !this.crewOpen; this.renderCrewTop(); });
    pill.appendChild(toggle);

    const kids: HTMLElement[] = [pill];
    if (open) {
      const pop = document.createElement("div");
      pop.className = "bp-crew-pop";
      pop.setAttribute("data-testid", "crew-pop");
      pop.setAttribute("role", "menu");
      const head = document.createElement("div");
      head.className = "bp-crew-pop-head";
      const title = document.createElement("span");
      title.className = "bp-crew-pop-title";
      title.textContent = `${t("sidebar.tab.crew", "Crew").toUpperCase()} ${allBots.length}`;
      head.appendChild(title);
      if (this.cb.onNewBot) {
        const add = document.createElement("button");
        add.type = "button";
        add.className = "bp-crew-pop-act";
        add.textContent = `+ ${t("bots.new", "New bot")}`;
        add.setAttribute("data-testid", "crew-pop-new-bot");
        add.addEventListener("click", () => { this.crewOpen = false; this.renderCrewTop(); this.cb.onNewBot?.(); });
        head.appendChild(add);
      }
      const tab = document.createElement("button");
      tab.type = "button";
      tab.className = "bp-crew-pop-act";
      tab.textContent = `${t("sidebar.tab.crew", "Crew")} ›`;
      tab.setAttribute("data-testid", "crew-pop-open-tab");
      tab.addEventListener("click", () => {
        this.crewOpen = false;
        this.cb.onShowSidebar?.();
        this.pickTab("crew");
      });
      head.appendChild(tab);
      pop.appendChild(head);

      const list = document.createElement("div");
      list.className = "bp-crew-pop-list";
      for (const bot of allBots) {
        const row = document.createElement("button");
        row.type = "button";
        row.className = "bp-crew-pop-row" + (bot.uber ? " is-uber" : "") + (bot.thread === this.selectedThreadId ? " active" : "");
        row.setAttribute("role", "menuitem");
        row.setAttribute("data-testid", `crew-pop-row-${bot.id}`);
        row.title = botTagTip(bot.name, bot.note, bot.about);
        const nm = document.createElement("span");
        nm.className = "bp-crew-pop-name";
        nm.textContent = bot.name;
        const m = botMoodWord(moodOf(bot), bot.note);
        const st = document.createElement("span");
        st.className = `bp-crew-pop-mood bp-mood-tone-${m.tone}`;
        st.textContent = m.word;
        row.append(catOf(bot, bot.uber ? 24 : 20, "bp-crew-pop-cat"), nm, st);
        row.addEventListener("click", () => { this.crewOpen = false; this.renderCrewTop(); this.cb.onSelectBot(bot); });
        list.appendChild(row);
      }
      pop.appendChild(list);
      kids.push(pop);
    }
    this.crewEl.classList.remove("bp-hidden");
    this.crewEl.replaceChildren(...kids);
  }

  /** Create Uberbot, where the uberbot would stand; null when there is one, or the hub has not said its bots. */
  private uberButton(cls: string, testid: string): HTMLButtonElement | null {
    if (!this.cb.onNewUber || !this.cb.needsUber?.()) return null;
    const b = document.createElement("button");
    b.type = "button";
    b.className = `${cls} bp-crew-create`;
    b.setAttribute("data-testid", testid);
    b.append(makeSvgIcon(["M12 5v14", "M5 12h14"], 13), t("bots.uber.create", "Create Uberbot"));
    b.addEventListener("click", () => this.cb.onNewUber?.());
    return b;
  }

  /** Full Crew tab body: Uberbot (Bub), Bots list with real 20px cats + status words + `+ New bot`, Rooms list + `+ New room`. */
  private renderCrewTab(frag: DocumentFragment, q: string): void {
    const uber = this.bots.find((b) => b.uber);
    const hit = (b: BotItem) => !q || [b.name, b.note ?? "", ...(b.work?.rows ?? []).map((r) => r.title)].some((w) => w.toLowerCase().includes(q));
    const otherBots = this.bots.filter((b) => !b.uber && hit(b));
    const rooms = (this.sections === null ? this.rooms : crewRooms(this.rooms)).filter((r) => !q || r.name.toLowerCase().includes(q));
    const showUber = Boolean(uber && hit(uber));

    if (showUber && uber) {
      const sec = document.createElement("section");
      sec.className = "bp-side-section bp-sec-crew-uber";
      const row = document.createElement("button");
      row.type = "button";
      row.className = "bp-crew-row bp-crew-row-uber" + (uber.thread === this.selectedThreadId ? " active" : "");
      row.setAttribute("data-testid", `crew-tab-uber-${uber.id}`);
      row.title = botTagTip(uber.name, uber.note, uber.about);

      const effMood = botEffectiveMood(uber, this.threads, this.sections);
      const needs = botNeedsAttention(uber, this.threads, this.sections);
      const cat = document.createElement("span");
      cat.className = `bp-crew-row-cat ${moodClass(effMood)}` + (needs ? " bp-cat-bounce" : "");
      cat.appendChild(makeCatSprite(26, { ...uber, mood: effMood }));

      const meta = document.createElement("span");
      meta.className = "bp-crew-uber-col";
      const name = document.createElement("span");
      name.className = "bp-crew-row-name";
      name.textContent = uber.name;
      const mood = botRowWord(uber, effMood);
      const st = document.createElement("span");
      st.className = `bp-crew-row-status bp-mood-tone-${mood.tone}`;
      st.textContent = mood.word;
      meta.append(name, st);

      row.append(cat, meta);
      // where it lives, when that is another machine: the chip the desktop's row has, said in full to a screen reader
      if (uber.mark?.short) {
        const chip = document.createElement("span");
        chip.className = "bp-crew-row-machine" + (uber.mark.away ? " bp-away" : "");
        chip.textContent = uber.mark.short;
        const where = t("presence.awake", "{bot} lives on {home}", { bot: uber.name, home: uber.mark.name || uber.mark.short });
        chip.title = where;
        chip.setAttribute("aria-label", where);
        chip.setAttribute("data-testid", "crew-uber-machine");
        row.appendChild(chip);
      }
      row.addEventListener("click", () => this.cb.onSelectBot(uber));
      this.appendBotRow(sec, uber, row, q);
      frag.appendChild(sec);
    }

    const make = q ? null : this.uberButton("bp-crew-create-row", "crew-create-uber");
    if (make) frag.appendChild(make);

    if (otherBots.length > 0 || (Boolean(this.cb.onNewBot) && !q)) {
      const sec = document.createElement("section");
      sec.className = "bp-side-section bp-sec-crew-bots";
      sec.setAttribute("data-testid", "crew-bots");

      const head = document.createElement("div");
      head.className = "bp-side-section-head bp-side-section-row";
      const lbl = document.createElement("span");
      lbl.className = "bp-sec-title";
      lbl.textContent = `${t("sidebar.crew.bots", "Bots").toUpperCase()} ${otherBots.length}`;
      head.appendChild(lbl);
      if (this.cb.onNewBot && !q) {
        const add = document.createElement("button");
        add.type = "button";
        add.className = "bp-side-head-act bp-side-head-dim";
        add.textContent = `+ ${t("bots.new", "New bot")}`;
        add.title = t("bots.new", "New bot");
        add.setAttribute("aria-label", t("bots.new", "New bot"));
        add.setAttribute("data-testid", "crew-new-bot");
        add.addEventListener("click", () => this.cb.onNewBot?.());
        head.appendChild(add);
      }
      sec.appendChild(head);

      for (const bot of otherBots) {
        const effMood = botEffectiveMood(bot, this.threads, this.sections);
        const needs = botNeedsAttention(bot, this.threads, this.sections);
        const row = document.createElement("button");
        row.type = "button";
        row.className = `bp-crew-row ${moodClass(effMood)}` + (bot.thread === this.selectedThreadId ? " active" : "");
        row.title = botTagTip(bot.name, bot.note, bot.about);
        row.setAttribute("aria-label", `@${bot.name}`);
        row.setAttribute("data-testid", `crew-bot-${bot.id}`);

        const cat = document.createElement("span");
        cat.className = "bp-crew-row-cat" + (needs ? " bp-cat-bounce" : "");
        cat.appendChild(makeCatSprite(20, { ...bot, mood: effMood }));

        const name = document.createElement("span");
        name.className = "bp-crew-row-name";
        name.textContent = bot.name;

        const mood = botRowWord(bot, effMood);
        const st = document.createElement("span");
        st.className = `bp-crew-row-status bp-mood-tone-${mood.tone}`;
        st.textContent = mood.word;

        const on = machineMark(bot.mark);
        row.append(cat, name, st, ...(on ? [on] : []));
        row.addEventListener("click", () => this.cb.onSelectBot(bot));
        if (bot.delete && this.cb.onDeleteBot) {
          row.addEventListener("contextmenu", (ev) => {
            ev.preventDefault();
            const ask = bot.ask || t("native.bot.delete.ask", "Delete {name}?").replace("{name}", bot.name);
            this.openCrewDeleteMenu(
              row,
              t("bots.delete", "Delete bot"),
              ask,
              `crew-bot-delete-${bot.id}`,
              () => this.cb.onDeleteBot?.(bot),
            );
          });
        }
        this.appendBotRow(sec, bot, row, q);
      }
      frag.appendChild(sec);
    }

    if (rooms.length > 0 || (Boolean(this.cb.onNewRoom) && !q)) {
      const sec = document.createElement("section");
      sec.className = "bp-side-section bp-sec-crew-rooms";
      sec.setAttribute("data-testid", "crew-rooms");

      const head = document.createElement("div");
      head.className = "bp-side-section-head bp-side-section-row";
      const lbl = document.createElement("span");
      lbl.className = "bp-sec-title";
      lbl.textContent = `${t("sidebar.crew.rooms", "Rooms").toUpperCase()} ${rooms.length}`;
      head.appendChild(lbl);
      if (this.cb.onNewRoom && !q) {
        const add = document.createElement("button");
        add.type = "button";
        add.className = "bp-side-head-act bp-side-head-dim";
        add.textContent = `+ ${t("rooms.new", "New room")}`;
        add.title = t("rooms.new", "New room");
        add.setAttribute("aria-label", t("rooms.new", "New room"));
        add.setAttribute("data-testid", "crew-new-room");
        add.addEventListener("click", () => this.cb.onNewRoom?.());
        head.appendChild(add);
      }
      sec.appendChild(head);

      for (const room of rooms) sec.appendChild(this.renderRoomRow(room));
      frag.appendChild(sec);
    }
  }

  /** The bots whose threads are all listed (past "n more"). */
  private readonly workAll = new Set<string>();

  /** A bot's row, and its own threads under it as a project's are: the chevron in the gutter folds them (the hub keeps the fold), a few rows,
   *  then "n more". A bot with none is its row alone. */
  private appendBotRow(sec: HTMLElement, bot: BotItem, row: HTMLElement, q: string): void {
    const work = bot.work;
    if (!work) { sec.appendChild(row); return; }
    const folded = work.folded && !q;
    const head = document.createElement("div");
    head.className = "bp-bot-head";
    const chev = this.makeFoldChevron(folded, bot.id);
    chev.classList.add("bp-bot-chev");
    const flip = () => { work.folded = !work.folded; this.render(); };
    chev.addEventListener("click", () => { flip(); void this.cb.onToggleProjectFold?.(work.key).catch(flip); });
    head.append(row, chev);
    sec.appendChild(head);
    if (folded) return;
    // a search that names the bot lists all its threads, any other those it names
    const has = (w: string) => w.toLowerCase().includes(q);
    const all = q !== "" || this.workAll.has(bot.id);
    const rows = has(bot.name) ? work.rows : work.rows.filter((r) => has(r.title));
    // the open thread shows wherever it is among them
    const shown = all ? rows : rows.filter((r, i) => i < work.few || rawThreadId(r.id) === rawThreadId(this.selectedThreadId));
    for (const r of shown) sec.appendChild(this.renderSectionThreadRow(r, true));
    const left = all ? work.more : work.more - Math.max(0, shown.length - work.few);
    if (q || left <= 0) return;
    const more = this.moreButton(all ? t("todos.fewer", "Show fewer") : t("web.bots.more", "{n} more", { n: left }), `bot-more-${bot.id}`, () => {
      if (!this.workAll.delete(bot.id)) this.workAll.add(bot.id);
      this.render();
    });
    more.classList.add("bp-bot-more");
    sec.appendChild(more);
  }

  /** A room's row: in the Crew list, or (`under`) in its project's tree, one step in as its threads are. */
  private renderRoomRow(room: RoomItem, under = false): HTMLElement {
    const row = document.createElement("button");
    row.type = "button";
    row.className = "bp-crew-row bp-crew-room-row" + (under ? " bp-room-under" : "");
    row.setAttribute("data-testid", `${under ? "project" : "crew"}-room-${room.id}`);
    const hash = document.createElement("span");
    hash.className = "bp-crew-room-hash";
    hash.textContent = "#";
    const name = document.createElement("span");
    name.className = "bp-crew-row-name";
    name.textContent = room.name;
    row.append(hash, name);
    if (room.members !== undefined && room.members > 0) {
      const cnt = document.createElement("span");
      cnt.className = "bp-crew-row-status bp-mood-tone-dim";
      cnt.textContent = `${room.members} ${room.members === 1 ? "member" : "members"}`;
      row.appendChild(cnt);
    }
    row.title = room.members ? `#${room.name} (${room.members})` : `#${room.name}`;
    row.addEventListener("click", () => this.cb.onSelectRoom?.(room));
    if (room.delete && this.cb.onDeleteRoom) {
      row.addEventListener("contextmenu", (ev) => {
        ev.preventDefault();
        const ask = room.ask || t("native.bot.delete.ask", "Delete {name}?").replace("{name}", `#${room.name}`);
        this.openCrewDeleteMenu(
          row,
          t("rooms.delete", "Delete room"),
          ask,
          `crew-room-delete-${room.id}`,
          () => this.cb.onDeleteRoom?.(room),
        );
      });
    }
    return row;
  }

  private crewMenuEl: HTMLElement | null = null;
  private crewMenuCleanup: (() => void) | null = null;

  private closeCrewMenu(): void {
    this.crewMenuCleanup?.();
    this.crewMenuCleanup = null;
    this.crewMenuEl?.remove();
    this.crewMenuEl = null;
  }

  private openCrewDeleteMenu(
    anchor: HTMLElement,
    actionLabel: string,
    askText: string,
    testPrefix: string,
    onConfirm: () => Promise<void> | void,
  ): void {
    this.closeCrewMenu();
    const pop = document.createElement("div");
    pop.className = "bp-popover";
    pop.setAttribute("data-testid", `${testPrefix}-menu`);
    pop.style.position = "fixed";
    pop.style.right = "auto";
    const rect = anchor.getBoundingClientRect();
    pop.style.left = `${Math.max(8, Math.round(rect.left))}px`;
    pop.style.top = `${Math.max(8, Math.round(rect.bottom + 4))}px`;

    const showAction = (): void => {
      pop.replaceChildren();
      const item = document.createElement("button");
      item.type = "button";
      item.className = "bp-popover-item danger";
      item.textContent = actionLabel;
      item.setAttribute("data-testid", `${testPrefix}-action`);
      item.addEventListener("click", (e) => {
        e.stopPropagation();
        showConfirm();
      });
      pop.appendChild(item);
    };

    const showConfirm = (): void => {
      pop.replaceChildren();
      const ask = document.createElement("div");
      ask.className = "bp-popover-item";
      ask.style.cursor = "default";
      ask.textContent = askText;
      const errEl = document.createElement("div");
      errEl.className = "bp-popover-item danger";
      errEl.style.display = "none";
      errEl.style.cursor = "default";

      const row = document.createElement("div");
      row.style.display = "flex";
      row.style.gap = "6px";
      row.style.padding = "6px 10px";

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "bp-popover-item danger";
      delBtn.style.width = "auto";
      delBtn.style.padding = "4px 10px";
      delBtn.style.borderBottom = "0";
      delBtn.textContent = t("common.delete", "Delete");
      delBtn.setAttribute("data-testid", `${testPrefix}-confirm`);

      const cancelBtn = document.createElement("button");
      cancelBtn.type = "button";
      cancelBtn.className = "bp-popover-item";
      cancelBtn.style.width = "auto";
      cancelBtn.style.padding = "4px 10px";
      cancelBtn.style.borderBottom = "0";
      cancelBtn.textContent = t("common.cancel", "Cancel");
      cancelBtn.setAttribute("data-testid", `${testPrefix}-cancel`);
      cancelBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.closeCrewMenu();
      });

      delBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        delBtn.disabled = true;
        cancelBtn.disabled = true;
        errEl.style.display = "none";
        void Promise.resolve(onConfirm())
          .then(() => this.closeCrewMenu())
          .catch((err: unknown) => {
            errEl.textContent = err instanceof Error ? err.message : String(err);
            errEl.style.display = "block";
            delBtn.disabled = false;
            cancelBtn.disabled = false;
          });
      });

      row.append(delBtn, cancelBtn);
      pop.append(ask, errEl, row);
    };

    showAction();
    this.mountSidebarMenu(pop);
  }

  private mountSidebarMenu(pop: HTMLElement): void {
    document.body.appendChild(pop);
    this.crewMenuEl = pop;
    const onDown = (ev: MouseEvent): void => {
      if (!pop.contains(ev.target as Node)) this.closeCrewMenu();
    };
    const onKey = (ev: KeyboardEvent): void => {
      if (!isImeEvent(ev) && ev.key === "Escape") this.closeCrewMenu();
    };
    window.addEventListener("mousedown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    this.crewMenuCleanup = () => {
      window.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  }

  /** Chats' "+": a new chat with no project. */
  private newChatButton(): HTMLElement | null {
    if (!this.cb.onNewChat) return null;
    const add = document.createElement("button");
    add.type = "button";
    add.className = "bp-side-sec-plus bp-side-sec-btn";
    add.textContent = "+";
    add.title = t("chats.new.noproject", "New chat (no project)");
    add.setAttribute("aria-label", add.title);
    add.setAttribute("data-testid", "section-new-chat");
    add.addEventListener("click", (e) => { e.stopPropagation(); this.cb.onNewChat?.(); });
    return add;
  }

  private projectsHead(title: string, headAction?: SectionHeadAction): HTMLElement {
    const head = document.createElement("div");
    head.className = "bp-side-section-head";
    const showAct = Boolean(headAction && headAction.label && headAction.action && this.cb.onSidebarAct);
    if (!showAct) {
      head.textContent = title;
      return head;
    }
    head.classList.add("bp-side-section-row");
    const lbl = document.createElement("span");
    lbl.textContent = title;
    head.appendChild(lbl);
    const right = document.createElement("span");
    right.className = "bp-side-sec-right";
    if (showAct && headAction) {
      const actBtn = document.createElement("button");
      actBtn.type = "button";
      actBtn.className = "bp-side-head-act";
      actBtn.textContent = trs(headAction.label);
      if (headAction.hint) actBtn.title = trs(headAction.hint);
      actBtn.setAttribute("data-testid", `section-head-act-${headAction.action}`);
      actBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.cb.onSidebarAct?.(headAction.action, headAction.value);
      });
      right.appendChild(actBtn);
    }
    head.appendChild(right);
    return head;
  }

  /** Build a crisp single-line 24px foldable section header: `TITLE COUNT` (no parens) · ellipsis summary · optional action · right chevron (`›`/`⌄`). */
  private makeFoldHead(
    sec: SidebarSection,
    titleText: string,
    count: number,
    isOpen: boolean,
    extraClass = "",
    extras: HTMLElement[] = [],
  ): HTMLElement {
    const hasHeadAct = Boolean(sec.headAction && sec.headAction.label && sec.headAction.action && this.cb.onSidebarAct);
    const wrap = hasHeadAct ? document.createElement("div") : null;
    if (wrap) wrap.className = `bp-side-section-head bp-side-fold-wrap ${extraClass}`.trim();

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = hasHeadAct
      ? "bp-side-section-toggle bp-side-fold-btn"
      : `bp-side-section-head bp-side-section-toggle ${extraClass}`.trim();
    if (sec.hint) btn.title = sec.hint;
    btn.setAttribute("data-testid", `section-toggle-${sec.id}`);
    btn.addEventListener("click", () => {
      if (sec.toggle) this.cb.onToggleSection?.(sec.toggle);
    });

    // its fold first (▸ shut, ▾ open), then what kind of list it is, then its title and count
    const chev = document.createElement("span");
    chev.className = "bp-sec-chev bp-sec-chev-lead";
    chev.textContent = isOpen ? "▾" : "▸";
    chev.setAttribute("aria-hidden", "true");
    btn.setAttribute("aria-expanded", isOpen ? "true" : "false");
    btn.appendChild(chev);
    if (sec.glyph) btn.appendChild(makeGlyph(sec.glyph, headGlyphTone(sec.id), "bp-sec-glyph"));
    const lbl = document.createElement("span");
    lbl.className = "bp-sec-title";
    lbl.textContent = `${titleText} ${count}`;
    btn.appendChild(lbl);

    if (sec.summary) {
      const translated = sec.summary.split(" · ").map((part) => t(part, part)).join(" · ");
      const sp = document.createElement("span");
      sp.className = "bp-sec-summary" +
        (sec.summaryTone === "wait" ? " bp-sec-summary-wait" : sec.summaryTone === "ok" ? " bp-sec-summary-ok" : "");
      sp.textContent = translated;
      sp.title = translated;
      btn.appendChild(sp);
    }

    if ((wrap && sec.headAction) || extras.length > 0) {
      const box = wrap ?? document.createElement("div");
      if (!wrap) {
        box.className = `bp-side-section-head bp-side-fold-wrap ${extraClass}`.trim();
        btn.className = "bp-side-section-toggle bp-side-fold-btn";
      }
      box.appendChild(btn);
      if (sec.headAction && hasHeadAct) {
        const actBtn = document.createElement("button");
        actBtn.type = "button";
        actBtn.className = "bp-side-head-act" + (sec.headAction.icon === "undo" ? " bp-side-head-undo" : "");
        actBtn.textContent = sec.headAction.icon === "undo" ? trs(sec.headAction.label) : `✓ ${trs(sec.headAction.label)}`;
        const tipParts = [trs(sec.headAction.hint ?? ""), sec.headAction.names].filter(Boolean);
        if (tipParts.length > 0) actBtn.title = tipParts.join(" — ");
        actBtn.setAttribute("data-testid", `section-head-act-${sec.id}`);
        actBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          this.cb.onSidebarAct?.(sec.headAction!.action, sec.headAction!.value);
        });
        box.appendChild(actBtn);
      }
      for (const x of extras) box.appendChild(x);
      return box;
    }

    return btn;
  }

  /** Append a faint inline section summary (`bms-16s · today`) to a non-foldable section header. */
  private appendSectionSummary(head: HTMLElement, summary?: string, tone?: string): void {
    if (!summary) return;
    const translated = summary.split(" · ").map((part) => t(part, part)).join(" · ");
    const sp = document.createElement("span");
    sp.className = "bp-sec-summary" +
      (tone === "wait" ? " bp-sec-summary-wait" : tone === "ok" ? " bp-sec-summary-ok" : "");
    sp.textContent = translated;
    sp.title = translated;
    head.appendChild(sp);
  }

  /** Compact single-line Waiting project row: leading warn dot · name · plain warn tag · when · hover Resume. */
  private renderWaitingProjectRow(proj: SectionProjectRow): HTMLElement {
    const row = document.createElement("div");
    row.className = "bp-wait-proj-row" + (proj.off ? " bp-dim" : "");
    row.setAttribute("data-project-id", proj.id);
    if (proj.nav || proj.key) row.setAttribute("data-project-key", proj.nav || proj.key || "");
    row.setAttribute("data-testid", `waiting-project-${proj.id}`);
    if (this.selectedProjectId && rawThreadId(proj.id) === this.selectedProjectId) {
      row.classList.add("active");
      row.setAttribute("aria-current", "page");
    }

    const dot = document.createElement("span");
    dot.className = "bp-inline-dot bp-dot-tone-wait";
    dot.setAttribute("aria-hidden", "true");
    row.appendChild(dot);

    const name = document.createElement("span");
    name.className = "bp-wait-proj-name";
    name.textContent = proj.title || proj.id;
    name.title = proj.title || proj.id;
    row.appendChild(name);

    if (proj.waitTag) {
      const tag = document.createElement("span");
      tag.className = "bp-wait-tag";
      tag.textContent = proj.waitTag;
      row.appendChild(tag);
    }

    if (proj.waitWhen) {
      if (proj.waitTag) {
        const sep = document.createElement("span");
        sep.className = "bp-wait-sep";
        sep.textContent = "·";
        sep.setAttribute("aria-hidden", "true");
        row.appendChild(sep);
      }
      const when = document.createElement("span");
      when.className = "bp-wait-when";
      when.textContent = proj.waitWhen;
      row.appendChild(when);
    }

    if (proj.wake && this.cb.onSidebarAct) {
      const wakeBtn = document.createElement("button");
      wakeBtn.type = "button";
      wakeBtn.className = "bp-text-act-btn bp-wait-resume-btn";
      wakeBtn.textContent = t("menu.resume", "Resume");
      wakeBtn.title = t("menu.resume", "Resume");
      wakeBtn.setAttribute("data-testid", `wait-resume-${proj.id}`);
      wakeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.cb.onSidebarAct?.("project-wait", proj.wake!);
      });
      row.appendChild(wakeBtn);
    }

    row.addEventListener("click", () => {
      if (!proj.off) this.cb.onOpenProject?.(proj.id);
    });
    if (Array.isArray(proj.menu) && proj.menu.length > 0 && this.cb.onSidebarAct) {
      row.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        this.openProjectMenu(proj, e.clientX, e.clientY);
      });
    }
    return row;
  }

  /** Context menu for a project row's hub-supplied `menu` (Waiting on ›, Resume, Check back in ›, Make quiet, etc.). */
  private openProjectMenu(proj: SectionProjectRow, x: number, y: number): void {
    const items = (proj.menu ?? []).filter((m) => m.label && (m.action === "project-wait" || m.action === "project-archive" || m.id === "wait" || m.id === "wait-more" || m.id === "resume" || m.id === "quiet"));
    const local = proj.menu?.find(m => m.action === "proj-remove")?.value;
    if (local && local !== "scratch" && local !== "chats" && !local.includes("~"))
      items.push({id: "locate", label: t("web.clone.change.folder", "Change folder"), action: "picker-move", value: local});
    if (items.length === 0) return;
    this.closeCrewMenu();
    const pop = document.createElement("div");
    pop.className = "bp-popover bp-proj-menu-pop";
    pop.style.position = "fixed";
    pop.style.left = `${Math.min(x, window.innerWidth - 210)}px`;
    pop.style.top = `${Math.min(y, window.innerHeight - 260)}px`;
    pop.style.zIndex = "1200";
    for (const item of items) {
      if (Array.isArray(item.sub) && item.sub.length > 0) {
        const hdr = document.createElement("div");
        hdr.className = "bp-proj-menu-hdr";
        hdr.textContent = item.label;
        pop.appendChild(hdr);
        for (const sub of item.sub) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "bp-popover-item bp-proj-menu-sub";
          btn.textContent = sub.label;
          btn.addEventListener("click", (e) => {
            e.stopPropagation();
            this.closeCrewMenu();
            if (sub.action) this.cb.onSidebarAct?.(sub.action, sub.value ?? "");
          });
          pop.appendChild(btn);
        }
      } else if (item.action) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-popover-item";
        btn.textContent = item.label;
        btn.addEventListener("click", (e) => {
          e.stopPropagation();
          this.closeCrewMenu();
          this.cb.onSidebarAct?.(item.action!, item.value ?? "");
        });
        pop.appendChild(btn);
      }
    }
    this.mountSidebarMenu(pop);
  }

  /** Borderless status indicator: leading 6px semantic dot + plain colored status WORD (zero boxed pills). */
  private renderStatusPill(pill: StatusPill, say?: string): HTMLElement {
    const el = document.createElement("span");
    el.className = `bp-status-word bp-status-tone-${pill.tone}`;
    const dot = document.createElement("span");
    dot.className = `bp-inline-dot bp-dot-tone-${pill.tone}`;
    dot.setAttribute("aria-hidden", "true");
    const txt = document.createElement("span");
    txt.textContent = pill.label;
    el.append(dot, txt);
    if (say) el.title = say;
    return el;
  }

  private renderRowActions(row: SectionThreadRow): HTMLElement | null {
    if (row.off) return null;
    const hasSnooze = Array.isArray(row.snooze) && row.snooze.length > 0 && Boolean(this.cb.onSnoozeRow);
    const hasWake = Boolean(row.wake) && Boolean(this.cb.onSnoozeRow);
    const isSwarm = row.kind === "swarm";
    const hasSettle = Boolean(row.settle) && (!isSwarm || Boolean(this.cb.onSettleSwarm));
    const hasMove = Boolean(row.chat) && Boolean(this.cb.onMoveToProject);
    const moveMachineItem = Array.isArray(row.menu)
      ? row.menu.find((m) => m.id === "move_machine" && Array.isArray(m.sub) && m.sub.length > 0)
      : undefined;
    const hasMoveMachine = Boolean(moveMachineItem) && Boolean(this.cb.onMoveToMachine);
    if (!hasSnooze && !hasWake && !hasSettle && !hasMove && !hasMoveMachine) return null;

    const acts = document.createElement("span");
    acts.className = "bp-row-acts";

    if (hasWake && row.wake) {
      const wakeBtn = document.createElement("button");
      wakeBtn.type = "button";
      wakeBtn.className = "bp-row-act-btn bp-wake-btn";
      wakeBtn.textContent = t("menu.wake", "Wake");
      wakeBtn.title = t("menu.wake", "Wake snoozed thread");
      wakeBtn.setAttribute("data-testid", `wake-row-${row.id}`);
      wakeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.cb.onSnoozeRow?.(row.wake!);
      });
      acts.appendChild(wakeBtn);
    }

    if (hasSnooze && row.snooze) {
      const snBtn = document.createElement("button");
      snBtn.type = "button";
      snBtn.className = "bp-row-act-btn bp-snooze-btn";
      snBtn.title = t("menu.snooze", "Snooze thread");
      snBtn.setAttribute("aria-label", t("menu.snooze", "Snooze thread"));
      snBtn.setAttribute("data-testid", `snooze-row-${row.id}`);
      snBtn.appendChild(makeClockIcon(11));
      snBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.snoozeMenuRowId = this.snoozeMenuRowId === row.id ? "" : row.id;
        this.render();
      });
      acts.appendChild(snBtn);
    }

    if (hasMove) {
      const moveBtn = document.createElement("button");
      moveBtn.type = "button";
      moveBtn.className = "bp-row-act-btn bp-move-btn";
      moveBtn.title = t("chats.move", "Move to project…");
      moveBtn.setAttribute("aria-label", t("chats.move", "Move to project…"));
      moveBtn.setAttribute("data-testid", `move-row-${row.id}`);
      moveBtn.appendChild(makeMoveIcon(11));
      moveBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.cb.onMoveToProject?.(rawThreadId(row.id));
      });
      acts.appendChild(moveBtn);
    }

    if (hasMoveMachine && moveMachineItem?.sub) {
      const mmBtn = document.createElement("button");
      mmBtn.type = "button";
      mmBtn.className = "bp-row-act-btn bp-move-machine-btn";
      mmBtn.title = t("thread.move_machine", "Move to machine…");
      mmBtn.setAttribute("aria-label", t("thread.move_machine", "Move to machine…"));
      mmBtn.setAttribute("data-testid", `move-machine-row-${row.id}`);
      mmBtn.textContent = "⇄";
      mmBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        const targets = (moveMachineItem.sub ?? [])
          .filter((x) => x.label && x.value)
          .map((x) => ({ label: x.label!, value: x.value!, note: x.note }));
        this.cb.onMoveToMachine?.(rawThreadId(row.id), targets);
      });
      acts.appendChild(mmBtn);
    }

    if (hasSettle && row.settle) {
      const settleBtn = document.createElement("button");
      settleBtn.type = "button";
      settleBtn.className = "bp-row-act-btn bp-settle-btn";
      settleBtn.title = t("menu.settle", "Settle");
      settleBtn.setAttribute("aria-label", t("menu.settle", "Settle"));
      settleBtn.setAttribute("data-testid", `settle-row-${row.id}`);
      settleBtn.appendChild(makeCheckIcon(11));
      settleBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        if (isSwarm) this.cb.onSettleSwarm?.(rawThreadId(row.settle!));
        else this.cb.onThreadAct(rawThreadId(row.settle!), "settle");
      });
      acts.appendChild(settleBtn);
    }

    return acts;
  }

  private renderAgendaRow(row: SectionAgendaRow): HTMLElement {
    const isReminder = row.kind === "reminder";
    const target = row.nav || "";
    const isRoomNav = target.startsWith("@room:");
    const el = document.createElement("div");
    el.className = "bp-agenda-row" + (target ? " bp-agenda-clickable" : "");
    el.setAttribute("data-agenda-id", row.id);
    el.setAttribute("data-testid", `agenda-row-${row.id}`);

    const icon = document.createElement("span");
    icon.className = "bp-agenda-icon " + (isReminder ? "bp-agenda-reminder" : "bp-agenda-task");
    icon.setAttribute("aria-hidden", "true");
    icon.textContent = isReminder ? "◷" : "☐";

    const main = document.createElement("div");
    main.className = "bp-agenda-main";

    const top = document.createElement("div");
    top.className = "bp-agenda-top";
    const title = document.createElement("div");
    title.className = "bp-agenda-title";
    title.textContent = row.title;
    title.title = row.title;
    top.appendChild(title);
    if (row.when) {
      const when = document.createElement("span");
      when.className = "bp-agenda-when";
      when.textContent = row.when;
      top.appendChild(when);
    }
    main.appendChild(top);

    const metaText = agendaMetaText(row);
    if (metaText) {
      const meta = document.createElement("div");
      meta.className = "bp-agenda-meta";
      meta.textContent = metaText;
      main.appendChild(meta);
    }

    el.append(icon, main);

    if (target && (!isRoomNav || this.cb.hasRoomView && this.cb.onSelectSwarm)) {
      titleButton(title);
      if (isRoomNav) {
        el.addEventListener("click", () => this.cb.onSelectSwarm?.(rawThreadId(target.slice(6))));
      } else {
        el.addEventListener("click", () => this.cb.onSelectThread(rawThreadId(target)));
      }
    }
    return el;
  }

  private renderSectionThreadRow(row: SectionThreadRow, ...how: RowPlace): HTMLElement {
    const el = this.makeThreadRow(row, ...how);
    this.rowEls.set(row, { el, how });
    return el;
  }

  private makeThreadRow(row: SectionThreadRow, showTreeBranch: boolean, isInbox = false, sectionId = "", compact = false): HTMLElement {
    const isWaitDue = row.kind === "wait";
    const target = row.nav || row.id;
    const isRoomNav = target.startsWith("@room:");
    const isSelected = !this.selectedProjectId && !isWaitDue && (
      row.id === this.selectedThreadId ||
      rawThreadId(row.id) === this.selectedThreadId ||
      (isRoomNav && (target === this.selectedThreadId || `@room:${rawThreadId(target.slice(6))}` === this.selectedThreadId))
    );
    const isCompactRun = isInbox && (sectionId === "running" || compact);
    const isUnreadRecent = isInbox && sectionId === "recent" && Boolean(row.unread);
    const isReadRecent = isInbox && sectionId === "recent" && !row.unread;
    const isFailedLike = row.word === "failed" || row.word === "cut" || row.word === "interrupted" || row.want === "failed" || row.want === "stopped";

    const el = document.createElement("div");
    el.className = "bp-thread-row" +
      (isInbox ? " bp-inbox-row" : "") +
      (isCompactRun ? " bp-run-compact" : "") +
      (isWaitDue ? " bp-wait-due-row" : "") +
      (isFailedLike ? " bp-row-failed" : "") +
      (isUnreadRecent ? " bp-row-unread" : "") +
      (isReadRecent ? " bp-row-read" : "") +
      (isSelected ? " active" : "") +
      (row.off ? " bp-dim" : "");
    el.setAttribute("data-thread-id", row.id);
    el.setAttribute("data-testid", `thread-row-${row.id}`);

    const pill = statusPillOf(row);
    const acts = this.renderRowActions(row);

    let title: HTMLElement;
    if (isWaitDue) {
      // Compact 2-line due-wait row (zero borders, aligned on 12px gutter):
      // Line 1: project name · right-aligned age
      // Line 2: dot + plain colored wait WORD · 1-line prompt + borderless trailing actions (Resume · +3d)
      const main = document.createElement("div");
      main.className = "bp-inbox-main";
      const line1 = document.createElement("div");
      line1.className = "bp-wait-due-top";
      title = document.createElement("span");
      title.className = "bp-thread-title";
      title.textContent = row.title || "Untitled";
      line1.appendChild(title);
      if (row.ago) {
        const age = document.createElement("span");
        age.className = "bp-thread-age";
        age.textContent = row.ago;
        line1.appendChild(age);
      }
      main.appendChild(line1);

      const line2 = document.createElement("div");
      line2.className = "bp-wait-due-sub";
      const waitWord = row.waitTag || row.label || "";
      if (waitWord) {
        const tag = document.createElement("span");
        tag.className = "bp-status-word bp-status-tone-wait";
        const dot = document.createElement("span");
        dot.className = "bp-inline-dot bp-dot-tone-wait";
        dot.setAttribute("aria-hidden", "true");
        const txt = document.createElement("span");
        txt.textContent = waitWord;
        tag.append(dot, txt);
        line2.appendChild(tag);
      }
      if (row.detail) {
        const detail = document.createElement("span");
        detail.className = "bp-wait-due-prompt";
        detail.textContent = waitWord ? `· ${row.detail}` : row.detail;
        detail.title = row.detail;
        line2.appendChild(detail);
      }
      if (Array.isArray(row.actions) && row.actions.length > 0 && this.cb.onSidebarAct) {
        const actRow = document.createElement("span");
        actRow.className = "bp-wait-due-acts";
        for (const a of row.actions) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "bp-wait-due-btn" + (a.label === "Resume" ? " bp-wait-resume" : "");
          btn.textContent = a.label === "+3 days" ? "+3d" : a.label;
          btn.title = a.label;
          btn.setAttribute("data-testid", `wait-act-${row.id}-${a.label.toLowerCase().replace(/\W+/g, "-")}`);
          btn.addEventListener("click", (e) => {
            e.stopPropagation();
            this.cb.onSidebarAct?.(a.action, a.value);
          });
          actRow.appendChild(btn);
        }
        line2.appendChild(actRow);
      }
      main.appendChild(line2);
      el.appendChild(main);
    } else if (isCompactRun) {
      // Compact 1-line row at rest (inline 6px dot/clock · title · muted project · right-aligned age) on uniform 12px gutter.
      const main = document.createElement("div");
      main.className = "bp-inbox-main";
      const line = document.createElement("div");
      line.className = "bp-run-line";
      if (sectionId === "waiting" && row.wake) {
        const clk = document.createElement("span");
        clk.className = "bp-wait-clock";
        clk.textContent = "◷";
        clk.setAttribute("aria-hidden", "true");
        line.appendChild(clk);
      } else {
        const dot = document.createElement("span");
        const tone = sectionId === "running" ? "run" : isUnreadRecent ? "ok" : (pill?.tone ?? "run");
        dot.className = `bp-inline-dot bp-dot-tone-${tone}`;
        if (pill) dot.title = `${pill.label}${row.say ? ` — ${row.say}` : ""}`;
        dot.setAttribute("aria-hidden", "true");
        line.appendChild(dot);
      }
      title = document.createElement("span");
      title.className = "bp-thread-title";
      title.textContent = row.title || "Untitled thread";
      title.title = row.detail ? `${row.title} — ${row.detail}` : (row.title || "");
      line.appendChild(title);
      if (row.project && !row.chat && (row.title || "").length <= 20) {
        if (row.projectId && this.cb.onOpenProject) {
          const proj = document.createElement("button");
          proj.type = "button";
          proj.className = "bp-run-proj bp-proj-link";
          proj.textContent = row.project;
          proj.title = t("web.home.open", "Open project home");
          proj.addEventListener("click", (e) => {
            e.stopPropagation();
            this.cb.onOpenProject?.(row.projectId!);
          });
          line.appendChild(proj);
        } else {
          const proj = document.createElement("span");
          proj.className = "bp-run-proj";
          proj.textContent = row.project;
          line.appendChild(proj);
        }
      }
      const on = machineMark(row.mark);
      if (on) line.appendChild(on);
      if (acts) line.appendChild(acts);
      if (row.ago) {
        const age = document.createElement("span");
        age.className = "bp-thread-age";
        age.textContent = sectionId === "waiting" && row.wake ? `in ${row.ago}` : row.ago;
        line.appendChild(age);
      }
      main.appendChild(line);
      if (row.detail) {
        const detail = document.createElement("div");
        detail.className = "bp-inbox-detail bp-run-detail";
        detail.textContent = row.detail;
        detail.title = row.detail;
        main.appendChild(detail);
      }
      el.appendChild(main);
    } else if (isInbox) {
      // High-signal 2-line Inbox row (zero boxed pills, aligned on 12px gutter):
      // Line 1: Title + hover actions + right-aligned age
      // Line 2: Leading dot + plain colored status WORD · Project · swarm · model · plain Checks
      const main = document.createElement("div");
      main.className = "bp-inbox-main";

      const line1 = document.createElement("div");
      line1.className = "bp-inbox-top";
      if (isUnreadRecent) {
        const dot = document.createElement("span");
        dot.className = "bp-unread-dot";
        dot.setAttribute("aria-hidden", "true");
        line1.appendChild(dot);
      }
      title = document.createElement("div");
      title.className = "bp-thread-title";
      title.textContent = row.title || "Untitled thread";
      line1.appendChild(title);
      const on = machineMark(row.mark);
      if (on) line1.appendChild(on);
      if (acts) line1.appendChild(acts);
      if (row.ago) {
        const age = document.createElement("span");
        age.className = "bp-thread-age";
        age.textContent = row.ago;
        if (row.pinned) age.title = t("tools.pinned", "Pinned");
        line1.appendChild(age);
      }
      main.appendChild(line1);

      if (row.detail) {
        const detail = document.createElement("div");
        detail.className = "bp-inbox-detail" + (row.word === "needs" || row.word === "failed" ? " bp-inbox-detail-alert" : "");
        detail.textContent = row.detail;
        detail.title = row.detail;
        main.appendChild(detail);
      }

      const refs = Array.isArray(row.refs) ? row.refs.filter((r) => r && r.label).slice(0, 3) : [];
      if (refs.length > 0) {
        const chips = document.createElement("div");
        chips.className = "bp-inbox-chips";
        for (const ref of refs) {
          if (ref.url) {
            const a = document.createElement("a");
            a.className = "bp-inbox-ref bp-inbox-ref-link";
            a.href = ref.url;
            a.target = "_blank";
            a.rel = "noopener noreferrer";
            a.textContent = ref.label;
            a.addEventListener("click", (e) => e.stopPropagation());
            chips.appendChild(a);
          } else {
            const sp = document.createElement("span");
            sp.className = "bp-inbox-ref";
            sp.textContent = ref.label;
            chips.appendChild(sp);
          }
        }
        main.appendChild(chips);
      }

      if (row.next) {
        const nextEl = document.createElement("div");
        nextEl.className = "bp-inbox-next";
        const lbl = document.createElement("span");
        lbl.className = "bp-inbox-next-lbl";
        lbl.textContent = `${t("gpui.f.next", "Next")}:`;
        const txt = document.createElement("span");
        txt.className = "bp-inbox-next-txt";
        txt.textContent = row.next;
        nextEl.append(lbl, txt);
        main.appendChild(nextEl);
      }

      const line2 = document.createElement("div");
      line2.className = "bp-inbox-meta";
      if (pill) line2.appendChild(this.renderStatusPill(pill, row.say));
      if (row.project && !row.chat) {
        if (pill) {
          const sep = document.createElement("span");
          sep.className = "bp-inbox-sep";
          sep.textContent = "·";
          line2.appendChild(sep);
        }
        if (row.projectId && this.cb.onOpenProject) {
          const proj = document.createElement("button");
          proj.type = "button";
          proj.className = "bp-inbox-proj bp-proj-link";
          proj.textContent = row.project;
          proj.title = t("web.home.open", "Open project home");
          proj.addEventListener("click", (e) => {
            e.stopPropagation();
            this.cb.onOpenProject?.(row.projectId!);
          });
          line2.appendChild(proj);
        } else {
          const proj = document.createElement("span");
          proj.className = "bp-inbox-proj";
          proj.textContent = row.project;
          proj.title = row.project;
          line2.appendChild(proj);
        }
      }
      if (row.kind === "swarm" && typeof row.members === "number" && row.members > 0) {
        const w = typeof row.working === "number" ? row.working : 0;
        const sw = document.createElement("span");
        sw.className = "bp-inbox-proj";
        sw.textContent = `· ${w > 0 ? `${w}/${row.members}` : `${row.members}`}`;
        line2.appendChild(sw);
      }
      main.appendChild(line2);
      el.appendChild(main);
    } else {
      // Nested project thread row: 1-step indent (no L-tick) + leading dot + title + optional status word + hover actions + age
      if (showTreeBranch) el.classList.add("bp-thread-nested");
      const dot = document.createElement("span");
      dot.className = `bp-inline-dot bp-dot-tone-${pill?.tone ?? "dim"}`;
      dot.setAttribute("aria-hidden", "true");
      el.appendChild(dot);

      title = document.createElement("div");
      title.className = "bp-thread-title";
      title.textContent = row.title || "Untitled thread";
      el.appendChild(title);

      // a bot's finished thread: its green dot is enough, the title takes the word's and the age's place
      const atRest = row.owned && pill?.tone === "ok";
      if (atRest) dot.title = pill!.label;
      if (pill && pill.tone !== "dim" && !atRest) {
        const st = document.createElement("span");
        st.className = `bp-nested-status bp-status-tone-${pill.tone}`;
        st.textContent = pill.label;
        el.appendChild(st);
      }

      const on = machineMark(row.mark);
      if (on) el.appendChild(on);
      if (acts) el.appendChild(acts);

      if (row.ago && !atRest) {
        const age = document.createElement("span");
        age.className = "bp-thread-age";
        age.textContent = row.ago;
        if (row.pinned) age.title = t("tools.pinned", "Pinned");
        el.appendChild(age);
      }
    }

    // On Focus rows, the project's larger badge leads the row; elsewhere, the status glyph leads.
    const hasProjBadge = Boolean(row.icon || row.css);
    const glyphName = row.glyph || (isWaitDue ? "clock" : row.wake ? "clock" : glyphOfLabel(row.label ?? ""));
    if (hasProjBadge) {
      el.querySelectorAll(".bp-inline-dot, .bp-wait-clock, .bp-unread-dot").forEach((d) => d.remove());
      el.insertBefore(makeProjectBadge(row.icon, row.css, 18), el.firstChild);
      el.classList.add("bp-has-glyph");
    } else if (row.chat && (isInbox || isCompactRun)) {
      el.querySelectorAll(".bp-inline-dot, .bp-wait-clock, .bp-unread-dot").forEach((d) => d.remove());
      el.insertBefore(makeGlyph("message-square", "dim", "bp-focus-proj-badge"), el.firstChild);
      el.classList.add("bp-has-glyph");
    } else if (glyphName) {
      el.querySelectorAll(".bp-inline-dot, .bp-wait-clock, .bp-unread-dot").forEach((d) => d.remove());
      el.insertBefore(makeGlyph(glyphName, isWaitDue || row.wake ? (isWaitDue ? "wait" : "dim") : glyphTone(row)), el.firstChild);
      el.classList.add("bp-has-glyph");
    }
    if (row.tip) el.title = row.tip;

    if (isSelected) title.setAttribute("aria-current", "page");
    const statusDesc = [
      row.unread ? t("native.plane.unread", "Unread") : "",
      pill ? trs(pill.label) : (sectionId === "running" ? t("phone.working", "Working") : ""),
      row.say,
      isCompactRun ? row.detail : "",
    ].filter(Boolean).join(" — ");
    if (statusDesc) title.setAttribute("aria-description", statusDesc);

    if (!row.off) {
      if (isWaitDue && row.page) {
        if (this.cb.onOpenProject) titleButton(title);
        el.addEventListener("click", () => this.cb.onOpenProject?.(row.page!));
      } else if (target) {
        if (isRoomNav) {
          if (this.cb.hasRoomView && this.cb.onSelectSwarm) {
            titleButton(title);
            el.addEventListener("click", () => this.cb.onSelectSwarm?.(rawThreadId(target.slice(6))));
          }
        } else {
          titleButton(title);
          el.addEventListener("click", () => this.cb.onSelectThread(rawThreadId(target)));
        }
      }
    }

    if (showTreeBranch && !row.off && row.kind !== "swarm" && !row.pinned && row.projectKey && this.cb.onFolderAct) {
      const tid = rawThreadId(row.id);
      const pkey = row.projectKey;
      const folder = row.folder ?? "";
      el.draggable = true;
      el.addEventListener("dragstart", (e) => {
        this.draggingThread = { id: tid, projectKey: pkey, folder };
        el.classList.add("bp-dragging");
        e.dataTransfer?.setData("text/plain", tid);
        if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
      });
      el.addEventListener("dragend", () => {
        this.draggingThread = null;
        el.classList.remove("bp-dragging");
      });
      el.addEventListener("dragover", (e) => {
        const d = this.draggingThread;
        if (!d || d.projectKey !== pkey || d.folder === folder) return;
        e.preventDefault();
        el.classList.add("bp-drop-into");
      });
      el.addEventListener("dragleave", (e) => {
        if (!(e.relatedTarget instanceof Node && el.contains(e.relatedTarget))) {
          el.classList.remove("bp-drop-into");
        }
      });
      el.addEventListener("drop", (e) => {
        el.classList.remove("bp-drop-into");
        const d = this.draggingThread;
        if (!d || d.projectKey !== pkey || d.folder === folder) return;
        e.preventDefault();
        this.draggingThread = null;
        this.cb.onFolderAct?.("thread-file", `${d.id}\u001f${folder}`);
      });
    }

    const showSnoozeBar = this.snoozeMenuRowId === row.id && Array.isArray(row.snooze) && row.snooze.length > 0;
    const need = row.kind === "swarm" ? parseNeed(row.need) : null;
    if (!need && !showSnoozeBar) return el;

    const wrap = document.createElement("div");
    wrap.className = "bp-need-wrap";
    wrap.appendChild(el);

    // Inline Snooze duration picker (1 hour · Tomorrow · 1 week)
    if (showSnoozeBar && row.snooze) {
      const bar = document.createElement("div");
      bar.className = "bp-snooze-bar" + (showTreeBranch ? " nested" : "");
      bar.setAttribute("data-testid", `snooze-bar-${row.id}`);
      const lbl = document.createElement("span");
      lbl.className = "bp-dim";
      lbl.textContent = "Snooze:";
      bar.appendChild(lbl);
      for (const opt of row.snooze) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-snooze-opt";
        b.textContent = opt.label;
        b.addEventListener("click", (e) => {
          e.stopPropagation();
          this.snoozeMenuRowId = "";
          this.cb.onSnoozeRow?.(opt.value);
          this.render();
        });
        bar.appendChild(b);
      }
      wrap.appendChild(bar);
    }

    if (need) {
      const line = document.createElement("div");
      line.className = "bp-need" + (showTreeBranch ? " nested" : "") + (row.off ? " bp-dim" : "");
      line.setAttribute("data-testid", `need-${row.id}`);
      const text = document.createElement("span");
      text.className = "bp-need-line";
      text.textContent = need.line;
      text.title = need.line;
      line.appendChild(text);
      for (const a of need.actions) {
        if (!needPress(a, Boolean(this.cb.hasRoomView))) continue;
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-need-btn";
        b.textContent = a.label;
        b.setAttribute("data-testid", `need-${a.act}-${row.id}`);
        b.disabled = Boolean(row.off) || this.needBusy.has(row.id) || !this.cb.onNeedAct;
        b.addEventListener("click", (e) => {
          e.stopPropagation();
          const act = this.cb.onNeedAct;
          if (!act) return;
          this.needErr.delete(row.id);
          this.needBusy.add(row.id);
          this.render();
          act(a)
            .catch((err: unknown) => { this.needErr.set(row.id, err instanceof Error ? err.message : String(err)); })
            .finally(() => { this.needBusy.delete(row.id); this.render(); });
        });
        line.appendChild(b);
      }
      wrap.appendChild(line);
      const err = this.needErr.get(row.id);
      if (err) {
        const e = document.createElement("div");
        e.className = "bp-need-err" + (showTreeBranch ? " nested" : "");
        e.textContent = err;
        wrap.appendChild(e);
      }
    }
    return wrap;
  }

  /** Compact single-line 24px note section (`IDLE 5  bench-supply-ui, ble-…  ✓ Settle 5`). */
  private renderNoteSection(sec: SidebarSection): HTMLElement {
    const secWrap = document.createElement("section");
    secWrap.className = `bp-side-section bp-side-note bp-sec-${sec.id}`;
    secWrap.setAttribute("data-section-id", sec.id);
    secWrap.setAttribute("data-testid", `section-note-${sec.id}`);

    const head = document.createElement("div");
    head.className = "bp-side-section-head bp-side-note-row";
    if (sec.glyph) head.appendChild(makeGlyph(sec.glyph, headGlyphTone(sec.id), "bp-sec-glyph"));
    const lbl = document.createElement("span");
    lbl.className = "bp-sec-title";
    const count = typeof sec.count === "number" ? sec.count : 0;
    lbl.textContent = count > 0 ? `${sec.title.toUpperCase()} ${count}` : sec.title.toUpperCase();
    head.appendChild(lbl);

    if (sec.summary) {
      const body = document.createElement("span");
      body.className = "bp-sec-summary";
      body.textContent = sec.summary;
      body.title = sec.headAction?.names || sec.summary;
      head.appendChild(body);
    }

    if (sec.headAction && sec.headAction.label && sec.headAction.action && this.cb.onSidebarAct) {
      const actBtn = document.createElement("button");
      actBtn.type = "button";
      actBtn.className = "bp-side-head-act" + (sec.headAction.icon === "undo" ? " bp-side-head-undo" : "");
      actBtn.textContent = sec.headAction.icon === "undo" ? trs(sec.headAction.label) : `✓ ${trs(sec.headAction.label)}`;
      const tipParts = [trs(sec.headAction.hint ?? ""), sec.headAction.names].filter(Boolean);
      if (tipParts.length > 0) actBtn.title = tipParts.join(" — ");
      actBtn.setAttribute("data-testid", `section-head-act-${sec.id}`);
      actBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        this.cb.onSidebarAct?.(sec.headAction!.action, sec.headAction!.value);
      });
      head.appendChild(actBtn);
    }
    secWrap.appendChild(head);
    return secWrap;
  }

  private renderHubSections(frag: DocumentFragment, q: string, paneId: "focus" | "projects"): void {
    const allSections = this.sections ?? [];

    const sections = allSections.filter((sec) => {
      const tab = sectionTabOf(sec);
      return tab !== "" && tab === paneId;
    });

    const listedThreadIds = new Set<string>();
    for (const sec of sections) {
      if (sec.kind === "threads") {
        for (const r of sec.rows as SectionThreadRow[]) {
          listedThreadIds.add(r.id);
          listedThreadIds.add(rawThreadId(r.id));
        }
      } else if (sec.kind === "projects") {
        for (const p of sec.rows as SectionProjectRow[]) {
          for (const th of p.threads ?? []) {
            listedThreadIds.add(th.id);
            listedThreadIds.add(rawThreadId(th.id));
          }
          for (const th of p.done ?? []) {
            listedThreadIds.add(th.id);
            listedThreadIds.add(rawThreadId(th.id));
          }
        }
      }
    }
    const selectedMeta = this.selectedThreadId
      ? this.threads.find((x) => x.id === this.selectedThreadId) ?? null
      : null;

    let anyProjectRows = false;
    for (const sec of sections) {
      if (sec.kind === "projects" && (sec.rows.length > 0 || (sec.count ?? 0) > 0)) anyProjectRows = true;
    }

    let renderedAny = false;

    for (const sec of sections) {
      if (sec.kind === "bub") continue;

      if (sec.kind === "note") {
        if (q && !(sec.summary ?? "").toLowerCase().includes(q) && !sec.title.toLowerCase().includes(q)) continue;
        frag.appendChild(this.renderNoteSection(sec));
        renderedAny = true;
        continue;
      }

      if (sec.kind === "threads") {
        const isFoldable = Boolean(sec.fold && sec.toggle);
        const hubFiltered = Boolean(q) && this.sectionsQuery === q;
        const rows = (sec.rows as SectionThreadRow[]).filter((r) => {
          if (!q || hubFiltered) return true;
          return `${r.title} ${r.project ?? ""} ${r.detail ?? ""} ${r.next ?? ""}`.toLowerCase().includes(q);
        });
        if (!isFoldable && rows.length === 0) continue;
        if (isFoldable && q && rows.length === 0) continue;
        if (isFoldable && !q && (sec.count ?? rows.length) === 0) continue;

        const secWrap = document.createElement("section");
        secWrap.className = `bp-side-section bp-side-inbox bp-sec-${sec.id}`;
        secWrap.setAttribute("data-section-id", sec.id);

        if (isFoldable) {
          const count = q ? rows.length : (sec.count ?? rows.length);
          const title = sec.id === CHATS ? t("chats.title", sec.title).toUpperCase() : sec.title.toUpperCase();
          const plus = sec.id === CHATS ? this.newChatButton() : null;
          secWrap.appendChild(this.makeFoldHead(sec, title, count, Boolean(sec.open) || Boolean(q), sec.id === "needs" ? "bp-head-needs" : sec.id === "running" ? "bp-head-running" : "", plus ? [plus] : []));
        } else {
          const head = document.createElement("div");
          head.className = "bp-side-section-head" +
            (sec.id === "needs" ? " bp-head-needs" : sec.id === "running" ? " bp-head-running" : "");
          if (sec.id === CHATS && this.cb.onNewChat) {
            // Chats (the threads in no project): its + starts one
            head.classList.add("bp-side-section-row");
            const lbl = document.createElement("span");
            lbl.textContent = `${t("chats.title", sec.title).toUpperCase()} ${rows.length}`;
            const add = document.createElement("button");
            add.type = "button";
            add.className = "bp-side-sec-plus bp-side-sec-btn";
            add.textContent = "+";
            add.title = t("chats.new.noproject", "New chat (no project)");
            add.setAttribute("aria-label", add.title);
            add.setAttribute("data-testid", "section-new-chat");
            add.addEventListener("click", (e) => { e.stopPropagation(); this.cb.onNewChat?.(); });
            head.append(lbl, add);
          } else {
            head.textContent = `${sec.title.toUpperCase()} ${rows.length}`;
            this.appendSectionSummary(head, sec.summary, sec.summaryTone);
          }
          secWrap.appendChild(head);
        }

        // For `recent`, hub sends up to 3 unread rows even when folded — render compactly + "+N more" when total > visible (B3).
        if (!isFoldable || Boolean(sec.open) || Boolean(q) || (sec.id === "recent" && rows.length > 0)) {
          const compactFolded = sec.id === "recent" && isFoldable && !sec.open && !q;
          const visible = compactFolded ? rows.slice(0, 3) : rows;
          for (const r of visible) {
            secWrap.appendChild(this.renderSectionThreadRow(r, false, true, sec.id, compactFolded));
          }
          const moreCount = typeof sec.more === "number" ? sec.more : Math.max(0, (sec.count ?? rows.length) - visible.length);
          if (compactFolded && moreCount > 0 && sec.toggle) {
            secWrap.appendChild(this.moreButton(`${moreCount} more`, "recent-unread-more", () => this.cb.onToggleSection?.(sec.toggle!)));
          }
        }
        frag.appendChild(secWrap);
        renderedAny = true;
        continue;
      }

      if (sec.kind === "waiting") {
        const isFoldable = Boolean(sec.fold && sec.toggle);
        const rows = (sec.rows as Array<SectionProjectRow | SectionThreadRow>).filter((r) => {
          if (!q) return true;
          const pr = r as SectionProjectRow;
          const tr = r as SectionThreadRow;
          return `${r.title ?? ""} ${pr.waitTag ?? ""} ${pr.waitWhen ?? ""} ${tr.project ?? ""}`.toLowerCase().includes(q);
        });
        if (!isFoldable && rows.length === 0) continue;
        if (isFoldable && q && rows.length === 0) continue;
        if (isFoldable && !q && (sec.count ?? rows.length) === 0) continue;

        const secWrap = document.createElement("section");
        secWrap.className = `bp-side-section bp-side-inbox bp-sec-${sec.id}`;
        secWrap.setAttribute("data-section-id", sec.id);

        if (isFoldable) {
          const count = q ? rows.length : (sec.count ?? rows.length);
          secWrap.appendChild(this.makeFoldHead(sec, sec.title.toUpperCase(), count, Boolean(sec.open) || Boolean(q), "bp-head-waiting"));
        } else {
          const head = document.createElement("div");
          head.className = "bp-side-section-head bp-head-waiting";
          head.textContent = `${sec.title.toUpperCase()} ${rows.length}`;
          this.appendSectionSummary(head, sec.summary, sec.summaryTone);
          secWrap.appendChild(head);
        }

        if (!isFoldable || Boolean(sec.open) || Boolean(q)) {
          for (const r of rows) {
            const pr = r as SectionProjectRow;
            if (pr.kind === "project" || Boolean(pr.key)) {
              secWrap.appendChild(this.renderWaitingProjectRow(pr));
            } else {
              secWrap.appendChild(this.renderSectionThreadRow(r as SectionThreadRow, false, true, "waiting", true));
            }
          }
        }
        frag.appendChild(secWrap);
        renderedAny = true;
        continue;
      }

      if (sec.kind === "agenda") {
        const isFoldable = Boolean(sec.fold && sec.toggle);
        const rows = (sec.rows as SectionAgendaRow[]).filter((r) => {
          if (!q) return true;
          return `${r.title} ${r.project ?? ""} ${r.status ?? ""} ${r.when ?? ""}`.toLowerCase().includes(q);
        });
        if (!isFoldable && rows.length === 0) continue;
        if (isFoldable && q && rows.length === 0) continue;
        if (isFoldable && !q && (sec.count ?? rows.length) === 0) continue;

        const secWrap = document.createElement("section");
        secWrap.className = `bp-side-section bp-side-inbox bp-sec-${sec.id}`;
        secWrap.setAttribute("data-section-id", sec.id);

        if (isFoldable) {
          const count = q ? rows.length : (sec.count ?? rows.length);
          secWrap.appendChild(this.makeFoldHead(sec, t("inbox.agenda", sec.title).toUpperCase(), count, Boolean(sec.open) || Boolean(q)));
        } else {
          const head = document.createElement("div");
          head.className = "bp-side-section-head";
          head.textContent = `${t("inbox.agenda", sec.title).toUpperCase()} ${rows.length}`;
          secWrap.appendChild(head);
        }

        if (!isFoldable || Boolean(sec.open) || Boolean(q)) {
          for (const r of rows) {
            secWrap.appendChild(this.renderAgendaRow(r));
          }
        }
        frag.appendChild(secWrap);
        renderedAny = true;
        continue;
      }

      if (sec.kind === "projects") {
        const rawRows = sec.rows as SectionProjectRow[];
        let projRows = rawRows.filter((p) => {
          if (!q) return true;
          if ((p.title || p.id).toLowerCase().includes(q)) return true;
          if ((p.threads ?? []).some((th) => th.title.toLowerCase().includes(q))) return true;
          if ((p.swarms ?? []).some((sw) => sw.title.toLowerCase().includes(q))) return true;
          if ((p.rooms ?? []).some((r) => r.name.toLowerCase().includes(q))) return true;
          return false;
        });
        if (q && sec.id === "all" && this.projects.length > 0) {
          const seen = new Set(projRows.map((p) => p.id));
          for (const s of sections) {
            if (s.kind === "projects" && s.id !== "all") {
              for (const r of s.rows as SectionProjectRow[]) seen.add(r.id);
            }
          }
          for (const p of this.projects) {
            if (!p.id || seen.has(p.id)) continue;
            if ((p.title || p.id).toLowerCase().includes(q)) {
              seen.add(p.id);
              projRows.push({
                id: p.id,
                key: p.id,
                title: p.title || p.id,
                icon: p.icon,
                color: p.color,
                css: p.css,
                threads: [],
                done: [],
              });
            }
          }
          projRows.sort((a, b) => (a.title || a.id).localeCompare(b.title || b.id, undefined, { numeric: true, sensitivity: "base" }));
        }

        const isFoldable = Boolean(sec.fold && sec.toggle);
        if (q && projRows.length === 0) continue;
        if (!isFoldable && sec.id !== "active" && projRows.length === 0) continue;

        const secWrap = document.createElement("section");
        secWrap.className = `bp-side-section bp-sec-${sec.id}`;
        secWrap.setAttribute("data-section-id", sec.id);

        if (isFoldable) {
          const count = q ? projRows.length : (sec.count ?? projRows.length);
          secWrap.appendChild(this.makeFoldHead(sec, sec.title.toUpperCase(), count, Boolean(sec.open) || Boolean(q), "", []));
        } else {
          const count = q ? projRows.length : (sec.count ?? projRows.length);
          const titleWithCount = count > 0 ? `${sec.title.toUpperCase()} ${count}` : sec.title.toUpperCase();
          secWrap.appendChild(this.projectsHead(titleWithCount, sec.headAction));
        }

        const isOpen = !isFoldable || Boolean(sec.open) || Boolean(q);
        if (isOpen) {
          if (sec.id === "all" && !q) {
            const hasHw = rawRows.some((p) => p.hasBoard || p.hasSchematic);
            const hasSw = rawRows.some((p) => !p.hasBoard && !p.hasSchematic);
            if (hasHw && hasSw) {
              const bar = document.createElement("div");
              bar.className = "bp-proj-filter";
              bar.setAttribute("data-testid", "all-projects-filter");
              const opts: Array<{ id: "all" | "hw" | "sw"; label: string }> = [
                { id: "all", label: "All" },
                { id: "hw", label: "Boards" },
                { id: "sw", label: "Code" },
              ];
              for (const opt of opts) {
                const btn = document.createElement("button");
                btn.type = "button";
                btn.className = "bp-proj-filter-btn" + (this.allFilter === opt.id ? " active" : "");
                btn.textContent = opt.label;
                btn.addEventListener("click", () => {
                  this.allFilter = opt.id;
                  this.render();
                });
                bar.appendChild(btn);
              }
              secWrap.appendChild(bar);
              if (this.allFilter === "hw") projRows = projRows.filter((p) => p.hasBoard || p.hasSchematic);
              else if (this.allFilter === "sw") projRows = projRows.filter((p) => !p.hasBoard && !p.hasSchematic);
            }
          }

          if (sec.id === "active" && !anyProjectRows && !q) {
            const empty = document.createElement("div");
            empty.className = "bp-side-empty";
            empty.textContent = "No projects yet.";
            secWrap.appendChild(empty);
          }

          for (const proj of projRows) {
            const group = document.createElement("div");
            group.className = "bp-proj-group" + (proj.off || sec.id === "quiet" ? " bp-dim" : "");
            group.setAttribute("data-project-id", proj.id);
            if (proj.nav || proj.key) group.setAttribute("data-project-key", proj.nav || proj.key || "");

            const header = document.createElement("div");
            header.className = "bp-proj-head";

            const toggle = document.createElement("button");
            toggle.type = "button";
            toggle.className = "bp-proj-toggle";
            const isHw = Boolean(proj.hasBoard || proj.hasSchematic);
            const icon = isHw ? makeBoardIcon(14) : makeFolderIcon();
            if (proj.css) icon.style.color = proj.css;
            const nameSpan = document.createElement("span");
            nameSpan.className = "bp-proj-name";
            nameSpan.textContent = proj.title || proj.id;
            toggle.append(icon, nameSpan);
            const canFold = proj.fold === "project-fold" && Boolean(proj.nav);
            let foldSeq = 0;
            const fold = (): void => {
              if (!canFold || !this.cb.onToggleProjectFold) return;
              const seq = ++foldSeq;
              const before = chev.getAttribute("aria-expanded") === "false";
              const show = (closed: boolean): void => {
                this.setFoldChevron(chev, closed);
                group.classList.toggle("bp-folded", closed && !q);
                if (closed && !proj.folded && !q) this.foldedGroup = { row: proj, acknowledged: false };
                else if (this.foldedGroup?.row === proj) this.foldedGroup = undefined;
              };
              show(!before);
              void this.cb.onToggleProjectFold(proj.nav!).catch(() => false).then((ok) => {
                if (!ok && seq === foldSeq && this.listEl.contains(group)) show(before);
              });
            };
            // the name opens the project's home; the chevron beside it folds its threads (an older hub has no home: the name folds)
            if (!proj.off && this.cb.canOpenProject?.()) toggle.title = t("web.home.open", "Open project home");
            toggle.setAttribute("data-testid", `project-open-${proj.id}`);
            if (this.selectedProjectId && rawThreadId(proj.id) === this.selectedProjectId) header.classList.add("active");
            toggle.addEventListener("click", () => {
              if (proj.off || !this.cb.onOpenProject?.(proj.id)) fold();
            });
            const chev = this.makeFoldChevron(Boolean(proj.folded), proj.id);
            if (canFold) chev.addEventListener("click", (e) => { e.stopPropagation(); fold(); });
            else chev.disabled = true;
            header.appendChild(chev);

            const meta = document.createElement("div");
            meta.className = "bp-proj-meta";
            if ((proj.needsCount ?? 0) > 0) {
              const nw = document.createElement("span");
              nw.className = "bp-proj-status bp-proj-status-need";
              nw.textContent = t("sidebar.needs", "Needs you");
              nw.title = `${proj.needsCount} needing you`;
              meta.appendChild(nw);
            } else if ((proj.running ?? 0) > 0) {
              const rw = document.createElement("span");
              rw.className = "bp-proj-status bp-proj-status-run";
              rw.textContent = `${proj.running} ${t("sidebar.running.lower", "running")}`;
              rw.title = `${proj.running} running`;
              meta.appendChild(rw);
            }
            // (the open thread, listed under it, says it itself)
            const on = selectedMeta?.mark && selectedMeta.project === rawThreadId(proj.id) && !proj.folded ? null : machineMark(proj.mark);
            if (on) meta.appendChild(on);
            if (proj.age && (proj.needsCount ?? 0) === 0 && (proj.running ?? 0) === 0) {
              const ageEl = document.createElement("span");
              ageEl.className = "bp-proj-age";
              ageEl.textContent = proj.age;
              meta.appendChild(ageEl);
            }
            if (proj.pinned && sec.id !== "pinned") {
              meta.appendChild(makePinIcon(11));
            }
            if (proj.settleReady && proj.settle && this.cb.onSidebarAct) {
              const sBtn = document.createElement("button");
              sBtn.type = "button";
              sBtn.className = "bp-proj-settle-btn";
              sBtn.title = t("menu.quiet", "Make quiet");
              sBtn.setAttribute("aria-label", `${t("menu.quiet", "Make quiet")} (${proj.title})`);
              sBtn.setAttribute("data-testid", `settle-project-${proj.id}`);
              sBtn.appendChild(makeCheckIcon(11));
              sBtn.addEventListener("click", (e) => {
                e.stopPropagation();
                this.cb.onSidebarAct?.(proj.settleAction || "project-archive", proj.settle!);
              });
              meta.appendChild(sBtn);
            }
            if (Array.isArray(proj.menu) && proj.menu.length > 0 && this.cb.onSidebarAct) {
              header.addEventListener("contextmenu", (e) => {
                e.preventDefault();
                this.openProjectMenu(proj, e.clientX, e.clientY);
              });
            }

            const acts = document.createElement("div");
            acts.className = "bp-proj-acts";
            if (!proj.off && this.cb.onQuickOpenViewer) {
              if (proj.hasBoard) {
                const bBtn = document.createElement("button");
                bBtn.type = "button";
                bBtn.className = "bp-proj-quick";
                bBtn.title = t("viewer.board", "Open Board");
                bBtn.setAttribute("aria-label", `Open Board (${proj.title})`);
                bBtn.setAttribute("data-testid", `quick-board-${proj.id}`);
                bBtn.appendChild(makeBoardIcon(13, ""));
                bBtn.addEventListener("click", (e) => {
                  e.stopPropagation();
                  this.cb.onQuickOpenViewer?.(rawThreadId(proj.id), "board");
                });
                acts.appendChild(bBtn);
              }
              if (proj.hasSchematic) {
                const sBtn = document.createElement("button");
                sBtn.type = "button";
                sBtn.className = "bp-proj-quick";
                sBtn.title = t("viewer.schematic", "Open Schematic");
                sBtn.setAttribute("aria-label", `Open Schematic (${proj.title})`);
                sBtn.setAttribute("data-testid", `quick-sch-${proj.id}`);
                sBtn.appendChild(makeSchematicIcon(13));
                sBtn.addEventListener("click", (e) => {
                  e.stopPropagation();
                  this.cb.onQuickOpenViewer?.(rawThreadId(proj.id), "schematic");
                });
                acts.appendChild(sBtn);
              }
            }

            const projKey = proj.nav || proj.key || "";
            if (!proj.off && projKey && this.cb.onFolderAct) {
              const fBtn = document.createElement("button");
              fBtn.type = "button";
              fBtn.className = "bp-proj-quick";
              fBtn.title = t("gpui.sections.folder.new", "New folder");
              fBtn.setAttribute("aria-label", `${t("gpui.sections.folder.new", "New folder")} (${proj.title})`);
              fBtn.setAttribute("data-testid", `new-folder-${proj.id}`);
              fBtn.appendChild(makeFolderIcon());
              fBtn.addEventListener("click", (e) => {
                e.stopPropagation();
                this.renamingFolderId = "";
                this.creatingFolderForProject = projKey;
                this.render();
              });
              acts.appendChild(fBtn);

              header.addEventListener("dragover", (e) => {
                const d = this.draggingThread;
                if (!d || d.projectKey !== projKey || !d.folder) return;
                e.preventDefault();
                header.classList.add("bp-drop-into");
              });
              header.addEventListener("dragleave", (e) => {
                if (!(e.relatedTarget instanceof Node && header.contains(e.relatedTarget))) {
                  header.classList.remove("bp-drop-into");
                }
              });
              header.addEventListener("drop", (e) => {
                header.classList.remove("bp-drop-into");
                const d = this.draggingThread;
                if (!d || d.projectKey !== projKey || !d.folder) return;
                e.preventDefault();
                this.draggingThread = null;
                this.cb.onFolderAct?.("thread-file", `${d.id}\u001f`);
              });
            }

            const addBtn = document.createElement("button");
            addBtn.type = "button";
            addBtn.className = "icon bp-proj-add";
            addBtn.title = t("thread.new", "New thread");
            addBtn.setAttribute("aria-label", t("android.thread.new.in", "New thread in {project}", { project: proj.title || proj.id }));
            addBtn.textContent = "+";
            addBtn.setAttribute("data-testid", `new-thread-${proj.id}`);
            if (proj.off) addBtn.disabled = true;
            addBtn.addEventListener("click", (e) => {
              e.stopPropagation();
              this.cb.onNewThread(rawThreadId(proj.id));
            });
            acts.appendChild(addBtn);

            header.append(toggle, meta, acts);
            group.appendChild(header);

            const projNameMatches = Boolean(q) && (proj.title || proj.id).toLowerCase().includes(q);
            const isProjFolded = Boolean(proj.folded && !q);
            for (const sw of proj.swarms ?? []) {
              if (!isSwarmVisibleUnderProject(sw, isProjFolded)) continue;
              if (q && !projNameMatches && !sw.title.toLowerCase().includes(q)) continue;
              group.appendChild(this.renderSectionThreadRow(sw, true));
            }
            for (const room of isProjFolded ? [] : proj.rooms ?? []) {
              if (q && !projNameMatches && !room.name.toLowerCase().includes(q)) continue;
              group.appendChild(this.renderRoomRow({ ...room, id: rawThreadId(room.id) }, true));
            }
            if (!isProjFolded) {
              for (const th of proj.threads ?? []) {
                if (q && !projNameMatches && !th.title.toLowerCase().includes(q)) continue;
                group.appendChild(this.renderSectionThreadRow(th, true));
              }
              if (
                selectedMeta &&
                selectedMeta.project === rawThreadId(proj.id) &&
                !listedThreadIds.has(selectedMeta.id) &&
                (!q || projNameMatches || selectedMeta.title.toLowerCase().includes(q))
              ) {
                group.appendChild(this.renderSectionThreadRow({
                  id: selectedMeta.id,
                  title: selectedMeta.title,
                  status: selectedMeta.status,
                  state: selectedMeta.state,
                  ago: formatAge(selectedMeta.updatedAt),
                  pinned: selectedMeta.pinned,
                  nav: selectedMeta.id,
                  mark: selectedMeta.mark,
                }, true));
              }
              if (!q) {
                if (this.creatingFolderForProject === projKey && this.cb.onFolderAct) {
                  const newRow = document.createElement("div");
                  newRow.className = "bp-folder-row";
                  const inp = document.createElement("input");
                  inp.type = "text";
                  inp.className = "bp-side-search";
                  inp.placeholder = t("gpui.sections.folder.new", "New folder");
                  inp.maxLength = 40;
                  let committed = false;
                  const finish = (save: boolean): void => {
                    if (committed) return;
                    committed = true;
                    const val = inp.value.trim();
                    this.creatingFolderForProject = "";
                    if (save && val) this.cb.onFolderAct?.("folder-new", `${projKey}\u001f${val}`);
                    else this.render();
                  };
                  inp.addEventListener("keydown", (ev) => {
                    if (isImeEvent(ev)) return;
                    if (ev.key === "Enter") { ev.preventDefault(); finish(true); }
                    else if (ev.key === "Escape") { ev.preventDefault(); finish(false); }
                  });
                  inp.addEventListener("blur", () => finish(false));
                  newRow.append(makeFolderIcon(), inp);
                  group.appendChild(newRow);
                  queueMicrotask(() => inp.focus());
                }
                for (const fld of proj.folders ?? []) {
                  const fRow = document.createElement("div");
                  fRow.className = "bp-folder-row";
                  fRow.setAttribute("data-folder-id", fld.id);
                  fRow.setAttribute("data-testid", `folder-${fld.id}`);

                  if (this.renamingFolderId === fld.id && this.cb.onFolderAct) {
                    const inp = document.createElement("input");
                    inp.type = "text";
                    inp.className = "bp-side-search";
                    inp.value = fld.title;
                    inp.maxLength = 40;
                    let committed = false;
                    const finish = (save: boolean): void => {
                      if (committed) return;
                      committed = true;
                      const val = inp.value.trim();
                      this.renamingFolderId = "";
                      if (save && val && val !== fld.title) this.cb.onFolderAct?.("folder-rename", `${fld.id}\u001f${val}`);
                      else this.render();
                    };
                    inp.addEventListener("keydown", (ev) => {
                      if (isImeEvent(ev)) return;
                      if (ev.key === "Enter") { ev.preventDefault(); finish(true); }
                      else if (ev.key === "Escape") { ev.preventDefault(); finish(false); }
                    });
                    inp.addEventListener("blur", () => finish(false));
                    fRow.append(makeFolderIcon(), inp);
                    group.appendChild(fRow);
                    queueMicrotask(() => { inp.focus(); inp.select(); });
                    continue;
                  }

                  const fToggle = document.createElement("button");
                  fToggle.type = "button";
                  fToggle.className = "bp-folder-toggle";
                  const fChev = document.createElement("span");
                  fChev.className = "bp-folder-chev";
                  fChev.textContent = fld.open ? "▾" : "▸";
                  const fIcon = makeFolderIcon();
                  const fName = document.createElement("span");
                  fName.className = "bp-folder-name";
                  fName.textContent = fld.title;
                  fToggle.append(fChev, fIcon, fName);
                  fToggle.addEventListener("click", (e) => {
                    e.stopPropagation();
                    this.cb.onFolderAct?.("folder-fold", fld.id);
                  });
                  fRow.appendChild(fToggle);

                  if (fld.count > 0) {
                    const fCount = document.createElement("span");
                    fCount.className = "bp-folder-count";
                    fCount.textContent = String(fld.count);
                    fRow.appendChild(fCount);
                  }

                  if (this.cb.onFolderAct) {
                    const fActs = document.createElement("div");
                    fActs.className = "bp-folder-acts";
                    const renBtn = document.createElement("button");
                    renBtn.type = "button";
                    renBtn.className = "bp-folder-act";
                    renBtn.title = t("gpui.sections.folder.rename", "Rename folder");
                    renBtn.setAttribute("aria-label", renBtn.title);
                    renBtn.textContent = "✎";
                    renBtn.addEventListener("click", (e) => {
                      e.stopPropagation();
                      this.creatingFolderForProject = "";
                      this.renamingFolderId = fld.id;
                      this.render();
                    });
                    const delBtn = document.createElement("button");
                    delBtn.type = "button";
                    delBtn.className = "bp-folder-act";
                    delBtn.title = t("gpui.sections.folder.delete.tip", "Threads move back to the project");
                    delBtn.setAttribute("aria-label", t("common.delete", "Delete"));
                    delBtn.textContent = "×";
                    delBtn.addEventListener("click", (e) => {
                      e.stopPropagation();
                      this.cb.onFolderAct?.("folder-delete", fld.id);
                    });
                    fActs.append(renBtn, delBtn);
                    fRow.appendChild(fActs);

                    fRow.addEventListener("dragover", (e) => {
                      const d = this.draggingThread;
                      if (!d || d.projectKey !== fld.project || d.folder === fld.id) return;
                      e.preventDefault();
                      fRow.classList.add("bp-drop-into");
                    });
                    fRow.addEventListener("dragleave", (e) => {
                      if (!(e.relatedTarget instanceof Node && fRow.contains(e.relatedTarget))) {
                        fRow.classList.remove("bp-drop-into");
                      }
                    });
                    fRow.addEventListener("drop", (e) => {
                      fRow.classList.remove("bp-drop-into");
                      const d = this.draggingThread;
                      if (!d || d.projectKey !== fld.project || d.folder === fld.id) return;
                      e.preventDefault();
                      this.draggingThread = null;
                      this.cb.onFolderAct?.("thread-file", `${d.id}\u001f${fld.id}`);
                    });
                  }

                  group.appendChild(fRow);
                  for (const th of fld.threads ?? []) {
                    const row = this.renderSectionThreadRow(th, true);
                    row.classList.add("bp-thread-in-folder");
                    if (th.faded) row.classList.add("bp-thread-settled");
                    group.appendChild(row);
                  }
                }
              }
              const doneCount = proj.doneCount ?? 0;
              const doneOpen = Boolean(proj.doneOpen);
              const doneToggle = proj.doneToggle ?? "";
              if (!q && (doneCount > 0 || doneOpen) && doneToggle) {
                const doneBtn = document.createElement("button");
                doneBtn.type = "button";
                doneBtn.className = "bp-settled-toggle bp-proj-done-toggle";
                doneBtn.setAttribute("data-testid", `project-done-${proj.id}`);
                doneBtn.textContent = `${doneOpen ? "▾" : "▸"} ${t("gpui.sections.done", "Done ({n})").replace("{n}", String(doneCount))}`;
                doneBtn.addEventListener("click", (e) => {
                  e.stopPropagation();
                  this.cb.onToggleSection?.(doneToggle);
                });
                group.appendChild(doneBtn);
                if (doneOpen) {
                  for (const th of proj.done ?? []) {
                    const row = this.renderSectionThreadRow(th, true);
                    row.classList.add("bp-thread-settled");
                    group.appendChild(row);
                  }
                }
              }
            }

            secWrap.appendChild(group);
          }
        }

        frag.appendChild(secWrap);
        renderedAny = true;
      }
    }

    if (paneId === "focus" && !q && this.execFocusEnabled && this.execFocusPending > 0) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "bp-focus-side-entry";
      row.setAttribute("data-testid", "sidebar-exec-focus");
      row.style.cssText =
        "display:flex;align-items:center;justify-content:space-between;width:calc(100% - 16px);margin:8px 8px 4px;padding:7px 10px;background:var(--panel);border:1px solid var(--line);color:var(--ink);font:500 12px/1.2 var(--font-ui);cursor:pointer;text-align:left;";
      const lbl = document.createElement("span");
      lbl.textContent = t("focus.title", "Executive Focus");
      const badge = document.createElement("span");
      badge.className = "bp-top-badge";
      badge.textContent = String(this.execFocusPending);
      row.append(lbl, badge);
      row.addEventListener("click", () => { this.onOpenExecFocus?.(); });
      frag.appendChild(row);
      renderedAny = true;
    }

    if (!renderedAny && !q && paneId === "focus") {
      const empty = document.createElement("div");
      empty.className = "bp-side-empty bp-focus-clear";
      const msg = document.createElement("div");
      msg.textContent = t("sidebar.focus.clear", "Nothing needs you. Nothing is running.");
      empty.append(msg);
      frag.appendChild(empty);
    }
  }

  /** Render the 3 vertically stacked, independently scrollable, collapsible, draggable & resizable panes (Crew, Focus, Projects). */
  private renderStackedPanes(frag: DocumentFragment, q: string): void {
    const tabs = deriveSideTabs(this.sections, this.bots, this.hubTabs);
    const order = tabs.map((tb) => tb.id);
    const paneEls = new Map<string, HTMLElement>();
    const weights: Record<string, number> = {};
    const openMap: Record<string, boolean> = {};
    for (const tb of tabs) {
      openMap[tb.id] = Boolean(q) || (this.paneOpenLocal.has(tb.id) ? this.paneOpenLocal.get(tb.id)! : tb.open !== false);
      weights[tb.id] = this.paneSizeLocal.get(tb.id) ?? tb.size ?? defaultPaneSize(tb.id);
    }

    let prevOpenId: string | null = null;
    for (const tb of tabs) {
      const isOpen = openMap[tb.id];

      // Resizable sash between two consecutive open panes
      if (isOpen && prevOpenId !== null) {
        const idA = prevOpenId;
        const idB = tb.id;
        const sash = document.createElement("div");
        sash.className = "bp-pane-sash";
        sash.setAttribute("role", "separator");
        sash.setAttribute("aria-orientation", "horizontal");
        sash.setAttribute("data-testid", `sidebar-sash-${idA}-${idB}`);
        sash.addEventListener("mousedown", (e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          const elA = paneEls.get(idA);
          const elB = paneEls.get(idB);
          if (!elA || !elB) return;
          const startY = e.clientY;
          const hA = elA.getBoundingClientRect().height;
          const hB = elB.getBoundingClientRect().height;
          const pairPx = Math.max(1, hA + hB);
          const startA = weights[idA];
          const startB = weights[idB];
          sash.classList.add("dragging");
          document.body.classList.add("bp-pane-resizing");
          const onMove = (ev: MouseEvent): void => {
            const [nextA, nextB] = resizePanePair(startA, startB, (ev.clientY - startY) / pairPx);
            weights[idA] = nextA;
            weights[idB] = nextB;
            elA.style.flex = `${nextA} 1 0`;
            elB.style.flex = `${nextB} 1 0`;
          };
          const onUp = (): void => {
            window.removeEventListener("mousemove", onMove);
            window.removeEventListener("mouseup", onUp);
            sash.classList.remove("dragging");
            document.body.classList.remove("bp-pane-resizing");
            this.paneSizeLocal.set(idA, weights[idA]);
            this.paneSizeLocal.set(idB, weights[idB]);
            this.cb.onSidebarAct?.("pane-size", formatPaneSizes(weights, order));
          };
          window.addEventListener("mousemove", onMove);
          window.addEventListener("mouseup", onUp);
        });
        frag.appendChild(sash);
      }

      const pane = document.createElement("section");
      pane.className = `bp-side-pane bp-pane-${tb.id} ${isOpen ? "is-open" : "is-folded"}`;
      pane.setAttribute("data-pane-id", tb.id);
      pane.setAttribute("data-testid", `sidebar-pane-${tb.id}`);
      pane.style.flex = isOpen ? `${weights[tb.id]} 1 0` : "0 0 auto";
      paneEls.set(tb.id, pane);

      const head = document.createElement("div");
      head.className = "bp-pane-head";
      head.draggable = true;
      head.setAttribute("role", "button");
      head.setAttribute("tabindex", "0");
      head.setAttribute("aria-expanded", isOpen ? "true" : "false");
      head.setAttribute("data-tab", tb.id);
      head.setAttribute("data-testid", `sidebar-tab-${tb.id}`);

      const chev = document.createElement("span");
      chev.className = "bp-pane-chev";
      chev.textContent = isOpen ? "▾" : "▸";
      chev.setAttribute("aria-hidden", "true");
      head.appendChild(chev);

      const title = document.createElement("span");
      title.className = "bp-pane-title";
      title.textContent = tb.title;
      head.appendChild(title);

      if (tb.count > 0) {
        const cnt = document.createElement("span");
        cnt.className =
          "bp-side-tab-cnt" +
          (tb.tone === "bad" ? " bp-tab-cnt-bad" : tb.tone === "run" ? " bp-tab-cnt-run" : "");
        cnt.textContent = String(tb.count);
        head.appendChild(cnt);
      }

      const toggleFold = (): void => {
        if (q) return;
        const nextOpen = !openMap[tb.id];
        this.paneOpenLocal.set(tb.id, nextOpen);
        this.render();
        this.cb.onSidebarAct?.("pane-fold", tb.id);
      };
      head.addEventListener("click", () => toggleFold());
      head.addEventListener("keydown", (e) => {
        if (!isImeEvent(e) && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); toggleFold(); }
      });

      // Vertical drag-and-drop reordering of the 3 stacked pane headers
      head.addEventListener("dragstart", (e) => {
        this.draggingTab = tb.id;
        head.classList.add("bp-tab-dragging");
        if (e.dataTransfer) {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", tb.id);
        }
      });
      head.addEventListener("dragover", (e) => {
        if (!this.draggingTab || this.draggingTab === tb.id) return;
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
        head.classList.add("bp-pane-drop-over");
      });
      head.addEventListener("dragleave", () => { head.classList.remove("bp-pane-drop-over"); });
      head.addEventListener("dragend", () => {
        this.draggingTab = null;
        head.classList.remove("bp-tab-dragging", "bp-pane-drop-over");
      });
      head.addEventListener("drop", (e) => {
        e.preventDefault();
        head.classList.remove("bp-pane-drop-over");
        const from = this.draggingTab || e.dataTransfer?.getData("text/plain") || "";
        this.draggingTab = null;
        const next = reorderTabs(order, from, tb.id);
        if (!next) return;
        const nextIds = next.split(",");
        if (this.hubTabs && this.hubTabs.length > 0) {
          const byId = new Map<string, SideTab>(this.hubTabs.map((x) => [x.id, x]));
          this.hubTabs = nextIds.map((id) => byId.get(id)).filter((x): x is SideTab => Boolean(x));
        }
        this.render();
        this.cb.onSidebarAct?.("tabs-order", next);
      });

      pane.appendChild(head);

      if (isOpen) {
        const body = document.createElement("div");
        body.className = "bp-pane-body";
        body.setAttribute("data-testid", `sidebar-pane-body-${tb.id}`);
        const bodyFrag = document.createDocumentFragment();
        if (tb.id === "crew") {
          this.renderCrewTab(bodyFrag, q);
        } else {
          this.renderHubSections(bodyFrag, q, tb.id);
        }
        body.appendChild(bodyFrag);
        const savedScroll = this.paneScrollTop.get(tb.id) ?? 0;
        if (savedScroll > 0) this.pendingScroll.set(body, tb.id);
        body.addEventListener("scroll", () => {
          if (body.clientHeight && !this.pendingScroll.has(body) && this.listEl.contains(body)) this.paneScrollTop.set(tb.id, body.scrollTop);
        }, { passive: true });
        pane.appendChild(body);
        if (q) {
          const countSel = tb.id === "projects"
            ? ".bp-sec-proj-row, .bp-proj-head"
            : ".bp-thread-row, .bp-sec-proj-row, .bp-proj-head, .bp-crew-row, .bp-bot-row, .bp-room-row";
          const filteredCount = body.querySelectorAll(countSel).length;
          // While filtering, let small Crew panes size to their content so rows (like ROOMS 1) are never clipped below the fold.
          if (tb.id === "crew" && filteredCount > 0 && filteredCount <= 6) {
            pane.style.flex = "0 0 auto";
            body.style.flex = "0 0 auto";
          }
          let badge = head.querySelector<HTMLElement>(".bp-side-tab-cnt");
          if (filteredCount > 0) {
            if (!badge) {
              badge = document.createElement("span");
              badge.className = "bp-side-tab-cnt";
              head.appendChild(badge);
            }
            badge.textContent = String(filteredCount);
          } else if (badge) {
            badge.remove();
          }
        } else if (tb.id === "focus") {
          const baseCount = tb.count;
          const baseTone = tb.tone;
          const syncFocusBadge = (): void => {
            const extra =
              body.querySelectorAll('[data-testid="second-machine-prompt"], .bp-mem-conflict-card').length;
            const total = baseCount + extra;
            let badge = head.querySelector<HTMLElement>(".bp-side-tab-cnt");
            if (total > 0) {
              if (!badge) {
                badge = document.createElement("span");
                head.appendChild(badge);
              }
              const tone = extra > 0 ? "bad" : baseTone;
              badge.className =
                "bp-side-tab-cnt" +
                (tone === "bad" ? " bp-tab-cnt-bad" : tone === "run" ? " bp-tab-cnt-run" : "");
              badge.textContent = String(total);
            } else if (badge) {
              badge.remove();
            }
          };
          this.focusObserver?.disconnect();
          if (typeof MutationObserver !== "undefined") {
            this.focusObserver = new MutationObserver(() => syncFocusBadge());
            this.focusObserver.observe(body, { childList: true, subtree: true, attributes: true, attributeFilter: ["style"] });
          }
          syncFocusBadge();
        }
        prevOpenId = tb.id;
      }

      frag.appendChild(pane);
    }
  }

  private workspaceStatus = "";

  public setWorkspaceStatus(text: string): void {
    if (this.workspaceStatus === text) return;
    this.workspaceStatus = text;
    this.render();
  }

  /** All that `render` reads of what the hub sends. Null: it must draw (an older hub's list, or the workspace's own line). */
  private picture(): Drawn | null {
    if (this.workspaceStatus || !this.sections) return null;
    const q = this.filterText;
    const rows: Drawn["rows"] = [];
    // `activity` moves on with every message and is not drawn; a faded row in a folder is dimmed from outside
    const apart = (list?: SectionThreadRow[]): unknown => list?.map((row) => {
      rows.push({ row, said: JSON.stringify({ ...row, activity: 0 }) });
      return [row.id, row.faded];
    });
    const listed = new Set<string>();
    const sections = this.sections.map((sec) => {
      if (sec.kind === "threads") {
        if (sectionTabOf(sec) === "projects") for (const r of sec.rows) listed.add(r.id).add(rawThreadId(r.id));
        return { ...sec, rows: apart(sec.rows as SectionThreadRow[]) };
      }
      if (sec.kind === "waiting") return { ...sec, rows: sec.rows.map((r) => isProjectRow(r) ? r : apart([r as SectionThreadRow])) };
      if (sec.kind !== "projects") return sec;
      return { ...sec, rows: (sec.rows as SectionProjectRow[]).map((p) => {
        // The hub omits hidden children. Compare the still-mounted rows until another
        // structural change redraws the list. Changes to project counts still redraw the header.
        const kept = this.foldedGroup?.row;
        if (kept && p.folded && p.nav === kept.nav && p.id === kept.id && !q) {
          p = { ...p, folded: kept.folded, swarms: kept.swarms, rooms: kept.rooms, threads: kept.threads, folders: kept.folders,
            done: kept.done, doneOpen: kept.doneOpen, doneCount: kept.doneCount,
            doneToggle: kept.doneToggle, more: kept.more };
        }
        for (const th of [...(p.threads ?? []), ...(p.done ?? [])]) listed.add(th.id).add(rawThreadId(th.id));
        const { threads, done, folders, swarms, rooms, doneOpen, doneCount, doneToggle, more, ...head } = p;
        return { ...head, swarms, rooms, doneOpen, doneCount, doneToggle, more, threads: apart(threads), done: apart(done), folders: folders?.map((f) => ({ ...f, threads: apart(f.threads) })) };
      }) };
    });
    const open = this.selectedThreadId ? this.threads.find((x) => x.id === this.selectedThreadId) : undefined;
    return { rows, rest: JSON.stringify([
      sections,
      deriveSideTabs(this.sections, this.bots, this.hubTabs).map((tb) => [tb, this.paneOpenLocal.get(tb.id), this.paneSizeLocal.get(tb.id)]),
      this.bots, this.bots.map((b) => botEffectiveMood(b, this.threads, this.sections)), this.rooms,
      // the open thread: its project leaves its machine to it, and it has a row of its own where the hub lists none
      open && [open.project, open.mark, !listed.has(open.id) && [open.id, open.title, open.status, open.state, formatAge(open.updatedAt), open.pinned]],
      this.cb.canOpenProject?.(), this.cb.hasRoomView,
      q && [q, this.sectionsQuery === q, this.projects],
    ]) };
  }

  /** Bring the list up to date with what the hub sent: nothing new draws nothing, a thread row's news draws that row, all else the list. */
  private draw(): void {
    const was = this.drawn;
    const now = was && this.picture();
    // a folder's name is being typed, or a row dragged: news would take it out of the person's hand, and comes with the first after that
    if (now && was && this.listEl.querySelector("input.bp-side-search, .bp-dragging, .bp-tab-dragging")) return;
    if (!was || !now || now.rest !== was.rest) return this.render();
    const news = now.rows.flatMap((r, i) => r.said === was.rows[i].said ? [] : [i]);
    if (news.length > 0 && this.filterText) return this.render(); // what a row says decides if it is there
    for (const i of news) {
      const shown = this.rowEls.get(was.rows[i].row); // none: folded away
      this.rowEls.delete(was.rows[i].row);
      was.rows[i] = now.rows[i];
      if (!shown) continue;
      const el = this.renderSectionThreadRow(now.rows[i].row, ...shown.how);
      for (const c of ["bp-thread-in-folder", "bp-thread-settled"]) if (shown.el.classList.contains(c)) el.classList.add(c);
      const focused = document.activeElement?.classList.contains("bp-thread-title") && shown.el.contains(document.activeElement);
      const prior = shown.el.querySelector<HTMLElement>(titles);
      shown.el.replaceWith(el);
      // The first available title can change as a machine comes or goes.
      if (prior?.tabIndex !== -1) {
        const group = el.closest?.(titleGroups);
        if (group && !group.querySelector('[role="button"][tabindex="0"]')) startTitles(group);
      }
      if (focused) el.querySelector<HTMLElement>(titles)?.focus({ preventScroll: true });
    }
  }

  public render(): void {
    this.rowEls.clear();
    this.foldedGroup = undefined;
    this.drawn = this.picture();
    this.paneObserver?.disconnect();
    // A newly visible pane can still be waiting for its first resize callback.
    // Its initial zero must not overwrite the last position the reader saw.
    this.listEl.querySelectorAll<HTMLElement>(".bp-side-pane").forEach((p) => {
      const id = p.getAttribute("data-pane-id");
      const b = p.querySelector<HTMLElement>(".bp-pane-body");
      if (id && b?.clientHeight && !this.pendingScroll.has(b)) this.paneScrollTop.set(id, b.scrollTop);
    });
    this.pendingScroll.clear();

    if (this.workspaceStatus) {
      const el = document.createElement("div");
      el.className = "bp-side-empty";
      el.setAttribute("role", "status");
      el.textContent = this.workspaceStatus;
      this.listEl.replaceChildren(el);
      return;
    }
    const q = this.filterText;

    this.renderCrewTop();

    const frag = document.createDocumentFragment();

    if (this.sections !== null) {
      this.renderStackedPanes(frag, q);
    } else if (!q && this.activeTab === "crew") {
      this.renderCrewTab(frag, "");
    } else {
      const byProject = new Map<string, ThreadItem[]>();
      for (const th of this.threads) {
        if (th.archived || th.swarm) continue;
        if (q) {
          const hay = `${th.title} ${th.preview ?? ""}`.toLowerCase();
          if (!hay.includes(q)) continue;
        }
        const list = byProject.get(th.project) ?? [];
        list.push(th);
        byProject.set(th.project, list);
      }

      frag.appendChild(this.projectsHead("RECENT"));

      if (this.projects.length === 0 && this.threads.length === 0) {
        const empty = document.createElement("div");
        empty.className = "bp-side-empty";
        empty.textContent = "No projects yet.";
        frag.appendChild(empty);
      }

      for (const proj of this.projects) {
        const pThreads = byProject.get(proj.id) ?? [];
        if (q && pThreads.length === 0 && !proj.title.toLowerCase().includes(q)) continue;

        const sec = document.createElement("section");
        sec.className = "bp-proj-group";
        sec.setAttribute("data-project-id", proj.id);

        const header = document.createElement("div");
        header.className = "bp-proj-head";

        const toggle = document.createElement("button");
        toggle.type = "button";
        toggle.className = "bp-proj-toggle";
        const collapsed = this.collapsedProjects.has(proj.id) && !q;
        const folder = makeFolderIcon();
        if (proj.css) folder.style.color = proj.css;
        const nameSpan = document.createElement("span");
        nameSpan.className = "bp-proj-name";
        nameSpan.textContent = proj.title || proj.id;
        toggle.append(folder, nameSpan);
        const fold = (): void => {
          if (this.collapsedProjects.has(proj.id)) this.collapsedProjects.delete(proj.id);
          else this.collapsedProjects.add(proj.id);
          this.render();
        };
        if (this.cb.canOpenProject?.()) toggle.title = t("web.home.open", "Open project home");
        toggle.setAttribute("data-testid", `project-open-${proj.id}`);
        if (this.selectedProjectId && proj.id === this.selectedProjectId) header.classList.add("active");
        toggle.addEventListener("click", () => {
          if (!this.cb.onOpenProject?.(proj.id)) fold();
        });
        const chev = this.makeFoldChevron(collapsed, proj.id);
        chev.addEventListener("click", (e) => { e.stopPropagation(); fold(); });
        header.appendChild(chev);

        const addBtn = document.createElement("button");
        addBtn.type = "button";
        addBtn.className = "icon bp-proj-add";
        addBtn.title = t("thread.new", "New thread");
        addBtn.setAttribute("aria-label", t("android.thread.new.in", "New thread in {project}", { project: proj.title || proj.id }));
        addBtn.textContent = "+";
        addBtn.setAttribute("data-testid", `new-thread-${proj.id}`);
        addBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          this.cb.onNewThread(proj.id);
        });

        header.append(toggle, addBtn);
        sec.appendChild(header);

        if (!collapsed) {
          for (const th of pThreads) {
            sec.appendChild(this.renderSectionThreadRow({
              id: th.id,
              title: th.title,
              status: th.status,
              state: th.state,
              ago: formatAge(th.updatedAt),
              pinned: th.pinned,
              nav: th.id,
            }, true));
          }
        }

        frag.appendChild(sec);
      }
    }

    // A selection also redraws the sidebar. Keep the next Tab in the same pane.
    const active = document.activeElement;
    const row = active?.matches?.(".bp-thread-title:focus-visible, .bp-agenda-title:focus-visible") && this.listEl.contains(active)
      ? active.closest<HTMLElement>("[data-thread-id], [data-agenda-id]") : null;
    this.listEl.replaceChildren(frag);
    this.listEl.querySelectorAll(titleGroups).forEach(startTitles);
    if (row) {
      const pane = row.closest<HTMLElement>("[data-pane-id]")?.dataset.paneId;
      const within = pane ? `[data-pane-id="${CSS.escape(pane)}"] ` : "";
      const id = row.dataset.threadId ? `data-thread-id="${CSS.escape(row.dataset.threadId)}"` : `data-agenda-id="${CSS.escape(row.dataset.agendaId!)}"`;
      this.listEl.querySelector(`${within}[${id}]`)?.querySelector<HTMLElement>(titles)?.focus({ preventScroll: true });
    }
    this.mountCards();
    // Restore once connected, before another synchronous push can save the new panes at zero.
    this.restorePaneScroll();
    // display:none has no scroll range. Wait for the remaining panes to reopen.
    if (this.pendingScroll.size && typeof ResizeObserver !== "undefined") {
      this.paneObserver ??= new ResizeObserver(() => this.restorePaneScroll());
      for (const body of this.pendingScroll.keys()) this.paneObserver.observe(body);
    }
  }

  private restorePaneScroll(): void {
    for (const [body, id] of this.pendingScroll) {
      if (body.clientHeight) {
        this.pendingScroll.delete(body);
        this.paneObserver?.unobserve(body);
        body.scrollTop = this.paneScrollTop.get(id) ?? 0;
      }
    }
  }
}
