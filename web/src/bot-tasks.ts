// Remote bot task rows + pre-dispatch sentence (present/bot_tasks.rs).
// Pure keyed catalog rendering: unknown keys or missing placeholders render nothing.

import { getLocale, t } from "./i18n";

export interface KeyedArg {
  k: string;
  v: string | number;
  as?: "time" | "datetime" | "money" | string;
  currency?: string;
}

export interface ActionMachineRef {
  mid: string;
  name: string;
}

export interface TaskRowAction {
  id: "cancel" | "request_stop" | "open_result" | "check_result" | "run_again" | string;
  label_key: string;
}

export interface TaskRowView {
  action_id: string;
  bot_id: string;
  state: "reserved" | "running" | "succeeded" | "failed" | "cancelled" | "outcome_unknown";
  label_key: string;
  title_key: string;
  title_args?: KeyedArg[];
  reason_code?: string | null;
  args: KeyedArg[];
  tone: "neutral" | "positive" | "attention" | "danger" | string;
  machine?: ActionMachineRef | null;
  result_ref?: string | null;
  allowed_actions: TaskRowAction[];
  revision: string;
  /** whose task list the row is on: the person's own, or an org's (bot.tasks.act routes by it) */
  realm?: "personal" | "org" | string;
}

export interface PreDispatchView {
  label_key: string;
  args: KeyedArg[];
  machine: ActionMachineRef;
  revision: string;
}

const UNRESOLVED_PLACEHOLDER_RE = /\{[a-zA-Z0-9_.-]+\}/;

export function formatArgValue(a: KeyedArg, locale = getLocale(), nowMs = Date.now()): string | number {
  if (typeof a.v === "number") {
    if (a.as === "time") {
      const d = new Date(a.v);
      return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    }
    if (a.as === "datetime") {
      const d = new Date(a.v);
      const otherYear = d.getFullYear() !== new Date(nowMs).getFullYear();
      try {
        return new Intl.DateTimeFormat(locale, {
          ...(otherYear ? { year: "numeric" } : {}),
          month: "short",
          day: "numeric",
          hour: "2-digit",
          minute: "2-digit",
          hour12: false,
        }).format(d);
      } catch {
        return `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, "0")}-${String(d.getUTCDate()).padStart(2, "0")} ${String(d.getUTCHours()).padStart(2, "0")}:${String(d.getUTCMinutes()).padStart(2, "0")}`;
      }
    }
    if (a.as === "money") {
      const currency = a.currency || "USD";
      const major = a.v / 100;
      const frac = Math.abs(major) > 0 && Math.abs(major) < 0.1 ? 3 : 2;
      try {
        return new Intl.NumberFormat(locale, {
          style: "currency",
          currency,
          minimumFractionDigits: frac,
          maximumFractionDigits: frac,
        }).format(major);
      } catch {
        return `${major.toFixed(frac)} ${currency}`;
      }
    }
  }
  return a.v;
}

export function keyedVars(args?: KeyedArg[], locale = getLocale()): Record<string, string | number> {
  const vars: Record<string, string | number> = {};
  for (const a of args || []) {
    vars[a.k] = formatArgValue(a, locale);
  }
  return vars;
}

/**
 * Say a hub-provided `{label_key, args}` from the client's catalog.
 * Returns `null` when the key is unknown to this build or any placeholder value is missing
 * (never renders a raw key or an unfilled `{hole}`).
 */
export function formatKeyedLine(
  key: string | null | undefined,
  args?: KeyedArg[],
  locale = getLocale(),
): string | null {
  if (!key) return null;
  const text = t(key, "", keyedVars(args, locale));
  if (!text || text === key || UNRESOLVED_PLACEHOLDER_RE.test(text)) return null;
  return text;
}

export interface TaskRowCallbacks {
  onAction: (row: TaskRowView, actionId: string) => void | Promise<void>;
  onOpenResult?: (row: TaskRowView) => void;
  busyActionId?: string | null;
}

/** Render the pre-dispatch sentence naming machine, project, and (optional) revision. */
export function renderPreDispatch(pd: PreDispatchView | null | undefined): HTMLElement | null {
  if (!pd) return null;
  const text = formatKeyedLine(pd.label_key, pd.args);
  if (!text) return null;
  const el = document.createElement("div");
  el.className = "bp-predispatch";
  el.textContent = text;
  return el;
}

function preDispatchStatement(machine: string, project: string, locale = getLocale()): string {
  if (locale === "ja") return `${machine} で ${project} を使って実行されます。`;
  if (locale === "es") return `Se ejecutará en ${machine} usando ${project}.`;
  return `Will run on ${machine} using ${project}.`;
}

function preDispatchStatusForRow(
  row: TaskRowView,
  preDispatch?: PreDispatchView | null,
): string | null {
  if (row.state !== "reserved") return null;
  const machine = preDispatch?.machine?.name || row.machine?.name || "";
  if (!machine) return null;
  const pdProj = preDispatch?.args?.find((a) => a.k === "project")?.v;
  const rowProj = row.title_args?.find((a) => a.k === "project")?.v;
  const project =
    (typeof pdProj === "string" && pdProj) ||
    (typeof rowProj === "string" && rowProj) ||
    "";
  if (!project) return null;
  return preDispatchStatement(machine, project);
}

/** Render one remote task row (machine chip, keyed title, keyed status, optional reason, allowed actions). */
export function renderTaskRow(
  row: TaskRowView,
  cb: TaskRowCallbacks,
  preDispatch?: PreDispatchView | null,
): HTMLElement | null {
  const statusText = preDispatchStatusForRow(row, preDispatch) || formatKeyedLine(row.label_key, row.args);
  if (!statusText) return null;
  const titleText = formatKeyedLine(row.title_key, row.title_args);
  const reasonText = row.reason_code ? formatKeyedLine(row.reason_code) : null;

  const card = document.createElement("div");
  card.className = `bp-task-row bp-tone-${row.tone || "neutral"}`;
  card.dataset.state = row.state;

  const head = document.createElement("div");
  head.className = "bp-task-head";

  const main = document.createElement("div");
  main.className = "bp-task-main";

  if (titleText) {
    const titleEl = document.createElement("span");
    titleEl.className = "bp-task-title";
    titleEl.textContent = friendlyToolTitle(titleText);
    main.appendChild(titleEl);
  }

  if (row.machine?.name) {
    const chip = document.createElement("span");
    chip.className = "bp-machine-chip";
    chip.textContent = row.machine.name;
    main.appendChild(chip);
  }

  head.appendChild(main);

  // Filter out any retry/run_again on outcome_unknown defensively (hub already strips it).
  const safeActions = (row.allowed_actions || []).filter((a) => {
    if (row.state === "outcome_unknown" && (a.id === "run_again" || a.id === "retry")) {
      return false;
    }
    return Boolean(formatKeyedLine(a.label_key));
  });

  if (safeActions.length > 0) {
    const actionsEl = document.createElement("div");
    actionsEl.className = "bp-task-actions";
    for (const act of safeActions) {
      const label = formatKeyedLine(act.label_key);
      if (!label) continue;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className =
        act.id === "request_stop" || act.id === "cancel"
          ? "bp-btn bp-btn-danger"
          : act.id === "open_result" || act.id === "check_result"
            ? "bp-btn bp-btn-accent"
            : "bp-btn";
      btn.textContent = label;
      btn.disabled = cb.busyActionId === row.action_id;
      btn.addEventListener("click", () => {
        if (act.id === "open_result" && cb.onOpenResult) {
          cb.onOpenResult(row);
        } else {
          void cb.onAction(row, act.id);
        }
      });
      actionsEl.appendChild(btn);
    }
    head.appendChild(actionsEl);
  }

  card.appendChild(head);

  const sub = document.createElement("div");
  sub.className = "bp-task-status";
  sub.textContent = statusText;
  card.appendChild(sub);

  if (reasonText) {
    const reasonEl = document.createElement("div");
    reasonEl.className = "bp-task-reason";
    reasonEl.textContent = reasonText;
    card.appendChild(reasonEl);
  }

  return card;
}

function friendlyToolTitle(s: string): string {
  return s
    .replace(/\bkicad_drc\b/g, "DRC")
    .replace(/\bkicad_erc\b/g, "ERC")
    .replace(/\bkicad_export\b/g, "Gerber export");
}

function recentTasksLabel(count: number, open: boolean): string {
  const caret = open ? "▾" : "▸";
  const loc = getLocale();
  if (loc === "ja") return `最近のタスク ${count} 件 ${caret}`;
  if (loc === "es") return count === 1 ? `1 tarea reciente ${caret}` : `${count} tareas recientes ${caret}`;
  return count === 1 ? `1 recent task ${caret}` : `${count} recent tasks ${caret}`;
}

/** Render a list of remote task rows (optionally preceded by a pre-dispatch sentence).
 *  Active / needs-a-look rows stay pinned; finished (`succeeded`, `cancelled`) rows collapse
 *  behind a quiet toggle so they never crowd narrow viewports.
 */
export function renderTaskList(
  rows: TaskRowView[],
  cb: TaskRowCallbacks,
  preDispatch?: PreDispatchView | null,
): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "bp-task-list";

  const active = rows.filter((r) => r.state !== "succeeded" && r.state !== "cancelled");
  const finished = rows.filter((r) => r.state === "succeeded" || r.state === "cancelled");
  const hasReserved = active.some((r) => r.state === "reserved");
  if (!hasReserved) {
    const pdEl = renderPreDispatch(preDispatch);
    if (pdEl) wrap.appendChild(pdEl);
  }

  let usedPreDispatch = false;
  for (const row of active) {
    const usePd = !usedPreDispatch && row.state === "reserved" ? preDispatch : null;
    if (usePd) usedPreDispatch = true;
    const el = renderTaskRow(row, cb, usePd);
    if (el) wrap.appendChild(el);
  }
  if (finished.length > 0) {
    let open = false;
    const toggle = document.createElement("button");
    toggle.type = "button";
    toggle.className = "bp-task-recent-toggle";
    toggle.setAttribute("data-testid", "task-recent-toggle");
    toggle.style.background = "transparent";
    toggle.style.border = "0";
    toggle.style.padding = "4px 2px";
    toggle.style.color = "var(--dim, #8d97a6)";
    toggle.style.fontSize = "12px";
    toggle.style.cursor = "pointer";
    toggle.style.textAlign = "left";
    toggle.textContent = recentTasksLabel(finished.length, false);

    const recentBox = document.createElement("div");
    recentBox.className = "bp-task-recent-box";
    recentBox.style.display = "none";
    recentBox.style.flexDirection = "column";
    recentBox.style.gap = "8px";
    for (const row of finished) {
      const el = renderTaskRow(row, cb);
      if (el) recentBox.appendChild(el);
    }
    toggle.addEventListener("click", () => {
      open = !open;
      recentBox.style.display = open ? "flex" : "none";
      toggle.textContent = recentTasksLabel(finished.length, open);
    });
    wrap.append(toggle, recentBox);
  }
  return wrap;
}
