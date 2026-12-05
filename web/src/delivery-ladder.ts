// Delivery ladder projection renderer for outgoing-message rows (present/delivery.rs + net/farsend.rs).
// Pure state decoder (`deliveryLadderState`) + DOM renderer (`renderDeliveryLadder`), using the client's
// i18n catalog (`en`/`es`/`ja`) and never rendering raw keys, braces, or IDs.
import { getLocale, t } from "./i18n";

export interface KeyedArg {
  k: string;
  v: string | number;
  as?: "time" | "datetime" | "money" | string;
  currency?: string;
}

export interface DeliveryAction {
  id: string;
  label_key: string;
}

export interface DeliveryView {
  message_id?: string;
  state: string;
  label_key: string;
  reason_code?: string;
  args: KeyedArg[];
  tone?: "neutral" | "attention" | string;
  allowed_actions?: DeliveryAction[];
  revision?: string;
}

export interface DeliveryButtonState {
  id: string;
  label: string;
}

export interface DeliveryLadderState {
  text: string;
  attention: boolean;
  state: string;
  buttons: DeliveryButtonState[];
}

/** Format a unix timestamp (seconds or milliseconds) as local HH:MM. */
export function formatClockTime(raw: number): string {
  const ms = raw < 1e11 ? raw * 1000 : raw;
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

/** Format a money value given in cents (possibly fractional, e.g. 1.8 -> $0.018) in the client's locale.
 *  Sub-cent amounts preserve 3 decimal places so $0.018 is never rounded to $0.02. */
export function formatMoneyCents(cents: number, currency = "USD", locale = getLocale()): string {
  const dollars = cents / 100;
  const isSubCent = Math.abs(cents - Math.round(cents)) > 1e-6;
  const digits = isSubCent ? 3 : 2;
  try {
    return new Intl.NumberFormat(locale, {
      style: "currency",
      currency: currency || "USD",
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    }).format(dollars);
  } catch {
    const sym = currency === "USD" ? "$" : currency === "EUR" ? "€" : currency === "JPY" ? "¥" : `${currency} `;
    return `${sym}${dollars.toFixed(digits)}`;
  }
}

/** Build interpolation vars from `[{k, v, as?, currency?}]`. */
export function keyedArgsToVars(args: KeyedArg[] | undefined, locale = getLocale()): Record<string, string | number> {
  const vars: Record<string, string | number> = {};
  for (const a of args || []) {
    if (a.as === "time" && typeof a.v === "number") {
      vars[a.k] = formatClockTime(a.v);
    } else if (a.as === "money" && typeof a.v === "number") {
      vars[a.k] = formatMoneyCents(a.v, a.currency || "USD", locale);
    } else if (a.k === "memory" && typeof a.v === "string" && /^\d+(\.\d+)?$/.test(a.v.trim())) {
      vars[a.k] = `${a.v.trim()} GB`;
    } else {
      vars[a.k] = a.v;
    }
  }
  return vars;
}

/** Resolve `{label_key, args}` against the client's catalog. Returns null for an unknown key
 *  or a line left with an unfilled `{placeholder}` (never draws a raw key or brace on screen). */
export function formatKeyedLine(
  labelKey: string | undefined,
  args?: KeyedArg[],
  locale = getLocale(),
): string | null {
  if (!labelKey) return null;
  const text = t(labelKey, "", keyedArgsToVars(args, locale)).replace(/\\n/g, "\n");
  if (!text || text === labelKey || /\{[a-zA-Z0-9_.-]+\}/.test(text)) return null;
  return text;
}

/** Pure presentation state for a delivery ladder badge + action buttons. */
export function deliveryLadderState(d: DeliveryView | null | undefined): DeliveryLadderState | null {
  if (!d || !d.label_key) return null;
  const text = formatKeyedLine(d.label_key, d.args);
  if (!text) return null;
  const buttons: DeliveryButtonState[] = [];
  for (const act of d.allowed_actions || []) {
    // "wait" is not an action button (the message is already waiting).
    if (!act.id || act.id === "wait") continue;
    const label = formatKeyedLine(act.label_key);
    if (label) buttons.push({ id: act.id, label });
  }
  return {
    text,
    attention: d.tone === "attention",
    state: d.state,
    buttons,
  };
}

/** Render a delivery ladder strip element matching Backplane's square-corner panel chrome.
 *  When `opts.inline` is true (mounted as the status subtitle inside a queue row that already
 *  provides Edit/Remove), omits the outer box and duplicate edit/remove/cancel buttons. */
export function renderDeliveryLadder(
  d: DeliveryView | null | undefined,
  onAction?: (actionId: string, messageId: string) => void,
  opts?: { inline?: boolean },
): HTMLElement | null {
  const st = deliveryLadderState(d);
  if (!st || !d) return null;
  const inline = Boolean(opts?.inline);
  const el = document.createElement("div");
  el.className = `bp-delivery-ladder${st.attention ? " is-attention" : ""}${inline ? " is-inline" : ""}`;
  el.dataset.testid = "delivery-ladder";
  el.dataset.state = st.state;
  el.style.display = "flex";
  el.style.flexWrap = "wrap";
  el.style.alignItems = "center";
  el.style.gap = "6px 10px";
  if (inline) {
    el.style.padding = "0 10px 6px 10px";
  } else {
    el.style.padding = "5px 8px";
    el.style.border = `1px solid ${st.attention ? "var(--bad, #c94a4a)" : "var(--line, #2a2f36)"}`;
    el.style.background = "var(--panel, #16191e)";
  }
  el.style.fontSize = "12px";
  el.style.lineHeight = "1.35";

  const txt = document.createElement("span");
  txt.className = "bp-delivery-text";
  txt.dataset.testid = "delivery-text";
  txt.style.flex = "1 1 180px";
  txt.style.minWidth = "0";
  txt.style.overflowWrap = "anywhere";
  txt.style.color = st.attention ? "var(--bad, #e06c6c)" : "var(--dim, #a7b0bd)";
  txt.textContent = st.text;
  el.appendChild(txt);

  const buttons = inline
    ? st.buttons.filter((b) => b.id !== "edit" && b.id !== "remove" && b.id !== "cancel")
    : st.buttons;

  if (buttons.length > 0) {
    const actions = document.createElement("div");
    actions.className = "bp-delivery-actions";
    actions.style.display = "flex";
    actions.style.flexWrap = "wrap";
    actions.style.gap = "6px";
    for (const b of buttons) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-delivery-btn";
      btn.dataset.testid = `delivery-act-${b.id}`;
      btn.style.padding = "2px 8px";
      btn.style.border = "1px solid var(--line, #2a2f36)";
      btn.style.background = "var(--raise, #1f242c)";
      btn.style.color = "var(--text, #e6ebf2)";
      btn.style.fontSize = "11px";
      btn.style.cursor = "pointer";
      btn.textContent = b.label;
      btn.addEventListener("click", () => onAction?.(b.id, d.message_id || ""));
      actions.appendChild(btn);
    }
    el.appendChild(actions);
  }
  return el;
}
