// Memory-conflict "keep which?" picker card (present/mem_conflict.rs, bot.memory.conflicts / bot.memory.resolve).
// On browsers where `bot.memory.resolve` is Denied by webpolicy, renders read-only with a calm hint
// saying where to resolve (computer or phone) and zero dead buttons. Never shows raw `rn` or `mid`.
import { formatClockTime, formatKeyedLine, type KeyedArg } from "./delivery-ladder";
import { getLocale } from "./i18n";

export interface ConflictVersionCard {
  rn: string;
  machine: { mid: string; name: string };
  at: number;
  value: unknown;
}

export interface ConflictKeepAction {
  id: string;
  rn: string;
  label_key: string;
  args: KeyedArg[];
}

export interface MemoryConflictCard {
  key: string;
  label_key: string;
  args: KeyedArg[];
  versions: ConflictVersionCard[];
  allowed_actions: ConflictKeepAction[];
  revision?: string;
}

export interface MemoryConflictCardState {
  key: string;
  prompt: string;
  versions: Array<{
    rn: string;
    machineName: string;
    time: string;
    preview: string;
    keepLabel: string | null;
  }>;
  readOnly: boolean;
  readOnlyHint: string | null;
}

function previewValue(v: unknown): string {
  if (typeof v === "string") return v;
  if (v === null || v === undefined) return "";
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

function browserReadOnlyHint(locale = getLocale()): string {
  if (locale === "ja") return "この競合はコンピューターまたはスマートフォンの Backplane で解決できます。";
  if (locale === "es") return "Resuelve este conflicto en tu computadora o teléfono.";
  return "Resolve this on your computer or phone.";
}

/** Pure state projection for a single memory-conflict card. */
export function memoryConflictState(
  card: MemoryConflictCard | null | undefined,
  readOnly = true,
  locale = getLocale(),
): MemoryConflictCardState | null {
  if (!card || !card.label_key) return null;
  const prompt = formatKeyedLine(card.label_key, card.args, locale);
  if (!prompt) return null;
  const keepByRn = new Map<string, string>();
  for (const act of card.allowed_actions || []) {
    const label = formatKeyedLine(act.label_key, act.args, locale);
    if (label) keepByRn.set(act.rn, label);
  }
  return {
    key: card.key,
    prompt,
    versions: (card.versions || []).map((v) => ({
      rn: v.rn,
      machineName: v.machine?.name || "",
      time: formatClockTime(v.at),
      preview: previewValue(v.value),
      keepLabel: readOnly ? null : (keepByRn.get(v.rn) ?? null),
    })),
    readOnly,
    readOnlyHint: readOnly ? browserReadOnlyHint(locale) : null,
  };
}

/** Render a memory-conflict card. In browser mode (`readOnly: true`), displays versions cleanly
 *  with the where-to-decide line and no dead action buttons. */
export function renderMemoryConflictCard(
  card: MemoryConflictCard,
  opts: { readOnly?: boolean; onResolve?: (key: string, keepRn: string) => void } = {},
): HTMLElement | null {
  const st = memoryConflictState(card, opts.readOnly ?? true);
  if (!st) return null;
  const el = document.createElement("div");
  el.className = "bp-mem-conflict-card";
  el.dataset.testid = `mem-conflict-${card.key}`;
  el.style.display = "flex";
  el.style.flexDirection = "column";
  el.style.gap = "8px";
  el.style.padding = "10px 12px";
  el.style.border = "1px solid var(--line, #2a2f36)";
  el.style.background = "var(--panel, #16191e)";
  el.style.fontSize = "13px";

  const head = document.createElement("div");
  head.className = "bp-mem-conflict-prompt";
  head.dataset.testid = "mem-conflict-prompt";
  head.style.fontWeight = "600";
  head.style.color = "var(--text, #e6ebf2)";
  head.style.overflowWrap = "anywhere";
  head.textContent = st.prompt;
  el.appendChild(head);

  const list = document.createElement("div");
  list.style.display = "flex";
  list.style.flexDirection = "column";
  list.style.gap = "6px";
  for (const v of st.versions) {
    const row = document.createElement("div");
    row.className = "bp-mem-conflict-ver";
    row.style.display = "flex";
    row.style.flexDirection = "column";
    row.style.gap = "4px";
    row.style.padding = "8px";
    row.style.border = "1px solid var(--line, #2a2f36)";
    row.style.background = "var(--raise, #1f242c)";

    const meta = document.createElement("div");
    meta.style.display = "flex";
    meta.style.justifyContent = "space-between";
    meta.style.gap = "8px";
    meta.style.fontSize = "12px";
    meta.style.color = "var(--dim, #a7b0bd)";

    const name = document.createElement("span");
    name.style.fontWeight = "600";
    name.textContent = v.machineName;
    const time = document.createElement("span");
    time.textContent = v.time;
    meta.append(name, time);

    const val = document.createElement("div");
    val.style.color = "var(--text, #e6ebf2)";
    val.style.fontSize = "12px";
    val.style.overflowWrap = "anywhere";
    val.textContent = v.preview;

    row.append(meta, val);

    if (v.keepLabel) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.dataset.testid = `mem-conflict-keep-${v.machineName}`;
      btn.style.alignSelf = "flex-start";
      btn.style.marginTop = "2px";
      btn.style.padding = "4px 10px";
      btn.style.border = "1px solid var(--line, #2a2f36)";
      btn.style.background = "var(--panel, #16191e)";
      btn.style.color = "var(--text, #e6ebf2)";
      btn.style.fontSize = "12px";
      btn.style.cursor = "pointer";
      btn.textContent = v.keepLabel;
      btn.addEventListener("click", () => opts.onResolve?.(card.key, v.rn));
      row.appendChild(btn);
    }
    list.appendChild(row);
  }
  el.appendChild(list);

  if (st.readOnlyHint) {
    const hint = document.createElement("div");
    hint.className = "bp-mem-conflict-hint";
    hint.dataset.testid = "mem-conflict-readonly";
    hint.style.fontSize = "12px";
    hint.style.color = "var(--faint, #808a99)";
    hint.textContent = st.readOnlyHint;
    el.appendChild(hint);
  }
  return el;
}

/** Render a stack of memory-conflict cards (returns null when empty). */
export function renderMemoryConflicts(
  cards: MemoryConflictCard[],
  opts: { readOnly?: boolean; onResolve?: (key: string, keepRn: string) => void } = {},
): HTMLElement | null {
  const rendered = (cards || [])
    .map((c) => renderMemoryConflictCard(c, opts))
    .filter((n): n is HTMLElement => n !== null);
  if (rendered.length === 0) return null;
  const wrap = document.createElement("div");
  wrap.className = "bp-mem-conflicts";
  wrap.dataset.testid = "mem-conflicts-list";
  wrap.style.display = "flex";
  wrap.style.flexDirection = "column";
  wrap.style.gap = "8px";
  for (const n of rendered) wrap.appendChild(n);
  return wrap;
}
