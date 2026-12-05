// Cloud VM cost-before-creation confirmation card (present/prompts.rs + present/onboard_alwayson.rs).
// Formats `as: "money"` args in the client's locale preserving sub-cent hourly rates ($0.018 not rounded),
// works cleanly when provider/region are omitted, and renders right before the Create button.
import { formatKeyedLine, type KeyedArg } from "./delivery-ladder";
import { getLocale } from "./i18n";

export interface CloudCostAction {
  id: string;
  label_key: string;
}

export interface CloudVmCostCardView {
  plan_id: string;
  plan_name: string;
  label_key: string;
  args: KeyedArg[];
  hourly_cents: number;
  monthly_estimate_cents: number;
  currency: string;
  billed_by?: string;
  requires_confirm: boolean;
  allowed_actions: CloudCostAction[];
  revision?: string;
}

export interface CloudCostCardState {
  summary: string;
  priceLine: string;
  billingLine: string | null;
  buttons: Array<{ id: string; label: string; primary: boolean }>;
}

function splitCostLines(summary: string): { priceLine: string; billingLine: string | null } {
  // the catalog line breaks where the second line starts, in every language: no words are looked for
  const nl = summary.indexOf("\n");
  if (nl >= 0 && summary.slice(nl + 1).trim()) return { priceLine: summary.slice(0, nl).trim(), billingLine: summary.slice(nl + 1).trim() };
  const enIdx = summary.indexOf(", billed by ");
  if (enIdx >= 0) {
    return {
      priceLine: summary.slice(0, enIdx).trim(),
      billingLine: `Billed by ${summary.slice(enIdx + ", billed by ".length).trim()}`,
    };
  }
  const jaIdx = summary.indexOf("。");
  if (jaIdx >= 0 && summary.slice(jaIdx + 1).trim()) {
    return {
      priceLine: summary.slice(0, jaIdx).trim(),
      billingLine: summary.slice(jaIdx + 1).trim(),
    };
  }
  const esIdx = summary.indexOf(", facturado por ");
  if (esIdx >= 0) {
    return {
      priceLine: summary.slice(0, esIdx).trim(),
      billingLine: `Facturado por ${summary.slice(esIdx + ", facturado por ".length).trim()}`,
    };
  }
  return { priceLine: summary, billingLine: null };
}

/** Pure state projection for the Cloud VM cost card before creation. */
export function cloudCostCardState(
  card: CloudVmCostCardView | null | undefined,
  locale = getLocale(),
): CloudCostCardState | null {
  if (!card || !card.label_key) return null;
  const summary = formatKeyedLine(card.label_key, card.args, locale);
  if (!summary) return null;
  const { priceLine, billingLine } = splitCostLines(summary);
  const buttons: Array<{ id: string; label: string; primary: boolean }> = [];
  for (const a of card.allowed_actions || []) {
    const label = formatKeyedLine(a.label_key, [], locale);
    if (label) buttons.push({ id: a.id, label, primary: a.id === "confirm_create" });
  }
  return { summary, priceLine, billingLine, buttons };
}

/** Render the Cloud VM cost-before-creation card. */
export function renderCloudCostCard(
  card: CloudVmCostCardView | null | undefined,
  opts: { onAction?: (actionId: string) => void; showButtons?: boolean } = {},
): HTMLElement | null {
  const st = cloudCostCardState(card);
  if (!st || !card) return null;
  const el = document.createElement("div");
  el.className = "bp-cloud-cost-card";
  el.dataset.testid = "cloud-cost-card";
  el.style.display = "flex";
  el.style.flexDirection = "column";
  el.style.gap = "8px";
  el.style.padding = "10px 12px";
  el.style.border = "1px solid var(--line, #2a2f36)";
  el.style.background = "var(--panel, #16191e)";
  el.style.fontSize = "13px";

  const txt = document.createElement("div");
  txt.dataset.testid = "cloud-cost-summary";
  txt.style.color = "var(--text, #e6ebf2)";
  txt.style.lineHeight = "1.45";
  txt.style.overflowWrap = "anywhere";
  txt.textContent = st.priceLine;
  el.appendChild(txt);

  if (st.billingLine) {
    const bill = document.createElement("div");
    bill.dataset.testid = "cloud-cost-billing";
    bill.style.color = "var(--dim, #a7b0bd)";
    bill.style.fontSize = "12px";
    bill.style.lineHeight = "1.4";
    bill.style.overflowWrap = "anywhere";
    bill.textContent = st.billingLine;
    el.appendChild(bill);
  }

  if (opts.showButtons !== false && st.buttons.length > 0) {
    const bar = document.createElement("div");
    bar.style.display = "flex";
    bar.style.flexWrap = "wrap";
    bar.style.gap = "8px";
    for (const b of st.buttons) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.dataset.testid = `cloud-cost-act-${b.id}`;
      btn.style.padding = "5px 12px";
      btn.style.border = "1px solid var(--line, #2a2f36)";
      btn.style.background = b.primary ? "var(--accent, #3b82f6)" : "var(--raise, #1f242c)";
      btn.style.color = b.primary ? "var(--on-accent, #ffffff)" : "var(--text, #e6ebf2)";
      btn.style.fontWeight = b.primary ? "600" : "400";
      btn.style.fontSize = "12px";
      btn.style.cursor = "pointer";
      btn.textContent = b.label;
      btn.addEventListener("click", () => opts.onAction?.(b.id));
      bar.appendChild(btn);
    }
    el.appendChild(bar);
  }
  return el;
}
