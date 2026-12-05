// Cross-machine approval card built on the existing Allow / Allow for session / Deny card,
// extending it with bounded time-box scope choices (Once / Session / Until... / Project).

import { formatArgValue, formatKeyedLine, type KeyedArg } from "./bot-tasks";
import { getLocale } from "./i18n";

export type ApprovalScopeKind = "once" | "session" | "until_time" | "this_project";

export interface ApprovalTimePreset {
  hours: number;
  until_ms: number;
  args: KeyedArg[];
}

export interface ApprovalScopeOption {
  scope: ApprovalScopeKind;
  label_key: string;
  args: KeyedArg[];
  presets?: ApprovalTimePreset[];
}

export interface ApprovalCardAction {
  id: "allow_once" | "allow_session" | "allow_until" | "allow_project" | "deny" | string;
  label_key: string;
  args: KeyedArg[];
}

export interface ApprovalCardView {
  approval_id: string;
  gate_kind: "bot_action" | "bot_migrate" | "bot_secret_access" | string;
  status: "pending" | "approved" | "denied" | "expired";
  label_key: string;
  args: KeyedArg[];
  tone: string;
  request_expires_at_ms?: number | null;
  expiry_label_key?: string | null;
  expiry_args?: KeyedArg[];
  scopes: ApprovalScopeOption[];
  allowed_actions: ApprovalCardAction[];
  outcome_label_key?: string | null;
  outcome_args?: KeyedArg[];
  revision: string;
}

export interface ApprovalDecideParams {
  id: string;
  scope: ApprovalScopeKind;
  until_ms?: number;
  deny: boolean;
}

export interface ApprovalCardCallbacks {
  onDecide: (params: ApprovalDecideParams) => void | Promise<void>;
  staleNoticeKey?: string | null;
  busyId?: string | null;
}

export interface ApprovalCardSelection {
  scope: ApprovalScopeKind;
  presetIndex: number;
}

function formatDurationLabel(hours: number, locale = getLocale()): string {
  if (hours % 24 === 0) {
    const days = hours / 24;
    if (locale === "ja") return `${days}日間`;
    if (locale === "es") return days === 1 ? "1 día" : `${days} días`;
    return days === 1 ? "1 day" : `${days} days`;
  }
  if (locale === "ja") return `${hours}時間`;
  if (locale === "es") return `${hours} h`;
  return `${hours} h`;
}

function resolveAllowButtonLabel(
  card: ApprovalCardView,
  scope: ApprovalScopeKind,
  preset: ApprovalTimePreset | undefined,
): string | null {
  if (scope === "once") {
    return formatKeyedLine("approval.action.allow.once");
  }
  if (scope === "session") {
    return formatKeyedLine("approval.action.allow.session");
  }
  if (scope === "until_time") {
    const untilArg: KeyedArg = preset
      ? { k: "until", v: preset.until_ms, as: "datetime" }
      : { k: "until", v: Date.now() + 7 * 86_400_000, as: "datetime" };
    return formatKeyedLine("approval.action.allow.until", [untilArg]);
  }
  const projOpt = card.scopes.find((s) => s.scope === "this_project");
  return formatKeyedLine("approval.action.allow.project", projOpt?.args);
}

/** Render a single cross-machine or personal approval card matching the existing ask card chrome. */
export function renderApprovalCard(
  card: ApprovalCardView,
  cb: ApprovalCardCallbacks,
  initialSelection?: Partial<ApprovalCardSelection>,
): HTMLElement | null {
  const promptText = formatKeyedLine(card.label_key, card.args);
  if (!promptText) return null;

  const el = document.createElement("div");
  el.className = `bp-ask-card bp-tone-${card.tone || "neutral"}${card.status === "expired" ? " bp-muted" : ""}`;
  el.dataset.status = card.status;

  const head = document.createElement("div");
  head.className = "bp-ask-prompt";
  head.textContent = promptText;
  el.appendChild(head);

  if (card.status === "pending" && card.expiry_label_key) {
    const expiryArgs = (card.expiry_args || []).map((a) =>
      a.as === "time" ? { ...a, as: "datetime" as const } : a,
    );
    const expText = formatKeyedLine(card.expiry_label_key, expiryArgs);
    if (expText) {
      const meta = document.createElement("div");
      meta.className = "bp-ask-meta";
      meta.textContent = expText;
      el.appendChild(meta);
    }
  }

  if (card.status !== "pending" && card.outcome_label_key) {
    const outArgs = (card.outcome_args || []).map((a) =>
      a.as === "time" ? { ...a, as: "datetime" as const } : a,
    );
    const outText = formatKeyedLine(card.outcome_label_key, outArgs);
    if (outText) {
      const badge = document.createElement("div");
      badge.className = `bp-ask-outcome bp-tone-${card.tone || "neutral"}`;
      badge.textContent = outText;
      el.appendChild(badge);
    }
  }

  if (card.status === "pending" && card.scopes.length > 0) {
    let selectedScope: ApprovalScopeKind =
      initialSelection?.scope && card.scopes.some((s) => s.scope === initialSelection.scope)
        ? initialSelection.scope
        : card.scopes[0].scope;
    const untilOpt = card.scopes.find((s) => s.scope === "until_time");
    const presets = untilOpt?.presets || [];
    let presetIdx =
      initialSelection?.presetIndex !== undefined && presets[initialSelection.presetIndex]
        ? initialSelection.presetIndex
        : presets.length > 1
          ? 1
          : 0;

    const controls = document.createElement("div");
    controls.className = "bp-ask-controls";

    const scopeRow = document.createElement("div");
    scopeRow.className = "bp-scope-row";
    scopeRow.setAttribute("role", "radiogroup");

    const allowBtn = document.createElement("button");
    allowBtn.type = "button";
    allowBtn.className = "bp-btn bp-btn-accent";
    allowBtn.disabled = cb.busyId === card.approval_id;

    let durationSelect: HTMLSelectElement | null = null;

    const syncControls = () => {
      if (durationSelect) {
        durationSelect.style.display = selectedScope === "until_time" ? "" : "none";
      }
      const preset = presets[presetIdx];
      const lbl = resolveAllowButtonLabel(card, selectedScope, preset);
      if (lbl) allowBtn.textContent = lbl;
    };

    for (const opt of card.scopes) {
      const wrap = document.createElement("span");
      wrap.className = "bp-scope-opt";

      const label = document.createElement("label");
      label.className = "bp-radio-chip";

      const radio = document.createElement("input");
      radio.type = "radio";
      radio.name = `bp-scope-${card.approval_id}`;
      radio.checked = selectedScope === opt.scope;
      radio.addEventListener("change", () => {
        selectedScope = opt.scope;
        syncControls();
      });

      const optArgs = (opt.args || []).map((a) =>
        a.as === "time" ? { ...a, as: "datetime" as const } : a,
      );
      const optText = formatKeyedLine(opt.label_key, optArgs);
      if (!optText) continue;

      label.appendChild(radio);
      const span = document.createElement("span");
      span.textContent = optText;
      label.appendChild(span);
      wrap.appendChild(label);

      if (opt.scope === "until_time" && presets.length > 0) {
        durationSelect = document.createElement("select");
        durationSelect.className = "bp-select-inline";
        presets.forEach((p, idx) => {
          const o = document.createElement("option");
          o.value = String(idx);
          const formattedUntil = formatArgValue({ k: "until", v: p.until_ms, as: "datetime" });
          o.textContent = `${formatDurationLabel(p.hours)} (${formattedUntil})`;
          if (idx === presetIdx) o.selected = true;
          durationSelect!.appendChild(o);
        });
        durationSelect.addEventListener("change", () => {
          presetIdx = Number(durationSelect!.value) || 0;
          syncControls();
        });
        wrap.appendChild(durationSelect);
      }

      scopeRow.appendChild(wrap);
    }

    const actionRow = document.createElement("div");
    actionRow.className = "bp-ask-actions";

    allowBtn.addEventListener("click", () => {
      const preset = presets[presetIdx];
      void cb.onDecide({
        id: card.approval_id,
        scope: selectedScope,
        until_ms: selectedScope === "until_time" ? preset?.until_ms : undefined,
        deny: false,
      });
    });
    actionRow.appendChild(allowBtn);

    if (card.allowed_actions.some((a) => a.id === "deny")) {
      const denyText = formatKeyedLine("approval.action.deny");
      if (denyText) {
        const denyBtn = document.createElement("button");
        denyBtn.type = "button";
        denyBtn.className = "bp-btn bp-btn-danger";
        denyBtn.textContent = denyText;
        denyBtn.disabled = cb.busyId === card.approval_id;
        denyBtn.addEventListener("click", () => {
          void cb.onDecide({ id: card.approval_id, scope: "once", deny: true });
        });
        actionRow.appendChild(denyBtn);
      }
    }

    syncControls();
    controls.appendChild(scopeRow);
    controls.appendChild(actionRow);
    el.appendChild(controls);
  }

  return el;
}

/** Render a list of approval cards with an optional calm stale-decision banner (`approval.stale`). */
export function renderApprovalCardList(
  cards: ApprovalCardView[],
  cb: ApprovalCardCallbacks,
  selections?: Record<string, Partial<ApprovalCardSelection>>,
): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "bp-approval-list";

  if (cb.staleNoticeKey) {
    const staleText = formatKeyedLine(cb.staleNoticeKey);
    if (staleText) {
      const banner = document.createElement("div");
      banner.className = "bp-stale-banner";
      banner.setAttribute("role", "status");
      banner.textContent = staleText;
      wrap.appendChild(banner);
    }
  }

  for (const card of cards) {
    const el = renderApprovalCard(card, cb, selections?.[card.approval_id]);
    if (el) wrap.appendChild(el);
  }

  return wrap;
}

/** Short calendar date ("Dec 12", "12 dic", "12月12日") so durations read naturally without date arithmetic. */
export function formatShortDateMs(ms: number): string {
  const lang = getLocale();
  const d = new Date(ms);
  const m = d.getUTCMonth();
  const day = d.getUTCDate();
  if (lang === "ja") return `${m + 1}月${day}日`;
  if (lang === "es") {
    const es = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];
    return `${day} ${es[m] ?? ""}`;
  }
  const en = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  return `${en[m] ?? ""} ${day}`;
}

export function toolNameFromHead(head: string): string {
  const h = (head || "").trim();
  const m = /^(?:Allow|Run)\s+(.+?)\??$/.exec(h);
  if (m && m[1].trim()) return m[1].trim();
  const colon = /^([A-Za-z0-9_.-]+):/.exec(h);
  if (colon && colon[1].trim()) return colon[1].trim();
  return "tool";
}

function durationPhrase(hours: number, lang: string): string {
  if (hours === 24) return lang === "es" ? "24 horas" : lang === "ja" ? "24時間" : "24 hours";
  if (hours % 24 === 0) {
    const days = hours / 24;
    return lang === "es" ? `${days} días` : lang === "ja" ? `${days}日間` : `${days} days`;
  }
  return lang === "es" ? `${hours} horas` : lang === "ja" ? `${hours}時間` : `${hours} hours`;
}

export function sessionButtonLabel(tool: string): string {
  const lang = getLocale();
  if (lang === "es") return `Permitir todo ${tool} en esta sesión`;
  if (lang === "ja") return `セッション中は ${tool} をすべて許可`;
  return `Allow all ${tool} for session`;
}

export function longerButtonLabel(open: boolean): string {
  const caret = open ? "▴" : "▾";
  const lang = getLocale();
  if (lang === "es") return `Permitir más tiempo ${caret}`;
  if (lang === "ja") return `期間指定で許可 ${caret}`;
  return `Allow longer ${caret}`;
}

export function longerPresetLabel(tool: string, hours: number, untilMs: number): string {
  const lang = getLocale();
  const dur = durationPhrase(hours, lang);
  const date = formatShortDateMs(untilMs);
  if (lang === "es") return `Permitir todo ${tool} en este hilo durante ${dur} (hasta ${date})`;
  if (lang === "ja") return `このスレッドで ${tool} を ${dur} 許可（${date}まで）`;
  return `Allow all ${tool} in this thread for ${dur} (until ${date})`;
}

export function longerProjectLabel(tool: string, project: string): string {
  const lang = getLocale();
  if (lang === "es") return `Permitir todo ${tool} en ${project} hasta que lo revoque`;
  if (lang === "ja") return `${project} で取り消すまで ${tool} をすべて許可`;
  return `Allow all ${tool} in ${project} until I revoke`;
}

export function resolvedGrantNotice(
  tool: string,
  scope: "until_time" | "this_project",
  hours?: number,
  untilMs?: number,
  project?: string,
): string {
  const lang = getLocale();
  if (scope === "this_project") {
    const proj = project || "this project";
    if (lang === "es") return `Permitido todo ${tool} en ${proj} hasta que lo revoques`;
    if (lang === "ja") return `${proj} で取り消すまで ${tool} をすべて許可しました`;
    return `Allowed all ${tool} in ${proj} until you revoke`;
  }
  const dur = durationPhrase(hours ?? 168, lang);
  const date = untilMs ? formatShortDateMs(untilMs) : "";
  if (lang === "es") return `Permitido todo ${tool} en este hilo durante ${dur} (hasta ${date})`;
  if (lang === "ja") return `このスレッドで ${tool} を ${dur} 許可しました（${date}まで）`;
  return `Allowed all ${tool} in this thread for ${dur} (until ${date})`;
}

export function changeLinkLabel(): string {
  const lang = getLocale();
  if (lang === "es") return "Cambiar";
  if (lang === "ja") return "変更";
  return "Change";
}
