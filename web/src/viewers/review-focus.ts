// Pure Intermediate Review View ("review-view") model & resolver for Web KiCad.
// Resolves LLM/agent ReviewFocus specs (nets, footprints, callouts by {x,y}/{ref}/{net},
// dim_others, ratsnest, legend, auto-zoom bbox) against the live Blood scene items.

import { sanitizeGlyphText, type ReviewCalloutPin } from "./plot2d";

export interface ReviewCalloutSpec {
  x?: number;
  y?: number;
  ref?: string;
  net?: string;
  label: string;
  color?: string;
}

export interface ReviewFocusSpec {
  active?: boolean;
  title?: string;
  nets?: string[];
  footprints?: string[];
  layers?: string[];
  dim_others?: boolean;
  dimOthers?: boolean;
  show_ratsnest?: boolean;
  showRatsnest?: boolean;
  show_pad_nets?: boolean;
  show_courtyards?: boolean;
  show_drc?: boolean;
  focus?: "auto" | "board" | [number, number, number, number];
  callouts?: ReviewCalloutSpec[];
  show_legend?: boolean;
  showLegend?: boolean;
}

export interface ReviewSceneItemLike {
  uuid?: string;
  ref?: string;
  net?: string;
  xNm?: number;
  yNm?: number;
  x0Nm?: number;
  y0Nm?: number;
  x1Nm?: number;
  y1Nm?: number;
}

export interface ReviewLegendEntry {
  kind: "net" | "footprint";
  name: string;
  color: string;
  count: number;
}

export interface ResolvedReviewFocus {
  active: boolean;
  title: string;
  dimOthers: boolean;
  showRatsnest: boolean;
  showLegend: boolean;
  focusedItemIndices: Set<number>;
  callouts: ReviewCalloutPin[];
  legend: ReviewLegendEntry[];
  bboxMm: [number, number, number, number] | null;
}

const REVIEW_PALETTE: ReadonlyArray<string> = [
  "#38bdf8", // sky
  "#f59e0b", // amber
  "#34d399", // emerald
  "#f472b6", // pink
  "#a78bfa", // violet
  "#fb7185", // rose
  "#2dd4bf", // teal
  "#facc15", // yellow
];

function normName(s: string | undefined): string {
  return (s ?? "").trim().toLowerCase();
}

function itemCenterMm(it: ReviewSceneItemLike): [number, number] | null {
  if (typeof it.xNm === "number" && typeof it.yNm === "number") {
    return [it.xNm / 1_000_000, it.yNm / 1_000_000];
  }
  if (
    typeof it.x0Nm === "number" &&
    typeof it.y0Nm === "number" &&
    typeof it.x1Nm === "number" &&
    typeof it.y1Nm === "number"
  ) {
    return [(it.x0Nm + it.x1Nm) / 2_000_000, (it.y0Nm + it.y1Nm) / 2_000_000];
  }
  return null;
}

function itemBoundsMm(it: ReviewSceneItemLike): [number, number, number, number] | null {
  if (
    typeof it.x0Nm === "number" &&
    typeof it.y0Nm === "number" &&
    typeof it.x1Nm === "number" &&
    typeof it.y1Nm === "number"
  ) {
    const x0 = Math.min(it.x0Nm, it.x1Nm) / 1_000_000;
    const y0 = Math.min(it.y0Nm, it.y1Nm) / 1_000_000;
    const x1 = Math.max(it.x0Nm, it.x1Nm) / 1_000_000;
    const y1 = Math.max(it.y0Nm, it.y1Nm) / 1_000_000;
    return [x0, y0, x1, y1];
  }
  const c = itemCenterMm(it);
  if (!c) return null;
  return [c[0] - 1, c[1] - 1, c[0] + 1, c[1] + 1];
}

export function resolveReviewFocus(
  spec: ReviewFocusSpec | null | undefined,
  items: ReadonlyArray<ReviewSceneItemLike>
): ResolvedReviewFocus {
  if (!spec || spec.active === false) {
    return {
      active: false,
      title: "",
      dimOthers: false,
      showRatsnest: false,
      showLegend: false,
      focusedItemIndices: new Set<number>(),
      callouts: [],
      legend: [],
      bboxMm: null,
    };
  }

  const nets = (spec.nets ?? []).map((n) => sanitizeGlyphText(n)).filter(Boolean);
  const footprints = (spec.footprints ?? []).map((f) => sanitizeGlyphText(f)).filter(Boolean);
  const calloutSpecs = Array.isArray(spec.callouts) ? spec.callouts : [];
  const active = nets.length > 0 || footprints.length > 0 || calloutSpecs.length > 0 || Boolean(spec.active);

  const colorByKey = new Map<string, string>();
  let colorIdx = 0;
  const pickColor = (key: string): string => {
    const k = normName(key);
    const existing = colorByKey.get(k);
    if (existing) return existing;
    const c = REVIEW_PALETTE[colorIdx++ % REVIEW_PALETTE.length];
    colorByKey.set(k, c);
    return c;
  };

  const netSet = new Set(nets.map(normName));
  const fpSet = new Set(footprints.map(normName));
  const netCounts = new Map<string, number>();
  const fpCounts = new Map<string, number>();
  const focusedItemIndices = new Set<number>();

  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  const includeBounds = (b: [number, number, number, number] | null) => {
    if (!b) return;
    if (b[0] < minX) minX = b[0];
    if (b[1] < minY) minY = b[1];
    if (b[2] > maxX) maxX = b[2];
    if (b[3] > maxY) maxY = b[3];
  };

  const refCenters = new Map<string, [number, number]>();
  const netCenters = new Map<string, [number, number]>();

  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    const nKey = normName(it.net);
    const rKey = normName(it.ref);
    const c = itemCenterMm(it);
    if (rKey && c && !refCenters.has(rKey)) refCenters.set(rKey, c);
    if (nKey && c && !netCenters.has(nKey)) netCenters.set(nKey, c);

    let matched = false;
    if (nKey && netSet.has(nKey)) {
      matched = true;
      netCounts.set(nKey, (netCounts.get(nKey) ?? 0) + 1);
    }
    if (rKey && fpSet.has(rKey)) {
      matched = true;
      fpCounts.set(rKey, (fpCounts.get(rKey) ?? 0) + 1);
    }
    if (matched) {
      focusedItemIndices.add(i);
      includeBounds(itemBoundsMm(it));
    }
  }

  const legend: ReviewLegendEntry[] = [];
  for (const n of nets) {
    legend.push({ kind: "net", name: n, color: pickColor(`net:${n}`), count: netCounts.get(normName(n)) ?? 0 });
  }
  for (const f of footprints) {
    legend.push({ kind: "footprint", name: f, color: pickColor(`fp:${f}`), count: fpCounts.get(normName(f)) ?? 0 });
  }

  const callouts: ReviewCalloutPin[] = [];
  for (const cs of calloutSpecs) {
    const label = sanitizeGlyphText(cs.label || cs.ref || cs.net || "");
    if (!label) continue;
    let xMm: number | undefined = typeof cs.x === "number" && Number.isFinite(cs.x) ? cs.x : undefined;
    let yMm: number | undefined = typeof cs.y === "number" && Number.isFinite(cs.y) ? cs.y : undefined;
    let color = cs.color || "#38bdf8";

    if ((xMm === undefined || yMm === undefined) && cs.ref) {
      const c = refCenters.get(normName(cs.ref));
      if (c) { xMm = c[0]; yMm = c[1]; }
      color = cs.color || pickColor(`fp:${cs.ref}`);
    }
    if ((xMm === undefined || yMm === undefined) && cs.net) {
      const c = netCenters.get(normName(cs.net));
      if (c) { xMm = c[0]; yMm = c[1]; }
      color = cs.color || pickColor(`net:${cs.net}`);
    }
    if (xMm !== undefined && yMm !== undefined) {
      callouts.push({ xMm, yMm, label, color });
      includeBounds([xMm - 1.5, yMm - 1.5, xMm + 1.5, yMm + 1.5]);
    }
  }

  let bboxMm: [number, number, number, number] | null = null;
  if (Array.isArray(spec.focus) && spec.focus.length === 4 && spec.focus.every((n) => typeof n === "number" && Number.isFinite(n))) {
    bboxMm = [spec.focus[0], spec.focus[1], spec.focus[2], spec.focus[3]];
  } else if (spec.focus !== "board" && Number.isFinite(minX) && Number.isFinite(maxX)) {
    const padX = Math.max(3, (maxX - minX) * 0.18);
    const padY = Math.max(3, (maxY - minY) * 0.18);
    bboxMm = [minX - padX, minY - padY, maxX + padX, maxY + padY];
  }

  return {
    active,
    title: sanitizeGlyphText(spec.title || "Review Focus"),
    dimOthers: spec.dim_others ?? spec.dimOthers ?? true,
    showRatsnest: spec.show_ratsnest ?? spec.showRatsnest ?? false,
    showLegend: spec.show_legend ?? spec.showLegend ?? true,
    focusedItemIndices,
    callouts,
    legend,
    bboxMm,
  };
}

export function drawReviewCallouts(
  callouts: ReadonlyArray<ReviewCalloutPin>,
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  scale: number,
  halfW: number,
  halfH: number,
  canvasW: number,
  light: boolean
): void {
  if (callouts.length === 0) return;
  ctx.save();
  ctx.font = "600 11px ui-monospace, SFMono-Regular, Menlo, monospace";
  for (const c of callouts) {
    const sx = (c.xMm * 1000 - cx) * scale + halfW;
    const sy = (c.yMm * 1000 - cy) * scale + halfH;
    const txt = sanitizeGlyphText(c.label);
    if (!txt) continue;
    ctx.fillStyle = c.color;
    ctx.beginPath();
    ctx.arc(sx, sy, 4.5, 0, Math.PI * 2);
    ctx.fill();
    ctx.strokeStyle = "#0b0e12";
    ctx.lineWidth = 1.4;
    ctx.stroke();

    const tw = ctx.measureText(txt).width;
    const padX = 6;
    const boxW = tw + padX * 2;
    const boxH = 20;
    let bx = sx + 12;
    const by = sy - 26;
    if (bx + boxW > canvasW - 6) bx = sx - 12 - boxW;
    ctx.strokeStyle = c.color;
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    ctx.moveTo(sx, sy);
    ctx.lineTo(bx < sx ? bx + boxW : bx, by + boxH / 2);
    ctx.stroke();

    ctx.fillStyle = light ? "rgba(250,250,252,0.95)" : "rgba(17,22,29,0.94)";
    ctx.fillRect(bx, by, boxW, boxH);
    ctx.strokeRect(bx, by, boxW, boxH);
    ctx.fillStyle = light ? "#11161d" : "#eef2f6";
    ctx.textBaseline = "middle";
    ctx.fillText(txt, bx + padX, by + boxH / 2);
  }
  ctx.restore();
}
