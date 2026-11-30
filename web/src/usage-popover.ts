// Context & token-cost usage popover matching native/gpui/src/screens/usage.rs:
// Floats above the composer anchored to the token/ctx chip. Draws the hub's
// present/tokstats.rs `usage` payload as-is: context meter, bot turn feeds,
// 4-part turn breakdown bars, non-overlapping 1-3 column totals with B/T
// scaling & sparkline, side lanes, session models, task budget bar/actions,
// account row, and Compact / Switch model / Accounts actions.
import { t, trs } from "./i18n";

export const USAGE_W = 404;
export const USAGE_W_THREE = 456;

export interface UsageCtx {
  big?: string;
  line?: string;
  room?: string;
  hint?: string;
  tip?: string;
  tone?: string;
  frac?: number;
}

export interface UsageFeed {
  label?: string;
  value?: string;
  sub?: string;
  meter?: string;
  tip?: string;
  frac?: number;
}

export interface UsageSessionItem {
  label?: string;
  value?: string;
  tip?: string;
}

export interface UsageTurnPart {
  key?: string;
  label?: string;
  short?: string;
  exact?: string;
  frac?: number;
}

export interface UsageTurn {
  title?: string;
  live?: boolean;
  total?: string;
  totalTip?: string;
  cost?: string;
  costTip?: string;
  meta?: string;
  parts?: UsageTurnPart[];
}

export interface UsageTotal {
  title?: string;
  tokens?: string;
  cost?: string;
  sub?: string;
  tip?: string;
  spark?: number[];
  sparkTip?: string;
}

export interface UsageLane {
  name?: string;
  sub?: string;
  account?: string;
  tokens?: string;
  cost?: string;
  tip?: string;
}

export interface UsageModelRow {
  name?: string;
  tokens?: string;
  cost?: string;
  tip?: string;
}

export interface UsageBudgetButton {
  label: string;
  action: string;
  value?: string;
}

export interface UsageBudget {
  limit?: string;
  spent?: string;
  frac?: number;
  reached?: boolean;
  buttons?: UsageBudgetButton[];
}

export interface UsageAction {
  id: string;
  label: string;
  tip?: string;
}

export interface UsagePayload {
  kind?: string;
  model?: string;
  window?: string;
  ctx?: UsageCtx | null;
  ctxNote?: string;
  feeds?: UsageFeed[];
  session?: UsageSessionItem[];
  turns?: UsageTurn[];
  totals?: UsageTotal[];
  lanes?: UsageLane[];
  lanesNote?: string;
  models?: UsageModelRow[];
  budget?: UsageBudget | null;
  actions?: UsageAction[];
  note?: string;
}

export interface UsageCombo {
  account?: string;
  left?: number;
  tone?: string;
}

export type UsageActId = "compact" | "model" | "accounts";

export interface UsagePopoverCallbacks {
  onAction: (act: UsageActId) => void;
  onBudgetAction: (action: string, value: string) => void;
  onClose?: () => void;
}

/** Panel width matching GPUI usage.rs `panel_width`: 456px for >=3 total columns, 404px otherwise, clamped to viewport - 24px. */
export function usagePanelWidth(totalsCount: number, viewportW: number): number {
  const base = totalsCount >= 3 ? USAGE_W_THREE : USAGE_W;
  return Math.max(0, Math.min(base, viewportW - 24));
}

/** Horizontal gap between total columns matching GPUI usage.rs `totals_gap`. */
export function usageTotalsGap(totalsCount: number): number {
  return totalsCount >= 3 ? 10 : 14;
}

/** Bar/swatch CSS tone class for the 4 parts of a turn (matches GPUI `part_color`). */
export function usagePartTone(key?: string): "input" | "accent" | "queued" | "ok" {
  switch (key) {
    case "input":
      return "input";
    case "cread":
      return "accent";
    case "cwrite":
      return "queued";
    default:
      return "ok";
  }
}

/** Meter tone class (matches GPUI `tone_color`). */
export function usageMeterTone(tone?: string): "bad" | "warn" | "accent" {
  if (tone === "bad") return "bad";
  if (tone === "warn") return "warn";
  return "accent";
}

/** Sparkline bar heights in px, clamped to [1, h] so quiet turns remain visible (matches GPUI `spark_heights`). */
export function sparkHeights(values: number[], heightPx: number): number[] {
  return values.map((v) => {
    const clamped = Math.max(0, Math.min(1, Number.isFinite(v) ? v : 0));
    return Math.max(1, clamped * heightPx);
  });
}

export function usageActOf(id?: string): UsageActId | null {
  if (id === "compact" || id === "model" || id === "accounts") return id;
  return null;
}

function el(tag: string, className?: string, text?: string): HTMLElement {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function rule(): HTMLElement {
  return el("div", "bp-usage-rule");
}

function head(text: string): HTMLElement {
  return el("div", "bp-usage-head", text.toUpperCase());
}

/** Renders the usage popover contents into `container`. */
export function renderUsagePopover(
  container: HTMLElement,
  usage: UsagePayload | null | undefined,
  combo: UsageCombo | null | undefined,
  cb: UsagePopoverCallbacks,
  viewportW = typeof window !== "undefined" ? window.innerWidth : 1280,
): void {
  container.replaceChildren();
  const tots = Array.isArray(usage?.totals) ? usage.totals : [];
  const width = usagePanelWidth(tots.length, viewportW);
  container.style.width = `${width}px`;
  container.setAttribute("data-totals-cols", String(tots.length));

  if (!usage || typeof usage !== "object") {
    const empty = el("div", "bp-usage-sect bp-usage-empty", t("web.usage.empty", "No usage data yet."));
    container.appendChild(empty);
    return;
  }

  // 1. Model + Context meter
  const topSect = el("div", "bp-usage-sect bp-usage-top");
  const titleRow = el("div", "bp-usage-title-row");
  if (usage.model) {
    titleRow.appendChild(el("span", "bp-usage-model", trs(usage.model)));
  }
  if (usage.window) {
    titleRow.appendChild(el("span", "bp-usage-window", trs(usage.window)));
  }
  titleRow.appendChild(el("span", "bp-usage-spacer"));
  if (usage.kind === "bot") {
    titleRow.appendChild(el("span", "bp-usage-bot-badge", trs("Bot chat")));
  }
  topSect.appendChild(titleRow);

  if (usage.ctx && typeof usage.ctx === "object") {
    const ctx = usage.ctx;
    const tone = usageMeterTone(ctx.tone);
    const frac = Math.max(0, Math.min(1, Number(ctx.frac ?? 0)));
    const ctxBox = el("div", "bp-usage-ctx");
    ctxBox.setAttribute("data-testid", "usage-ctx");
    if (ctx.tip) ctxBox.title = ctx.tip;

    const metrics = el("div", "bp-usage-ctx-metrics");
    metrics.appendChild(el("span", `bp-usage-ctx-big tone-${tone}`, ctx.big ?? ""));
    if (ctx.line) metrics.appendChild(el("span", "bp-usage-ctx-line", trs(ctx.line)));
    metrics.appendChild(el("span", "bp-usage-spacer"));
    if (ctx.room) metrics.appendChild(el("span", "bp-usage-ctx-room", trs(ctx.room)));
    ctxBox.appendChild(metrics);

    const bar = el("div", "bp-usage-bar");
    const fill = el("div", `bp-usage-bar-fill tone-${tone}`);
    fill.style.width = `${(frac * 100).toFixed(2)}%`;
    bar.appendChild(fill);
    ctxBox.appendChild(bar);

    if (ctx.hint) {
      ctxBox.appendChild(el("div", "bp-usage-ctx-hint", trs(ctx.hint)));
    }
    topSect.appendChild(ctxBox);
  } else if (usage.ctxNote) {
    topSect.appendChild(el("div", "bp-usage-ctx-note", trs(usage.ctxNote)));
  }
  container.appendChild(topSect);

  // 2. Bot turn feeds & session metadata
  const feeds = Array.isArray(usage.feeds) ? usage.feeds : [];
  const session = Array.isArray(usage.session) ? usage.session : [];
  if (feeds.length > 0 || session.length > 0) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    sec.appendChild(head(trs("Each turn starts with")));
    for (const f of feeds) {
      const row = el("div", "bp-usage-feed-row");
      if (f.tip) row.title = f.tip;
      row.appendChild(el("span", "bp-usage-feed-lbl", trs(f.label ?? "")));
      const valWrap = el("span", "bp-usage-feed-val");
      valWrap.appendChild(el("span", "bp-usage-feed-main", trs(f.value ?? "")));
      if (f.sub) valWrap.appendChild(el("span", "bp-usage-feed-sub", ` · ${trs(f.sub)}`));
      row.appendChild(valWrap);
      if (f.meter) row.appendChild(el("span", "bp-usage-feed-meter", f.meter));
      if (typeof f.frac === "number" && Number.isFinite(f.frac)) {
        const mini = el("span", "bp-usage-mini-bar");
        const mfill = el("span", "bp-usage-mini-fill");
        mfill.style.width = `${(Math.max(0.02, Math.min(1, f.frac)) * 100).toFixed(1)}%`;
        mini.appendChild(mfill);
        row.appendChild(mini);
      }
      sec.appendChild(row);
    }
    if (session.length > 0) {
      const srow = el("div", "bp-usage-session-row");
      for (const s of session) {
        const chip = el("span", "bp-usage-session-chip");
        if (s.tip) chip.title = s.tip;
        chip.append(
          el("span", "bp-usage-faint", trs(s.label ?? "")),
          el("span", "bp-usage-dim", trs(s.value ?? "")),
        );
        srow.appendChild(chip);
      }
      sec.appendChild(srow);
    }
    container.appendChild(sec);
  }

  // 3. Turns (4-part stacked bar + 2-column legend)
  const turns = Array.isArray(usage.turns) ? usage.turns : [];
  for (const turn of turns) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    const hdr = el("div", "bp-usage-turn-hdr");
    if (turn.live) hdr.appendChild(el("span", "bp-usage-live-dot"));
    hdr.appendChild(head(trs(turn.title ?? "")));
    hdr.appendChild(el("span", "bp-usage-spacer"));
    const totEl = el("span", "bp-usage-turn-num", turn.total ?? "");
    if (turn.totalTip) totEl.title = turn.totalTip;
    hdr.appendChild(totEl);
    if (turn.cost) {
      hdr.appendChild(el("span", "bp-usage-faint", "·"));
      const costEl = el("span", "bp-usage-turn-num", turn.cost);
      if (turn.costTip) costEl.title = turn.costTip;
      hdr.appendChild(costEl);
    }
    sec.appendChild(hdr);

    const parts = Array.isArray(turn.parts) ? turn.parts : [];
    if (parts.length > 0) {
      const bar = el("div", "bp-usage-bar bp-usage-bar-split");
      for (const p of parts) {
        const frac = Number(p.frac ?? 0);
        if (frac <= 0) continue;
        const seg = el("div", `bp-usage-bar-seg tone-${usagePartTone(p.key)}`);
        seg.style.width = `${(frac * 100).toFixed(2)}%`;
        bar.appendChild(seg);
      }
      sec.appendChild(bar);

      const legend = el("div", "bp-usage-parts");
      for (const p of parts) {
        const item = el("div", "bp-usage-part");
        if (p.exact) item.title = p.exact;
        item.append(
          el("span", `bp-usage-swatch tone-${usagePartTone(p.key)}`),
          el("span", "bp-usage-part-lbl", trs(p.label ?? "")),
          el("span", "bp-usage-part-val", p.short ?? ""),
        );
        legend.appendChild(item);
      }
      sec.appendChild(legend);
    }
    if (turn.meta) {
      sec.appendChild(el("div", "bp-usage-turn-meta", trs(turn.meta)));
    }
    container.appendChild(sec);
  }

  // 4. Totals strip (1–3 non-overlapping columns with B/T scaling + sparkline)
  if (tots.length > 0) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    const strip = el("div", "bp-usage-totals");
    strip.style.gap = `${usageTotalsGap(tots.length)}px`;
    strip.setAttribute("data-testid", "usage-totals");

    tots.forEach((tot, i) => {
      if (i > 0) strip.appendChild(el("div", "bp-usage-vrule"));
      const tile = el("div", "bp-usage-total-col");
      tile.appendChild(el("div", "bp-usage-head bp-usage-trunc", trs(tot.title ?? "").toUpperCase()));

      const valWrap = el("div", "bp-usage-total-vals");
      if (tot.tip) valWrap.title = tot.tip;
      const tokRow = el("div", "bp-usage-total-tok-row");
      tokRow.appendChild(el("span", "bp-usage-total-tok", tot.tokens ?? ""));
      if (tot.tokens) {
        tokRow.appendChild(el("span", "bp-usage-total-unit", trs("tokens")));
      }
      valWrap.appendChild(tokRow);
      if (tot.cost) {
        valWrap.appendChild(el("div", "bp-usage-total-cost", tot.cost));
      }
      tile.appendChild(valWrap);

      if (tot.sub) {
        tile.appendChild(el("div", "bp-usage-total-sub", trs(tot.sub)));
      }
      if (Array.isArray(tot.spark) && tot.spark.length > 0) {
        const sparkEl = el("div", "bp-usage-spark");
        if (tot.sparkTip) sparkEl.title = tot.sparkTip;
        for (const h of sparkHeights(tot.spark, 18)) {
          const b = el("span", "bp-usage-spark-bar");
          b.style.height = `${h.toFixed(1)}px`;
          sparkEl.appendChild(b);
        }
        tile.appendChild(sparkEl);
      }
      strip.appendChild(tile);
    });
    sec.appendChild(strip);
    container.appendChild(sec);
  }

  // 5. Side lanes today (bots)
  const lanes = Array.isArray(usage.lanes) ? usage.lanes : [];
  if (lanes.length > 0 || usage.lanesNote) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    sec.appendChild(head(trs("Side lanes today")));
    for (const lane of lanes) {
      const row = el("div", "bp-usage-lane-row");
      if (lane.tip) row.title = lane.tip;
      const left = el("div", "bp-usage-lane-left");
      left.appendChild(el("span", "bp-usage-lane-name", trs(lane.name ?? "")));
      const subText = `${trs(lane.sub ?? "")}${lane.account ? ` · ${lane.account}` : ""}`;
      if (subText.trim()) left.appendChild(el("span", "bp-usage-lane-sub", subText));
      row.append(
        left,
        el("span", "bp-usage-lane-num", lane.tokens ?? ""),
        el("span", "bp-usage-lane-cost", lane.cost ?? ""),
      );
      sec.appendChild(row);
    }
    if (usage.lanesNote) {
      sec.appendChild(el("div", "bp-usage-faint-note", trs(usage.lanesNote)));
    }
    container.appendChild(sec);
  }

  // 6. This session by model
  const models = Array.isArray(usage.models) ? usage.models : [];
  if (models.length > 0) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    sec.appendChild(head(trs("This session by model")));
    for (const m of models) {
      const row = el("div", "bp-usage-model-row");
      if (m.tip) row.title = m.tip;
      row.append(
        el("span", "bp-usage-model-name", trs(m.name ?? "")),
        el("span", "bp-usage-model-tok", m.tokens ?? ""),
        el("span", "bp-usage-model-cost", m.cost ?? ""),
      );
      sec.appendChild(row);
    }
    container.appendChild(sec);
  }

  // 7. Optional per-task spend budget
  if (usage.budget && typeof usage.budget === "object") {
    const b = usage.budget;
    const lim = b.limit ?? "";
    const spent = b.spent ?? "";
    const reached = b.reached === true;
    const frac = Math.max(0, Math.min(1, Number(b.frac ?? 0)));

    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    sec.setAttribute("data-testid", "usage-budget");
    const hdr = el("div", "bp-usage-turn-hdr");
    hdr.append(
      head(trs("Task budget")),
      el("span", "bp-usage-spacer"),
      el("span", `bp-usage-budget-amt${reached ? " tone-warn" : ""}`, `${spent} / ${trs(lim)}`),
    );
    sec.appendChild(hdr);

    if (lim !== "Unlimited") {
      const bar = el("div", "bp-usage-bar bp-usage-bar-sm");
      const fill = el("div", `bp-usage-bar-fill tone-${reached ? "warn" : "accent"}`);
      fill.style.width = `${(frac * 100).toFixed(2)}%`;
      bar.appendChild(fill);
      sec.appendChild(bar);
    }

    const btns = Array.isArray(b.buttons) ? b.buttons : [];
    if (btns.length > 0) {
      const actRow = el("div", "bp-usage-act-row");
      for (const btnSpec of btns) {
        if (!btnSpec?.label || !btnSpec?.action) continue;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-usage-btn";
        btn.textContent = trs(btnSpec.label);
        btn.addEventListener("click", () => {
          cb.onClose?.();
          cb.onBudgetAction(btnSpec.action, btnSpec.value ?? "");
        });
        actRow.appendChild(btn);
      }
      sec.appendChild(actRow);
    }
    container.appendChild(sec);
  }

  // 8. Account row + actions + note
  const actions = (Array.isArray(usage.actions) ? usage.actions : []).filter((a) => usageActOf(a?.id) !== null);
  const acct = combo?.account ?? "";
  if (acct || actions.length > 0 || usage.note) {
    container.appendChild(rule());
    const foot = el("div", "bp-usage-sect bp-usage-foot");
    if (acct) {
      const acctBtn = document.createElement("button");
      acctBtn.type = "button";
      acctBtn.className = "bp-usage-acct-row";
      acctBtn.setAttribute("data-testid", "usage-account");
      acctBtn.title = trs("Accounts in Settings");
      acctBtn.appendChild(el("span", "bp-usage-acct-name", acct));
      if (typeof combo?.left === "number" && Number.isFinite(combo.left)) {
        const tone = combo.tone && combo.tone !== "text" ? `tone-${combo.tone}` : "bp-usage-dim";
        acctBtn.appendChild(
          el("span", `bp-usage-acct-left ${tone}`, t("gpui.combo.left", "{pct}% left", { pct: Math.round(combo.left) })),
        );
      }
      acctBtn.appendChild(el("span", "bp-usage-spacer"));
      acctBtn.appendChild(el("span", "bp-usage-faint", `${trs("Accounts")} ›`));
      acctBtn.addEventListener("click", () => {
        cb.onClose?.();
        cb.onAction("accounts");
      });
      foot.appendChild(acctBtn);
    }

    if (actions.length > 0) {
      const actRow = el("div", "bp-usage-act-row");
      for (const a of actions) {
        const actId = usageActOf(a.id);
        if (!actId) continue;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-usage-btn";
        btn.setAttribute("data-testid", `usage-act-${actId}`);
        btn.textContent = trs(a.label);
        if (a.tip) btn.title = a.tip;
        btn.addEventListener("click", () => {
          cb.onClose?.();
          cb.onAction(actId);
        });
        actRow.appendChild(btn);
      }
      foot.appendChild(actRow);
    }
    container.appendChild(foot);

    if (usage.note) {
      container.appendChild(el("div", "bp-usage-foot-note", trs(usage.note)));
    }
  }
}
