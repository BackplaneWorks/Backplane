// Pure Command Palette model: item building, GPUI-matching ranking, urgency ordering,
// remote search merge, and match-range highlighting. Zero DOM or virtual-module imports.
import type { SlashCommand } from "./composer";
import type { RailEntry } from "./rail";
import type { BotItem, ProjectItem, ThreadItem } from "./sidebar";

export type PaletteAction =
  | { type: "thread"; id: string; /** the message to open it at */ msg?: string }
  | { type: "project"; id: string }
  | { type: "rail"; id: string }
  | { type: "thread-act"; action: string }
  | { type: "rename" }
  | { type: "prev-thread" }
  | { type: "next-thread" }
  | { type: "command"; word: string; runDirectly: boolean }
  | { type: "new-thread"; projectId: string }
  | { type: "new-project" }
  | { type: "new-chat" }
  | { type: "move-project" }
  | { type: "improvements" }
  | { type: "settings" }
  | { type: "sidebar" }
  | { type: "streamer" }
  | { type: "sidebar-act"; action: string; value: string };

export type PaletteKind = "thread" | "bot" | "project" | "action" | "command" | "you said" | "agent said";

export interface PaletteItem {
  label: string;
  place: string;
  kind: PaletteKind;
  shortcut?: string;
  urgency?: number;
  dotClass?: string;
  want?: string;
  action: PaletteAction;
}

export interface PaletteSearchMessage {
  thread: string;
  title?: string;
  project?: string;
  role?: string;
  text?: string;
  msg?: string;
}

export interface PaletteSearchResult {
  threads?: ThreadItem[];
  projects?: ProjectItem[];
  messages?: PaletteSearchMessage[];
}

export interface PaletteState {
  selectedThreadId: string;
  threads: ThreadItem[];
  projects: ProjectItem[];
  bots: BotItem[];
  railItems: RailEntry[];
  commands: SlashCommand[];
  /** streamer mode is on (streamer.ts): the palette offers to turn it off */
  streamerOn?: boolean;
  /** Hub sidebar sections for lifecycle commands (Waiting on, Resume, Make quiet, Settle N, Undo N). */
  sections?: import("./sidebar").SidebarSection[];
}

export interface PaletteLabels {
  trs: (s: string) => string;
  t: (key: string, fallback: string) => string;
}

const DEFAULT_LABELS: PaletteLabels = {
  trs: (s) => s,
  t: (_key, fallback) => fallback,
};

// Zero-argument composer commands that execute directly via `composer.run`.
// Commands that take arguments (`/btw <q>`, `/intent <text>`, `/project <name>`, `/give ...`)
// prefill the composer draft and focus it so the user can supply arguments.
const DIRECT_COMMANDS = new Set(["/settle"]);

function isAsciiAlnum(c: number): boolean {
  return (c >= 48 && c <= 57) || (c >= 97 && c <= 122);
}

function isPureAsciiAlnum(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    if (!isAsciiAlnum(s.charCodeAt(i))) return false;
  }
  return true;
}

function rankLabelNorm(label: string, query: string, alnumQuery: boolean): number {
  if (!query) return 1;
  const low = label.toLowerCase();
  if (low.startsWith(query)) return 3;
  // Equivalent to low.split(/[^a-z0-9]+/i).some(w => w.startsWith(query)) without allocating.
  // A split word only contains [a-z0-9], so a non-alnum query can never prefix-match a word.
  if (alnumQuery) {
    let at = low.indexOf(query, 1);
    while (at > 0) {
      if (!isAsciiAlnum(low.charCodeAt(at - 1))) return 2;
      at = low.indexOf(query, at + 1);
    }
  }
  let pos = 0;
  for (let i = 0; i < query.length; i++) {
    const idx = low.indexOf(query[i], pos);
    if (idx < 0) return 0;
    pos = idx + 1;
  }
  return 1;
}

/**
 * Match ranking identical to GPUI's `screens/palette.rs::rank`:
 * - empty query -> 1
 * - prefix match -> 3
 * - word-boundary prefix match -> 2
 * - ordered subsequence match -> 1
 * - no match -> 0
 */
export function rankLabel(label: string, q: string): number {
  const query = q.trim().toLowerCase();
  if (!query) return 1;
  return rankLabelNorm(label, query, isPureAsciiAlnum(query));
}

/**
 * Urgency score matching GPUI's `palette.rs::urgency`:
 * threads waiting on the person surface first when the query is empty.
 */
export function urgencyOf(th: ThreadItem): { urgency: number; want: string } {
  if (th.status === "waiting" || th.status === "needs") return { urgency: 3, want: "waiting" };
  if (th.status === "asking") return { urgency: 2, want: "question" };
  if (th.status === "failed" || th.state === "failed") return { urgency: 1, want: "failed" };
  return { urgency: 0, want: "" };
}

function dotClassFor(th: ThreadItem): string {
  const s = th.status || th.state;
  if (s === "active" || s === "working" || s === "running" || s === "monitoring") return "bp-dot-work";
  if (s === "finished") return "bp-dot-done";
  if (s === "waiting" || s === "needs" || s === "asking" || s === "blocked" || s === "failed") return "bp-dot-need";
  return "bp-dot-idle";
}

export function markRange(label: string, q: string): [number, number] | null {
  // a phrase in quotes: its first word, without them, as the hub finds it
  const firstWord = q.trim().replace(/^["\u201c\u201d\u201e]+|["\u201c\u201d]+$/g, "").trim().split(/\s+/)[0]?.toLowerCase() ?? "";
  if (!firstWord) return null;
  const low = label.toLowerCase();
  if (low.length !== label.length) return null;
  const idx = low.indexOf(firstWord);
  if (idx < 0) return null;
  return [idx, idx + firstWord.length];
}

export function buildPaletteItems(state: PaletteState, labels: PaletteLabels = DEFAULT_LABELS): PaletteItem[] {
  const { t, trs } = labels;
  const out: PaletteItem[] = [];
  const projById = new Map<string, string>();
  for (const p of state.projects) projById.set(p.id, p.title || p.id);

  const cur = state.threads.find((x) => x.id === state.selectedThreadId) ?? null;

  // 1. Enabled rail pages and tools (excluding `commands` itself, matching GPUI palette.rs:95)
  for (const row of state.railItems) {
    if (row.state === "disabled" || row.id === "commands") continue;
    if (!cur && row.id !== "terminal") continue;
    out.push({
      label: trs(row.label),
      place: row.id === "terminal" ? "" : "viewer",
      kind: "action",
      shortcut: row.key ? row.key.toUpperCase() : undefined,
      action: { type: "rail", id: row.id },
    });
  }

  // 2. Active thread actions (only actions supported by data/1 `thread.act`)
  if (cur) {
    out.push({
      label: cur.pinned ? t("menu.unpin", "Unpin") : t("menu.pin", "Pin"),
      place: "",
      kind: "action",
      action: { type: "thread-act", action: cur.pinned ? "unpin" : "pin" },
    });
    out.push({
      label: cur.settled ? t("phone.unsettle", "Unsettle") : t("menu.settle", "Settle"),
      place: "",
      kind: "action",
      action: { type: "thread-act", action: cur.settled ? "unsettle" : "settle" },
    });
    out.push({
      label: cur.archived ? t("palette.unarchive", "Unarchive") : t("palette.archive", "Archive"),
      place: "",
      kind: "action",
      action: { type: "thread-act", action: cur.archived ? "unarchive" : "archive" },
    });
    // a chat that belongs to no project: it can go to one, with all it says
    if (cur.project === "chats") {
      out.push({
        label: t("chats.move", "Move to project…"),
        place: "",
        kind: "action",
        action: { type: "move-project" },
      });
    }
    out.push({
      label: t("sheet.rename", "Rename thread"),
      place: "",
      kind: "action",
      action: { type: "rename" },
    });
    out.push({
      label: t("gpui.previous.thread", "Previous thread"),
      place: "",
      kind: "action",
      action: { type: "prev-thread" },
    });
    out.push({
      label: t("gpui.next.thread", "Next thread"),
      place: "",
      kind: "action",
      action: { type: "next-thread" },
    });
  }

  // 3. Hub composer commands (`hello.commands`)
  if (cur) {
    for (const cmd of state.commands) {
      if (!cmd.word || cmd.refused) continue;
      const runDirectly = DIRECT_COMMANDS.has(cmd.word.toLowerCase());
      out.push({
        label: cmd.label ? `${cmd.word} — ${cmd.label}` : cmd.word,
        place: cmd.desc || "command",
        kind: "command",
        action: { type: "command", word: cmd.word, runDirectly },
      });
    }
  }

  // 3b. Project & section lifecycle actions from hub sections (G3 parity with GPUI palette.rs)
  if (Array.isArray(state.sections)) {
    const curProjId = cur?.project ?? "";
    for (const sec of state.sections) {
      if (sec.headAction && sec.headAction.label && sec.headAction.action) {
        out.push({
          label: `${trs(sec.title)}: ${trs(sec.headAction.label)}`,
          place: sec.headAction.names || trs(sec.headAction.hint || ""),
          kind: "action",
          action: { type: "sidebar-act", action: sec.headAction.action, value: sec.headAction.value },
        });
      }
      if (curProjId && (sec.kind === "projects" || sec.kind === "waiting")) {
        for (const row of sec.rows as import("./sidebar").SectionProjectRow[]) {
          const rid = row.id?.includes("|") ? row.id.slice(row.id.indexOf("|") + 1) : row.id;
          if (rid !== curProjId || !Array.isArray(row.menu)) continue;
          for (const item of row.menu) {
            if ((item.id === "wait" || item.id === "wait-more") && Array.isArray(item.sub)) {
              for (const sub of item.sub) {
                if (!sub.action) continue;
                out.push({
                  label: `${trs(item.label)}: ${trs(sub.label)}`,
                  place: row.title || "",
                  kind: "action",
                  action: { type: "sidebar-act", action: sub.action, value: sub.value ?? "" },
                });
              }
            } else if ((item.id === "resume" || item.id === "quiet") && item.action) {
              out.push({
                label: item.id === "resume" ? `${trs(item.label)}: ${row.title}` : trs(item.label),
                place: row.title || "",
                kind: "action",
                action: { type: "sidebar-act", action: item.action, value: item.value ?? "" },
              });
            }
          }
        }
      }
    }
  }

  // 4. Global actions
  out.push({
    label: t("gpui.improvements", "Improvements"),
    place: "",
    kind: "action",
    action: { type: "improvements" },
  });
  out.push({
    label: t("palette.settings", "Settings"),
    place: "",
    kind: "action",
    action: { type: "settings" },
  });
  out.push({
    label: t("gpui.fold.or.unfold.the.sidebar", "Fold or unfold the sidebar"),
    place: "",
    kind: "action",
    action: { type: "sidebar" },
  });
  out.push({
    label: state.streamerOn
      ? t("gpui.streamer.off", "Streamer mode: turn off")
      : t("gpui.streamer.on", "Streamer mode: hide emails, paths and machine names"),
    place: "",
    kind: "action",
    shortcut: typeof navigator !== "undefined" && /Mac/.test(navigator.platform) ? "⌘⌥⇧S" : "Ctrl+Alt+Shift+S",
    action: { type: "streamer" },
  });

  out.push({ label: t("project.create", "New project"), place: "", kind: "action", action: { type: "new-project" } });

  // a chat in no project: always offered, whatever is open
  out.push({
    label: t("chats.new.noproject", "New chat (no project)"),
    place: "",
    kind: "action",
    action: { type: "new-chat" },
  });

  // 5. New thread in each project
  for (const p of state.projects) {
    out.push({
      label: `New thread in ${p.title || p.id}`,
      place: "",
      kind: "action",
      action: { type: "new-thread", projectId: p.id },
    });
  }

  // 6. Threads
  for (const th of state.threads) {
    const { urgency, want } = urgencyOf(th);
    out.push({
      label: th.title || "Untitled thread",
      place: th.project === "chats" ? t("chats.title", "Chats") : th.bot ? (state.bots.find((b) => b.id === th.bot)?.name ?? "") : th.project ? (projById.get(th.project) ?? "") : "",
      kind: "thread",
      urgency,
      want,
      dotClass: dotClassFor(th),
      action: { type: "thread", id: th.id },
    });
  }

  // 7. Bots (descending natural order to match hub jump list)
  const sortedBots = state.bots.slice().sort((a, b) =>
    (b.name || "").localeCompare(a.name || "", undefined, { numeric: true, sensitivity: "base" }),
  );
  for (const b of sortedBots) {
    if (!b.name || !b.thread) continue;
    out.push({
      label: b.name,
      place: "Chats with no project",
      kind: "bot",
      action: { type: "thread", id: b.thread },
    });
  }

  return out;
}

export function filterPaletteItems(
  all: PaletteItem[],
  q: string,
  search: PaletteSearchResult | null,
  projects: ProjectItem[] = [],
  maxLocal = 10,
  maxTotal = 30, // the ten rows and every message the hub sends (20)
): PaletteItem[] {
  const trimmed = q.trim();
  const empty = trimmed.length === 0;

  // When the hub returned a ranked thread list for a non-empty query, prefer its exact ranking
  // over local sidebar threads so Web and GPUI display identical rows in identical order.
  const hasHubThreads = !empty && Boolean(search?.threads && search.threads.length > 0);
  const combined = hasHubThreads ? all.filter((it) => it.kind !== "thread") : all.slice();
  if (search?.threads && search.threads.length > 0) {
    const projById = new Map<string, string>();
    for (const p of projects) projById.set(p.id, p.title || p.id);
    const heldThreads = new Map<string, number>();
    for (let i = 0; i < combined.length; i++) {
      const it = combined[i];
      if (it.action.type === "thread") heldThreads.set(it.action.id, i);
    }
    for (const th of search.threads) {
      if (!th.id) continue;
      const ptitle = (th as ThreadItem & { projectTitle?: string }).projectTitle || (th.project ? (projById.get(th.project) ?? "") : "");
      const existingIdx = heldThreads.get(th.id);
      if (existingIdx !== undefined) {
        if (!combined[existingIdx].place && ptitle) {
          combined[existingIdx] = { ...combined[existingIdx], place: ptitle };
        }
        continue;
      }
      heldThreads.set(th.id, combined.length);
      const { urgency, want } = urgencyOf(th);
      combined.push({
        label: th.title || "Untitled thread",
        place: ptitle,
        kind: "thread",
        urgency,
        want,
        dotClass: dotClassFor(th),
        action: { type: "thread", id: th.id },
      });
    }
  }
  if (search?.projects && search.projects.length > 0) {
    const heldProjects = new Set<string>();
    for (const it of combined) {
      if (it.action.type === "project") heldProjects.add(it.action.id);
    }
    const sortedProjects = [...search.projects].sort((a, b) =>
      (b.title || b.id).localeCompare(a.title || a.id, undefined, { numeric: true, sensitivity: "base" }),
    );
    for (const pr of sortedProjects) {
      if (!pr.id || heldProjects.has(pr.id)) continue;
      heldProjects.add(pr.id);
      combined.push({
        label: pr.title || pr.id,
        place: "Desktop",
        kind: "project",
        urgency: 1,
        want: "",
        dotClass: "bp-dot-dim",
        action: { type: "project", id: pr.id },
      });
    }
  }

  const hubThreads = new Set((search?.threads ?? []).map((th) => th.id));
  const queryLow = trimmed.toLowerCase();
  const alnumQuery = !empty && isPureAsciiAlnum(queryLow);
  const kindOrder = (k: string, sc: number): number => {
    if (sc >= 3) return k === "thread" ? 0 : k === "project" ? 1 : 2;
    return k === "bot" ? 0 : k === "thread" ? 1 : k === "project" ? 2 : 3;
  };
  // Bucket directly in exact priority order (urgency/score, kindOrder, input index)
  // so we never sort all 13k+ items just to take `maxLocal` unique entries.
  const bucketCount = empty ? 16 : 12;
  const buckets: PaletteItem[][] = Array.from({ length: bucketCount }, () => []);
  const bucketSeen: Set<string>[] = Array.from({ length: bucketCount }, () => new Set());
  for (let i = 0; i < combined.length; i++) {
    const it = combined[i];
    const score = empty
      ? 1
      : (() => {
          const labelRank = rankLabelNorm(it.label, queryLow, alnumQuery);
          if (labelRank >= 1) return labelRank;
          if (it.action.type === "thread" && hubThreads.has(it.action.id)) return 1; // its words stand apart in the title
          return it.place ? Math.min(1, rankLabelNorm(it.place, queryLow, alnumQuery)) : 0;
        })();
    if (score === 0) continue;
    const b = empty
      ? (3 - Math.min(3, Math.max(0, it.urgency ?? 0))) * 4 + kindOrder(it.kind, 1)
      : (3 - score) * 4 + kindOrder(it.kind, score);
    if (buckets[b].length >= maxLocal) continue;
    const key = `${it.label}\0${it.place}\0${it.kind}`;
    if (bucketSeen[b].has(key)) continue;
    bucketSeen[b].add(key);
    buckets[b].push(it);
    if (b === 0 && buckets[0].length >= maxLocal) break;
  }

  const seen = new Set<string>();
  const local: PaletteItem[] = [];
  for (let b = 0; b < bucketCount && local.length < maxLocal; b++) {
    for (const it of buckets[b]) {
      const key = `${it.label}\0${it.place}\0${it.kind}`;
      if (seen.has(key)) continue;
      seen.add(key);
      local.push(it);
      if (local.length >= maxLocal) break;
    }
  }

  if (search?.messages && search.messages.length > 0 && local.length < maxTotal) {
    const room = maxTotal - local.length;
    for (const m of search.messages.slice(0, room)) {
      if (!m.thread || !m.text) continue;
      const place = m.project ? `${m.title || ""} · ${m.project}` : (m.title || "");
      local.push({
        label: m.text,
        place,
        kind: m.role === "user" ? "you said" : "agent said",
        action: { type: "thread", id: m.thread, ...(m.msg ? { msg: m.msg } : {}) },
      });
    }
  }

  return local;
}
