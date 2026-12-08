// Pure Management Strip model (BOM | Checks | Lifecycle | Plan | Fab):
// Matches mobile/android DataMgmt.kt and native/gpui/src/screens/mgmt*.rs.
// All tab order, badges, counts, and rows come from the hub's `mgmt.*` and `kicad.checks.*`
// info frames; this module only formats and filters what the hub sends.

export interface MgmtPanelTab {
  id: string;
  label: string;
}

export interface MgmtBadge {
  text: string;
  tone: "warn" | "bad";
}

export interface MgmtStateInfo {
  project?: string;
  open?: string;
  side?: string;
  size?: number;
  panels?: MgmtPanelTab[];
}

export interface BomStock {
  status?: string;
  stock?: number;
  need?: number;
  price?: number;
  class?: string;
  fab?: string;
}

export interface BomLine {
  id: string;
  refs?: string[];
  qty?: number;
  value?: string;
  footprint?: string;
  mpn?: string;
  mfr?: string;
  fab?: string;
  dnp?: boolean;
  key?: string;
  stock?: BomStock;
}

export interface BomAlternative {
  fab?: string;
  model?: string;
  mfr?: string;
  stock?: number;
  class?: string;
  price?: number;
  package?: string;
}

export interface BomInfo {
  badge?: { n?: number; tone?: string };
  source?: string;
  parts?: number;
  missing_mpn?: number;
  dnp?: number;
  more?: number;
  priced?: number;
  lookups?: number;
  checking?: number;
  cost?: number;
  paused?: boolean;
  stock_note?: string;
  lines?: BomLine[];
}

export interface CheckRow {
  id: string;
  source?: string;
  severity?: string;
  rule?: string;
  title?: string;
  names?: string;
  doc?: string;
}

export interface CheckGroup {
  source: string;
  severity: string;
  rule: string;
  n: number;
  rows?: CheckRow[];
}

export interface ChecksInfo {
  badge?: { n?: number; tone?: string };
  total?: number;
  sources?: Record<string, { label?: string; state?: string; judged?: boolean }>;
  groups?: CheckGroup[];
}

export interface LifePart {
  key: string;
  id?: string;
  refs?: string[];
  mpn?: string;
  lifecycle?: string;
  stock?: number;
  price?: number;
  n?: number;
}

export interface LifeInfo {
  badge?: { n?: number; tone?: string };
  counts?: { active?: number; nrnd?: number; eol?: number; unknown?: number };
  unchecked?: number;
  samples?: number;
  since?: number;
  bom?: { cost?: Array<[number, number]>; instock?: Array<[number, number]>; lines?: number };
  parts?: LifePart[];
}

export interface PlanGuideActiveItem {
  id?: string;
  name?: string;
  layer?: string;
  routed?: number;
  total?: number;
  step?: number;
  steps?: number;
  why?: string;
}

export interface PlanGuideBlockerItem {
  id?: string;
  name?: string;
  layer?: string;
  state?: string;
  problem_text?: string;
}

export interface PlanGuide {
  stage: number;
  phase: string;
  actor: string;
  actor_label?: string;
  badge_label?: string;
  badge_tone?: string;
  headline: string;
  detail: string;
  primary_action: string;
  primary_label: string;
  primary_hint?: string;
  mode_note?: string;
  active_item?: PlanGuideActiveItem | null;
  blocker_item?: PlanGuideBlockerItem | null;
}

export interface PlanItem {
  id: string;
  name?: string;
  kind?: string;
  state?: string;
  state_label?: string;
  why?: string;
  net_names?: string[];
  notes?: string[];
  can_approve?: boolean;
  can_reject?: boolean;
  color?: string;
  locked?: boolean;
  nets?: number;
  reference?: string;
  routed?: number;
  total?: number;
  width?: number | null;
  impedance?: string | null;
  problems?: number;
  problem_text?: string;
  edited?: boolean;
  order?: number;
  priority?: number;
  from?: string[];
  to?: string[];
}

export interface PlanPartBox {
  r: string;
  s: "F" | "B" | string;
  b: [number, number, number, number];
  o: boolean;
}

export interface PlanCopperLayer {
  layer: string;
  index: number;
  role: string;
  alias?: string;
  title?: string;
  subtitle?: string;
}

export interface PlanBoardGeom {
  bbox: [number, number, number, number];
  outline: Array<Array<[number, number]>>;
  parts: PlanPartBox[];
}

export interface PlanBand {
  id: string;
  layer: string;
  width?: number;
  path?: Array<[number, number]>;
  state?: string;
  color?: string;
  nets?: number;
  net_names?: string[];
  vias?: Array<[number, number]>;
  name?: string;
  group?: string;
  locked?: boolean;
  edited?: boolean;
  order?: number;
  from?: string[];
  to?: string[];
  impedance?: string | null;
  guides?: Array<[number, number, number, number]>;
  problem_text?: string;
}

export interface PlanRegion {
  id: string;
  layer: string;
  net?: string;
  rail?: string;
  area_mm2?: number;
  outline?: Array<[number, number]>;
  holes?: Array<Array<[number, number]>>;
  state?: string;
  color?: string;
  locked?: boolean;
  edited?: boolean;
  reference?: string;
  priority?: number;
  problem_text?: string;
}

export interface PlanPlacement {
  id: string;
  name?: string;
  color?: string;
  parts?: string[];
  bounds?: [number, number, number, number];
  locked?: boolean;
  state?: string;
  note?: string;
}

export interface PlanLayer {
  layer: string;
  index?: number;
  title?: string;
  subtitle?: string;
  role?: string;
  stackup?: string;
  status?: string;
  done?: number;
  approved?: number;
  total?: number;
  items?: PlanItem[];
}

export interface PlanInfo {
  badge?: { n?: number; tone?: string };
  on?: boolean;
  empty?: boolean;
  live?: boolean;
  routing?: boolean;
  revision?: number;
  total?: number;
  awaiting?: number;
  approved?: number;
  blocked?: number;
  done?: number;
  routed?: number;
  verified?: number;
  rejected?: number;
  status?: string;
  stackup_summary?: string;
  impedances?: string[];
  asks?: Array<{ id?: string; what?: string; note?: string }>;
  elsewhere?: Array<{ pcb?: string; rel?: string; name?: string }>;
  board?: PlanBoardGeom;
  board_trimmed?: boolean;
  seed?: boolean;
  paused?: boolean;
  placements?: PlanPlacement[];
  copper_layers?: PlanCopperLayer[];
  notes?: Array<{ id?: string; text?: string; by?: string }>;
  constraints?: unknown;
  draw?: { bands?: PlanBand[]; regions?: PlanRegion[] };
  keys_note?: string;
  guide?: PlanGuide;
  layers?: PlanLayer[];
}

export interface PlanCamera {
  cx: number;
  cy: number;
  scale: number;
  fitted: number;
  touched: boolean;
}

export type PlanHit =
  | { kind: "vertex"; id: string; isPlane: boolean; idx: number }
  | { kind: "midpoint"; id: string; isPlane: boolean; segIdx: number; pos: [number, number] }
  | { kind: "placement_handle"; id: string; corner: number }
  | { kind: "band"; id: string }
  | { kind: "region"; id: string }
  | { kind: "placement"; id: string };

export interface PlanPlacedLabel {
  text: string;
  cx: number;
  cy: number;
}

export interface FabLimitSide {
  text?: string;
  source?: string;
  fetched?: string;
  confidence?: string;
}

export interface FabLimit {
  label?: string;
  changed?: boolean;
  inherited?: boolean;
  free?: FabLimitSide;
  extra?: FabLimitSide;
}

export interface FabInfo {
  badge?: { n?: number; tone?: string };
  error?: string;
  rev?: number;
  updated?: string;
  board?: string;
  tier?: string;
  review?: {
    running?: boolean;
    at?: number | null;
    scope?: string;
    judge?: string;
    counts?: { error?: number; warning?: number; info?: number };
  };
  drc?: { state?: string };
  conflicts?: string[];
  suggestions?: Array<{ key: string; label?: string; project?: number; fab?: number }>;
  stackup?: { chosen?: string; by?: string; outer_50_mm?: number };
  changed?: string[];
  limits?: FabLimit[];
}

const KNOWN_PANELS = new Set(["bom", "checks", "life", "plan", "fab"]);

export function mgmtPanelsOf(state: MgmtStateInfo | null | undefined): MgmtPanelTab[] {
  if (!state || !Array.isArray(state.panels)) return [];
  return state.panels.filter((p) => p && typeof p.id === "string" && KNOWN_PANELS.has(p.id));
}

export function badgeOf(data: { badge?: { n?: number; tone?: string } } | null | undefined): MgmtBadge | null {
  const n = data?.badge?.n ?? 0;
  if (!Number.isFinite(n) || n <= 0) return null;
  return {
    text: n > 99 ? "99+" : String(Math.floor(n)),
    tone: data?.badge?.tone === "bad" ? "bad" : "warn",
  };
}

/** "C2, C4, C37 +1": references fitting in `max` chars, then +N remainder. */
export function refsFit(refs: string[], max = 22): string {
  const all = refs.join(", ");
  if (all.length <= max) return all;
  let out = "";
  for (let i = 0; i < refs.length; i++) {
    const r = refs[i];
    const next = out ? `${out}, ${r}` : r;
    const rem = refs.length - i - 1;
    if (next.length + (rem > 0 ? ` +${rem}`.length : 0) > max) {
      return out ? `${out} +${refs.length - i}` : `${refs[0]} +${refs.length - 1}`;
    }
    out = next;
  }
  return out;
}

/** 1060770 -> "1.1M", 12400 -> "12k", 450 -> "450". */
export function abbrev(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "?";
  if (n < 1000) return String(Math.round(n));
  if (n < 1_000_000) {
    const k = n / 1000;
    return k < 10 ? `${k.toFixed(1).replace(/\.0$/, "")}k` : `${Math.round(k)}k`;
  }
  const m = n / 1_000_000;
  return m < 10 ? `${m.toFixed(1).replace(/\.0$/, "")}M` : `${Math.round(m)}M`;
}

/** $1.20, $0.50, $0.0029 */
export function money(v: number): string {
  if (!Number.isFinite(v)) return "";
  if (v >= 1) return `$${v.toFixed(2)}`;
  const trimmed = v.toFixed(4).replace(/0+$/, "");
  const frac = trimmed.split(".")[1] ?? "";
  return frac.length < 2 ? `$${v.toFixed(2)}` : `$${trimmed}`;
}

const STD_PKGS = new Set(["0201", "0402", "0603", "0805", "1206", "1210", "1812", "2010", "2512"]);
const IC_FAMS = new Set([
  "QFN", "DFN", "SOT", "SOIC", "SOP", "SSOP", "TSSOP", "MSOP",
  "QFP", "LQFP", "TQFP", "BGA", "WLCSP", "SOD", "TO", "SON", "LGA",
]);

/** Footprint package summary matching DataMgmt.kt::pkg. */
export function pkgName(fp: string): string {
  if (!fp) return "";
  const idx = fp.indexOf(":");
  const name = idx >= 0 ? fp.slice(idx + 1) : fp;
  const parts = name.split("_");
  for (const p of parts) {
    if (STD_PKGS.has(p)) return p;
  }
  const head = parts[0] ?? "";
  const fam = head.replace(/[^a-zA-Z].*$/, "").toUpperCase();
  if (IC_FAMS.has(fam)) {
    const dash = head.split("-");
    if (dash.length >= 2 && /^\d+$/.test(dash[1])) return `${dash[0]}-${dash[1]}`;
    return dash[0];
  }
  return parts.slice(0, 2).join("_");
}

export function stockSummary(st: BomStock | undefined): { text: string; tone: "ok" | "warn" | "bad" | "faint" } | null {
  const s = st?.status ?? "";
  if (!s) return null;
  const n = typeof st?.stock === "number" ? st.stock : -1;
  if (s === "checking") return { text: "…", tone: "faint" };
  if (s === "unknown") return { text: "?", tone: "faint" };
  if (s === "out") return { text: `out ${abbrev(Math.max(n, 0))}`, tone: "bad" };
  if (s === "low") return { text: `low ${abbrev(n)}`, tone: "warn" };
  return { text: abbrev(n), tone: "ok" };
}

export function filterBomLines(lines: BomLine[], q: string): BomLine[] {
  const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return lines;
  return lines.filter((l) => {
    const hay = [
      (l.refs ?? []).join(" "),
      l.value ?? "",
      l.footprint ?? "",
      l.mpn ?? "",
      l.mfr ?? "",
      l.fab ?? "",
    ].join(" ").toLowerCase();
    return words.every((w) => (w === "dnp" && Boolean(l.dnp)) || hay.includes(w));
  });
}

export function filterBomAlts(alts: BomAlternative[], q: string): BomAlternative[] {
  const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return alts;
  return alts.filter((a) => {
    const hay = [a.mfr ?? "", a.model ?? "", a.fab ?? ""].join(" ").toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

export function formatBomComponentInfo(l: BomLine): string {
  const out: string[] = [];
  const refs = (l.refs ?? []).filter(Boolean).join(", ");
  if (refs) out.push(`Refs: ${refs}`);
  const val = (l.value ?? "").trim();
  if (val) out.push(`Value: ${val}`);
  const fp = (l.footprint ?? "").trim();
  if (fp) out.push(`Footprint: ${fp}`);
  const mfr = (l.mfr ?? "").trim();
  if (mfr) out.push(`Manufacturer: ${mfr}`);
  const mpn = (l.mpn ?? "").trim();
  if (mpn) out.push(`MPN: ${mpn}`);
  const fab = (l.stock?.fab || l.fab || "").trim();
  if (fab) out.push(`Fab PN: ${fab}`);
  return out.join("\n");
}

export function formatBomAltInfo(alt: BomAlternative): string {
  const out: string[] = [];
  const mfr = (alt.mfr ?? "").trim();
  if (mfr) out.push(`Manufacturer: ${mfr}`);
  const model = (alt.model ?? "").trim();
  if (model) out.push(`MPN: ${model}`);
  const fab = (alt.fab ?? "").trim();
  if (fab) out.push(`Fab PN: ${fab}`);
  const pkg = (alt.package ?? "").trim();
  if (pkg) out.push(`Package: ${pkg}`);
  const cls = (alt.class ?? "").trim();
  if (cls) out.push(`Class: ${cls}`);
  if (typeof alt.stock === "number" && alt.stock >= 0) out.push(`Stock: ${abbrev(alt.stock)}`);
  if (typeof alt.price === "number") out.push(`Price: ${money(alt.price)}`);
  return out.join("\n");
}

export function formatBomAllAlts(alts: BomAlternative[]): string {
  const lines: string[] = [];
  for (const alt of alts) {
    const model = (alt.model ?? "").trim();
    const mfr = (alt.mfr ?? "").trim();
    const head = model && mfr ? `${model} · ${mfr}` : model || mfr || (alt.fab ?? "").trim();
    if (!head) continue;
    const meta: string[] = [];
    const fab = (alt.fab ?? "").trim();
    if (fab && fab !== head) meta.push(fab);
    const pkg = (alt.package ?? "").trim();
    if (pkg) meta.push(pkg);
    const cls = (alt.class ?? "").trim();
    if (cls) meta.push(cls);
    if (typeof alt.stock === "number" && alt.stock >= 0) meta.push(`stock: ${abbrev(alt.stock)}`);
    if (typeof alt.price === "number") meta.push(money(alt.price));
    lines.push(meta.length > 0 ? `- ${head} (${meta.join(", ")})` : `- ${head}`);
  }
  return lines.join("\n");
}

export function askAiBomContext(l: BomLine, alts?: BomAlternative[]): string {
  const parts: string[] = [];
  const info = formatBomComponentInfo(l);
  if (info) parts.push(`BOM Component:\n${info}`);
  if (alts && alts.length > 0) {
    const altsText = formatBomAllAlts(alts);
    if (altsText) parts.push(`Alternative Parts:\n${altsText}`);
  }
  return parts.join("\n\n");
}

export function bomWebSearchUrl(mpn?: string, mfr?: string): string | null {
  const q = (mpn ?? "").trim() || (mfr ?? "").trim();
  if (!q) return null;
  return `https://www.google.com/search?q=${encodeURIComponent(q)}`;
}

export function findingRefs(names: string): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const part of names.split("·")) {
    const ref = part.trim().split(".")[0] ?? "";
    if (/^[A-Z#]{1,6}[0-9]{1,6}[A-Z]?$/.test(ref) && !seen.has(ref)) {
      seen.add(ref);
      out.push(ref);
    }
  }
  return out;
}

export function filterCheckGroups(groups: CheckGroup[], source: string): CheckGroup[] {
  if (!source) return groups;
  return groups.filter((g) => g.source === source);
}

export function lifeWord(l: string): { label: string; tone: "ok" | "warn" | "bad" | "faint" } {
  if (l === "active") return { label: "Active", tone: "ok" };
  if (l === "nrnd") return { label: "NRND", tone: "warn" };
  if (l === "eol") return { label: "EOL", tone: "bad" };
  return { label: "Unknown", tone: "faint" };
}

export function formatUtcDay(unixSec: number): string {
  if (!Number.isFinite(unixSec) || unixSec <= 0) return "";
  const d = new Date(unixSec * 1000);
  const y = d.getUTCFullYear();
  const m = String(d.getUTCMonth() + 1).padStart(2, "0");
  const day = String(d.getUTCDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

export function planDone(item: PlanItem): boolean {
  return item.state === "routed" || item.state === "verified";
}

export function planMark(item: PlanItem): string {
  switch (item.state) {
    case "approved": return "✓";
    case "edited": return "✎";
    case "verified": return "✓✓";
    case "routed": return "100%";
    case "rejected":
    case "failed": return "✗";
    case "routing":
      return typeof item.routed === "number" && typeof item.total === "number" && item.total > 0
        ? `${item.routed}/${item.total}`
        : "…";
    case "blocked":
      return `⚠ ${Math.max(1, item.problems ?? 1)}`;
    default:
      return "";
  }
}

export function planStatePill(item: PlanItem): { label: string; tone: "ok" | "accent" | "warn" | "bad" | "dim" } {
  const st = item.state || "proposed";
  let label = item.state_label || "";
  if (!label) {
    switch (st) {
      case "proposed": label = "Proposed"; break;
      case "edited": label = "Edited"; break;
      case "approved": label = "Approved"; break;
      case "routing":
        label = typeof item.total === "number" && item.total > 0
          ? `Routing ${item.routed ?? 0}/${item.total}`
          : "Routing";
        break;
      case "routed": label = "Routed"; break;
      case "verified": label = "Verified"; break;
      case "blocked":
        label = (item.problems ?? 0) === 1
          ? "Blocked (1 issue)"
          : (item.problems ?? 0) > 1
            ? `Blocked (${item.problems} issues)`
            : "Blocked";
        break;
      case "failed": label = "Failed"; break;
      case "rejected": label = "Rejected"; break;
      default: label = "Proposed"; break;
    }
  }
  const tone =
    st === "verified" || st === "routed"
      ? "ok"
      : st === "approved" || st === "routing"
        ? "accent"
        : st === "proposed" || st === "edited"
          ? "warn"
          : st === "blocked" || st === "failed"
            ? "bad"
            : "dim";
  return { label, tone };
}

export function planStepperStates(
  stage: number,
  phase: string,
): Array<{ num: number; label: string; state: "done" | "active" | "blocked" | "idle" }> {
  const steps = [
    { num: 1, label: "Plan" },
    { num: 2, label: "Review" },
    { num: 3, label: "Route" },
    { num: 4, label: "Verify" },
  ];
  return steps.map(({ num, label }) => {
    let state: "done" | "active" | "blocked" | "idle" = "idle";
    if (stage > 0) {
      if (phase === "verified" || num < stage) state = "done";
      else if (num === stage) state = phase === "blocked" || phase === "rejected" ? "blocked" : "active";
    }
    return { num, label, state };
  });
}

export function resolvePlanGuide(d: PlanInfo): PlanGuide {
  if (d.guide && typeof d.guide.phase === "string" && d.guide.phase.length > 0) {
    return d.guide;
  }
  const on = d.on === true;
  const empty = d.empty === true;
  const seed = d.seed === true;
  const awaiting = d.awaiting ?? 0;
  const blocked = d.blocked ?? 0;
  const doneN = d.done ?? 0;
  const totalN = d.total ?? 0;
  const approved = d.approved ?? 0;
  const routing = d.routing === true;
  const live = d.live === true;
  if (!on && empty && !seed) {
    return {
      stage: 0, phase: "off", actor: "you",
      headline: "Plan before routing is off",
      detail: "Agents route directly as asked. Turn on to review corridors and power zones before copper is placed.",
      primary_action: "enable", primary_label: "Turn on Plan before routing",
    };
  }
  if (empty && !seed) {
    return {
      stage: 1, phase: "empty", actor: "either",
      headline: "No routing plan yet",
      detail: "Generate a starting floorplan from this board, or ask the agent to propose one.",
      primary_action: "generate", primary_label: "Generate floorplan",
    };
  }
  if (seed) {
    const rw = totalN === 1 ? "route" : "routes";
    return {
      stage: 1, phase: "seed", actor: "you", badge_label: "Preview", badge_tone: "accent",
      headline: `Starting floorplan preview (${totalN} ${rw})`,
      detail: "Not saved yet. Save this draft to review, edit, and approve routes before the agent places copper.",
      primary_action: "use_seed", primary_label: "Save draft to review",
    };
  }
  if (d.paused && (!routing || !live)) {
    return {
      stage: 3, phase: "paused", actor: "you", actor_label: "Your turn", badge_label: "Paused", badge_tone: "warn",
      headline: `Routing paused (${doneN}/${totalN} routed)`,
      detail: "Finished copper stays. Review or edit remaining routes below, then resume when ready.",
      primary_action: "resume", primary_label: "Resume routing",
    };
  }
  if (routing) {
    return {
      stage: 3, phase: "routing", actor: live ? "agent" : "saved",
      actor_label: live ? "Agent routing" : "Was routing when saved",
      badge_label: "Routing", badge_tone: "accent",
      headline: `Routing approved plan (${doneN}/${totalN} routed)`,
      detail: live
        ? "Placing copper inside approved corridors and planes. Stop routing pauses and keeps finished copper."
        : "Saved routing snapshot — open the board in KiCad to monitor or stop live routing.",
      primary_action: live ? "stop" : "", primary_label: live ? "Stop routing" : "",
    };
  }
  if (blocked > 0) {
    return {
      stage: 2, phase: "blocked", actor: "you",
      headline: `${blocked} route(s) blocked — fix before routing`,
      detail: "Select a flagged route to inspect the issue, adjust width or layer, then re-approve.",
      primary_action: "inspect_blocker", primary_label: "Inspect blocker",
    };
  }
  if (awaiting > 0) {
    return {
      stage: 2, phase: "awaiting", actor: "you",
      headline: `${awaiting} routes awaiting your approval`,
      detail: "Click any route to edit width, layer, or lock it. The agent routes only what you approve.",
      primary_action: "approve_all", primary_label: `Approve all (${awaiting})`,
    };
  }
  if (d.status === "verified") {
    return {
      stage: 4, phase: "verified", actor: "done",
      headline: `All ${totalN} routes verified`,
      detail: "DRC, unrouted checks, and length/skew targets passed.",
      primary_action: "", primary_label: "",
    };
  }
  if (totalN > 0 && doneN === totalN) {
    return {
      stage: 4, phase: "routed", actor: "you",
      headline: `All ${totalN} routes placed — ready to verify`,
      detail: "Run Verify to check DRC, unrouted connections, and length/skew targets.",
      primary_action: live ? "verify" : "", primary_label: live ? "Verify plan" : "",
    };
  }
  if (approved > 0) {
    return {
      stage: 3, phase: "ready", actor: "agent",
      headline: `${approved} approved — ready for agent to route`,
      detail: "Ask the agent in chat to route the plan. It places copper only inside approved corridors and planes.",
      primary_action: "", primary_label: "",
    };
  }
  return {
    stage: 2, phase: "rejected", actor: "you",
    headline: "All routes rejected",
    detail: "Re-approve individual routes below or regenerate a fresh floorplan.",
    primary_action: "redo", primary_label: "Regenerate floorplan",
  };
}

export function planStatusBadge(d: PlanInfo): {
  key: string;
  label: string;
  tone: "ok" | "warn" | "bad" | "accent" | "faint";
} {
  switch (d.status) {
    case "blocked": return { key: "gpui.mgmt.plan.st.blocked", label: "Blocked", tone: "bad" };
    case "routing": return { key: "gpui.mgmt.plan.st.routing", label: "Routing", tone: "accent" };
    case "awaiting": return { key: "gpui.mgmt.plan.st.awaiting", label: "Awaiting review", tone: "warn" };
    case "verified": return { key: "gpui.mgmt.plan.st.verified", label: "Verified", tone: "ok" };
    case "routed": return { key: "gpui.mgmt.plan.st.routed", label: "Routed", tone: "ok" };
    case "ready": return { key: "gpui.mgmt.plan.st.approved", label: "Approved", tone: "accent" };
    case "partial": return { key: "gpui.mgmt.plan.st.partial", label: "Partial", tone: "warn" };
    case "rejected": return { key: "gpui.mgmt.plan.st.rejected", label: "Rejected", tone: "bad" };
    default:
      if ((d.blocked ?? 0) > 0) return { key: "gpui.mgmt.plan.st.blocked", label: "Blocked", tone: "bad" };
      if (d.routing) return { key: "gpui.mgmt.plan.st.routing", label: "Routing", tone: "accent" };
      if ((d.awaiting ?? 0) > 0) return { key: "gpui.mgmt.plan.st.awaiting", label: "Awaiting review", tone: "warn" };
      return { key: "gpui.mgmt.plan.st.empty", label: "Empty", tone: "faint" };
  }
}

export function planProgressSegments(d: PlanInfo): Array<{
  count: number;
  tone: "ok" | "accent" | "input" | "warn" | "bad";
}> {
  let doneN = d.done ?? 0;
  let approvedN = d.approved ?? 0;
  const awaitingN = d.awaiting ?? 0;
  const blockedN = d.blocked ?? 0;
  let routingN = 0;

  if (typeof d.total !== "number") {
    for (const l of d.layers ?? []) {
      for (const it of l.items ?? []) {
        if (it.state === "routed" || it.state === "verified") doneN += 1;
        else if (it.state === "routing") routingN += 1;
        else if (it.state === "approved") approvedN += 1;
      }
    }
  } else if (d.routing) {
    routingN = Math.max(0, d.total - (doneN + approvedN + awaitingN + blockedN));
  }

  return [
    { count: doneN, tone: "ok" },
    { count: routingN, tone: "accent" },
    { count: approvedN, tone: "input" },
    { count: awaitingN, tone: "warn" },
    { count: blockedN, tone: "bad" },
  ];
}

export function drcWords(state: string): { text: string; button: string | null } {
  switch (state) {
    case "current": return { text: "The fab's limits are in the DRC rules", button: null };
    case "stale": return { text: "The DRC rules have older fab limits", button: "Update" };
    case "none": return { text: "The fab's limits are not in the DRC rules", button: "Write" };
    default: return { text: "No KiCad project for DRC rules", button: null };
  }
}

export function tierWords(tier: string): string {
  return tier === "extra" ? "costs-more limits" : "base-price limits";
}

export interface BomUndoRecord {
  project: string;
  editId: string;
  refs: string[];
  field: string;
  was: string;
}

export interface BomWriteSnapshot {
  watchGen: number;
  editGen: number;
  project: string;
  editId: string;
}

export interface ChecksFixSnapshot {
  watchGen: number;
  project: string;
  threadId: string;
  threadGen: number;
}

export function isBomWriteCurrent(start: BomWriteSnapshot, now: BomWriteSnapshot): boolean {
  return (
    start.watchGen === now.watchGen &&
    start.editGen === now.editGen &&
    start.project !== "" &&
    start.project === now.project &&
    start.editId !== "" &&
    start.editId === now.editId
  );
}

export function buildBomUndoParams(undo: BomUndoRecord): {
  project: string;
  refs: string[];
  field: string;
  value: string;
} {
  return {
    project: undo.project,
    refs: undo.refs.slice(),
    field: undo.field,
    value: undo.was,
  };
}

export function isChecksFixCurrent(start: ChecksFixSnapshot, now: ChecksFixSnapshot): boolean {
  return (
    start.watchGen === now.watchGen &&
    start.project !== "" &&
    start.project === now.project &&
    start.threadId !== "" &&
    start.threadId === now.threadId &&
    start.threadGen === now.threadGen
  );
}

// ---- Interactive Floorplanner Canvas pure helpers ----

const PLAN_RAIL_PALETTE = [
  "#f59e0b", "#38bdf8", "#c084fc", "#2dd4bf", "#ef4444", "#a3e635", "#f97316", "#ec4899",
];
const PLAN_BUS_PALETTE = [
  "#14b8a6", "#f59e0b", "#c084fc", "#22c55e", "#38bdf8", "#ef4444", "#e879f9", "#84cc16",
];

function fnv1aHash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h;
}

export function planRailColor(net: string, fallback = ""): string {
  const low = fallback.trim().toLowerCase();
  if (low && low !== "#5a7a9a" && low !== "#8a8a8a") return fallback;
  const up = net.toUpperCase();
  if (up.includes("3V3A") || up.includes("AVDD") || up.includes("VDDA")) return "#38bdf8";
  if (up.includes("1V8") || up.includes("1.8V")) return "#c084fc";
  if (up.includes("2V5") || up.includes("2.5V")) return "#a3e635";
  if (up.includes("3V3") || up.includes("3.3V") || up.includes("VCC")) return "#f59e0b";
  if (up.includes("5V") || up.startsWith("+5")) return "#ef4444";
  if (up.includes("12V") || up.includes("24V")) return "#f97316";
  if (up.includes("VBAT") || up.includes("VIN")) return "#ec4899";
  if (up.includes("GND")) return "#2dd4bf";
  return PLAN_RAIL_PALETTE[fnv1aHash(up) % PLAN_RAIL_PALETTE.length];
}

export function planBusColor(name: string, fallback = ""): string {
  const low = fallback.trim().toLowerCase();
  if (low && low !== "#8a8a8a") return fallback;
  return PLAN_BUS_PALETTE[fnv1aHash(name) % PLAN_BUS_PALETTE.length];
}

const PLAN_PLACEMENT_PALETTE = ["#38bdf8", "#2dd4bf", "#f59e0b", "#c084fc", "#84cc16", "#f97316", "#ec4899", "#60a5fa"];

export function planPlacementColor(name: string, fallback = ""): string {
  const low = fallback.trim().toLowerCase();
  if (low && low !== "#8a8a8a") return fallback;
  return PLAN_PLACEMENT_PALETTE[fnv1aHash(name) % PLAN_PLACEMENT_PALETTE.length];
}

export function planNormBounds(b?: [number, number, number, number] | number[]): [number, number, number, number] | null {
  if (!b || b.length < 4) return null;
  return [Math.min(b[0], b[2]), Math.min(b[1], b[3]), Math.max(b[0], b[2]), Math.max(b[1], b[3])];
}

export function planResizeBounds(
  orig: [number, number, number, number],
  corner: number,
  wx: number,
  wy: number,
): [number, number, number, number] {
  let [x0, y0, x1, y1] = orig;
  if (corner === 0) { x0 = wx; y0 = wy; }
  else if (corner === 1) { x1 = wx; y0 = wy; }
  else if (corner === 2) { x1 = wx; y1 = wy; }
  else { x0 = wx; y1 = wy; }
  const minSpan = 2;
  const [nx0, nx1] = x0 <= x1 ? [x0, Math.max(x1, x0 + minSpan)] : [x1, Math.max(x0, x1 + minSpan)];
  const [ny0, ny1] = y0 <= y1 ? [y0, Math.max(y1, y0 + minSpan)] : [y1, Math.max(y0, y1 + minSpan)];
  const r = (v: number) => Math.round(v * 1000) / 1000;
  return [r(nx0), r(ny0), r(nx1), r(ny1)];
}

export function planPartsInBounds(board: PlanBoardGeom, b: [number, number, number, number]): string[] {
  const out: string[] = [];
  for (const p of board.parts ?? []) {
    if (!p.r || !p.b || p.b.length < 4) continue;
    const cx = (p.b[0] + p.b[2]) * 0.5;
    const cy = (p.b[1] + p.b[3]) * 0.5;
    if (cx >= b[0] && cx <= b[2] && cy >= b[1] && cy <= b[3]) out.push(p.r);
  }
  return out;
}

/** Strip KiCad net markup (`+3V3_{ISO}` -> `+3V3_ISO`, `~{RST}` -> `RST`) and split hierarchical sheet path (`/Sheet/NET` -> `{ name: "NET", sheet: "Sheet" }`). */
export function planFormatNetName(raw: string): { name: string; sheet: string } {
  const clean = raw
    .trim()
    .replace(/_\{([^}]*)\}/g, "_$1")
    .replace(/\^\{([^}]*)\}/g, "$1")
    .replace(/~\{([^}]*)\}/g, "$1");
  const trimmed = clean.replace(/^\/+/, "");
  const slash = trimmed.lastIndexOf("/");
  if (slash > 0 && slash < trimmed.length - 1) {
    return { name: trimmed.slice(slash + 1), sheet: trimmed.slice(0, slash) };
  }
  return { name: trimmed || clean, sheet: "" };
}

/** Show a placement group tag pill at rest only for multi-part named functional groups (not single-part or bare anchor-ref names). Always show when selected, hovered, or locked. */
export function planShowPlacementTag(pl: PlanPlacement, selected: boolean, hovered: boolean): boolean {
  const name = (pl.name || "").trim();
  if (!name) return false;
  if (selected || hovered || pl.locked) return true;
  const parts = pl.parts ?? [];
  if (parts.length <= 1) return false;
  if (parts.includes(name)) return false;
  return true;
}

export function planFitCamera(bbox: [number, number, number, number], w: number, h: number, pad = 14): PlanCamera {
  const bw = Math.max(1, Math.abs(bbox[2] - bbox[0]));
  const bh = Math.max(1, Math.abs(bbox[3] - bbox[1]));
  const uw = Math.max(20, w - pad * 2);
  const uh = Math.max(20, h - pad * 2);
  const scale = Math.max(0.05, Math.min(200, Math.min(uw / bw, uh / bh)));
  return {
    cx: (bbox[0] + bbox[2]) * 0.5,
    cy: (bbox[1] + bbox[3]) * 0.5,
    scale,
    fitted: scale,
    touched: false,
  };
}

export function planWorldToPx(cam: PlanCamera, x: number, y: number, w: number, h: number): [number, number] {
  return [w * 0.5 + (x - cam.cx) * cam.scale, h * 0.5 + (y - cam.cy) * cam.scale];
}

export function planPxToWorld(cam: PlanCamera, pxX: number, pxY: number, w: number, h: number): [number, number] {
  const s = Math.max(1e-4, cam.scale);
  return [cam.cx + (pxX - w * 0.5) / s, cam.cy + (pxY - h * 0.5) / s];
}

export function planPanCamera(cam: PlanCamera, dxPx: number, dyPx: number): PlanCamera {
  const s = Math.max(1e-4, cam.scale);
  return { ...cam, cx: cam.cx - dxPx / s, cy: cam.cy - dyPx / s, touched: true };
}

export function planZoomCamera(cam: PlanCamera, factor: number, mx: number, my: number, w: number, h: number): PlanCamera {
  const minS = Math.max(0.02, cam.fitted * 0.35);
  const maxS = Math.max(40, cam.fitted * 24);
  const ns = Math.max(minS, Math.min(maxS, cam.scale * factor));
  const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
  return {
    ...cam,
    cx: wx - (mx - w * 0.5) / ns,
    cy: wy - (my - h * 0.5) / ns,
    scale: ns,
    touched: true,
  };
}

export function planPolylineMidpoint(pts: Array<[number, number]>): [number, number] | null {
  if (pts.length === 0) return null;
  if (pts.length === 1) return pts[0];
  let total = 0;
  for (let i = 0; i + 1 < pts.length; i++) {
    total += Math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]);
  }
  if (total < 1e-6) return pts[0];
  const target = total * 0.5;
  let acc = 0;
  for (let i = 0; i + 1 < pts.length; i++) {
    const segLen = Math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]);
    if (acc + segLen >= target && segLen > 1e-9) {
      const t = (target - acc) / segLen;
      return [
        pts[i][0] + (pts[i + 1][0] - pts[i][0]) * t,
        pts[i][1] + (pts[i + 1][1] - pts[i][1]) * t,
      ];
    }
    acc += segLen;
  }
  return pts[pts.length - 1];
}

export function planInsertVertex(
  pts: Array<[number, number]>,
  segIdx: number,
  pos: [number, number],
  closed: boolean,
): Array<[number, number]> {
  const out = pts.map((p) => [p[0], p[1]] as [number, number]);
  if (out.length === 0) return [pos];
  const at = closed && segIdx + 1 >= out.length ? out.length : Math.min(segIdx + 1, out.length);
  out.splice(at, 0, [pos[0], pos[1]]);
  return out;
}

export function planRemoveVertex(
  pts: Array<[number, number]>,
  idx: number,
  closed: boolean,
): Array<[number, number]> | null {
  const minPts = closed ? 3 : 2;
  if (pts.length <= minPts || idx < 0 || idx >= pts.length) return null;
  const out = pts.map((p) => [p[0], p[1]] as [number, number]);
  out.splice(idx, 1);
  return out;
}

function distToSegSq(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const dx = bx - ax;
  const dy = by - ay;
  const lenSq = dx * dx + dy * dy;
  if (lenSq < 1e-6) return (px - ax) * (px - ax) + (py - ay) * (py - ay);
  const t = Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / lenSq));
  const cx = ax + t * dx;
  const cy = ay + t * dy;
  return (px - cx) * (px - cx) + (py - cy) * (py - cy);
}

function pointInRing(x: number, y: number, ring: Array<[number, number]>): boolean {
  if (ring.length < 3) return false;
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const [xi, yi] = ring[i];
    const [xj, yj] = ring[j];
    const intersect = (yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi + 1e-12) + xi;
    if (intersect) inside = !inside;
  }
  return inside;
}

export function planBandStrokePx(widthMm: number, scale: number): number {
  return Math.max(5, Math.min(32, widthMm * scale));
}

export function planHitTest(
  bands: PlanBand[],
  regions: PlanRegion[],
  layer: string,
  selectedId: string,
  cam: PlanCamera,
  w: number,
  h: number,
  mx: number,
  my: number,
  placements: PlanPlacement[] = [],
): PlanHit | null {
  if (selectedId) {
    for (const pl of placements) {
      if (pl.id !== selectedId || pl.locked) continue;
      const bb = planNormBounds(pl.bounds);
      if (!bb) continue;
      const corners: Array<[number, number]> = [[bb[0], bb[1]], [bb[2], bb[1]], [bb[2], bb[3]], [bb[0], bb[3]]];
      for (let i = 0; i < corners.length; i++) {
        const [vx, vy] = planWorldToPx(cam, corners[i][0], corners[i][1], w, h);
        if (Math.hypot(mx - vx, my - vy) <= 10) return { kind: "placement_handle", id: selectedId, corner: i };
      }
    }
    for (const b of bands) {
      if (b.layer !== layer || b.id !== selectedId || b.locked) continue;
      const pts = b.path ?? [];
      for (let i = 0; i < pts.length; i++) {
        const [vx, vy] = planWorldToPx(cam, pts[i][0], pts[i][1], w, h);
        if (Math.hypot(mx - vx, my - vy) <= 9.5) return { kind: "vertex", id: selectedId, isPlane: false, idx: i };
      }
      for (let i = 0; i + 1 < pts.length; i++) {
        const mid: [number, number] = [(pts[i][0] + pts[i + 1][0]) * 0.5, (pts[i][1] + pts[i + 1][1]) * 0.5];
        const [hx, hy] = planWorldToPx(cam, mid[0], mid[1], w, h);
        if (Math.hypot(mx - hx, my - hy) <= 8.5) return { kind: "midpoint", id: selectedId, isPlane: false, segIdx: i, pos: mid };
      }
    }
    for (const r of regions) {
      if (r.layer !== layer || r.id !== selectedId || r.locked) continue;
      const pts = r.outline ?? [];
      for (let i = 0; i < pts.length; i++) {
        const [vx, vy] = planWorldToPx(cam, pts[i][0], pts[i][1], w, h);
        if (Math.hypot(mx - vx, my - vy) <= 9.5) return { kind: "vertex", id: selectedId, isPlane: true, idx: i };
      }
      if (pts.length >= 3) {
        for (let i = 0; i < pts.length; i++) {
          const a = pts[i];
          const b = pts[(i + 1) % pts.length];
          const mid: [number, number] = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
          const [hx, hy] = planWorldToPx(cam, mid[0], mid[1], w, h);
          if (Math.hypot(mx - hx, my - hy) <= 8.5) return { kind: "midpoint", id: selectedId, isPlane: true, segIdx: i, pos: mid };
        }
      }
    }
  }

  let bestBand: { dist: number; id: string } | null = null;
  for (const b of bands) {
    if (b.layer !== layer) continue;
    const pts = b.path ?? [];
    if (pts.length < 2) continue;
    const thresh = Math.max(7, planBandStrokePx(b.width ?? 1.5, cam.scale) * 0.5 + 3);
    let minD2 = Number.POSITIVE_INFINITY;
    for (let i = 0; i + 1 < pts.length; i++) {
      const [ax, ay] = planWorldToPx(cam, pts[i][0], pts[i][1], w, h);
      const [bx, by] = planWorldToPx(cam, pts[i + 1][0], pts[i + 1][1], w, h);
      minD2 = Math.min(minD2, distToSegSq(mx, my, ax, ay, bx, by));
    }
    const dist = Math.sqrt(minD2);
    if (dist <= thresh && (!bestBand || dist <= bestBand.dist)) {
      bestBand = { dist, id: b.id };
    }
  }
  if (bestBand) return { kind: "band", id: bestBand.id };

  const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
  for (let i = regions.length - 1; i >= 0; i--) {
    const r = regions[i];
    if (r.layer !== layer) continue;
    const outer = r.outline ?? [];
    if (!pointInRing(wx, wy, outer)) continue;
    const inHole = (r.holes ?? []).some((hRing) => pointInRing(wx, wy, hRing));
    if (!inHole) return { kind: "region", id: r.id };
  }
  for (let i = placements.length - 1; i >= 0; i--) {
    const pl = placements[i];
    const bb = planNormBounds(pl.bounds);
    if (bb && wx >= bb[0] && wx <= bb[2] && wy >= bb[1] && wy <= bb[3]) {
      return { kind: "placement", id: pl.id };
    }
  }
  return null;
}

export function planDefaultLayerPair(layers: PlanLayer[]): string[] {
  let bestSig: { count: number; layer: string } | null = null;
  let bestPwr: { count: number; layer: string } | null = null;
  const allNames: string[] = [];
  for (const l of layers) {
    if (!l.layer) continue;
    allNames.push(l.layer);
    const items = l.items ?? [];
    const corN = items.filter((it) => it.kind === "corridor").length;
    const plnN = items.filter((it) => it.kind === "plane").length;
    if ((corN > 0 || l.role === "signal") && (!bestSig || corN > bestSig.count)) {
      bestSig = { count: corN, layer: l.layer };
    }
    if ((plnN > 0 || l.role === "power" || l.role === "plane") && (!bestPwr || plnN > bestPwr.count)) {
      bestPwr = { count: plnN, layer: l.layer };
    }
  }
  const out: string[] = [];
  if (bestSig) out.push(bestSig.layer);
  if (bestPwr && !out.includes(bestPwr.layer)) out.push(bestPwr.layer);
  for (const name of allNames) {
    if (out.length >= 2) break;
    if (!out.includes(name)) out.push(name);
  }
  return out;
}

export interface PlanCorridorPill {
  id: string;
  text: string;
  cx: number;
  cy: number;
  pw: number;
  ph: number;
  col: string;
  sel: boolean;
}

export function planPolylinePointAt(pts: Array<[number, number]>, frac: number): [number, number] | null {
  if (!pts || pts.length === 0) return null;
  if (pts.length === 1) return pts[0];
  const f = Math.max(0, Math.min(1, frac));
  let total = 0;
  for (let i = 1; i < pts.length; i++) {
    total += Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
  }
  if (total < 1e-6) return pts[0];
  const target = total * f;
  let acc = 0;
  for (let i = 1; i < pts.length; i++) {
    const len = Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
    if (acc + len >= target && len > 1e-9) {
      const t = (target - acc) / len;
      return [
        pts[i - 1][0] + (pts[i][0] - pts[i - 1][0]) * t,
        pts[i - 1][1] + (pts[i][1] - pts[i - 1][1]) * t,
      ];
    }
    acc += len;
  }
  return pts[pts.length - 1];
}

export function planLayerDisplayTitle(
  layer: string,
  copperLayers?: PlanCopperLayer[],
  allLayers?: PlanLayer[],
): string {
  for (const cl of copperLayers ?? []) {
    if (cl.layer === layer && cl.title) return cl.title;
  }
  for (const l of allLayers ?? []) {
    if (l.layer === layer && l.title) return l.title;
  }
  return layer;
}

export function planListLayersForView(
  viewMode: string,
  allLayers: PlanLayer[],
  visibleNames: string[],
): PlanLayer[] {
  if (viewMode === "split" && visibleNames.length > 0) {
    return allLayers.filter((l) => visibleNames.includes(l.layer));
  }
  return allLayers;
}

function planRectsOverlap(a: [number, number, number, number], b: [number, number, number, number]): boolean {
  return !(a[2] <= b[0] || a[0] >= b[2] || a[3] <= b[1] || a[1] >= b[3]);
}

function planPointInRing(x: number, y: number, ring: Array<[number, number]>): boolean {
  if (ring.length < 3) return false;
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const [xi, yi] = ring[i];
    const [xj, yj] = ring[j];
    const intersect = (yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi + 1e-12) + xi;
    if (intersect) inside = !inside;
  }
  return inside;
}

export function planPourLabelPoint(
  outer: Array<[number, number]>,
  holes: Array<Array<[number, number]>>,
): [number, number] | null {
  if (outer.length < 3) return null;
  let minx = Infinity, miny = Infinity, maxx = -Infinity, maxy = -Infinity, sx = 0, sy = 0;
  for (const p of outer) {
    minx = Math.min(minx, p[0]);
    miny = Math.min(miny, p[1]);
    maxx = Math.max(maxx, p[0]);
    maxy = Math.max(maxy, p[1]);
    sx += p[0];
    sy += p[1];
  }
  const cands: Array<[number, number]> = [
    [(minx + maxx) * 0.5, (miny + maxy) * 0.5],
    [sx / outer.length, sy / outer.length],
  ];
  for (const fy of [0.5, 0.25, 0.75, 0.125, 0.875]) {
    for (const fx of [0.5, 0.25, 0.75, 0.125, 0.875]) {
      cands.push([minx + (maxx - minx) * fx, miny + (maxy - miny) * fy]);
    }
  }
  for (const c of cands) {
    if (planPointInRing(c[0], c[1], outer) && !holes.some((h) => planPointInRing(c[0], c[1], h))) {
      return c;
    }
  }
  return null;
}

export function planPlaceCorridorPills(
  bands: PlanBand[],
  cam: PlanCamera,
  w: number,
  h: number,
  selectedId: string,
  hoverId: string,
): PlanCorridorPill[] {
  const cands: Array<{ b: PlanBand; pts: Array<[number, number]>; nets: number; sel: boolean; hov: boolean; pxLen: number; col: string }> = [];
  for (const b of bands) {
    const nets = b.nets ?? 0;
    const pts = b.path ?? [];
    if (nets <= 0 || pts.length < 2) continue;
    let pxLen = 0;
    for (let i = 1; i < pts.length; i++) {
      const [ax, ay] = planWorldToPx(cam, pts[i - 1][0], pts[i - 1][1], w, h);
      const [bx, by] = planWorldToPx(cam, pts[i][0], pts[i][1], w, h);
      pxLen += Math.hypot(bx - ax, by - ay);
    }
    cands.push({
      b,
      pts,
      nets,
      sel: selectedId === b.id,
      hov: hoverId === b.id,
      pxLen,
      col: planBusColor(b.name || b.id, b.color || ""),
    });
  }
  cands.sort((a, b) => {
    const pa = a.sel || a.hov ? 1 : 0;
    const pb = b.sel || b.hov ? 1 : 0;
    if (pb !== pa) return pb - pa;
    if (b.nets !== a.nets) return b.nets - a.nets;
    return a.b.id.localeCompare(b.b.id);
  });

  const placed: Array<[number, number, number, number]> = [];
  const out: PlanCorridorPill[] = [];
  const boxOf = (cx: number, cy: number, pw: number, ph: number, pad: number): [number, number, number, number] => [
    cx - pw * 0.5 - pad,
    cy - ph * 0.5 - pad,
    cx + pw * 0.5 + pad,
    cy + ph * 0.5 + pad,
  ];
  for (const c of cands) {
    const name = c.b.name || "";
    const shortTxt = String(c.nets);
    const fullTxt = name ? `${name} · ${c.nets}` : shortTxt;
    const texts = (c.sel || c.hov) && name ? [fullTxt, shortTxt] : [shortTxt];
    let chosen: PlanCorridorPill | null = null;
    const clampCx = (x: number, pw: number) => Math.max(pw * 0.5 + 3, Math.min(Math.max(pw * 0.5 + 3, w - pw * 0.5 - 3), x));
    const clampCy = (y: number, ph: number) => Math.max(ph * 0.5 + 3, Math.min(Math.max(ph * 0.5 + 3, h - ph * 0.5 - 3), y));
    outerLoop: for (const txt of texts) {
      const pw = Math.max(16, txt.length * 5.9 + 10);
      const ph = 15;
      for (const frac of [0.5, 0.35, 0.65, 0.22, 0.78]) {
        const pt = planPolylinePointAt(c.pts, frac);
        if (!pt) continue;
        const [rx, ry] = planWorldToPx(cam, pt[0], pt[1], w, h);
        const cx = clampCx(rx, pw);
        const cy = clampCy(ry, ph);
        const rect = boxOf(cx, cy, pw, ph, 2);
        if (!placed.some((o) => planRectsOverlap(rect, o))) {
          chosen = { id: c.b.id, text: txt, cx, cy, pw, ph, col: c.col, sel: c.sel };
          break outerLoop;
        }
      }
    }
    if (!chosen) {
      const pt = planPolylinePointAt(c.pts, 0.5);
      if (pt) {
        const [rx, ry] = planWorldToPx(cam, pt[0], pt[1], w, h);
        const pw = Math.max(16, shortTxt.length * 6.5 + 8);
        const ph = 15;
        const cx = clampCx(rx, pw);
        for (const dy of [-(ph + 3), ph + 3]) {
          const cy = clampCy(ry + dy, ph);
          if (!placed.some((o) => planRectsOverlap(boxOf(cx, cy, pw, ph, 2), o))) {
            chosen = { id: c.b.id, text: shortTxt, cx, cy, pw, ph, col: c.col, sel: c.sel };
            break;
          }
        }
      }
    }
    if (chosen) {
      placed.push(boxOf(chosen.cx, chosen.cy, chosen.pw, chosen.ph, 2));
      out.push(chosen);
    }
  }
  return out;
}

export function planLayoutLabels(
  parts: PlanPartBox[],
  cam: PlanCamera,
  w: number,
  h: number,
  pinned: string[],
  blockedBoxes: Array<[number, number, number, number]> = [],
): PlanPlacedLabel[] {
  const pinSet = new Set(pinned);
  const cands: Array<{ text: string; cx: number; cy: number; bw: number; bh: number; score: number }> = [];
  for (const p of parts) {
    if (!p.r || !p.b || p.b.length !== 4) continue;
    const [x0, y0] = planWorldToPx(cam, p.b[0], p.b[1], w, h);
    const [x1, y1] = planWorldToPx(cam, p.b[2], p.b[3], w, h);
    const pw = Math.abs(x1 - x0);
    const ph = Math.abs(y1 - y0);
    if (pw < 13 || ph < 9) continue;
    const cx = (x0 + x1) * 0.5;
    const cy = (y0 + y1) * 0.5;
    if (cx < 8 || cx > w - 8 || cy < 8 || cy > h - 8) continue;
    cands.push({
      text: p.r,
      cx,
      cy,
      bw: p.r.length * 5.8 + 4,
      bh: 11,
      score: pw * ph + (pinSet.has(p.r) ? 10000 : 0),
    });
  }
  cands.sort((a, b) => b.score - a.score);
  const placedBoxes: Array<[number, number, number, number]> = [...blockedBoxes];
  const out: PlanPlacedLabel[] = [];
  for (const c of cands) {
    const rect: [number, number, number, number] = [c.cx - c.bw * 0.5, c.cy - c.bh * 0.5, c.cx + c.bw * 0.5, c.cy + c.bh * 0.5];
    const overlaps = placedBoxes.some((o) => planRectsOverlap(rect, o));
    if (!overlaps) {
      placedBoxes.push(rect);
      out.push({ text: c.text, cx: c.cx, cy: c.cy });
    }
  }
  return out;
}

export function unwrapPlanGetPanel(res: unknown): PlanInfo | null {
  if (!res || typeof res !== "object") return null;
  const r = res as Record<string, unknown>;
  if (r.panel && typeof r.panel === "object") return r.panel as PlanInfo;
  if (r.result && typeof r.result === "object") {
    const nested = (r.result as Record<string, unknown>).panel;
    if (nested && typeof nested === "object") return nested as PlanInfo;
  }
  return null;
}

export function planAllCanvasLayers(layers: PlanLayer[], copperLayers?: PlanCopperLayer[]): PlanLayer[] {
  if (!copperLayers || copperLayers.length === 0) return layers;
  const byName = new Map<string, PlanLayer>();
  for (const l of layers) {
    if (l.layer) byName.set(l.layer, l);
  }
  const out: PlanLayer[] = [];
  const seen = new Set<string>();
  for (const cl of copperLayers) {
    if (!cl.layer) continue;
    seen.add(cl.layer);
    const existing = byName.get(cl.layer);
    if (existing) {
      out.push(existing);
    } else {
      out.push({
        layer: cl.layer,
        index: cl.index,
        title: cl.title || `L${cl.index} · ${cl.layer}`,
        subtitle: cl.subtitle || "",
        role: cl.role,
        status: "proposed",
        done: 0,
        approved: 0,
        total: 0,
        items: [],
      });
    }
  }
  for (const l of layers) {
    if (l.layer && !seen.has(l.layer)) out.push(l);
  }
  return out;
}

export function isPlanHydrationCurrent(
  reqWatchGen: number,
  curWatchGen: number,
  reqHydGen: number,
  curHydGen: number,
  reqProject: string,
  curProject: string,
  panelRev: number,
  prevHydratedRev: number | undefined,
): boolean {
  return (
    reqWatchGen === curWatchGen &&
    reqHydGen === curHydGen &&
    reqProject === curProject &&
    (prevHydratedRev === undefined || panelRev >= prevHydratedRev)
  );
}
