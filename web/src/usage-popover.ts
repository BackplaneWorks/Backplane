// Context & Usage popover matching native/gpui/src/screens/usage.rs:
// Floats above the composer anchored to the token/ctx chip. Draws the hub's
// present/tokstats.rs `usage` payload as-is: context meter, bot turn feeds,
// 4-part turn breakdown bars, 1-2 column totals with interactive 24-turn
// sparkline, unified Models & roles breakdown, single unpriced footnote,
// task budget bar/actions, account row, and Compact / Switch model actions.
import { t, trs } from "./i18n";

export const USAGE_W = 440;
export const USAGE_W_THREE = 468;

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

export interface UsageSparkBar {
  frac?: number;
  tokens?: string;
  model?: string;
  provider?: string;
  age?: string;
  colorIdx?: number;
  tip?: string;
}

export interface UsageTotal {
  title?: string;
  tokens?: string;
  cost?: string;
  sub?: string;
  taskDelta?: string;
  tip?: string;
  spark?: number[];
  sparkBars?: UsageSparkBar[];
  sparkTip?: string;
}

export interface UsageModelRole {
  model?: string;
  provider?: string;
  roles?: string[];
  turns?: number;
  turnsLabel?: string;
  tokens?: string;
  tokensExact?: string;
  cacheHitPct?: number;
  cacheHitLabel?: string;
  cost?: string;
  costExact?: string;
  priced?: boolean;
  share?: number;
  colorIdx?: number;
  roleBreakdownLine?: string;
  tip?: string;
}

export interface UsageModelRolesMore {
  count?: number;
  tokens?: string;
  cost?: string;
  label?: string;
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
  botName?: string;
  model?: string;
  window?: string;
  ctx?: UsageCtx | null;
  ctxNote?: string;
  feeds?: UsageFeed[];
  session?: UsageSessionItem[];
  turns?: UsageTurn[];
  totals?: UsageTotal[];
  modelRoles?: UsageModelRole[];
  modelRolesTitle?: string;
  modelRolesTotal?: string;
  modelRolesMore?: UsageModelRolesMore;
  unpricedNote?: string;
  unpriced?: string[];
  agents?: UsageModelRow[];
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

export type UsageColorTone = "accent" | "input" | "ok" | "queued" | "waiting" | "warn";

const MODEL_PALETTE: UsageColorTone[] = ["accent", "input", "ok", "queued", "waiting", "warn"];

/** Distinct model color tone shared by sparkline bars and Models & roles swatches (matches GPUI `model_color`). */
export function usageModelColor(idx: number): UsageColorTone {
  const safe = Number.isFinite(idx) && idx >= 0 ? Math.floor(idx) : 0;
  return MODEL_PALETTE[safe % MODEL_PALETTE.length];
}

/** Panel width matching GPUI usage.rs `panel_width`: 468px for >=3 legacy columns, 440px otherwise, clamped to viewport - 24px. */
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

/** Sparkline bar height in px: 1px for 0, at least 2px for nonzero values (matches GPUI `spark_bar_height`). */
export function sparkBarHeight(value: number, heightPx: number): number {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(value) ? value : 0));
  if (clamped > 0) return Math.min(Math.max(heightPx, 2), Math.max(2, clamped * heightPx));
  return 1;
}

/** Sparkline bar heights in px (matches GPUI `spark_heights`). */
export function sparkHeights(values: number[], heightPx: number): number[] {
  return values.map((v) => sparkBarHeight(v, heightPx));
}

/** Collapse legacy multi-line `unpriced` arrays into a single compact footnote (capped at 3 names) when `unpricedNote` is absent. */
export function compactUnpricedNote(usage: UsagePayload | null | undefined): string {
  if (!usage) return "";
  if (usage.unpricedNote && usage.unpricedNote.trim()) return usage.unpricedNote.trim();
  const arr = Array.isArray(usage.unpriced)
    ? usage.unpriced
        .map((s) => String(s).replace(/^No cost data for\s+/i, "").trim())
        .filter(Boolean)
    : [];
  if (arr.length === 0) return "";
  if (arr.length === 1) return `1 model has no published rate: ${arr[0]}`;
  if (arr.length <= 3) return `${arr.length} models have no published rate: ${arr.join(", ")}`;
  return `${arr.length} models have no published rate: ${arr.slice(0, 2).join(", ")}, +${arr.length - 2} more`;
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

/** Render ` · `-separated segments on clean stacked lines so there is never a dangling `·` at wrapped widths. */
function appendDotSegments(parent: HTMLElement, text: string): void {
  const segs = text.split(" · ").map((s) => s.trim()).filter(Boolean);
  for (const seg of segs) {
    parent.appendChild(el("div", "bp-usage-sub-line", seg));
  }
}

/** Render unpriced footnote keeping every model ID intact (never breaking mid-ID like `gpt-6.1- / terra`). */
function renderUnpricedFootnote(text: string): HTMLElement {
  const wrap = el("div", "bp-usage-unpriced-note");
  const colon = text.indexOf(":");
  if (colon === -1) {
    wrap.textContent = text;
    return wrap;
  }
  wrap.appendChild(document.createTextNode(`${text.slice(0, colon + 1)} `));
  const ids = text.slice(colon + 1).split(",").map((s) => s.trim()).filter(Boolean);
  ids.forEach((id, i) => {
    wrap.appendChild(el("span", "bp-usage-nowrap", i < ids.length - 1 ? `${id},` : id));
    if (i < ids.length - 1) wrap.appendChild(document.createTextNode(" "));
  });
  return wrap;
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

  // 1. Model + Context meter (hero)
  const topSect = el("div", "bp-usage-sect bp-usage-top");
  const titleRow = el("div", "bp-usage-title-row");
  if (usage.model) {
    titleRow.appendChild(el("span", "bp-usage-model", trs(usage.model)));
  }
  if (usage.window) {
    titleRow.appendChild(el("span", "bp-usage-window", trs(usage.window)));
  }
  titleRow.appendChild(el("span", "bp-usage-spacer"));
  if (usage.botName) {
    titleRow.appendChild(el("span", "bp-usage-bot-badge", usage.botName));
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
      const valWrap = el("div", "bp-usage-feed-val");
      valWrap.appendChild(el("div", "bp-usage-feed-main", trs(f.value ?? "")));
      if (f.sub) valWrap.appendChild(el("div", "bp-usage-feed-sub", trs(f.sub).replace(/back-office/gi, (m) => m.replace("-", "\u2011"))));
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
          el("span", "bp-usage-dim", trs(s.label ?? "")),
          el("span", "bp-usage-session-val", trs(s.value ?? "")),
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
      hdr.appendChild(el("span", "bp-usage-dim", "·"));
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

  // 4. Totals strip (max 2 columns + taskDelta) & full-width interactive 24-turn sparkline
  if (tots.length > 0) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    const strip = el("div", "bp-usage-totals");
    strip.style.gap = `${usageTotalsGap(tots.length)}px`;
    strip.setAttribute("data-testid", "usage-totals");

    tots.forEach((tot, i) => {
      if (i > 0) strip.appendChild(el("div", "bp-usage-vrule"));
      const tile = el("div", "bp-usage-total-col");
      tile.appendChild(head(trs(tot.title ?? "")));

      const valWrap = el("div", "bp-usage-total-vals");
      if (tot.tip) valWrap.title = tot.tip;
      const tokRow = el("div", "bp-usage-total-tok-row");
      tokRow.appendChild(el("span", "bp-usage-total-tok", tot.tokens ?? ""));
      if (tot.tokens) {
        tokRow.appendChild(el("span", "bp-usage-total-unit", trs("tokens")));
      }
      valWrap.appendChild(tokRow);
      if (tot.cost) {
        valWrap.appendChild(el("div", "bp-usage-total-cost", trs(tot.cost)));
      }
      tile.appendChild(valWrap);

      if (tot.sub) {
        const subEl = el("div", "bp-usage-total-sub");
        appendDotSegments(subEl, trs(tot.sub));
        tile.appendChild(subEl);
      }
      if (tot.taskDelta) {
        tile.appendChild(el("div", "bp-usage-total-delta", trs(tot.taskDelta)));
      }
      strip.appendChild(tile);
    });
    sec.appendChild(strip);

    // Full-width interactive 24-turn sparkline
    const first = tots[0];
    const sparkBars = Array.isArray(first?.sparkBars) ? first.sparkBars : [];
    const legacySpark = Array.isArray(first?.spark) ? first.spark : [];
    if (sparkBars.length > 0) {
      const sparkWrap = el("div", "bp-usage-spark-wrap");
      sparkWrap.setAttribute("data-testid", "usage-spark");
      const distinctModels: Array<{ model: string; colorIdx: number }> = [];
      for (const b of sparkBars) {
        if (b.model && !distinctModels.some((x) => x.model === b.model)) {
          distinctModels.push({ model: b.model, colorIdx: b.colorIdx ?? 0 });
        }
      }
      const multiModel = distinctModels.length > 1;

      const sparkHdr = el("div", "bp-usage-spark-hdr");
      sparkHdr.appendChild(head(first.sparkTip ? trs(first.sparkTip) : `Last ${sparkBars.length} turns`));
      const readout = el("span", "bp-usage-spark-readout", "");
      sparkHdr.appendChild(readout);
      sparkWrap.appendChild(sparkHdr);

      const barsRow = el("div", "bp-usage-spark");
      sparkBars.forEach((b, idx) => {
        const frac = Number(b.frac ?? 0);
        const h = sparkBarHeight(frac, 26);
        const tone = multiModel ? usageModelColor(b.colorIdx ?? 0) : "accent";
        const tipText =
          b.tip ||
          [b.tokens, b.model, b.age].filter((x) => Boolean(x && x.trim())).join(" · ");
        const slot = document.createElement("button");
        slot.type = "button";
        slot.className = "bp-usage-spark-slot";
        slot.setAttribute("data-testid", `usage-spark-bar-${idx}`);
        if (tipText) {
          slot.title = tipText;
          slot.setAttribute("aria-label", tipText);
        }
        const barEl = el("span", `bp-usage-spark-bar tone-${tone}${frac <= 0 ? " is-zero" : ""}`);
        barEl.style.height = `${h.toFixed(1)}px`;
        slot.appendChild(barEl);

        const showReadout = () => {
          readout.textContent = tipText;
        };
        slot.addEventListener("mouseenter", showReadout);
        slot.addEventListener("focus", showReadout);
        slot.addEventListener("click", showReadout);
        barsRow.appendChild(slot);
      });
      barsRow.addEventListener("mouseleave", () => {
        readout.textContent = "";
      });
      sparkWrap.appendChild(barsRow);

      if (multiModel) {
        const legend = el("div", "bp-usage-spark-legend");
        for (const dm of distinctModels.slice(0, 4)) {
          const item = el("span", "bp-usage-spark-legend-item");
          item.append(
            el("span", `bp-usage-swatch tone-${usageModelColor(dm.colorIdx)}`),
            el("span", "bp-usage-dim", dm.model),
          );
          legend.appendChild(item);
        }
        sparkWrap.appendChild(legend);
      }
      sec.appendChild(sparkWrap);
    } else if (legacySpark.length > 0) {
      const sparkWrap = el("div", "bp-usage-spark-wrap");
      if (first.sparkTip) sparkWrap.appendChild(head(trs(first.sparkTip)));
      const sparkEl = el("div", "bp-usage-spark");
      if (first.sparkTip) sparkEl.title = first.sparkTip;
      for (const h of sparkHeights(legacySpark, 22)) {
        const slot = el("span", "bp-usage-spark-slot");
        const b = el("span", "bp-usage-spark-bar tone-accent");
        b.style.height = `${h.toFixed(1)}px`;
        slot.appendChild(b);
        sparkEl.appendChild(slot);
      }
      sparkWrap.appendChild(sparkEl);
      sec.appendChild(sparkWrap);
    }

    container.appendChild(sec);
  }

  // 5. Unified "Models & roles" table (top 5 by default with expandable "+N more models" row)
  const modelRoles = Array.isArray(usage.modelRoles) ? usage.modelRoles : [];
  const unpricedNote = compactUnpricedNote(usage);
  if (modelRoles.length > 0) {
    container.appendChild(rule());
    const sec = el("div", "bp-usage-sect");
    sec.setAttribute("data-testid", "usage-model-roles");

    const hdr = el("div", "bp-usage-mr-hdr");
    const hdrTitle = usage.modelRolesTitle ? trs(usage.modelRolesTitle) : trs("Models & roles");
    const hdrRight = usage.modelRolesTotal || trs("TOKENS · COST");
    hdr.append(head(hdrTitle), el("span", "bp-usage-spacer"), el("span", "bp-usage-mr-cols", hdrRight));
    sec.appendChild(hdr);

    const rowsWrap = el("div", "bp-usage-mr-rows");
    let expanded = false;

    const buildRow = (mr: UsageModelRole, i: number): HTMLElement => {
      const row = el("div", "bp-usage-mr-row");
      if (mr.tip) row.title = mr.tip;
      const tone = usageModelColor(mr.colorIdx ?? i);
      const costText = mr.priced === false || !mr.cost ? "—" : mr.cost;

      const top = el("div", "bp-usage-mr-top");
      const idGroup = el("div", "bp-usage-mr-id");
      idGroup.append(
        el("span", `bp-usage-swatch tone-${tone}`),
        el("span", "bp-usage-mr-model", trs(mr.model ?? "")),
      );
      if (mr.provider) {
        idGroup.appendChild(el("span", "bp-usage-mr-provider", mr.provider));
      }
      const nums = el("div", "bp-usage-mr-nums");
      nums.append(
        el("span", "bp-usage-mr-tok", mr.tokens ?? ""),
        el("span", "bp-usage-mr-cost", costText),
      );
      top.append(idGroup, nums);
      row.appendChild(top);

      const roles = Array.isArray(mr.roles) ? mr.roles : [];
      const metaRight = [mr.turnsLabel, mr.cacheHitLabel].filter(Boolean).join(" · ");
      if (roles.length > 0 || metaRight) {
        const sub = el("div", "bp-usage-mr-sub");
        const chips = el("div", "bp-usage-mr-roles");
        for (const r of roles) {
          chips.appendChild(el("span", "bp-usage-role-chip", trs(r)));
        }
        sub.appendChild(chips);
        if (metaRight) {
          sub.appendChild(el("span", "bp-usage-mr-meta", metaRight));
        }
        row.appendChild(sub);
      }
      if (mr.roleBreakdownLine) {
        row.appendChild(el("div", "bp-usage-mr-split", mr.roleBreakdownLine));
      }

      const share = Number(mr.share ?? 0);
      if (share > 0) {
        const barWrap = el("div", "bp-usage-mr-share");
        const fill = el("div", `bp-usage-mr-share-fill tone-${tone}`);
        fill.style.width = `${(Math.max(0.02, Math.min(1, share)) * 100).toFixed(1)}%`;
        barWrap.appendChild(fill);
        row.appendChild(barWrap);
      }
      return row;
    };

    const renderRows = () => {
      rowsWrap.replaceChildren();
      const limit = !expanded && modelRoles.length > 5 ? 5 : modelRoles.length;
      for (let i = 0; i < limit; i++) {
        rowsWrap.appendChild(buildRow(modelRoles[i], i));
      }
      if (modelRoles.length > 5) {
        const hidden = modelRoles.length - 5;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-usage-mr-toggle";
        btn.setAttribute("data-testid", "usage-mr-toggle");
        const label = expanded
          ? trs("Show fewer models")
          : usage.modelRolesMore?.label || `${hidden} more models`;
        btn.append(
          el("span", "bp-usage-mr-toggle-lbl", label),
          el("span", "bp-usage-spacer"),
          el("span", "bp-usage-dim", expanded ? "▴" : "▾"),
        );
        btn.addEventListener("click", () => {
          expanded = !expanded;
          renderRows();
        });
        rowsWrap.appendChild(btn);
      }
    };
    renderRows();
    sec.appendChild(rowsWrap);

    if (unpricedNote) {
      sec.appendChild(renderUnpricedFootnote(trs(unpricedNote)));
    }
    if (usage.lanesNote) {
      sec.appendChild(el("div", "bp-usage-dim-note", trs(usage.lanesNote)));
    }
    container.appendChild(sec);
  } else {
    // Legacy fallback for older hubs without `modelRoles`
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
        if (lane.sub) left.appendChild(el("span", "bp-usage-lane-sub", trs(lane.sub)));
        row.append(
          left,
          el("span", "bp-usage-lane-num", lane.tokens ?? ""),
          el("span", "bp-usage-lane-cost", lane.cost || "—"),
        );
        sec.appendChild(row);
      }
      if (usage.lanesNote) {
        sec.appendChild(el("div", "bp-usage-dim-note", trs(usage.lanesNote)));
      }
      container.appendChild(sec);
    }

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
          el("span", "bp-usage-model-cost", m.cost || "—"),
        );
        sec.appendChild(row);
      }
      container.appendChild(sec);
    }

    if (unpricedNote) {
      container.appendChild(rule());
      const sec = el("div", "bp-usage-sect");
      sec.appendChild(el("div", "bp-usage-unpriced-note", trs(unpricedNote)));
      container.appendChild(sec);
    }
  }

  // 6. Optional per-task spend budget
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

  // 7. Account row + actions + note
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
      acctBtn.appendChild(el("span", "bp-usage-dim", `${trs("Accounts")} ›`));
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
