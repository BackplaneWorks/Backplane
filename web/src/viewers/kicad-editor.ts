// Interactive Backplane-eCAD Web Editor chrome & controller.
// Provides EDA tool palette, top action bar, co-edit lease / human takeover bar,
// dockable Layers / Inspector / Checks (DRC/ERC) / Sheets panel, keyboard shortcuts,
// and pointer tool state machine speaking `kicad.blood.scene` and `kicad.blood.edit`.

import { bloodLayerIndexAndColor, decodeBloodFfiSceneFrame } from "./cbor";
import { isImeEvent, shortcutKey } from "../dom";
export { decodeBloodFfiSceneFrame };
export { board3d, chooseSexy } from "./board3d";
import { addWords, t } from "../i18n";
// eslint-disable-next-line @typescript-eslint/ban-ts-comment
// @ts-ignore virtual module injected by web/build.ts: the words of this chunk, in the app's language
import { CATALOGS } from "virtual:i18n";
import type { HubClient } from "../ws";
import { kicadIcon, type KicadIconName } from "./kicad-icons";
import {
  applyLayerPreset,
  layerHidden,
  LAYER_PRESETS,
  sanitizeGlyphText,
  snapToGridMm,
  type CoeditLeaseOverlay,
  type LayerMasks,
  type LayerPresetId,
  type PlotGridOptions,
  type PlotOverlayFn,
  type PlotToolMode,
  type ToolGhost,
  type ToolPointerEvent,
  type ViolationPin,
} from "./plot2d";
import css from "./kicad-editor.css" with { type: "text" };
import { drawReviewCallouts, resolveReviewFocus, type ResolvedReviewFocus, type ReviewFocusSpec } from "./review-focus";

addWords(CATALOGS);

export type KicadDocKind = "pcb" | "schematic";

export type KicadEditorTool =
  | "select"
  | "move"
  | "rotate"
  | "flip"
  | "delete"
  | "wire"
  | "bus"
  | "label"
  | "global_label"
  | "hier_label"
  | "track"
  | "via"
  | "zone"
  | "refill"
  | "measure";

export type KicadPanelTab = "layers" | "inspector" | "checks" | "sheets";

export interface KicadToolDef {
  id: KicadEditorTool;
  icon: KicadIconName;
  label: string;
  shortcut: string;
  group: "edit" | "draw" | "pcb" | "util";
  instant?: boolean;
}

export interface BloodSceneItem {
  uuid: string;
  kind: number;
  kindName?: string;
  ref?: string;
  value?: string;
  net?: string;
  layer?: number;
  layerName?: string;
  xNm?: number;
  yNm?: number;
  x0Nm?: number;
  y0Nm?: number;
  x1Nm?: number;
  y1Nm?: number;
  angleDeg?: number;
  widthNm?: number;
  drillNm?: number;
  footprint?: string;
  sheetFile?: string;
  sheetName?: string;
  fields?: Record<string, string>;
}

export interface BloodSceneLayer {
  id: number;
  name: string;
  color?: string;
  visible?: boolean;
  active?: boolean;
  opacity?: number;
}

export interface BloodSceneSnapshot {
  revision?: number;
  docKind?: KicadDocKind;
  items: BloodSceneItem[];
  layers: BloodSceneLayer[];
  presentMask?: number;
  activeLayer?: number;
  dirty?: boolean;
  leases?: KicadCoeditLease[];
}

export interface KicadEditorViolation {
  id: string;
  severity: "error" | "warning" | "info";
  rule: string;
  message: string;
  xMm?: number;
  yMm?: number;
  items?: string[];
}

export interface KicadCoeditLease {
  id: string;
  actor: string;
  human: boolean;
  label?: string;
  items?: string[];
  boxMm?: [number, number, number, number];
  conflict?: boolean;
}

export interface KicadSheetNode {
  uuid: string;
  name: string;
  file: string;
  depth: number;
}

export interface KicadEditorCallbacks {
  hub: HubClient;
  getRoot: () => string;
  getPath: () => string;
  getRootPath?: () => string;
  getDocKind: () => KicadDocKind;
  onToolChange?: (mode: PlotToolMode) => void;
  onGridChange?: (opts: PlotGridOptions) => void;
  onLayerMasksChange?: (masks: LayerMasks) => void;
  onRatsnestToggle?: (visible: boolean) => void;
  onHighlightItems?: (ids?: Set<number>) => void;
  onOverlayChange?: (overlay: PlotOverlayFn | null) => void;
  onFocusBoxMm?: (boxMm: [number, number, number, number]) => void;
  onFocusWorldMm?: (xMm: number, yMm: number) => void;
  onFitView?: () => void;
  onGhostChange?: (ghost: ToolGhost | null) => void;
  onViolationsChange?: (pins: ViolationPin[]) => void;
  onLeasesChange?: (leases: CoeditLeaseOverlay[]) => void;
  onOpenSheet?: (sheetFile: string) => void;
  dockMarkup?: (toolbar?: HTMLElement) => void;
  onOpen3D?: () => void;
  onFixViolation?: (v: KicadEditorViolation) => void;
  onSceneReloaded?: (scene: BloodSceneSnapshot, rawFfi?: unknown) => void;
  /** There is no scene to edit (no Backplane-eCAD on the hub, or it cannot read the file). */
  onSceneFailed?: (why: string) => void;
  /** A phone: the side panel (layers, inspector, checks) waits for its button. */
  narrow?: boolean;
}

export const GRID_STEPS_MM: ReadonlyArray<number> = [0.05, 0.1, 0.25, 0.5, 1.0, 1.27, 2.54];

const ITEM_KIND_SHEET = 27;

const ITEM_KIND_NAMES: Record<number, string> = {
  1: "Footprint",
  2: "Pad",
  3: "Track",
  4: "Via",
  5: "Zone",
  6: "Graphic",
  7: "Text",
  8: "Dimension",
  20: "Symbol",
  21: "Pin",
  22: "Wire",
  23: "Bus",
  24: "Junction",
  25: "No-Connect",
  26: "Label",
  27: "Sheet",
  28: "Sheet Pin",
  29: "Field",
  30: "Image",
};

const PCB_TOOLS: ReadonlyArray<KicadToolDef> = [
  { id: "select", icon: "select", label: "Select", shortcut: "Esc", group: "edit" },
  { id: "move", icon: "move", label: "Move", shortcut: "M", group: "edit" },
  { id: "rotate", icon: "rotate", label: "Rotate 90°", shortcut: "R", group: "edit", instant: true },
  { id: "flip", icon: "flip", label: "Flip Side", shortcut: "F", group: "edit", instant: true },
  { id: "delete", icon: "delete", label: "Delete", shortcut: "Del", group: "edit", instant: true },
  { id: "track", icon: "track", label: "Route Track", shortcut: "X", group: "pcb" },
  { id: "via", icon: "via", label: "Place Via", shortcut: "V", group: "pcb" },
  { id: "zone", icon: "zone", label: "Draw Zone", shortcut: "Z", group: "pcb" },
  { id: "refill", icon: "refill", label: "Refill Zones", shortcut: "B", group: "pcb", instant: true },
  { id: "measure", icon: "measure", label: "Measure", shortcut: "Shift+M", group: "util" },
];

const SCHEMATIC_TOOLS: ReadonlyArray<KicadToolDef> = [
  { id: "select", icon: "select", label: "Select", shortcut: "Esc", group: "edit" },
  { id: "move", icon: "move", label: "Move", shortcut: "M", group: "edit" },
  { id: "rotate", icon: "rotate", label: "Rotate 90°", shortcut: "R", group: "edit", instant: true },
  { id: "flip", icon: "mirror", label: "Mirror", shortcut: "F", group: "edit", instant: true },
  { id: "delete", icon: "delete", label: "Delete", shortcut: "Del", group: "edit", instant: true },
  { id: "wire", icon: "wire", label: "Draw Wire", shortcut: "W", group: "draw" },
  { id: "bus", icon: "bus", label: "Draw Bus", shortcut: "U", group: "draw" },
  { id: "label", icon: "label", label: "Local Label", shortcut: "L", group: "draw" },
  { id: "global_label", icon: "global-label", label: "Global Label", shortcut: "Shift+L", group: "draw" },
  { id: "hier_label", icon: "hier-label", label: "Hier. Label", shortcut: "H", group: "draw" },
  { id: "measure", icon: "measure", label: "Measure", shortcut: "Shift+M", group: "util" },
];

export function toolsForDocKind(kind: KicadDocKind): ReadonlyArray<KicadToolDef> {
  return kind === "schematic" ? SCHEMATIC_TOOLS : PCB_TOOLS;
}

export function toolToPlotMode(tool: KicadEditorTool): PlotToolMode {
  switch (tool) {
    case "select":
      return "select";
    case "move":
      return "move";
    case "wire":
      return "wire";
    case "bus":
      return "bus";
    case "label":
    case "global_label":
    case "hier_label":
      return "label";
    case "track":
      return "track";
    case "via":
      return "via";
    case "zone":
      return "zone";
    case "measure":
      return "measure";
    default:
      return "select";
  }
}

export function formatCoord(mm: number, units: "mm" | "mil"): string {
  if (!Number.isFinite(mm)) return "0.00";
  if (units === "mil") {
    return `${(mm / 0.0254).toFixed(1)} mil`;
  }
  return `${mm.toFixed(2)} mm`;
}

export function nmToMm(nm: number | undefined): number {
  if (typeof nm !== "number" || !Number.isFinite(nm)) return 0;
  return Math.round((nm / 1e6) * 10000) / 10000;
}

export function itemKindLabel(item: BloodSceneItem): string {
  return item.kindName || ITEM_KIND_NAMES[item.kind] || `Item #${item.kind}`;
}

export interface EditOpBuildResult {
  ops: Array<Record<string, unknown>>;
  message: string;
}

export function buildMoveOp(item: BloodSceneItem, xMm: number, yMm: number): EditOpBuildResult {
  const target: Record<string, unknown> = item.uuid
    ? { id: item.uuid, at: [roundMm(xMm), roundMm(yMm)] }
    : { ref: item.ref ?? "", at: [roundMm(xMm), roundMm(yMm)] };
  return {
    ops: [{ move: target }],
    message: `Move ${item.ref || itemKindLabel(item)} to (${roundMm(xMm)}, ${roundMm(yMm)}) mm`,
  };
}

export function buildRotateOp(item: BloodSceneItem, deltaDeg = 90): EditOpBuildResult {
  const next = (((item.angleDeg ?? 0) + deltaDeg) % 360 + 360) % 360;
  const target: Record<string, unknown> = item.uuid
    ? { id: item.uuid, rot: next }
    : { ref: item.ref ?? "", rot: next };
  return {
    ops: [{ set: target }],
    message: `Rotate ${item.ref || itemKindLabel(item)} to ${next}°`,
  };
}

export function buildFlipOp(item: BloodSceneItem): EditOpBuildResult {
  const target: Record<string, unknown> = item.uuid ? { id: item.uuid } : { ref: item.ref ?? "" };
  return {
    ops: [{ flip: target }],
    message: `Flip ${item.ref || itemKindLabel(item)}`,
  };
}

export function buildDeleteOp(item: BloodSceneItem): EditOpBuildResult {
  const target: Record<string, unknown> = item.uuid ? { id: item.uuid } : { ref: item.ref ?? "" };
  return {
    ops: [{ delete: target }],
    message: `Delete ${item.ref || itemKindLabel(item)}`,
  };
}

export function buildWireOp(pointsMm: Array<[number, number]>, isBus = false): EditOpBuildResult {
  const pts = pointsMm.map(([x, y]) => [roundMm(x), roundMm(y)]);
  return {
    ops: [{ add: isBus ? { bus: pts } : { wire: pts } }],
    message: isBus ? `Draw bus (${pts.length} pts)` : `Draw wire (${pts.length} pts)`,
  };
}

export function buildLabelOp(
  text: string,
  atMm: [number, number],
  type: "local" | "global" | "hier" = "local"
): EditOpBuildResult {
  return {
    ops: [
      {
        add: {
          label: {
            text: sanitizeGlyphText(text),
            at: [roundMm(atMm[0]), roundMm(atMm[1])],
            type,
          },
        },
      },
    ],
    message: `Place ${type} label "${sanitizeGlyphText(text)}"`,
  };
}

export function buildTrackOp(
  pointsMm: Array<[number, number]>,
  layer: string,
  widthMm = 0.25,
  net?: string
): EditOpBuildResult {
  const ops: Array<Record<string, unknown>> = [];
  for (let i = 0; i + 1 < pointsMm.length; i++) {
    const seg: Record<string, unknown> = {
      start: [roundMm(pointsMm[i][0]), roundMm(pointsMm[i][1])],
      end: [roundMm(pointsMm[i + 1][0]), roundMm(pointsMm[i + 1][1])],
      width: widthMm,
      layer,
    };
    if (net) seg.net = net;
    ops.push({ add: { track: seg } });
  }
  return {
    ops,
    message: `Route ${ops.length} track segment${ops.length === 1 ? "" : "s"} on ${layer}`,
  };
}

export function buildViaOp(
  atMm: [number, number],
  sizeMm = 0.6,
  drillMm = 0.3,
  net?: string
): EditOpBuildResult {
  const via: Record<string, unknown> = {
    at: [roundMm(atMm[0]), roundMm(atMm[1])],
    size: sizeMm,
    drill: drillMm,
  };
  if (net) via.net = net;
  return {
    ops: [{ add: { via } }],
    message: `Place via at (${roundMm(atMm[0])}, ${roundMm(atMm[1])}) mm`,
  };
}

export function buildZoneOp(
  pointsMm: Array<[number, number]>,
  layer: string,
  net: string
): EditOpBuildResult {
  const pts = pointsMm.map(([x, y]) => [roundMm(x), roundMm(y)]);
  return {
    ops: [
      {
        add: {
          zone: {
            net,
            layer,
            outline: pts,
          },
        },
      },
    ],
    message: `Add zone (${net}) on ${layer}`,
  };
}

export function buildPropertiesOp(
  item: BloodSceneItem,
  patch: {
    xMm?: number;
    yMm?: number;
    rot?: number;
    value?: string;
    footprint?: string;
    fields?: Record<string, string>;
  }
): EditOpBuildResult {
  // Only what the person changed: a field the scene did not carry shows empty, and an
  // untouched empty field must never blank the design's own value.
  const ops: Array<Record<string, unknown>> = [];
  const idKey = item.uuid ? { id: item.uuid } : { ref: item.ref ?? "" };
  const moved = (now: number | undefined, nm: number | undefined) =>
    typeof now === "number" && Number.isFinite(now) && roundMm(now) !== nmToMm(nm);
  if (moved(patch.xMm, item.xNm) || moved(patch.yMm, item.yNm)) {
    const at = [patch.xMm, patch.yMm].map((v, i) =>
      typeof v === "number" && Number.isFinite(v) ? roundMm(v) : nmToMm(i ? item.yNm : item.xNm));
    ops.push({ move: { ...idKey, at } });
  }
  const setObj: Record<string, unknown> = { ...idKey };
  let hasSet = false;
  if (typeof patch.rot === "number" && Number.isFinite(patch.rot) && patch.rot !== (item.angleDeg ?? 0)) {
    setObj.rot = patch.rot;
    hasSet = true;
  }
  if (typeof patch.value === "string" && patch.value !== (item.value ?? "")) {
    setObj.value = patch.value;
    hasSet = true;
  }
  const fp = patch.footprint?.trim();
  if (fp && fp !== (item.footprint ?? "")) {
    setObj.footprint = fp;
    hasSet = true;
  }
  const fields = Object.fromEntries(
    Object.entries(patch.fields ?? {}).filter(([k, v]) => v !== (item.fields?.[k] ?? "")));
  if (Object.keys(fields).length > 0) {
    setObj.fields = fields;
    hasSet = true;
  }
  if (hasSet) ops.push({ set: setObj });
  return {
    ops,
    message: `Update properties of ${item.ref || itemKindLabel(item)}`,
  };
}

export function normalizeBloodSceneReply(raw: unknown, fallbackKind: KicadDocKind): BloodSceneSnapshot {
  if (!raw || typeof raw !== "object") {
    return { docKind: fallbackKind, items: [], layers: [] };
  }
  const obj = raw as Record<string, unknown>;
  const rawItems = Array.isArray(obj.items) ? obj.items : [];
  const items: BloodSceneItem[] = rawItems.map((entry, idx) => {
    const it = (entry && typeof entry === "object" ? entry : {}) as Record<string, unknown>;
    const xNm = typeof it.xNm === "number" ? it.xNm : typeof it.at_x === "number" ? it.at_x : typeof it.x0 === "number" ? it.x0 : undefined;
    const yNm = typeof it.yNm === "number" ? it.yNm : typeof it.at_y === "number" ? it.at_y : typeof it.y0 === "number" ? it.y0 : undefined;
    const rawAngle = typeof it.angleDeg === "number" ? it.angleDeg : typeof it.angle === "number" ? it.angle : undefined;
    // Blood FFI stores angle in decidegrees (tenths of a degree) when |angle| > 360 or integer angle; normalize cleanly.
    const angleDeg = typeof rawAngle === "number" ? (Math.abs(rawAngle) > 360 ? rawAngle / 10 : rawAngle) : undefined;
    return {
      uuid: typeof it.uuid === "string" ? it.uuid : `item-${idx}`,
      kind: typeof it.kind === "number" ? it.kind : 0,
      kindName: typeof it.kindName === "string" ? it.kindName : undefined,
      ref: typeof it.ref === "string" ? it.ref : typeof it.name === "string" ? it.name : undefined,
      value: typeof it.value === "string" ? it.value : undefined,
      net: typeof it.net === "string" ? it.net : undefined,
      layer: typeof it.layer === "number" ? it.layer : undefined,
      layerName: typeof it.layerName === "string" ? it.layerName : undefined,
      xNm,
      yNm,
      x0Nm: typeof it.x0Nm === "number" ? it.x0Nm : typeof it.x0 === "number" ? it.x0 : undefined,
      y0Nm: typeof it.y0Nm === "number" ? it.y0Nm : typeof it.y0 === "number" ? it.y0 : undefined,
      x1Nm: typeof it.x1Nm === "number" ? it.x1Nm : typeof it.x1 === "number" ? it.x1 : undefined,
      y1Nm: typeof it.y1Nm === "number" ? it.y1Nm : typeof it.y1 === "number" ? it.y1 : undefined,
      angleDeg,
      widthNm: typeof it.widthNm === "number" ? it.widthNm : undefined,
      drillNm: typeof it.drillNm === "number" ? it.drillNm : undefined,
      footprint: typeof it.footprint === "string" ? it.footprint : undefined,
      sheetFile: typeof it.sheetFile === "string" ? it.sheetFile : undefined,
      sheetName: typeof it.sheetName === "string" ? it.sheetName : undefined,
      fields: it.fields && typeof it.fields === "object" ? (it.fields as Record<string, string>) : undefined,
    };
  });
  const rawLayers = Array.isArray(obj.layers) ? obj.layers : [];
  const layers: BloodSceneLayer[] = rawLayers.map((entry, idx) => {
    const l = (entry && typeof entry === "object" ? entry : {}) as Record<string, unknown>;
    const name = typeof l.name === "string" ? l.name : `Layer ${idx}`;
    // The canvas masks work on plot layer indexes, so the panel speaks those, not KiCad's ids.
    const [id, color] = bloodLayerIndexAndColor(typeof l.id === "number" ? l.id : -1, name);
    return {
      id,
      name,
      color: typeof l.color === "string" ? l.color : `#${color.toString(16).padStart(6, "0")}`,
      visible: typeof l.visible === "boolean" ? l.visible : true,
      active: typeof l.active === "boolean" ? l.active : undefined,
      opacity: typeof l.opacity === "number" ? l.opacity : undefined,
    };
  });
  return {
    revision: typeof obj.revision === "number" ? obj.revision : undefined,
    docKind: (obj.docKind === "pcb" || obj.docKind === "schematic") ? obj.docKind : fallbackKind,
    items,
    layers,
    presentMask: typeof obj.presentMask === "number" ? obj.presentMask : layers.reduce((m, l) => l.id >= 32 ? m : (m | (1 << l.id)) >>> 0, 0) || undefined,
    activeLayer: typeof obj.activeLayer === "number" ? obj.activeLayer : undefined,
    dirty: typeof obj.dirty === "boolean" ? obj.dirty : typeof obj.dirty === "number" ? obj.dirty !== 0 : undefined,
    leases: Array.isArray(obj.leases) ? (obj.leases as KicadCoeditLease[]) : undefined,
  };
}

export function resolveSheetPath(currentDocPath: string, sheetFile: string): string {
  const clean = sheetFile.trim();
  if (!clean) return "";
  if (clean.startsWith("/") || /^[a-zA-Z]:[\\/]/.test(clean)) return clean;
  const normDoc = currentDocPath.replace(/\\/g, "/");
  const slash = normDoc.lastIndexOf("/");
  const baseDir = slash >= 0 ? normDoc.slice(0, slash) : "";
  const joined = baseDir ? `${baseDir}/${clean.replace(/\\/g, "/")}` : clean.replace(/\\/g, "/");
  const abs = joined.startsWith("/");
  const parts: string[] = [];
  for (const seg of joined.split("/")) {
    if (!seg || seg === ".") continue;
    if (seg === ".." && parts.length > 0 && parts[parts.length - 1] !== "..") parts.pop();
    else parts.push(seg);
  }
  return (abs ? "/" : "") + parts.join("/");
}

export function extractSheetTree(scene: BloodSceneSnapshot | null): KicadSheetNode[] {
  if (!scene || !Array.isArray(scene.items)) return [];
  const out: KicadSheetNode[] = [];
  for (const it of scene.items) {
    if (it.kind === ITEM_KIND_SHEET || it.sheetFile) {
      const name = sanitizeGlyphText(it.sheetName || it.ref || it.value || "Sheet");
      const file = sanitizeGlyphText(it.sheetFile || "");
      if (file || name) {
        out.push({
          uuid: it.uuid,
          name,
          file: file || `${name}.kicad_sch`,
          depth: 1,
        });
      }
    }
  }
  return out;
}

/** Why an edit reply is not a finished, saved edit; "" when it is one. */
export function unsavedReason(res: unknown): string {
  if (!res || typeof res !== "object") return "";
  const r = res as Record<string, unknown>;
  const body = (r.message && typeof r.message === "object" ? r.message : {}) as Record<string, unknown>;
  const why = r.not_saved ?? body.not_saved;
  if (typeof why === "string" && why) return why;
  if (typeof r.error === "string" && r.error) return r.error;
  return r.saved === false ? "The change is not saved" : "";
}

/** Every finding of a DRC/ERC report, or null when the reply is no report: that is never a clean one. */
function checkRows(raw: unknown): unknown[] | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const rows: unknown[] = [];
  let report = false;
  const take = (v: unknown) => {
    if (Array.isArray(v)) {
      report = true;
      rows.push(...v);
    }
  };
  for (const k of ["violations", "findings", "unconnected_items", "schematic_parity"]) take(obj[k]);
  if (Array.isArray(obj.sheets)) {
    report = true;
    for (const sheet of obj.sheets) take((sheet as Record<string, unknown> | null)?.violations);
  }
  return report ? rows : null;
}

export function isCheckReport(raw: unknown): boolean {
  return checkRows(raw) !== null;
}

export function parseCheckViolations(raw: unknown): KicadEditorViolation[] {
  const list = checkRows(raw) ?? [];
  const out: KicadEditorViolation[] = [];
  let idx = 0;
  for (const entry of list) {
    if (!entry || typeof entry !== "object") continue;
    const e = entry as Record<string, unknown>;
    const sevRaw = String(e.severity ?? e.level ?? "error").toLowerCase();
    const severity: "error" | "warning" | "info" =
      sevRaw.includes("warn") ? "warning" : sevRaw.includes("info") ? "info" : "error";
    const rule = sanitizeGlyphText(String(e.type ?? e.rule ?? e.code ?? "check"));
    const message = sanitizeGlyphText(String(e.description ?? e.message ?? e.title ?? rule));
    let xMm: number | undefined;
    let yMm: number | undefined;
    if (typeof e.x_mm === "number" && typeof e.y_mm === "number") {
      xMm = e.x_mm;
      yMm = e.y_mm;
    } else if (Array.isArray(e.at) && e.at.length >= 2 && typeof e.at[0] === "number" && typeof e.at[1] === "number") {
      xMm = e.at[0];
      yMm = e.at[1];
    } else if (e.pos && typeof e.pos === "object") {
      const p = e.pos as Record<string, unknown>;
      if (typeof p.x === "number" && typeof p.y === "number") {
        xMm = p.x;
        yMm = p.y;
      }
    }
    // kicad-cli puts the place on the items, not on the violation.
    if (xMm === undefined && Array.isArray(e.items)) {
      const pos = (e.items as Array<{ pos?: { x?: unknown; y?: unknown } } | null>).find((i) => i?.pos)?.pos;
      if (typeof pos?.x === "number" && typeof pos.y === "number") {
        xMm = pos.x;
        yMm = pos.y;
      }
    }
    const items = Array.isArray(e.items)
      ? e.items
          .map((x) => sanitizeGlyphText(String(x && typeof x === "object" ? (x as { description?: unknown }).description ?? "" : x)))
          .filter(Boolean)
      : undefined;
    out.push({
      id: String(e.id ?? `v-${idx++}`),
      severity,
      rule,
      message,
      xMm,
      yMm,
      items,
    });
  }
  return out;
}

export type ShortcutAction =
  | { type: "tool"; tool: KicadEditorTool }
  | { type: "undo" }
  | { type: "redo" }
  | { type: "save" }
  | { type: "fit" }
  | { type: "cancel" };

export function shortcutToAction(
  ev: { key: string; code?: string; ctrlKey?: boolean; metaKey?: boolean; shiftKey?: boolean; altKey?: boolean },
  kind: KicadDocKind
): ShortcutAction | null {
  const mod = Boolean(ev.ctrlKey || ev.metaKey);
  const k = shortcutKey(ev);
  if (mod && !ev.altKey && k === "z") return ev.shiftKey ? { type: "redo" } : { type: "undo" };
  if (mod && !ev.altKey && k === "y") return { type: "redo" };
  if (mod && !ev.altKey && k === "s") return { type: "save" };
  if (mod || ev.altKey) return null;

  if (k === "escape") return { type: "cancel" };
  if (k === "home") return { type: "fit" };
  if (k === "delete" || k === "backspace") return { type: "tool", tool: "delete" };
  if (k === "m" && ev.shiftKey) return { type: "tool", tool: "measure" };
  if (k === "m") return { type: "tool", tool: "move" };
  if (k === "r") return { type: "tool", tool: "rotate" };
  if (k === "f") return { type: "tool", tool: "flip" };

  if (kind === "pcb") {
    if (k === "x") return { type: "tool", tool: "track" };
    if (k === "v") return { type: "tool", tool: "via" };
    if (k === "z") return { type: "tool", tool: "zone" };
    if (k === "b") return { type: "tool", tool: "refill" };
  } else {
    if (k === "w") return { type: "tool", tool: "wire" };
    if (k === "u") return { type: "tool", tool: "bus" };
    if (k === "l" && ev.shiftKey) return { type: "tool", tool: "global_label" };
    if (k === "l") return { type: "tool", tool: "label" };
    if (k === "h") return { type: "tool", tool: "hier_label" };
  }
  return null;
}

export function matchesReviewFocusPath(payloadPath: unknown, currentPath: string): boolean {
  if (typeof payloadPath !== "string" || !payloadPath.trim()) return true;
  if (!currentPath) return false;
  return payloadPath.replace(/\\/g, "/") === currentPath.replace(/\\/g, "/");
}

function roundMm(v: number): number {
  return Math.round(v * 10000) / 10000;
}

function iconBtn(
  icon: KicadIconName,
  label: string,
  opts?: { compact?: boolean; shortcut?: string; testId?: string; className?: string }
): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "bp-ke-btn" + (opts?.compact ? " is-compact" : "") + (opts?.className ? ` ${opts.className}` : "");
  btn.title = opts?.shortcut ? `${label} (${opts.shortcut})` : label;
  btn.setAttribute("aria-label", label);
  if (opts?.testId) btn.setAttribute("data-testid", opts.testId);
  btn.appendChild(kicadIcon(icon, undefined, 15));
  if (!opts?.compact) {
    const span = document.createElement("span");
    span.className = "bp-ke-btn-lbl";
    span.textContent = label;
    btn.appendChild(span);
  }
  return btn;
}

let styled = false;
/** A constructed sheet: the page's CSP refuses a <style> element. */
function adoptStyles(): void {
  if (styled || typeof CSSStyleSheet === "undefined") return;
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(css);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  styled = true;
}

export class KicadWebEditor {
  public readonly root: HTMLElement;
  private cb: KicadEditorCallbacks;

  private topBar: HTMLElement;
  private leaseBar: HTMLElement;
  private reviewBar: HTMLElement;
  private leftRail: HTMLElement;
  private rightPanel: HTMLElement;
  private panelTabsEl: HTMLElement;
  private panelBodyEl: HTMLElement;
  private statusBar: HTMLElement;
  private coordEl: HTMLElement;
  private statusMsgEl: HTMLElement;
  private labelPopover: HTMLElement;

  private activeTool: KicadEditorTool = "select";
  private activePanel: KicadPanelTab | null = "layers";
  private grid: PlotGridOptions = { visible: true, stepMm: 1.27, style: "dots", snap: true };
  private units: "mm" | "mil" = "mm";
  private ratsnestVisible = true;
  private netHighlightOn = false;
  private activeLayerName = "F.Cu";
  private layerMasks: LayerMasks = { off: 0, dim: 0, lift: 255, opacities: {} };
  private layerOpacities: Record<number, number> = {};
  private layerPreset: LayerPresetId = "all";

  private sceneFailed = false;
  private scene: BloodSceneSnapshot | null = null;
  private selectedItem: BloodSceneItem | null = null;
  private violations: KicadEditorViolation[] = [];
  private leases: KicadCoeditLease[] = [];
  private reviewSpec: ReviewFocusSpec | null = null;
  private reviewResolved: ResolvedReviewFocus = resolveReviewFocus(null, []);
  private reviewHydrated: { root: string; path: string } | null = null;
  private destroyed = false;
  private loadSeq = 0;
  private draftPoints: Array<[number, number]> = [];
  private measureStart: [number, number] | null = null;
  private dirty = false;
  private checked = false;
  private busy = false;
  private statusText = "";
  private statusTone: "normal" | "ok" | "warn" | "bad" = "normal";

  private onKeyDownBound: (e: KeyboardEvent) => void;
  private onReviewFocusBound: (e: Event) => void;
  private unsubHubFrame: (() => void) | null = null;

  constructor(cb: KicadEditorCallbacks) {
    adoptStyles();
    this.cb = cb;
    if (cb.narrow) this.activePanel = null;

    this.root = document.createElement("div");
    this.root.className = "bp-ke-shell";
    this.root.setAttribute("data-testid", "kicad-blood-editor");

    this.topBar = document.createElement("div");
    this.topBar.className = "bp-ke-topbar";
    this.topBar.setAttribute("data-testid", "kicad-editor-topbar");

    this.leaseBar = document.createElement("div");
    this.leaseBar.className = "bp-ke-leasebar bp-hidden";
    this.leaseBar.setAttribute("data-testid", "kicad-editor-leasebar");

    this.reviewBar = document.createElement("div");
    this.reviewBar.className = "bp-ke-leasebar bp-hidden";
    this.reviewBar.setAttribute("data-testid", "kicad-review-focus-bar");

    this.leftRail = document.createElement("div");
    this.leftRail.className = "bp-ke-tools";
    this.leftRail.setAttribute("data-testid", "kicad-editor-tools");

    this.rightPanel = document.createElement("aside");
    this.rightPanel.className = "bp-ke-panel";
    this.rightPanel.setAttribute("data-testid", "kicad-editor-panel");

    this.panelTabsEl = document.createElement("div");
    this.panelTabsEl.className = "bp-ke-panel-tabs";
    this.panelBodyEl = document.createElement("div");
    this.panelBodyEl.className = "bp-ke-panel-body";
    this.rightPanel.append(this.panelTabsEl, this.panelBodyEl);

    this.statusBar = document.createElement("div");
    this.statusBar.className = "bp-ke-status";
    this.coordEl = document.createElement("span");
    this.coordEl.className = "bp-ke-coords";
    this.coordEl.textContent = "X 0.00 mm · Y 0.00 mm";
    this.statusMsgEl = document.createElement("span");
    this.statusMsgEl.className = "bp-ke-status-msg";
    this.statusBar.append(this.coordEl, this.statusMsgEl);

    this.labelPopover = document.createElement("div");
    this.labelPopover.className = "bp-ke-label-pop bp-hidden";

    this.root.append(this.topBar, this.leaseBar, this.reviewBar, this.leftRail, this.rightPanel, this.labelPopover, this.statusBar);

    this.onKeyDownBound = (e) => this.handleKeyDown(e);
    this.onReviewFocusBound = (e) => this.setReviewFocus(((e as CustomEvent).detail ?? null) as ReviewFocusSpec | null);
    window.addEventListener("keydown", this.onKeyDownBound);
    window.addEventListener("backplane:review-focus", this.onReviewFocusBound);
    if (typeof this.cb.hub.onFrame === "function") {
      this.unsubHubFrame = this.cb.hub.onFrame((f) => {
        if (f.t === "d" && typeof f.k === "string" && f.k.startsWith("kicad.review.focus")) {
          const payload = ((f as Record<string, unknown>).v ?? (f as Record<string, unknown>).data ?? f) as Record<string, unknown> | null;
          if (payload && !matchesReviewFocusPath(payload.path, this.cb.getPath())) return;
          this.setReviewFocus(payload as ReviewFocusSpec | null);
        }
      });
    }

    this.renderAll();
  }

  public destroy(): void {
    this.destroyed = true;
    window.removeEventListener("keydown", this.onKeyDownBound);
    window.removeEventListener("backplane:review-focus", this.onReviewFocusBound);
    this.unsubHubFrame?.();
    this.unsubHubFrame = null;
    this.cb.dockMarkup?.();
    this.root.remove();
  }

  public getActiveTool(): KicadEditorTool {
    return this.activeTool;
  }

  public setTool(tool: KicadEditorTool): void {
    const kind = this.cb.getDocKind();
    const def = toolsForDocKind(kind).find((d) => d.id === tool);
    if (def?.instant) {
      void this.runInstantTool(tool);
      return;
    }
    this.draftPoints = [];
    this.measureStart = null;
    this.hideLabelPopover();
    this.cb.onGhostChange?.(null);
    this.activeTool = tool;
    this.cb.onToolChange?.(toolToPlotMode(tool));
    this.setStatus(def ? `${def.label} (${def.shortcut})` : tool, "normal");
    this.renderLeftRail();
  }

  public setScene(scene: BloodSceneSnapshot): void {
    this.sceneFailed = false;
    this.scene = scene;
    if (scene.dirty !== undefined) this.dirty = scene.dirty;
    if (scene.leases) {
      this.setLeases(scene.leases);
    }
    if (scene.layers.length > 0) {
      const act = scene.layers.find((l) => l.active) ?? scene.layers[0];
      if (act) this.activeLayerName = act.name;
    }
    if (this.selectedItem) {
      const refreshed = scene.items.find((i) => i.uuid === this.selectedItem?.uuid) ?? null;
      this.selectedItem = refreshed;
    }
    if (this.reviewSpec) {
      this.applyReviewFocus(this.reviewSpec);
    }
    this.renderAll();
  }

  private current(root: string, path: string, seq = this.loadSeq): boolean {
    return !this.destroyed && seq === this.loadSeq && root === this.cb.getRoot() && path === this.cb.getPath();
  }

  private async hydrateReviewFocus(root: string, path: string, seq: number): Promise<void> {
    try {
      const res = await this.cb.hub.rpc<Record<string, unknown> | null>("kicad.blood.review_focus", { root, path });
      if (!res || typeof res !== "object") return;
      if (!this.current(root, path, seq) || !matchesReviewFocusPath(res.path, path)) return;
      if (res.active === true) {
        this.setReviewFocus(res as ReviewFocusSpec);
      }
    } catch {
      // Hub without review_focus RPC: ignore quietly.
    } finally {
      // A superseded request must leave the next scene free to fetch its focus.
      if (this.current(root, path, seq)) this.reviewHydrated = { root, path };
    }
  }

  public setReviewFocus(spec: ReviewFocusSpec | null): void {
    this.reviewSpec = spec && spec.active !== false ? spec : null;
    this.applyReviewFocus(this.reviewSpec);
  }

  public clearReviewFocus(notifyHub = true): void {
    this.reviewSpec = null;
    this.applyReviewFocus(null);
    if (notifyHub) {
      const root = this.cb.getRoot();
      const path = this.cb.getPath();
      if (root && path) {
        void this.cb.hub.rpc("kicad.blood.review_focus", { root, path, clear: true }).catch(() => {});
      }
    }
  }

  private applyReviewFocus(spec: ReviewFocusSpec | null): void {
    this.reviewResolved = resolveReviewFocus(spec, this.scene?.items ?? []);
    this.renderReviewBar();
    const r = this.reviewResolved;
    this.cb.onHighlightItems?.(r.active && r.dimOthers ? r.focusedItemIndices : undefined);
    this.cb.onOverlayChange?.(
      r.active && r.callouts.length > 0
        ? (ctx, cx, cy, s, hw, hh, w, lt) => drawReviewCallouts(r.callouts, ctx, cx, cy, s, hw, hh, w, lt)
        : null
    );
    if (r.showRatsnest) this.cb.onRatsnestToggle?.(true);
    if (r.bboxMm) this.cb.onFocusBoxMm?.(r.bboxMm);
  }

  private renderReviewBar(): void {
    const r = this.reviewResolved;
    if (!r.active) {
      this.reviewBar.classList.add("bp-hidden");
      this.reviewBar.replaceChildren();
      return;
    }
    this.reviewBar.classList.remove("bp-hidden");
    this.reviewBar.replaceChildren();

    const head = document.createElement("span");
    head.className = "bp-ke-lease-text";
    head.append(kicadIcon("cross-probe", undefined, 13), document.createTextNode(" " + r.title));
    this.reviewBar.appendChild(head);

    if (r.showLegend && r.legend.length > 0) {
      for (const entry of r.legend) {
        const chip = document.createElement("span");
        chip.className = "bp-ke-tag";
        const dot = document.createElement("span");
        dot.className = "bp-ke-swatch";
        dot.style.background = entry.color;
        chip.append(dot, document.createTextNode(" " + entry.name + (entry.count > 0 ? ` (${entry.count})` : "")));
        this.reviewBar.appendChild(chip);
      }
    }

    const clearBtn = iconBtn("error", "Clear Focus", { testId: "ke-clear-review-focus" });
    clearBtn.addEventListener("click", () => this.clearReviewFocus(true));
    this.reviewBar.appendChild(clearBtn);
  }

  /** Whether a live scene is loaded, so its items and the drawn frame agree. */
  public hasScene(): boolean {
    return this.scene !== null;
  }

  /** The scene items on a net, by index. */
  public netItems(net: string): Set<number> {
    const out = new Set<number>();
    this.scene?.items.forEach((it, i) => { if (it.net === net) out.add(i); });
    return out;
  }

  public selectByIndex(idx: number): void {
    const item = this.scene?.items[idx] ?? null;
    if (item) this.setSelectedItem(item);
  }

  public setSelectedItem(item: BloodSceneItem | null): void {
    this.selectedItem = item;
    if (this.netHighlightOn) this.cb.onHighlightItems?.(item?.net ? this.netItems(item.net) : undefined);
    if (item && this.activePanel === null) {
      this.activePanel = "inspector";
    }
    this.renderPanel();
    this.renderTopBar();
  }

  public setViolations(violations: KicadEditorViolation[]): void {
    this.violations = violations;
    const pins: ViolationPin[] = violations
      .filter((v) => typeof v.xMm === "number" && typeof v.yMm === "number")
      .map((v) => ({
        id: v.id,
        xMm: v.xMm!,
        yMm: v.yMm!,
        severity: v.severity,
        code: v.rule,
        message: v.message,
      }));
    this.cb.onViolationsChange?.(pins);
    this.renderTopBar();
    if (this.activePanel === "checks") this.renderPanelBody();
  }

  public setLeases(leases: KicadCoeditLease[]): void {
    this.leases = leases;
    const overlays: CoeditLeaseOverlay[] = leases
      .filter((l) => Array.isArray(l.boxMm) && l.boxMm.length === 4)
      .map((l) => ({
        id: l.id,
        actor: l.actor,
        human: l.human,
        label: l.label || l.actor,
        boxMm: l.boxMm!,
        conflict: l.conflict,
      }));
    this.cb.onLeasesChange?.(overlays);
    this.renderLeaseBar();
  }

  public setCursorWorldMm(xMm: number, yMm: number): void {
    const [sx, sy] = this.grid.snap ? snapToGridMm(xMm, yMm, this.grid.stepMm) : [xMm, yMm];
    this.coordEl.textContent = `X ${formatCoord(sx, this.units)} · Y ${formatCoord(sy, this.units)} · ${this.activeLayerName}`;
  }

  public async loadScene(): Promise<BloodSceneSnapshot | null> {
    const seq = ++this.loadSeq;
    const root = this.cb.getRoot();
    const path = this.cb.getPath();
    if (this.destroyed || !root || !path) return null;
    try {
      const res = await this.cb.hub.rpc<unknown>("kicad.blood.scene", { root, path });
      if (!this.current(root, path, seq)) return null;
      if (res && typeof res === "object") {
        const normalized = normalizeBloodSceneReply(res, this.cb.getDocKind());
        this.setScene(normalized);
        this.cb.onSceneReloaded?.(normalized, res);
        if (this.reviewHydrated?.root !== root || this.reviewHydrated.path !== path) {
          void this.hydrateReviewFocus(root, path, seq);
        }
        return normalized;
      }
      throw new Error("Missing Blood scene");
    } catch (err) {
      if (!this.current(root, path, seq)) return null;
      this.sceneFailed = true;
      // Without a live scene there is nothing safe to act on.
      this.scene = null;
      this.selectedItem = null;
      this.renderPanel();
      const why = err instanceof Error ? err.message : "Failed to load Blood scene";
      this.setStatus(why, "warn");
      this.cb.onSceneFailed?.(why);
    }
    return null;
  }

  public async dispatchEdit(ops: Array<Record<string, unknown>>, message: string): Promise<unknown> {
    const root = this.cb.getRoot();
    const path = this.cb.getPath();
    if (this.destroyed || !root || !path || ops.length === 0) return null;
    this.busy = true;
    this.setStatus(`${message}…`, "normal");
    this.renderTopBar();
    try {
      const res = await this.cb.hub.rpc("kicad.blood.edit", { root, path, ops, message });
      if (!this.current(root, path)) return null;
      const why = unsavedReason(res);
      const verb = Object.keys(ops[0])[0];
      if (verb !== "check") {
        // An edit is saved with its own call; undo and redo change only the open document.
        this.dirty = Boolean(why) || verb === "undo" || verb === "redo";
        await this.loadScene();
        if (!this.current(root, path)) return null;
      }
      this.setStatus(why || message, why ? "warn" : "ok");
      return res;
    } catch (err) {
      if (!this.current(root, path)) return null;
      const msg = err instanceof Error ? err.message : String(err);
      this.setStatus(msg, "bad");
      return null;
    } finally {
      this.busy = false;
      if (this.current(root, path)) this.renderTopBar();
    }
  }

  public handleToolPointer(ev: ToolPointerEvent): void {
    const [sx, sy] = ev.snappedMm;
    this.setCursorWorldMm(sx, sy);

    if (ev.phase === "move") {
      if (this.draftPoints.length > 0 && (this.activeTool === "wire" || this.activeTool === "bus" || this.activeTool === "track" || this.activeTool === "zone")) {
        this.cb.onGhostChange?.({
          kind: "polyline",
          pointsMm: [...this.draftPoints, [sx, sy]],
          widthMm: this.activeTool === "bus" ? 0.35 : 0.25,
          dashed: this.activeTool === "zone",
        });
      } else if (this.activeTool === "via") {
        this.cb.onGhostChange?.({ kind: "via", xMm: sx, yMm: sy, odMm: 0.6, drillMm: 0.3 });
      } else if (this.activeTool === "measure" && this.measureStart) {
        const dx = sx - this.measureStart[0];
        const dy = sy - this.measureStart[1];
        const dist = Math.hypot(dx, dy);
        this.cb.onGhostChange?.({
          kind: "polyline",
          pointsMm: [this.measureStart, [sx, sy]],
          dashed: true,
          label: `${formatCoord(dist, this.units)} (Δ${formatCoord(dx, this.units)}, Δ${formatCoord(dy, this.units)})`,
        });
      }
      return;
    }

    if (ev.phase !== "down" || ev.button !== 0) return;

    if (this.activeTool === "move" && this.selectedItem) {
      const req = buildMoveOp(this.selectedItem, sx, sy);
      void this.dispatchEdit(req.ops, req.message);
      this.setTool("select");
      return;
    }

    if (this.activeTool === "via") {
      const req = buildViaOp([sx, sy], 0.6, 0.3, this.selectedItem?.net);
      void this.dispatchEdit(req.ops, req.message);
      return;
    }

    if (this.activeTool === "label" || this.activeTool === "global_label" || this.activeTool === "hier_label") {
      const ltype = this.activeTool === "global_label" ? "global" : this.activeTool === "hier_label" ? "hier" : "local";
      this.openLabelPopover([sx, sy], ltype);
      return;
    }

    if (this.activeTool === "wire" || this.activeTool === "bus" || this.activeTool === "track" || this.activeTool === "zone") {
      const prev = this.draftPoints[this.draftPoints.length - 1];
      if (prev && Math.hypot(prev[0] - sx, prev[1] - sy) < 0.01 && this.draftPoints.length >= 2) {
        this.commitDraftPolyline();
        return;
      }
      this.draftPoints.push([sx, sy]);
      this.cb.onGhostChange?.({
        kind: "polyline",
        pointsMm: [...this.draftPoints],
        dashed: this.activeTool === "zone",
      });
      this.setStatus(`Point ${this.draftPoints.length} at (${roundMm(sx)}, ${roundMm(sy)}) — Enter to finish, Esc to cancel`, "normal");
      return;
    }

    if (this.activeTool === "measure") {
      if (!this.measureStart) {
        this.measureStart = [sx, sy];
        this.setStatus(`Measure from (${roundMm(sx)}, ${roundMm(sy)}) mm`, "normal");
      } else {
        const dx = sx - this.measureStart[0];
        const dy = sy - this.measureStart[1];
        const dist = Math.hypot(dx, dy);
        this.setStatus(`Distance: ${formatCoord(dist, this.units)} (ΔX ${formatCoord(dx, this.units)}, ΔY ${formatCoord(dy, this.units)})`, "ok");
        this.measureStart = null;
        this.cb.onGhostChange?.(null);
      }
    }
  }

  public commitDraftPolyline(): void {
    if (this.draftPoints.length < 2) {
      this.draftPoints = [];
      this.cb.onGhostChange?.(null);
      return;
    }
    const pts = [...this.draftPoints];
    this.draftPoints = [];
    this.cb.onGhostChange?.(null);

    if (this.activeTool === "wire") {
      const req = buildWireOp(pts, false);
      void this.dispatchEdit(req.ops, req.message);
    } else if (this.activeTool === "bus") {
      const req = buildWireOp(pts, true);
      void this.dispatchEdit(req.ops, req.message);
    } else if (this.activeTool === "track") {
      const req = buildTrackOp(pts, this.activeLayerName, 0.25, this.selectedItem?.net);
      void this.dispatchEdit(req.ops, req.message);
    } else if (this.activeTool === "zone" && pts.length >= 3) {
      const net = this.selectedItem?.net;
      if (!net) {
        this.setStatus("Select an item on the zone's net first", "warn");
        return;
      }
      const req = buildZoneOp(pts, this.activeLayerName, net);
      void this.dispatchEdit(req.ops, req.message);
    }
  }

  private async runInstantTool(tool: KicadEditorTool): Promise<void> {
    if (tool === "refill") {
      await this.dispatchEdit([{ refill: true }], "Refill copper zones");
      return;
    }
    if (!this.selectedItem) {
      this.setStatus(`Select an item first to ${tool}`, "warn");
      return;
    }
    if (tool === "rotate") {
      const req = buildRotateOp(this.selectedItem, 90);
      await this.dispatchEdit(req.ops, req.message);
    } else if (tool === "flip") {
      const req = buildFlipOp(this.selectedItem);
      await this.dispatchEdit(req.ops, req.message);
    } else if (tool === "delete") {
      const req = buildDeleteOp(this.selectedItem);
      await this.dispatchEdit(req.ops, req.message);
      this.selectedItem = null;
      this.renderPanelBody();
    }
  }

  private async runChecks(): Promise<void> {
    const root = this.cb.getRoot();
    const path = this.cb.getPath();
    const kind = this.cb.getDocKind();
    const label = kind === "schematic" ? "ERC" : "DRC";
    this.setStatus(`Running ${label}…`, "normal");
    const res = await this.dispatchEdit([{ check: true }], `Run ${label}`);
    if (!this.current(root, path)) return;
    this.checked = isCheckReport(res);
    if (!this.checked) {
      // dispatchEdit has shown the reason when the call itself failed.
      this.setViolations([]);
      if (res) this.setStatus(`${label} returned no report`, "bad");
      return;
    }
    const parsed = parseCheckViolations(res);
    this.setViolations(parsed);
    this.activePanel = "checks";
    this.renderPanel();
    const errs = parsed.filter((v) => v.severity === "error").length;
    const warns = parsed.filter((v) => v.severity === "warning").length;
    this.setStatus(`${label}: ${errs} errors, ${warns} warnings`, errs > 0 ? "bad" : warns > 0 ? "warn" : "ok");
  }

  private async requestTakeover(lease?: KicadCoeditLease): Promise<void> {
    const root = this.cb.getRoot();
    const path = this.cb.getPath();
    if (!root || !path) return;
    this.setStatus("Taking over co-edit lease…", "normal");
    try {
      await this.cb.hub.rpc("kicad.blood.takeover", {
        root,
        path,
        human: true,
        actor: lease?.actor ?? "",
        token: lease?.id ?? "",
      });
      if (!this.current(root, path)) return;
      this.setStatus("Human takeover active — agent paused", "ok");
      await this.loadScene();
    } catch (err) {
      if (!this.current(root, path)) return;
      this.setStatus(`Take over failed: ${err instanceof Error ? err.message : String(err)}`, "bad");
      await this.loadScene();
    }
  }

  private handleKeyDown(e: KeyboardEvent): void {
    const target = e.target as HTMLElement | null;
    if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable)) {
      return;
    }
    // A key belongs to the design only while the person is on it: Backspace elsewhere on the page
    // must not delete the selected part.
    const pane = this.root.parentElement;
    if (e.defaultPrevented || !pane || pane.classList.contains("bp-mark-active") || !(pane.matches(":hover") || pane.contains(document.activeElement))) return;
    if (e.key === "Enter" && this.draftPoints.length >= 2) {
      e.preventDefault();
      this.commitDraftPolyline();
      return;
    }
    const action = shortcutToAction(e, this.cb.getDocKind());
    if (!action) return;
    e.preventDefault();
    switch (action.type) {
      case "cancel":
        this.setTool("select");
        break;
      case "fit":
        this.cb.onFitView?.();
        break;
      case "undo":
        void this.dispatchEdit([{ undo: true }], "Undo");
        break;
      case "redo":
        void this.dispatchEdit([{ redo: true }], "Redo");
        break;
      case "save":
        void this.dispatchEdit([{ save: true }], "Save document");
        break;
      case "tool":
        this.setTool(action.tool);
        break;
    }
  }

  private openLabelPopover(atMm: [number, number], type: "local" | "global" | "hier"): void {
    this.labelPopover.replaceChildren();
    this.labelPopover.classList.remove("bp-hidden");

    const title = document.createElement("span");
    title.className = "bp-ke-pop-title";
    title.append(kicadIcon(type === "global" ? "global-label" : type === "hier" ? "hier-label" : "label", undefined, 14));
    const lbl = document.createElement("span");
    lbl.textContent = type === "global" ? "Global Label" : type === "hier" ? "Hierarchical Label" : "Net Label";
    title.appendChild(lbl);

    const input = document.createElement("input");
    input.type = "text";
    input.className = "bp-input bp-ke-pop-input";
    input.placeholder = "NET_NAME";
    input.setAttribute("data-testid", "kicad-label-input");

    const ok = iconBtn("check", "Place", { className: "is-primary" });
    const cancel = iconBtn("error", "Cancel", { compact: true });

    const commit = () => {
      const txt = input.value.trim();
      this.hideLabelPopover();
      if (!txt) return;
      const req = buildLabelOp(txt, atMm, type);
      void this.dispatchEdit(req.ops, req.message);
    };

    ok.addEventListener("click", commit);
    cancel.addEventListener("click", () => this.hideLabelPopover());
    input.addEventListener("keydown", (e) => {
      if (isImeEvent(e)) return;
      if (e.key === "Enter") { e.preventDefault(); commit(); }
      else if (e.key === "Escape") { e.preventDefault(); this.hideLabelPopover(); }
    });

    this.labelPopover.append(title, input, ok, cancel);
    requestAnimationFrame(() => input.focus());
  }

  private hideLabelPopover(): void {
    this.labelPopover.classList.add("bp-hidden");
    this.labelPopover.replaceChildren();
  }

  private setStatus(msg: string, tone: "normal" | "ok" | "warn" | "bad"): void {
    this.statusText = msg;
    this.statusTone = tone;
    this.statusMsgEl.textContent = msg;
    this.statusMsgEl.className = `bp-ke-status-msg tone-${tone}`;
  }

  public renderAll(): void {
    this.renderTopBar();
    this.renderLeaseBar();
    this.renderLeftRail();
    this.renderPanel();
    this.setStatus(this.statusText, this.statusTone);
  }

  private renderTopBar(): void {
    this.topBar.replaceChildren();
    const kind = this.cb.getDocKind();

    const undoBtn = iconBtn("undo", t("common.undo", "Undo"), { compact: true, shortcut: "Ctrl+Z", testId: "ke-undo" });
    undoBtn.disabled = this.busy;
    undoBtn.addEventListener("click", () => void this.dispatchEdit([{ undo: true }], "Undo"));

    const redoBtn = iconBtn("redo", t("common.redo", "Redo"), { compact: true, shortcut: "Ctrl+Y", testId: "ke-redo" });
    redoBtn.disabled = this.busy;
    redoBtn.addEventListener("click", () => void this.dispatchEdit([{ redo: true }], "Redo"));

    const saveBtn = iconBtn("save", t("common.save", "Save"), {
      compact: true,
      shortcut: "Ctrl+S",
      testId: "ke-save",
      className: this.dirty ? "is-dirty" : "",
    });
    saveBtn.disabled = this.busy;
    saveBtn.addEventListener("click", () =>
      void this.dispatchEdit([{ save: true }], "Save document")
    );

    const sep1 = document.createElement("span");
    sep1.className = "bp-ke-sep";

    const errCount = this.violations.filter((v) => v.severity === "error").length;
    const warnCount = this.violations.filter((v) => v.severity === "warning").length;
    const checkIcon: KicadIconName = kind === "schematic" ? "erc" : "drc";
    const checkLabel = kind === "schematic" ? "ERC" : "DRC";
    const checkBtn = iconBtn(checkIcon, checkLabel, { testId: "ke-check" });
    checkBtn.disabled = this.busy;
    if (errCount > 0 || warnCount > 0) {
      const badge = document.createElement("span");
      badge.className = `bp-ke-badge ${errCount > 0 ? "is-bad" : "is-warn"}`;
      badge.textContent = errCount > 0 ? String(errCount) : String(warnCount);
      checkBtn.appendChild(badge);
    }
    checkBtn.addEventListener("click", () => void this.runChecks());

    this.topBar.append(undoBtn, redoBtn, saveBtn, sep1, checkBtn);

    if (kind === "pcb") {
      const ratsBtn = iconBtn("ratsnest", "Ratsnest", {
        compact: true,
        testId: "ke-ratsnest",
        className: this.ratsnestVisible ? "is-on" : "",
      });
      ratsBtn.setAttribute("aria-pressed", String(this.ratsnestVisible));
      ratsBtn.addEventListener("click", () => {
        this.ratsnestVisible = !this.ratsnestVisible;
        this.cb.onRatsnestToggle?.(this.ratsnestVisible);
        this.renderTopBar();
      });
      this.topBar.appendChild(ratsBtn);
    }

    const netBtn = iconBtn("net", "Highlight Net", {
      compact: true,
      testId: "ke-net",
      className: this.netHighlightOn ? "is-on" : "",
    });
    netBtn.setAttribute("aria-pressed", String(this.netHighlightOn));
    netBtn.addEventListener("click", () => {
      this.netHighlightOn = !this.netHighlightOn;
      this.cb.onHighlightItems?.(this.netHighlightOn && this.selectedItem?.net ? this.netItems(this.selectedItem.net) : undefined);
      this.renderTopBar();
    });

    const gridWrap = document.createElement("label");
    gridWrap.className = "bp-ke-grid-wrap";
    gridWrap.title = "Grid step";
    gridWrap.appendChild(kicadIcon("grid", undefined, 14));
    const gridSel = document.createElement("select");
    gridSel.className = "bp-ke-select";
    gridSel.setAttribute("data-testid", "ke-grid-select");
    for (const step of GRID_STEPS_MM) {
      const opt = document.createElement("option");
      opt.value = String(step);
      opt.textContent = `${step} mm`;
      opt.selected = Math.abs(this.grid.stepMm - step) < 1e-6;
      gridSel.appendChild(opt);
    }
    gridSel.addEventListener("change", () => {
      const val = parseFloat(gridSel.value);
      if (Number.isFinite(val) && val > 0) {
        this.grid = { ...this.grid, stepMm: val };
        this.cb.onGridChange?.(this.grid);
      }
    });
    gridWrap.appendChild(gridSel);

    const unitsBtn = document.createElement("button");
    unitsBtn.type = "button";
    unitsBtn.className = "bp-ke-btn is-units";
    unitsBtn.textContent = this.units;
    unitsBtn.title = "Toggle mm / mil";
    unitsBtn.addEventListener("click", () => {
      this.units = this.units === "mm" ? "mil" : "mm";
      this.renderTopBar();
    });

    const fitBtn = iconBtn("fit", t("viewer.fit", "Fit"), { compact: true, shortcut: "Home", testId: "ke-fit" });
    fitBtn.addEventListener("click", () => this.cb.onFitView?.());

    const spacer = document.createElement("span");
    spacer.className = "bp-ke-spacer";

    this.topBar.append(netBtn, gridWrap, unitsBtn, fitBtn, spacer);

    if (kind === "pcb" && this.cb.onOpen3D) {
      const btn3d = iconBtn("3d", "SexyRendr 3D", { testId: "ke-open-3d", className: "is-3d" });
      btn3d.addEventListener("click", () => this.cb.onOpen3D?.());
      this.topBar.appendChild(btn3d);
    }

    const panelDefs: Array<{ id: KicadPanelTab; icon: KicadIconName; label: string }> = [
      { id: "layers", icon: "layers", label: "Layers" },
      { id: "inspector", icon: "properties", label: "Inspector" },
      { id: "checks", icon: kind === "schematic" ? "erc" : "drc", label: "Checks" },
    ];
    if (kind === "schematic") {
      panelDefs.push({ id: "sheets", icon: "sheet-tree", label: "Sheets" });
    }
    for (const p of panelDefs) {
      const btn = iconBtn(p.icon, p.label, {
        compact: true,
        testId: `ke-tab-${p.id}`,
        className: this.activePanel === p.id ? "is-on" : "",
      });
      btn.addEventListener("click", () => {
        this.activePanel = this.activePanel === p.id ? null : p.id;
        this.renderTopBar();
        this.renderPanel();
      });
      this.topBar.appendChild(btn);
    }
    this.cb.dockMarkup?.(this.topBar);
  }

  private renderLeaseBar(): void {
    const agentLeases = this.leases.filter((l) => !l.human);
    if (agentLeases.length === 0) {
      this.leaseBar.classList.add("bp-hidden");
      this.leaseBar.replaceChildren();
      return;
    }
    this.leaseBar.classList.remove("bp-hidden");
    this.leaseBar.replaceChildren();

    const lead = agentLeases[0];
    const icon = kicadIcon("agent", undefined, 14);
    const txt = document.createElement("span");
    txt.className = "bp-ke-lease-text";
    const extra = agentLeases.length > 1 ? ` (+${agentLeases.length - 1})` : "";
    txt.textContent = `${sanitizeGlyphText(lead.actor)}${extra} editing${lead.label ? ` · ${sanitizeGlyphText(lead.label)}` : ""}`;

    const takeBtn = iconBtn("takeover", "Take over", { testId: "ke-takeover", className: "is-primary" });
    takeBtn.addEventListener("click", () => void this.requestTakeover(lead));

    this.leaseBar.append(icon, txt, takeBtn);
  }

  private renderLeftRail(): void {
    this.leftRail.replaceChildren();
    const tools = toolsForDocKind(this.cb.getDocKind());
    let prevGroup = "";
    for (const def of tools) {
      if (prevGroup && prevGroup !== def.group) {
        const sep = document.createElement("div");
        sep.className = "bp-ke-rail-sep";
        this.leftRail.appendChild(sep);
      }
      prevGroup = def.group;
      const btn = iconBtn(def.icon, def.label, {
        compact: true,
        shortcut: def.shortcut,
        testId: `ke-tool-${def.id}`,
        className: this.activeTool === def.id ? "is-on" : "",
      });
      btn.setAttribute("aria-pressed", String(this.activeTool === def.id));
      btn.addEventListener("click", () => this.setTool(def.id));
      this.leftRail.appendChild(btn);
    }
  }

  private renderPanel(): void {
    if (!this.activePanel) {
      this.rightPanel.classList.add("bp-hidden");
      return;
    }
    this.rightPanel.classList.remove("bp-hidden");
    this.panelTabsEl.replaceChildren();
    const kind = this.cb.getDocKind();
    const tabs: Array<{ id: KicadPanelTab; icon: KicadIconName; label: string }> = [
      { id: "layers", icon: "layers", label: "Layers" },
      { id: "inspector", icon: "properties", label: "Inspect" },
      { id: "checks", icon: kind === "schematic" ? "erc" : "drc", label: "Checks" },
    ];
    if (kind === "schematic") {
      tabs.push({ id: "sheets", icon: "sheet-tree", label: "Sheets" });
    }
    for (const tab of tabs) {
      const el = document.createElement("button");
      el.type = "button";
      el.className = "bp-ke-ptab" + (this.activePanel === tab.id ? " is-on" : "");
      el.append(kicadIcon(tab.icon, undefined, 13));
      const lbl = document.createElement("span");
      lbl.textContent = tab.label;
      el.appendChild(lbl);
      el.addEventListener("click", () => {
        this.activePanel = tab.id;
        this.renderTopBar();
        this.renderPanel();
      });
      this.panelTabsEl.appendChild(el);
    }
    this.renderPanelBody();
  }

  private renderPanelBody(): void {
    this.panelBodyEl.replaceChildren();
    if (this.activePanel === "layers") this.renderLayersTab();
    else if (this.activePanel === "inspector") this.renderInspectorTab();
    else if (this.activePanel === "checks") this.renderChecksTab();
    else if (this.activePanel === "sheets") this.renderSheetsTab();
  }

  private renderLayersTab(): void {
    if (!this.scene) {
      const state = document.createElement("div");
      state.className = "bp-ke-empty";
      if (this.sceneFailed) {
        const retry = document.createElement("button");
        retry.className = "bp-ke-pill";
        retry.textContent = t("tools.retry", "Retry");
        retry.addEventListener("click", () => {
          retry.disabled = true;
          void this.loadScene();
        });
        state.appendChild(retry);
      } else {
        state.textContent = t("viewer.loading", "Loading…");
      }
      this.panelBodyEl.appendChild(state);
      return;
    }
    const layers = this.scene.layers;
    const presetsRow = document.createElement("div");
    presetsRow.className = "bp-ke-presets";
    const presentMask = this.scene?.presentMask ?? 0x01ffffff;
    for (const p of LAYER_PRESETS) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-ke-pill" + (this.layerPreset === p.id ? " is-on" : "");
      btn.textContent = p.label;
      btn.addEventListener("click", () => {
        this.layerPreset = p.id;
        const masks = applyLayerPreset(p.id, presentMask);
        const hidden = new Set(layers.filter(l => l.id >= 32 && p.id !== "all"
          && !(p.id === "copper" && l.name.toLowerCase().endsWith(".cu"))).map(l => l.id));
        this.layerMasks = { ...masks, hidden, opacities: { ...this.layerOpacities } };
        this.cb.onLayerMasksChange?.(this.layerMasks);
        this.renderPanelBody();
      });
      presetsRow.appendChild(btn);
    }
    this.panelBodyEl.appendChild(presetsRow);

    const list = document.createElement("div");
    list.className = "bp-ke-layer-list";
    for (const l of layers) {
      const isOff = layerHidden(this.layerMasks, l.id);
      const opacity = this.layerOpacities[l.id] ?? l.opacity ?? 1;
      const row = document.createElement("div");
      row.className = "bp-ke-layer-row" + (this.activeLayerName === l.name ? " is-active" : "") + (isOff ? " is-off" : "");

      const eye = document.createElement("button");
      eye.type = "button";
      eye.className = "bp-ke-eye";
      eye.title = isOff ? `Show ${l.name}` : `Hide ${l.name}`;
      eye.setAttribute("aria-label", eye.title);
      eye.setAttribute("aria-pressed", String(!isOff));
      eye.appendChild(kicadIcon(isOff ? "hidden" : "visible", undefined, 13));
      eye.addEventListener("click", (e) => {
        e.stopPropagation();
        const hidden = new Set(this.layerMasks.hidden);
        let off = this.layerMasks.off;
        if (l.id < 32) off = (off ^ (1 << l.id)) >>> 0;
        else if (isOff) hidden.delete(l.id);
        else hidden.add(l.id);
        this.layerMasks = { ...this.layerMasks, off, hidden };
        this.cb.onLayerMasksChange?.(this.layerMasks);
        this.renderPanelBody();
      });

      const swatch = document.createElement("span");
      swatch.className = "bp-ke-swatch";
      swatch.style.background = l.color || "#888";

      const name = document.createElement("span");
      name.className = "bp-ke-layer-name";
      name.textContent = l.name;

      const slider = document.createElement("input");
      slider.type = "range";
      slider.min = "0.1";
      slider.max = "1";
      slider.step = "0.05";
      slider.value = String(opacity);
      slider.className = "bp-ke-opacity";
      slider.title = `${l.name} opacity (${Math.round(opacity * 100)}%)`;
      slider.addEventListener("click", (e) => e.stopPropagation());
      slider.addEventListener("input", () => {
        const val = parseFloat(slider.value);
        this.layerOpacities[l.id] = val;
        this.layerMasks = { ...this.layerMasks, opacities: { ...this.layerOpacities } };
        this.cb.onLayerMasksChange?.(this.layerMasks);
      });

      row.addEventListener("click", () => {
        this.activeLayerName = l.name;
        this.layerMasks = { ...this.layerMasks, lift: l.id, opacities: { ...this.layerOpacities } };
        this.cb.onLayerMasksChange?.(this.layerMasks);
        this.renderPanelBody();
      });

      row.append(eye, swatch, name, slider);
      list.appendChild(row);
    }
    this.panelBodyEl.appendChild(list);
  }

  private renderInspectorTab(): void {
    const item = this.selectedItem;
    if (!item) {
      const empty = document.createElement("div");
      empty.className = "bp-ke-empty";
      empty.append(kicadIcon("select", undefined, 16));
      const p = document.createElement("span");
      p.textContent = "Select a footprint, symbol, track, wire, or label to inspect and edit.";
      empty.appendChild(p);
      this.panelBodyEl.appendChild(empty);
      return;
    }

    const head = document.createElement("div");
    head.className = "bp-ke-insp-head";
    const title = document.createElement("strong");
    title.textContent = sanitizeGlyphText(item.ref || itemKindLabel(item));
    const kindBadge = document.createElement("span");
    kindBadge.className = "bp-ke-tag";
    kindBadge.textContent = itemKindLabel(item);
    head.append(title, kindBadge);
    if (item.net) {
      const netBadge = document.createElement("span");
      netBadge.className = "bp-ke-tag is-net";
      netBadge.textContent = sanitizeGlyphText(item.net);
      head.appendChild(netBadge);
    }
    this.panelBodyEl.appendChild(head);

    const form = document.createElement("form");
    form.className = "bp-ke-form";

    const xInput = this.makeField(form, "X (mm)", String(nmToMm(item.xNm)), "number");
    const yInput = this.makeField(form, "Y (mm)", String(nmToMm(item.yNm)), "number");
    const rotInput = this.makeField(form, "Angle (°)", String(item.angleDeg ?? 0), "number");
    const valInput = this.makeField(form, "Value", item.value ?? "", "text");
    const fpInput = this.makeField(form, "Footprint", item.footprint ?? "", "text");
    const mpnInput = this.makeField(form, "MPN", item.fields?.MPN ?? item.fields?.mpn ?? "", "text");

    const actions = document.createElement("div");
    actions.className = "bp-ke-insp-actions";
    const applyBtn = iconBtn("check", "Apply", { className: "is-primary", testId: "ke-insp-apply" });
    applyBtn.type = "submit";
    const rotBtn = iconBtn("rotate", "Rotate", { compact: true });
    rotBtn.addEventListener("click", () => void this.runInstantTool("rotate"));
    const flipBtn = iconBtn("flip", "Flip", { compact: true });
    flipBtn.addEventListener("click", () => void this.runInstantTool("flip"));
    const delBtn = iconBtn("delete", "Delete", { compact: true, className: "is-danger" });
    delBtn.addEventListener("click", () => void this.runInstantTool("delete"));
    actions.append(applyBtn, rotBtn, flipBtn, delBtn);
    form.appendChild(actions);

    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const fields: Record<string, string> = {};
      const mpnKey = item.fields?.MPN === undefined && item.fields?.mpn !== undefined ? "mpn" : "MPN";
      fields[mpnKey] = mpnInput.value.trim();
      const req = buildPropertiesOp(item, {
        xMm: parseFloat(xInput.value),
        yMm: parseFloat(yInput.value),
        rot: parseFloat(rotInput.value),
        value: valInput.value,
        footprint: fpInput.value,
        fields,
      });
      if (req.ops.length === 0) {
        this.setStatus("Nothing changed", "normal");
        return;
      }
      void this.dispatchEdit(req.ops, req.message);
    });

    this.panelBodyEl.appendChild(form);
  }

  private makeField(parent: HTMLElement, label: string, value: string, type: "text" | "number"): HTMLInputElement {
    const row = document.createElement("label");
    row.className = "bp-ke-field";
    const lbl = document.createElement("span");
    lbl.textContent = label;
    const input = document.createElement("input");
    input.type = type;
    if (type === "number") input.step = "any";
    input.className = "bp-input";
    input.value = value;
    row.append(lbl, input);
    parent.appendChild(row);
    return input;
  }

  private renderChecksTab(): void {
    const bar = document.createElement("div");
    bar.className = "bp-ke-checks-bar";
    const kind = this.cb.getDocKind();
    const runBtn = iconBtn(kind === "schematic" ? "erc" : "drc", `Run ${kind === "schematic" ? "ERC" : "DRC"}`, {
      className: "is-primary",
    });
    runBtn.addEventListener("click", () => void this.runChecks());
    bar.appendChild(runBtn);
    this.panelBodyEl.appendChild(bar);

    if (this.violations.length === 0) {
      const ok = document.createElement("div");
      ok.className = "bp-ke-empty";
      ok.append(kicadIcon(this.checked ? "check" : kind === "schematic" ? "erc" : "drc", undefined, 16));
      const p = document.createElement("span");
      p.textContent = this.checked ? "Zero violations." : "Not checked yet.";
      ok.appendChild(p);
      this.panelBodyEl.appendChild(ok);
      return;
    }

    const list = document.createElement("div");
    list.className = "bp-ke-check-list";
    for (const v of this.violations) {
      const row = document.createElement("div");
      row.className = `bp-ke-check-row is-${v.severity}`;
      const ico = kicadIcon(v.severity === "error" ? "error" : "warning", undefined, 14);
      const body = document.createElement("div");
      body.className = "bp-ke-check-body";
      const rule = document.createElement("div");
      rule.className = "bp-ke-check-rule";
      rule.textContent = v.rule;
      const msg = document.createElement("div");
      msg.className = "bp-ke-check-msg";
      msg.textContent = v.message;
      body.append(rule, msg);

      row.append(ico, body);
      if (this.cb.onFixViolation) {
        const fix = iconBtn("agent", "Fix", { compact: true });
        fix.addEventListener("click", (e) => {
          e.stopPropagation();
          this.cb.onFixViolation?.(v);
        });
        row.appendChild(fix);
      }
      row.addEventListener("click", () => {
        if (typeof v.xMm === "number" && typeof v.yMm === "number") {
          this.cb.onFocusWorldMm?.(v.xMm, v.yMm);
        }
      });
      list.appendChild(row);
    }
    this.panelBodyEl.appendChild(list);
  }

  private renderSheetsTab(): void {
    const sheets = extractSheetTree(this.scene);
    const list = document.createElement("div");
    list.className = "bp-ke-sheet-list";

    const currentPath = this.cb.getPath();
    const rootPath = this.cb.getRootPath?.() || currentPath;
    const isAtRoot = !rootPath || rootPath === currentPath;

    const rootBtn = document.createElement("button");
    rootBtn.type = "button";
    rootBtn.className = isAtRoot ? "bp-ke-sheet-row is-root is-active" : "bp-ke-sheet-row is-root";
    rootBtn.setAttribute("data-testid", "ke-sheet-root");
    rootBtn.append(kicadIcon("sheet-tree", undefined, 14));
    const rootLbl = document.createElement("span");
    rootLbl.textContent = (rootPath || currentPath).split(/[\\/]/).pop() || "Root Sheet";
    rootBtn.appendChild(rootLbl);
    if (!isAtRoot) {
      rootBtn.addEventListener("click", () => this.cb.onOpenSheet?.(rootPath));
    }
    list.appendChild(rootBtn);

    if (!isAtRoot) {
      const curRow = document.createElement("div");
      curRow.className = "bp-ke-sheet-row is-active";
      curRow.style.paddingLeft = "26px";
      curRow.setAttribute("data-testid", "ke-sheet-current");
      curRow.append(kicadIcon("sheet", undefined, 14));
      const curLbl = document.createElement("span");
      curLbl.textContent = currentPath.split(/[\\/]/).pop() || currentPath;
      curRow.appendChild(curLbl);
      list.appendChild(curRow);
    }

    if (sheets.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-ke-empty";
      empty.textContent = isAtRoot
        ? "Single-sheet schematic (no child hierarchical sheets)."
        : "Leaf sheet (click root above to return).";
      list.appendChild(empty);
    } else {
      for (const s of sheets) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-ke-sheet-row";
        btn.style.paddingLeft = `${12 + s.depth * 14}px`;
        btn.setAttribute("data-testid", "ke-sheet-row");
        btn.setAttribute("data-sheet-file", s.file);
        btn.setAttribute("data-sheet-name", s.name);
        btn.setAttribute("data-sheet-uuid", s.uuid);
        btn.append(kicadIcon("sheet", undefined, 14));
        const name = document.createElement("span");
        name.textContent = `${s.name} (${s.file})`;
        btn.appendChild(name);
        btn.addEventListener("click", () => this.cb.onOpenSheet?.(s.file));
        list.appendChild(btn);
      }
    }
    this.panelBodyEl.appendChild(list);
  }
}
