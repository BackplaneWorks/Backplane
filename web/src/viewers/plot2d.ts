import {Redline, type PostMarkup} from "./redline";
import type { MarkHand } from "./mark-hand";
// Canvas2D renderer for Backplane 2D plots: Board, Schematic, Gerbers, and Gerber Compare.
// Mirrors native/gpui/src/screens/plotview.rs — hub decides chunk order, colors, and layer masks;
// this renderer is a pure camera + hit-tester with zero idle repaint loops.

import type { Plot2DFrame, PlotChunk } from "./cbor";
import { aeCanvasBgCss, aeChunkColor, aeProbeDimCss } from "./ae-theme";
import { pickSheetHit, shouldEnterSheetOnClick, type SheetHit } from "./sheets-model";

export interface LayerMasks {
  off: number;
  /** Extra Blood layers outside the 32-bit plot mask. */
  hidden?: ReadonlySet<number>;
  dim: number;
  /** Layer index to lift on top (255 = NO_LIFT), matching GPUI layers.rs `Masks::lift`. */
  lift: number;
  /** Optional per-layer opacity multiplier (0..1) keyed by layer index. */
  opacities?: Readonly<Record<number, number>>;
}

export function layerHidden(masks: LayerMasks, layer: number): boolean {
  return layer < 32 ? !!((masks.off >>> layer) & 1) : !!masks.hidden?.has(layer);
}

export type LayerPresetId = "all" | "front" | "back" | "copper" | "silk";

export interface LayerPreset {
  id: LayerPresetId;
  label: string;
}

export const LAYER_PRESETS: ReadonlyArray<LayerPreset> = [
  { id: "all", label: "All" },
  { id: "front", label: "Front" },
  { id: "back", label: "Back" },
  { id: "copper", label: "Copper" },
  { id: "silk", label: "Silk" },
];

// Board layer bit positions matching native/host/src/kicad/board.rs
const BOARD_FRONT_BITS = (1 << 28) | (1 << 12) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 17) | (1 << 18) | (1 << 22) | (1 << 23) | (1 << 24);
const BOARD_BACK_BITS = (1 << 27) | (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 22) | (1 << 23) | (1 << 24);
const BOARD_COPPER_BITS = (0x1ff << 5) | (1 << 22) | (1 << 23) | (1 << 24);
const BOARD_SILK_BITS = (1 << 1) | (1 << 3) | (1 << 16) | (1 << 17) | (1 << 22);

/** Compute LayerMasks for a named preset over the frame's `presentMask`. */
export function applyLayerPreset(preset: LayerPresetId, presentMask: number): LayerMasks {
  const present = presentMask >>> 0;
  let keep = present;
  let lift = NO_LIFT;
  switch (preset) {
    case "front":
      keep = present & BOARD_FRONT_BITS;
      lift = 12; // F.Cu
      break;
    case "back":
      keep = present & BOARD_BACK_BITS;
      lift = 5; // B.Cu
      break;
    case "copper":
      keep = present & BOARD_COPPER_BITS;
      break;
    case "silk":
      keep = present & BOARD_SILK_BITS;
      break;
    case "all":
    default:
      return { off: 0, dim: 0, lift: NO_LIFT };
  }
  const off = (present & ~keep) >>> 0;
  return { off, dim: 0, lift };
}

/** Snap world coordinates in mm to the given grid step (in mm). */
export function snapToGridMm(xMm: number, yMm: number, stepMm: number): [number, number] {
  if (!Number.isFinite(stepMm) || stepMm <= 0) return [xMm, yMm];
  return [
    Math.round(xMm / stepMm) * stepMm,
    Math.round(yMm / stepMm) * stepMm,
  ];
}

/** Strip replacement/control characters so Canvas2D HUD labels never render `?` glyph boxes. */
export function sanitizeGlyphText(s: string): string {
  return s.replace(/[\u0000-\u001f\u007f\uFFFD]/g, "").trim();
}

export interface PlotGridOptions {
  visible: boolean;
  stepMm: number;
  style?: "dots" | "lines";
  snap?: boolean;
}

export interface RatsnestWire {
  fromMm: [number, number];
  toMm: [number, number];
  net?: string;
  highlighted?: boolean;
}

export interface ViolationPin {
  id: string;
  xMm: number;
  yMm: number;
  severity: "error" | "warning" | "info";
  code?: string;
  message: string;
}

export interface ReviewCalloutPin {
  xMm: number;
  yMm: number;
  label: string;
  color: string;
}

export type PlotOverlayFn = (
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  scale: number,
  halfW: number,
  halfH: number,
  w: number,
  light: boolean
) => void;

export interface CoeditLeaseOverlay {
  id: string;
  actor: string;
  human?: boolean;
  label?: string;
  boxMm: [number, number, number, number];
  color?: string;
  conflict?: boolean;
}

export interface SelectionOverlay {
  id: string;
  boxMm: [number, number, number, number];
  label?: string;
  kind?: string;
}

export type ToolGhost =
  | {
      kind: "polyline";
      pointsMm: [number, number][];
      widthMm?: number;
      color?: string;
      label?: string;
      dashed?: boolean;
    }
  | {
      kind: "via";
      xMm: number;
      yMm: number;
      odMm: number;
      drillMm: number;
      color?: string;
    }
  | {
      kind: "box";
      boxMm: [number, number, number, number];
      color?: string;
      label?: string;
    }
  | {
      kind: "label";
      xMm: number;
      yMm: number;
      text: string;
      color?: string;
    };

export type PlotToolMode =
  | "pan"
  | "select"
  | "move"
  | "wire"
  | "bus"
  | "label"
  | "track"
  | "via"
  | "zone"
  | "measure";

export interface ToolPointerEvent {
  phase: "down" | "move" | "up";
  mode: PlotToolMode;
  xMm: number;
  yMm: number;
  snappedMm: [number, number];
  button: number;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
}

const NO_LIFT = 255;
const LAYER_DIM = 0.25;
const FINE_PX = 0.25;

/** Cached chunk-wide AABB `[x0, y0, x1, y1]` in µm for O(1) off-screen chunk rejection. */
const chunkBboxCache = new WeakMap<PlotChunk, [number, number, number, number]>();

function getChunkBbox(ch: PlotChunk): [number, number, number, number] {
  let b = chunkBboxCache.get(ch);
  if (b) return b;
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  const pieces = ch.pieces;
  for (let i = 0; i < pieces.length; i++) {
    const p = pieces[i];
    if (p.x0 < x0) x0 = p.x0;
    if (p.y0 < y0) y0 = p.y0;
    if (p.x1 > x1) x1 = p.x1;
    if (p.y1 > y1) y1 = p.y1;
  }
  b = [x0, y0, x1, y1];
  chunkBboxCache.set(ch, b);
  return b;
}

/** Reusable scalar out-buffer for zero-allocation Liang-Barsky segment clipping. */
const _clipOut = new Float64Array(4);

/** Zero-allocation inline scalar Liang-Barsky 2D segment clip writing into `out[0..3]`. */
function clipSegmentInto(
  ax: number, ay: number, bx: number, by: number,
  x0: number, y0: number, x1: number, y1: number,
  out: Float64Array
): boolean {
  const dx = bx - ax;
  const dy = by - ay;
  let t0 = 0;
  let t1 = 1;
  // Left edge: -dx * t <= ax - x0
  if (dx === 0) {
    if (ax < x0 || ax > x1) return false;
  } else {
    const r0 = (x0 - ax) / dx;
    const r1 = (x1 - ax) / dx;
    if (dx > 0) {
      if (r0 > t1 || r1 < t0) return false;
      if (r0 > t0) t0 = r0;
      if (r1 < t1) t1 = r1;
    } else {
      if (r1 > t1 || r0 < t0) return false;
      if (r1 > t0) t0 = r1;
      if (r0 < t1) t1 = r0;
    }
  }
  // Top/bottom edges
  if (dy === 0) {
    if (ay < y0 || ay > y1) return false;
  } else {
    const r0 = (y0 - ay) / dy;
    const r1 = (y1 - ay) / dy;
    if (dy > 0) {
      if (r0 > t1 || r1 < t0) return false;
      if (r0 > t0) t0 = r0;
      if (r1 < t1) t1 = r1;
    } else {
      if (r1 > t1 || r0 < t0) return false;
      if (r1 > t0) t0 = r1;
      if (r0 < t1) t1 = r0;
    }
  }
  out[0] = ax + t0 * dx;
  out[1] = ay + t0 * dy;
  out[2] = ax + t1 * dx;
  out[3] = ay + t1 * dy;
  return true;
}

function segDist2D(px: number, py: number, ax: number, ay: number, bx: number, by: number): number {
  const dx = bx - ax;
  const dy = by - ay;
  const l2 = dx * dx + dy * dy;
  const t = l2 > 0 ? Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / l2)) : 0;
  return Math.hypot(px - ax - t * dx, py - ay - t * dy);
}

/** The point of segment a-b nearest p within its middle half (where Optimize tracks names a picked track). */
export function segNearest2D(px: number, py: number, ax: number, ay: number, bx: number, by: number): [number, number] {
  const dx = bx - ax;
  const dy = by - ay;
  const l2 = dx * dx + dy * dy;
  // (kept off the segment's ends, its middle half: at a junction the other branches' tracks touch it there)
  const t = l2 > 0 ? Math.max(0.25, Math.min(0.75, ((px - ax) * dx + (py - ay) * dy) / l2)) : 0;
  return [ax + t * dx, ay + t * dy];
}

function pointInPoly2D(pts: Float32Array, at: number, n: number, x: number, y: number): boolean {
  let inside = false;
  let j = n - 1;
  for (let i = 0; i < n; i++) {
    const xi = pts[at + i * 2], yi = pts[at + i * 2 + 1];
    const xj = pts[at + j * 2], yj = pts[at + j * 2 + 1];
    if ((yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) {
      inside = !inside;
    }
    j = i;
  }
  return inside;
}

export interface PickHit {
  at: number;
  idx: number;
  layer?: number;
  /** A stroke's point nearest the click, in plot units (a track's: where Optimize tracks names it). */
  on?: [number, number];
}

export interface Plot2DCallbacks {
  onMarkup?: PostMarkup;
  markupKey?: () => string;
  /** On a phone: the modes and marks by thumb, in place of the desktop's markup bar. */
  hand?: ((plot: Plot2DViewer) => MarkHand) | null;
  onPick?: (hit: PickHit | null) => void;
  onSheet?: (id: string) => void;
  onUserMove?: () => void;
  onToolPointer?: (ev: ToolPointerEvent) => void;
  onHoverWorldMm?: (xMm: number, yMm: number, snappedMm: [number, number]) => void;
  onViolationClick?: (pin: ViolationPin) => void;
  onLeaseClick?: (lease: CoeditLeaseOverlay) => void;
}

function rgbCss(color: number, alpha: number): string {
  const r = (color >>> 16) & 0xff;
  const g = (color >>> 8) & 0xff;
  const b = color & 0xff;
  return alpha >= 0.999 ? `rgb(${r},${g},${b})` : `rgba(${r},${g},${b},${alpha.toFixed(3)})`;
}

export class Plot2DViewer {
  private markup?:Redline;
  hand?: MarkHand;
  /** The camera as viewer.redline takes it. */
  camera() {
    return {
      key: this.cbs.markupKey?.() ?? this.frame?.key ?? "", size: [this.canvas.clientWidth, this.canvas.clientHeight] as [number, number],
      scale: this.scale * 1000, center: [this.cx / 1000, this.cy / 1000] as [number, number], light: this.lightTheme, ...this.masks,
      off: this.masks.off >>> 0, dim: this.masks.dim >>> 0,
    };
  }
  dockMarkup(toolbar?: HTMLElement) { this.markup?.dock(toolbar); }
  canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private layerCanvas: HTMLCanvasElement;
  private layerCtx: CanvasRenderingContext2D;
  frame: Plot2DFrame | null = null;
  private masks: LayerMasks = { off: 0, dim: 0, lift: NO_LIFT };
  private highlights = new Set<string>();
  private lightTheme = false;
  private sheetHits: SheetHit[] = [];
  private downKey = "";
  private toolDownPos: { x: number; y: number; key: string } | null = null;
  private navigatingFrom: { key: string; at: number } | null = null;

  // Interactive EDA overlays & tool state (all pure data; redraws only on change, zero idle loops)
  private toolMode: PlotToolMode = "pan";
  private grid: PlotGridOptions = { visible: false, stepMm: 1.27, style: "dots", snap: true };
  private ratsnest: RatsnestWire[] = [];
  private ratsnestVisible = true;
  private violations: ViolationPin[] = [];
  private activeViolationId: string | null = null;
  private hoveredViolationId: string | null = null;
  private overlayFn: PlotOverlayFn | null = null;
  private leases: CoeditLeaseOverlay[] = [];
  private selections: SelectionOverlay[] = [];
  private marqueeMm: [number, number, number, number] | null = null;
  private ghost: ToolGhost | null = null;
  private cursorWorldMm: [number, number] | null = null;
  private toolDragging = false;

  // Camera: world (µm) -> screen CSS px: sx = (wx - cx) * scale + w/2
  cx = 0;
  cy = 0;
  scale = 1e-4;
  private fitScale = 1e-4;
  private fittedKey = "";
  private fitW = 0;
  private fitH = 0;
  userMoved = false;
  private dirty = false;
  private rafId = 0;

  // Pointer & touch state
  private pointers = new Map<number, { x: number; y: number }>();
  private dragStart: { x: number; y: number; cx: number; cy: number; moved: boolean } | null = null;
  private pinchStart: { dist: number; midX: number; midY: number; scale: number; cx: number; cy: number } | null = null;
  private resizeObs: ResizeObserver;
  private cbs: Plot2DCallbacks;

  constructor(container: HTMLElement, cbs: Plot2DCallbacks = {}) {
    this.cbs = cbs;
    this.canvas = document.createElement("canvas");
    this.canvas.className = "bp-viewer-canvas";
    this.canvas.style.width = "100%";
    this.canvas.style.height = "100%";
    this.canvas.style.display = "block";
    this.canvas.style.touchAction = "none";
    container.appendChild(this.canvas);

    const ctx = this.canvas.getContext("2d");
    if (!ctx) throw new Error("Canvas2D unavailable");
    this.ctx = ctx;

    this.layerCanvas = document.createElement("canvas");
    const lctx = this.layerCanvas.getContext("2d");
    if (!lctx) throw new Error("Offscreen Canvas2D unavailable");
    this.layerCtx = lctx;

    if (cbs.hand) this.hand = cbs.hand(this);
    else if (cbs.onMarkup) this.markup = new Redline(this.canvas, () => this.camera(), () => this.scheduleDraw(), cbs.onMarkup);
    this.resizeObs = new ResizeObserver(() => this.scheduleDraw());
    this.resizeObs.observe(this.canvas);

    this.canvas.addEventListener("pointerdown", this.onPointerDown);
    this.canvas.addEventListener("pointermove", this.onPointerMove);
    this.canvas.addEventListener("pointerup", this.onPointerUp);
    this.canvas.addEventListener("pointercancel", this.onPointerUp);
    this.canvas.addEventListener("wheel", this.onWheel, { passive: false });
    this.canvas.addEventListener("dblclick", this.onDblClick);
  }

  setTheme(light: boolean): void {
    if (this.lightTheme !== light) {
      this.lightTheme = light;
      this.scheduleDraw();
    }
  }

  setSheetHits(hits: SheetHit[]): void {
    this.sheetHits = hits;
  }

  setFrame(frame: Plot2DFrame | null): void {
    this.frame = frame;
    if (frame && frame.key !== this.fittedKey) {
      this.markup?.reset();
      this.fittedKey = frame.key;
      this.fit();
    } else {
      this.scheduleDraw();
    }
    this.hand?.shown();
  }

  setLayers(masks: LayerMasks): void {
    this.masks = masks;
    this.scheduleDraw();
  }

  setHighlights(matches: [number, number][]): void {
    this.highlights.clear();
    for (const [at, idx] of matches) this.highlights.add(`${at}:${idx}`);
    this.scheduleDraw();
  }

  setToolMode(mode: PlotToolMode): void {
    this.hand?.toolTaken(mode);
    if (this.toolMode !== mode) {
      this.toolMode = mode;
      this.toolDragging = false;
      this.canvas.style.cursor =
        mode === "pan" ? "" :
        mode === "select" ? "default" :
        mode === "move" ? "move" :
        "crosshair";
      this.scheduleDraw();
    }
  }

  getToolMode(): PlotToolMode {
    return this.toolMode;
  }

  setGrid(opts: Partial<PlotGridOptions>): void {
    this.grid = { ...this.grid, ...opts };
    this.scheduleDraw();
  }

  setRatsnest(wires: RatsnestWire[], visible?: boolean): void {
    this.ratsnest = wires;
    if (visible !== undefined) this.ratsnestVisible = visible;
    this.scheduleDraw();
  }

  setRatsnestVisible(visible: boolean): void {
    if (this.ratsnestVisible !== visible) {
      this.ratsnestVisible = visible;
      this.scheduleDraw();
    }
  }

  setViolations(pins: ViolationPin[], activeId?: string | null): void {
    this.violations = pins;
    if (activeId !== undefined) this.activeViolationId = activeId;
    this.scheduleDraw();
  }

  setOverlay(fn: PlotOverlayFn | null): void {
    this.overlayFn = fn;
    this.scheduleDraw();
  }

  setLeases(leases: CoeditLeaseOverlay[]): void {
    this.leases = leases;
    this.scheduleDraw();
  }

  setSelection(items: SelectionOverlay[]): void {
    this.selections = items;
    this.scheduleDraw();
  }

  setMarquee(boxMm: [number, number, number, number] | null): void {
    this.marqueeMm = boxMm;
    this.scheduleDraw();
  }

  setGhost(ghost: ToolGhost | null): void {
    this.ghost = ghost;
    this.scheduleDraw();
  }

  /** Convert canvas CSS-pixel coordinates `(sx, sy)` to world millimetres `[xMm, yMm]`. */
  screenToWorldMm(sx: number, sy: number): [number, number] {
    const rect = this.canvas.getBoundingClientRect();
    const wx = (sx - rect.width * 0.5) / this.scale + this.cx;
    const wy = (sy - rect.height * 0.5) / this.scale + this.cy;
    return [wx / 1000, wy / 1000];
  }

  /** Convert world millimetres `(xMm, yMm)` to canvas CSS-pixel coordinates `[sx, sy]`. */
  worldMmToScreen(xMm: number, yMm: number): [number, number] {
    const rect = this.canvas.getBoundingClientRect();
    const sx = (xMm * 1000 - this.cx) * this.scale + rect.width * 0.5;
    const sy = (yMm * 1000 - this.cy) * this.scale + rect.height * 0.5;
    return [sx, sy];
  }

  getCamera(): { cxMm: number; cyMm: number; scalePxPerMm: number } {
    return {
      cxMm: this.cx / 1000,
      cyMm: this.cy / 1000,
      scalePxPerMm: this.scale * 1000,
    };
  }

  setCamera(cxMm: number, cyMm: number, scalePxPerMm: number): void {
    this.cx = cxMm * 1000;
    this.cy = cyMm * 1000;
    this.scale = Math.max(1e-7, scalePxPerMm / 1000);
    this.userMoved = true;
    this.scheduleDraw();
  }

  /** Center and zoom the viewport around a world point in millimetres (click-to-jump for DRC/ERC). */
  zoomToPointMm(xMm: number, yMm: number, spanMm = 12): void {
    const half = Math.max(spanMm * 0.5, 1.0);
    this.zoomToBoxMm([xMm - half, yMm - half, xMm + half, yMm + half]);
  }

  /** Hit-test DRC/ERC violation pins at canvas-local CSS pixels `(sx, sy)`. */
  hitTestViolation(sx: number, sy: number): ViolationPin | null {
    if (this.violations.length === 0) return null;
    const rect = this.canvas.getBoundingClientRect();
    const halfW = rect.width * 0.5;
    const halfH = rect.height * 0.5;
    let best: ViolationPin | null = null;
    let bestD = 14;
    for (let i = 0; i < this.violations.length; i++) {
      const v = this.violations[i];
      const px = (v.xMm * 1000 - this.cx) * this.scale + halfW;
      const py = (v.yMm * 1000 - this.cy) * this.scale + halfH;
      const d = Math.hypot(sx - px, sy - py);
      if (d <= bestD) {
        bestD = d;
        best = v;
      }
    }
    return best;
  }

  /** Hit-test multi-agent co-edit lease overlays at canvas-local CSS pixels `(sx, sy)`. */
  hitTestLease(sx: number, sy: number): CoeditLeaseOverlay | null {
    if (this.leases.length === 0) return null;
    const [xMm, yMm] = this.screenToWorldMm(sx, sy);
    for (let i = this.leases.length - 1; i >= 0; i--) {
      const l = this.leases[i];
      const [x0, y0, x1, y1] = l.boxMm;
      const minX = Math.min(x0, x1), maxX = Math.max(x0, x1);
      const minY = Math.min(y0, y1), maxY = Math.max(y0, y1);
      if (xMm >= minX && xMm <= maxX && yMm >= minY && yMm <= maxY) return l;
    }
    return null;
  }

  /** Present layer bitmask for `viewer.layers`. */
  presentMask(): number {
    if (!this.frame) return 0;
    let mask = 0;
    for (const ch of this.frame.chunks) {
      if (ch.layer < 32) mask = (mask | (1 << ch.layer)) >>> 0;
    }
    return mask >>> 0;
  }

  /** First chunk colour per present layer (0xRRGGBB), for the Layers popover swatches. */
  presentColors(): Map<number, number> {
    const out = new Map<number, number>();
    if (!this.frame) return out;
    for (const ch of this.frame.chunks) {
      if (!out.has(ch.layer)) out.set(ch.layer, ch.color);
    }
    return out;
  }

  private applyFit(w: number, h: number): void {
    if (!this.frame || w < 10 || h < 10) return;
    const b = this.frame.box;
    const bw = Math.max(b[2] - b[0], 1000);
    const bh = Math.max(b[3] - b[1], 1000);
    this.cx = (b[0] + b[2]) * 0.5;
    this.cy = (b[1] + b[3]) * 0.5;
    this.scale = Math.min(w / bw, h / bh) * 0.92;
    this.fitScale = this.scale;
    this.fitW = w;
    this.fitH = h;
    this.userMoved = false;
  }

  fit(): void {
    if (!this.frame) return;
    this.userMoved = false;
    this.fitW = 0;
    this.fitH = 0;
    const rect = this.canvas.getBoundingClientRect();
    if (rect.width >= 10 && rect.height >= 10) {
      this.applyFit(rect.width, rect.height);
    }
    this.scheduleDraw();
  }

  /** Zoom to a box in millimetres `[x0, y0, x1, y1]` (Follow agent / finding focus). */
  zoomToBoxMm(boxMm: [number, number, number, number]): void {
    const x0 = boxMm[0] * 1000;
    const y0 = boxMm[1] * 1000;
    const x1 = boxMm[2] * 1000;
    const y1 = boxMm[3] * 1000;
    const bw = Math.max(x1 - x0, 1000);
    const bh = Math.max(y1 - y0, 1000);
    const rect = this.canvas.getBoundingClientRect();
    const w = Math.max(rect.width, 200);
    const h = Math.max(rect.height, 200);
    this.cx = (x0 + x1) * 0.5;
    this.cy = (y0 + y1) * 0.5;
    this.scale = Math.min(w / bw, h / bh) * 0.85;
    this.userMoved = true;
    this.scheduleDraw();
  }

  scheduleDraw(): void {
    if (this.dirty) return;
    this.dirty = true;
    this.rafId = requestAnimationFrame(() => {
      this.dirty = false;
      this.rafId = 0;
      this.draw();
      this.markup?.paint(this.ctx);
      this.hand?.paint();
    });
  }

  draw(): void {
    const rect = this.canvas.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width));
    const h = Math.max(1, Math.round(rect.height));
    const dpr = Math.min(window.devicePixelRatio || 1, 3);
    const pw = Math.round(w * dpr);
    const ph = Math.round(h * dpr);
    if (this.canvas.width !== pw || this.canvas.height !== ph) {
      this.canvas.width = pw;
      this.canvas.height = ph;
    }
    if (this.layerCanvas.width !== pw || this.layerCanvas.height !== ph) {
      this.layerCanvas.width = pw;
      this.layerCanvas.height = ph;
    }

    const ctx = this.ctx;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const frame = this.frame;
    ctx.fillStyle = aeCanvasBgCss(this.lightTheme, frame?.key ?? "");
    ctx.fillRect(0, 0, w, h);

    if (!frame) return;

    // Auto-refit untouched camera when first painted or when the canvas resizes (matches GPUI `refit_needed`).
    if (!this.userMoved && w >= 10 && h >= 10 && (Math.abs(this.fitW - w) > 2 || Math.abs(this.fitH - h) > 2)) {
      this.applyFit(w, h);
    }

    const halfW = w * 0.5;
    const halfH = h * 0.5;
    const scale = this.scale;
    const cx = this.cx;
    const cy = this.cy;

    // Visible world bounds in µm for viewport culling
    const vx0 = cx - halfW / scale;
    const vx1 = cx + halfW / scale;
    const vy0 = cy - halfH / scale;
    const vy1 = cy + halfH / scale;

    // Optional EDA grid behind geometry (auto-thins so zoomed-out views stay crisp)
    if (this.grid.visible && this.grid.stepMm > 0) {
      this.drawGrid(ctx, w, h, vx0, vy0, vx1, vy1, cx, cy, scale, halfW, halfH);
    }

    // Order chunks exactly like GPUI `viewers::layers::plan`:
    // omit hidden layers, including extra Blood layers;
    // `lift` is a layer index (255 = NO_LIFT) painted after all other layers.
    const { dim, lift, opacities } = this.masks;
    const normalOrder: number[] = [];
    const liftedOrder: number[] = [];
    for (let i = 0; i < frame.chunks.length; i++) {
      const layer = frame.chunks[i].layer;
      if (layerHidden(this.masks, layer)) continue;
      if (layer === lift) liftedOrder.push(i);
      else normalOrder.push(i);
    }

    const drawOrder = normalOrder.concat(liftedOrder);
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    // Composite translucent layers through a single offscreen layer canvas at full opacity first,
    // then blit once at layer alpha — matches iOS/Android coverage compositing and eliminates
    // double-alpha bullseyes where tracks, pads, and pours overlap on the same copper layer.
    const lctx = this.layerCtx;
    let oi = 0;
    while (oi < drawOrder.length) {
      const first = frame.chunks[drawOrder[oi]];
      const isDim = first.layer < 32 && ((dim >>> first.layer) & 1) === 1;
      const [, firstAlpha] = aeChunkColor(this.lightTheme, frame.key, first.layer, first.color, first.alpha, first.own);
      const layerMul = opacities && first.layer in opacities ? Math.max(0, Math.min(1, opacities[first.layer])) : 1;
      const groupAlpha = firstAlpha * layerMul * (isDim ? LAYER_DIM : 1);
      let oj = oi + 1;
      while (oj < drawOrder.length) {
        const next = frame.chunks[drawOrder[oj]];
        if (next.layer !== first.layer || next.own !== first.own) break;
        if (first.own && (next.color !== first.color || next.alpha !== first.alpha)) break;
        oj++;
      }

      if (groupAlpha > 0.01) {
        // Gather only chunks whose AABB intersects the viewport (O(1) per chunk)
        let visCount = 0;
        let dMinX = pw, dMinY = ph, dMaxX = 0, dMaxY = 0;
        for (let k = oi; k < oj; k++) {
          const ch = frame.chunks[drawOrder[k]];
          const pad = Math.max(ch.r, 1.0 / scale);
          const cb = getChunkBbox(ch);
          if (cb[2] < vx0 - pad || cb[0] > vx1 + pad || cb[3] < vy0 - pad || cb[1] > vy1 + pad) continue;
          visCount++;
          const marginPx = Math.ceil((Math.max(ch.r * scale, 1.0) + 2) * dpr);
          const x0p = Math.max(0, Math.floor(((cb[0] - cx) * scale + halfW) * dpr) - marginPx);
          const y0p = Math.max(0, Math.floor(((cb[1] - cy) * scale + halfH) * dpr) - marginPx);
          const x1p = Math.min(pw, Math.ceil(((cb[2] - cx) * scale + halfW) * dpr) + marginPx);
          const y1p = Math.min(ph, Math.ceil(((cb[3] - cy) * scale + halfH) * dpr) + marginPx);
          if (x0p < dMinX) dMinX = x0p;
          if (y0p < dMinY) dMinY = y0p;
          if (x1p > dMaxX) dMaxX = x1p;
          if (y1p > dMaxY) dMaxY = y1p;
        }
        if (visCount > 0 && dMaxX > dMinX && dMaxY > dMinY) {
          // Composite through offscreen layerCanvas only when translucent AND multiple chunks share the layer
          // (a single Canvas2D ctx.stroke() / ctx.fill() call already composites its own path without self-overdraw).
          // Clip clearRect + drawImage to the tight dirty pixel rect [dMinX..dMaxX, dMinY..dMaxY].
          const needsComposite = groupAlpha < 0.999 && visCount > 1;
          if (needsComposite) {
            const dw = dMaxX - dMinX;
            const dh = dMaxY - dMinY;
            lctx.setTransform(1, 0, 0, 1, 0, 0);
            lctx.clearRect(dMinX, dMinY, dw, dh);
            lctx.setTransform(dpr, 0, 0, dpr, 0, 0);
            lctx.lineCap = "round";
            lctx.lineJoin = "round";
            for (let k = oi; k < oj; k++) {
              const ch = frame.chunks[drawOrder[k]];
              const [effRgb] = aeChunkColor(this.lightTheme, frame.key, ch.layer, ch.color, ch.alpha, ch.own);
              this.drawChunk(lctx, ch, effRgb, 1.0, vx0, vy0, vx1, vy1, cx, cy, scale, halfW, halfH, w, h);
            }
            ctx.save();
            ctx.setTransform(1, 0, 0, 1, 0, 0);
            ctx.globalAlpha = groupAlpha;
            ctx.drawImage(this.layerCanvas, dMinX, dMinY, dw, dh, dMinX, dMinY, dw, dh);
            ctx.restore();
          } else {
            for (let k = oi; k < oj; k++) {
              const ch = frame.chunks[drawOrder[k]];
              const [effRgb] = aeChunkColor(this.lightTheme, frame.key, ch.layer, ch.color, ch.alpha, ch.own);
              this.drawChunk(ctx, ch, effRgb, groupAlpha, vx0, vy0, vx1, vy1, cx, cy, scale, halfW, halfH, w, h);
            }
          }
        }
      }
      oi = oj;
    }

    // Render Blood vector text labels (KB_PRIM_TEXT) with layer visibility/opacity & zero `?` glyphs
    if (frame.texts && frame.texts.length > 0) {
      this.drawTexts(ctx, frame, vx0, vy0, vx1, vy1, cx, cy, scale, halfW, halfH);
    }

    // Cross-probe highlight pass (matches GPUI plotview.rs PROBE_DIM + lit_paths):
    // dim the rest of the plot towards the canvas ground, then redraw lit pieces at full strength + edge outline.
    if (this.highlights.size > 0) {
      ctx.fillStyle = aeProbeDimCss(this.lightTheme, frame.key);
      ctx.fillRect(0, 0, w, h);
      const edgeColor = this.lightTheme ? "rgba(27,29,33,0.77)" : "rgba(217,221,228,0.77)";
      for (let oi = 0; oi < drawOrder.length; oi++) {
        const ci = drawOrder[oi];
        const ch = frame.chunks[ci];
        if (ch.mode === 0 && ch.r !== 0) continue; // Only tints skip probe highlighting.
        this.drawLitPieces(ctx, ch, ci, edgeColor, vx0, vy0, vx1, vy1, cx, cy, scale, halfW, halfH);
      }
    }

    // Live Backplane-eCAD EDA overlays (drawn in world mm -> screen px, zero idle loops)
    if (this.ratsnestVisible && this.ratsnest.length > 0) {
      this.drawRatsnest(ctx, cx, cy, scale, halfW, halfH, w, h);
    }
    if (this.leases.length > 0) {
      this.drawLeases(ctx, cx, cy, scale, halfW, halfH);
    }
    if (this.selections.length > 0 || this.marqueeMm) {
      this.drawSelections(ctx, cx, cy, scale, halfW, halfH);
    }
    if (this.ghost) {
      this.drawGhost(ctx, cx, cy, scale, halfW, halfH);
    }
    if (this.violations.length > 0) {
      this.drawViolations(ctx, cx, cy, scale, halfW, halfH, w);
    }
    this.overlayFn?.(ctx, cx, cy, scale, halfW, halfH, w, this.lightTheme);
    if (this.toolMode !== "pan" && this.cursorWorldMm) {
      this.drawCrosshair(ctx, w, h, cx, cy, scale, halfW, halfH);
    }
  }

  private drawTexts(
    ctx: CanvasRenderingContext2D,
    frame: Plot2DFrame,
    vx0: number,
    vy0: number,
    vx1: number,
    vy1: number,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    const texts = frame.texts;
    if (!texts || texts.length === 0) return;
    const { dim, opacities } = this.masks;
    ctx.save();
    for (let i = 0; i < texts.length; i++) {
      const t = texts[i];
      if (layerHidden(this.masks, t.layer)) continue;
      const pxSize = t.size * scale;
      if (pxSize < 2.5) continue;
      const pad = t.size * Math.max(4, t.text.length);
      if (t.x + pad < vx0 || t.x - pad > vx1 || t.y + pad < vy0 || t.y - pad > vy1) continue;

      const isDim = t.layer < 32 && ((dim >>> t.layer) & 1) === 1;
      const layerMul = opacities && t.layer in opacities ? Math.max(0, Math.min(1, opacities[t.layer])) : 1;
      const alpha = t.alpha * layerMul * (isDim ? LAYER_DIM : 1);
      if (alpha <= 0.02) continue;

      const label = sanitizeGlyphText(t.text);
      if (!label) continue;

      const sx = (t.x - cx) * scale + halfW;
      const sy = (t.y - cy) * scale + halfH;
      const bold = (t.flags & 128) !== 0 ? "700 " : "500 ";
      const italic = (t.flags & 256) !== 0 ? "italic " : "";
      ctx.font = `${italic}${bold}${Math.min(72, pxSize).toFixed(1)}px ui-monospace, SFMono-Regular, Menlo, monospace`;
      ctx.fillStyle = rgbCss(t.color, alpha);
      ctx.textAlign = (t.flags & 8) !== 0 ? "left" : (t.flags & 16) !== 0 ? "right" : "center";
      ctx.textBaseline = (t.flags & 32) !== 0 ? "top" : (t.flags & 64) !== 0 ? "bottom" : "middle";

      if (Math.abs(t.angleDeg) > 0.01) {
        ctx.save();
        ctx.translate(sx, sy);
        ctx.rotate((-t.angleDeg * Math.PI) / 180);
        ctx.fillText(label, 0, 0);
        ctx.restore();
      } else {
        ctx.fillText(label, sx, sy);
      }
    }
    ctx.restore();
  }

  private drawGrid(
    ctx: CanvasRenderingContext2D,
    w: number,
    h: number,
    vx0: number,
    vy0: number,
    vx1: number,
    vy1: number,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    let stepUm = this.grid.stepMm * 1000;
    if (!Number.isFinite(stepUm) || stepUm <= 0) return;
    while (stepUm * scale < 12) stepUm *= 2;
    const gx0 = Math.floor(vx0 / stepUm) * stepUm;
    const gy0 = Math.floor(vy0 / stepUm) * stepUm;
    const nx = Math.ceil((vx1 - gx0) / stepUm);
    const ny = Math.ceil((vy1 - gy0) / stepUm);
    if (nx * ny > 12_000) return;

    ctx.save();
    if (this.grid.style === "lines") {
      ctx.strokeStyle = this.lightTheme ? "rgba(24,32,48,0.08)" : "rgba(220,232,255,0.07)";
      ctx.lineWidth = 1;
      ctx.beginPath();
      for (let x = gx0; x <= vx1; x += stepUm) {
        const sx = Math.round((x - cx) * scale + halfW) + 0.5;
        ctx.moveTo(sx, 0);
        ctx.lineTo(sx, h);
      }
      for (let y = gy0; y <= vy1; y += stepUm) {
        const sy = Math.round((y - cy) * scale + halfH) + 0.5;
        ctx.moveTo(0, sy);
        ctx.lineTo(w, sy);
      }
      ctx.stroke();
    } else {
      ctx.fillStyle = this.lightTheme ? "rgba(24,32,48,0.22)" : "rgba(210,224,248,0.20)";
      for (let x = gx0; x <= vx1; x += stepUm) {
        const sx = Math.round((x - cx) * scale + halfW);
        for (let y = gy0; y <= vy1; y += stepUm) {
          const sy = Math.round((y - cy) * scale + halfH);
          ctx.fillRect(sx, sy, 1.5, 1.5);
        }
      }
    }
    ctx.restore();
  }

  private drawRatsnest(
    ctx: CanvasRenderingContext2D,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number,
    w: number,
    h: number
  ): void {
    ctx.save();
    const baseStroke = this.lightTheme ? "rgba(42,102,168,0.62)" : "rgba(176,214,255,0.52)";
    const litStroke = this.lightTheme ? "rgba(18,128,232,0.95)" : "rgba(96,232,255,0.95)";
    for (let pass = 0; pass < 2; pass++) {
      const lit = pass === 1;
      ctx.strokeStyle = lit ? litStroke : baseStroke;
      ctx.lineWidth = lit ? 1.6 : 1.0;
      ctx.setLineDash(lit ? [] : [4, 4]);
      ctx.beginPath();
      let count = 0;
      for (let i = 0; i < this.ratsnest.length; i++) {
        const r = this.ratsnest[i];
        if (Boolean(r.highlighted) !== lit) continue;
        const ax = (r.fromMm[0] * 1000 - cx) * scale + halfW;
        const ay = (r.fromMm[1] * 1000 - cy) * scale + halfH;
        const bx = (r.toMm[0] * 1000 - cx) * scale + halfW;
        const by = (r.toMm[1] * 1000 - cy) * scale + halfH;
        if (!clipSegmentInto(ax, ay, bx, by, -8, -8, w + 8, h + 8, _clipOut)) continue;
        ctx.moveTo(_clipOut[0], _clipOut[1]);
        ctx.lineTo(_clipOut[2], _clipOut[3]);
        count++;
      }
      if (count > 0) ctx.stroke();
    }
    ctx.restore();
  }

  private drawLeases(
    ctx: CanvasRenderingContext2D,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    ctx.save();
    ctx.font = "600 10px ui-monospace, SFMono-Regular, Menlo, monospace";
    for (let i = 0; i < this.leases.length; i++) {
      const l = this.leases[i];
      const [bx0, by0, bx1, by1] = l.boxMm;
      const sx0 = (Math.min(bx0, bx1) * 1000 - cx) * scale + halfW;
      const sy0 = (Math.min(by0, by1) * 1000 - cy) * scale + halfH;
      const sx1 = (Math.max(bx0, bx1) * 1000 - cx) * scale + halfW;
      const sy1 = (Math.max(by0, by1) * 1000 - cy) * scale + halfH;
      const rw = Math.max(4, sx1 - sx0);
      const rh = Math.max(4, sy1 - sy0);
      const accent = l.conflict
        ? "#ef4444"
        : l.color || (l.human ? "#22c55e" : "#38bdf8");

      ctx.fillStyle = l.conflict
        ? "rgba(239,68,68,0.14)"
        : l.human
          ? "rgba(34,197,94,0.10)"
          : "rgba(56,189,248,0.10)";
      ctx.fillRect(sx0, sy0, rw, rh);

      ctx.strokeStyle = accent;
      ctx.lineWidth = l.conflict ? 2 : 1.5;
      ctx.setLineDash(l.conflict ? [6, 3] : [5, 4]);
      ctx.strokeRect(sx0, sy0, rw, rh);
      ctx.setLineDash([]);

      const tagText = sanitizeGlyphText(
        l.conflict
          ? `${l.actor} · CONFLICT`
          : l.label
            ? `${l.actor} · ${l.label}`
            : l.actor
      );
      if (tagText) {
        const padX = 5;
        const tw = ctx.measureText(tagText).width + padX * 2;
        const th = 16;
        const ty = Math.max(2, sy0 - th - 2);
        ctx.fillStyle = accent;
        ctx.fillRect(sx0, ty, tw, th);
        ctx.fillStyle = "#0b0e14";
        ctx.fillText(tagText, sx0 + padX, ty + 11.5);
      }
    }
    ctx.restore();
  }

  private drawSelections(
    ctx: CanvasRenderingContext2D,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    ctx.save();
    for (let i = 0; i < this.selections.length; i++) {
      const s = this.selections[i];
      const [bx0, by0, bx1, by1] = s.boxMm;
      const sx0 = (Math.min(bx0, bx1) * 1000 - cx) * scale + halfW;
      const sy0 = (Math.min(by0, by1) * 1000 - cy) * scale + halfH;
      const rw = Math.max(6, (Math.max(bx0, bx1) * 1000 - cx) * scale + halfW - sx0);
      const rh = Math.max(6, (Math.max(by0, by1) * 1000 - cy) * scale + halfH - sy0);

      ctx.fillStyle = "rgba(56,189,248,0.12)";
      ctx.fillRect(sx0 - 2, sy0 - 2, rw + 4, rh + 4);
      ctx.strokeStyle = "#38bdf8";
      ctx.lineWidth = 1.5;
      ctx.strokeRect(sx0 - 2, sy0 - 2, rw + 4, rh + 4);

      // Corner grips
      ctx.fillStyle = "#38bdf8";
      const g = 4;
      ctx.fillRect(sx0 - 2 - g * 0.5, sy0 - 2 - g * 0.5, g, g);
      ctx.fillRect(sx0 + rw + 2 - g * 0.5, sy0 - 2 - g * 0.5, g, g);
      ctx.fillRect(sx0 - 2 - g * 0.5, sy0 + rh + 2 - g * 0.5, g, g);
      ctx.fillRect(sx0 + rw + 2 - g * 0.5, sy0 + rh + 2 - g * 0.5, g, g);
    }

    if (this.marqueeMm) {
      const [mx0, my0, mx1, my1] = this.marqueeMm;
      const sx0 = (Math.min(mx0, mx1) * 1000 - cx) * scale + halfW;
      const sy0 = (Math.min(my0, my1) * 1000 - cy) * scale + halfH;
      const rw = (Math.max(mx0, mx1) * 1000 - cx) * scale + halfW - sx0;
      const rh = (Math.max(my0, my1) * 1000 - cy) * scale + halfH - sy0;
      ctx.fillStyle = "rgba(56,189,248,0.14)";
      ctx.fillRect(sx0, sy0, rw, rh);
      ctx.strokeStyle = "#38bdf8";
      ctx.lineWidth = 1.25;
      ctx.setLineDash([4, 3]);
      ctx.strokeRect(sx0, sy0, rw, rh);
    }
    ctx.restore();
  }

  private drawGhost(
    ctx: CanvasRenderingContext2D,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    const g = this.ghost;
    if (!g) return;
    ctx.save();
    const color = g.color || "#38bdf8";
    if (g.kind === "polyline" && g.pointsMm.length >= 2) {
      ctx.strokeStyle = color;
      ctx.lineWidth = Math.max(1.5, (g.widthMm ?? 0.2) * 1000 * scale);
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      if (g.dashed) ctx.setLineDash([6, 4]);
      ctx.beginPath();
      for (let i = 0; i < g.pointsMm.length; i++) {
        const sx = (g.pointsMm[i][0] * 1000 - cx) * scale + halfW;
        const sy = (g.pointsMm[i][1] * 1000 - cy) * scale + halfH;
        if (i === 0) ctx.moveTo(sx, sy);
        else ctx.lineTo(sx, sy);
      }
      ctx.stroke();
      ctx.setLineDash([]);

      // Live length/angle HUD at last vertex
      const a = g.pointsMm[g.pointsMm.length - 2];
      const b = g.pointsMm[g.pointsMm.length - 1];
      const dist = Math.hypot(b[0] - a[0], b[1] - a[1]);
      const deg = (Math.atan2(b[1] - a[1], b[0] - a[0]) * 180) / Math.PI;
      const hud = sanitizeGlyphText(
        g.label ? `${g.label} · ${dist.toFixed(2)} mm` : `${dist.toFixed(2)} mm (${deg.toFixed(0)} deg)`
      );
      const ex = (b[0] * 1000 - cx) * scale + halfW + 10;
      const ey = (b[1] * 1000 - cy) * scale + halfH - 10;
      ctx.font = "600 10px ui-monospace, SFMono-Regular, Menlo, monospace";
      const tw = ctx.measureText(hud).width + 10;
      ctx.fillStyle = "rgba(11,14,20,0.88)";
      ctx.fillRect(ex, ey - 13, tw, 17);
      ctx.strokeStyle = color;
      ctx.lineWidth = 1;
      ctx.strokeRect(ex, ey - 13, tw, 17);
      ctx.fillStyle = "#f1f5f9";
      ctx.fillText(hud, ex + 5, ey - 1);
    } else if (g.kind === "via") {
      const sx = (g.xMm * 1000 - cx) * scale + halfW;
      const sy = (g.yMm * 1000 - cy) * scale + halfH;
      const ro = Math.max(4, g.odMm * 500 * scale);
      const ri = Math.max(2, g.drillMm * 500 * scale);
      ctx.fillStyle = color;
      ctx.globalAlpha = 0.7;
      ctx.beginPath();
      ctx.arc(sx, sy, ro, 0, Math.PI * 2);
      ctx.fill();
      ctx.globalAlpha = 1;
      ctx.fillStyle = "#0b0e14";
      ctx.beginPath();
      ctx.arc(sx, sy, ri, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.arc(sx, sy, ro, 0, Math.PI * 2);
      ctx.stroke();
    } else if (g.kind === "box") {
      const [bx0, by0, bx1, by1] = g.boxMm;
      const sx0 = (Math.min(bx0, bx1) * 1000 - cx) * scale + halfW;
      const sy0 = (Math.min(by0, by1) * 1000 - cy) * scale + halfH;
      const rw = (Math.max(bx0, bx1) * 1000 - cx) * scale + halfW - sx0;
      const rh = (Math.max(by0, by1) * 1000 - cy) * scale + halfH - sy0;
      ctx.fillStyle = "rgba(56,189,248,0.12)";
      ctx.fillRect(sx0, sy0, rw, rh);
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.5;
      ctx.setLineDash([5, 3]);
      ctx.strokeRect(sx0, sy0, rw, rh);
    } else if (g.kind === "label") {
      const sx = (g.xMm * 1000 - cx) * scale + halfW;
      const sy = (g.yMm * 1000 - cy) * scale + halfH;
      const text = sanitizeGlyphText(g.text) || "NET";
      ctx.font = "600 11px ui-monospace, SFMono-Regular, Menlo, monospace";
      const tw = ctx.measureText(text).width + 10;
      ctx.fillStyle = "rgba(11,14,20,0.85)";
      ctx.fillRect(sx + 4, sy - 16, tw, 16);
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.25;
      ctx.strokeRect(sx + 4, sy - 16, tw, 16);
      ctx.fillStyle = color;
      ctx.fillText(text, sx + 9, sy - 4);
    }
    ctx.restore();
  }

  private drawViolations(
    ctx: CanvasRenderingContext2D,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number,
    w: number
  ): void {
    ctx.save();
    let tooltipPin: { pin: ViolationPin; sx: number; sy: number } | null = null;
    for (let i = 0; i < this.violations.length; i++) {
      const v = this.violations[i];
      const sx = (v.xMm * 1000 - cx) * scale + halfW;
      const sy = (v.yMm * 1000 - cy) * scale + halfH;
      const active = v.id === this.activeViolationId || v.id === this.hoveredViolationId;
      const fill =
        v.severity === "error" ? "#ef4444" :
        v.severity === "warning" ? "#f59e0b" :
        "#38bdf8";
      const r = active ? 9 : 7;

      if (active) {
        ctx.strokeStyle = fill;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.arc(sx, sy, r + 5, 0, Math.PI * 2);
        ctx.stroke();
        tooltipPin = { pin: v, sx, sy };
      }

      // Crisp vector diamond/circle pin + vector icon mark (zero Unicode `?` glyphs)
      ctx.fillStyle = fill;
      ctx.beginPath();
      if (v.severity === "error") {
        ctx.moveTo(sx, sy - r);
        ctx.lineTo(sx + r, sy);
        ctx.lineTo(sx, sy + r);
        ctx.lineTo(sx - r, sy);
        ctx.closePath();
      } else {
        ctx.arc(sx, sy, r, 0, Math.PI * 2);
      }
      ctx.fill();
      ctx.strokeStyle = "#0b0e14";
      ctx.lineWidth = 1.25;
      ctx.stroke();

      // Inner vector mark ('x' for error, '!' for warning/info)
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 1.6;
      ctx.lineCap = "round";
      ctx.beginPath();
      if (v.severity === "error") {
        ctx.moveTo(sx - 2.6, sy - 2.6);
        ctx.lineTo(sx + 2.6, sy + 2.6);
        ctx.moveTo(sx + 2.6, sy - 2.6);
        ctx.lineTo(sx - 2.6, sy + 2.6);
      } else {
        ctx.moveTo(sx, sy - 3.2);
        ctx.lineTo(sx, sy + 0.6);
        ctx.moveTo(sx, sy + 2.8);
        ctx.lineTo(sx, sy + 3.0);
      }
      ctx.stroke();
    }

    if (tooltipPin) {
      const { pin, sx, sy } = tooltipPin;
      const label = sanitizeGlyphText(
        pin.code ? `${pin.code}: ${pin.message}` : pin.message
      );
      if (label) {
        ctx.font = "500 11px ui-monospace, SFMono-Regular, Menlo, monospace";
        const tw = Math.min(340, ctx.measureText(label).width + 14);
        const tx = Math.max(8, Math.min(w - tw - 8, sx + 14));
        const ty = Math.max(8, sy - 14);
        ctx.fillStyle = "rgba(11,14,20,0.94)";
        ctx.fillRect(tx, ty, tw, 22);
        ctx.strokeStyle = pin.severity === "error" ? "#ef4444" : "#f59e0b";
        ctx.lineWidth = 1;
        ctx.strokeRect(tx, ty, tw, 22);
        ctx.fillStyle = "#f8fafc";
        ctx.fillText(label.slice(0, 56), tx + 7, ty + 14.5);
      }
    }
    ctx.restore();
  }

  private drawCrosshair(
    ctx: CanvasRenderingContext2D,
    w: number,
    h: number,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    const pt = this.cursorWorldMm;
    if (!pt) return;
    const snapped = this.grid.snap && this.grid.stepMm > 0
      ? snapToGridMm(pt[0], pt[1], this.grid.stepMm)
      : pt;
    const sx = Math.round((snapped[0] * 1000 - cx) * scale + halfW) + 0.5;
    const sy = Math.round((snapped[1] * 1000 - cy) * scale + halfH) + 0.5;
    ctx.save();
    ctx.strokeStyle = this.lightTheme ? "rgba(15,23,42,0.22)" : "rgba(226,232,240,0.22)";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(sx, 0);
    ctx.lineTo(sx, h);
    ctx.moveTo(0, sy);
    ctx.lineTo(w, sy);
    ctx.stroke();
    ctx.restore();
  }

  private drawChunk(
    ctx: CanvasRenderingContext2D,
    ch: PlotChunk,
    color: number,
    alpha: number,
    vx0: number,
    vy0: number,
    vx1: number,
    vy1: number,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number,
    w: number,
    h: number
  ): void {
    // O(1) chunk-level AABB rejection with stroke/pad margin
    const pad = Math.max(ch.r, 1.0 / scale);
    const cb = getChunkBbox(ch);
    if (cb[2] < vx0 - pad || cb[0] > vx1 + pad || cb[3] < vy0 - pad || cb[1] > vy1 + pad) return;

    const pts = ch.pts;
    const baseColor = rgbCss(color, alpha);
    const ex0 = vx0 - pad, ey0 = vy0 - pad, ex1 = vx1 + pad, ey1 = vy1 + pad;

    if (ch.mode === 0) {
      // Fill polygons with screen-space sub-pixel vertex decimation and consistent CW winding
      // (positive signed area in Y-down) so overlapping pads & teardrops never cancel under nonzero fill.
      ctx.fillStyle = baseColor;
      ctx.beginPath();
      let count = 0;
      for (let pi = 0; pi < ch.pieces.length; pi++) {
        const p = ch.pieces[pi];
        if (p.x1 < ex0 || p.x0 > ex1 || p.y1 < ey0 || p.y0 > ey1) continue;
        if (p.n < 3) continue;
        const ox = pts[p.at], oy = pts[p.at + 1];
        let area2 = 0;
        for (let k = 0; k < p.n; k++) {
          const j = (k + 1) % p.n;
          area2 += (pts[p.at + k * 2] - ox) * (pts[p.at + j * 2 + 1] - oy)
            - (pts[p.at + j * 2] - ox) * (pts[p.at + k * 2 + 1] - oy);
        }
        const rev = area2 < 0;
        const firstIdx = rev ? p.n - 1 : 0;
        let lx = (pts[p.at + firstIdx * 2] - cx) * scale + halfW;
        let ly = (pts[p.at + firstIdx * 2 + 1] - cy) * scale + halfH;
        ctx.moveTo(lx, ly);
        for (let step = 1; step < p.n; step++) {
          const k = rev ? p.n - 1 - step : step;
          const sx = (pts[p.at + k * 2] - cx) * scale + halfW;
          const sy = (pts[p.at + k * 2 + 1] - cy) * scale + halfH;
          if (Math.abs(sx - lx) < FINE_PX && Math.abs(sy - ly) < FINE_PX) continue;
          ctx.lineTo(sx, sy);
          lx = sx;
          ly = sy;
        }
        ctx.closePath();
        count++;
      }
      if (count > 0) ctx.fill();
    } else if (ch.mode === 2) {
      // Dots
      const rad = Math.max(0.75, ch.r * scale);
      ctx.fillStyle = baseColor;
      ctx.beginPath();
      let count = 0;
      for (let pi = 0; pi < ch.pieces.length; pi++) {
        const p = ch.pieces[pi];
        if (p.x1 < ex0 || p.x0 > ex1 || p.y1 < ey0 || p.y0 > ey1) continue;
        const sx = (pts[p.at] - cx) * scale + halfW;
        const sy = (pts[p.at + 1] - cy) * scale + halfH;
        ctx.moveTo(sx + rad, sy);
        ctx.arc(sx, sy, rad, 0, Math.PI * 2);
        count++;
      }
      if (count > 0) ctx.fill();
    } else {
      // Strokes (min 1.0 px width matching GPUI plotview.rs) with Liang-Barsky deep-zoom clipping
      const lw = Math.max(1.0, ch.r * 2 * scale);
      const clipMargin = lw + 16;
      const cx0 = -clipMargin, cy0 = -clipMargin, cx1 = w + clipMargin, cy1 = h + clipMargin;
      ctx.strokeStyle = baseColor;
      ctx.lineWidth = lw;
      ctx.beginPath();
      let count = 0;
      for (let pi = 0; pi < ch.pieces.length; pi++) {
        const p = ch.pieces[pi];
        if (p.x1 < ex0 || p.x0 > ex1 || p.y1 < ey0 || p.y0 > ey1) continue;
        const x0 = (pts[p.at] - cx) * scale + halfW;
        const y0 = (pts[p.at + 1] - cy) * scale + halfH;
        if (p.n === 1) {
          ctx.moveTo(x0, y0);
          ctx.lineTo(x0 + 0.01, y0);
          count++;
        } else {
          let prevX = x0, prevY = y0;
          let penX = NaN, penY = NaN;
          for (let k = 1; k < p.n; k++) {
            const nx = (pts[p.at + k * 2] - cx) * scale + halfW;
            const ny = (pts[p.at + k * 2 + 1] - cy) * scale + halfH;
            if (k + 1 < p.n && Math.abs(nx - prevX) < FINE_PX && Math.abs(ny - prevY) < FINE_PX) continue;
            const hit = clipSegmentInto(prevX, prevY, nx, ny, cx0, cy0, cx1, cy1, _clipOut);
            prevX = nx;
            prevY = ny;
            if (!hit) {
              penX = NaN;
              continue;
            }
            const sx0 = _clipOut[0], sy0 = _clipOut[1], sx1 = _clipOut[2], sy1 = _clipOut[3];
            if (penX !== sx0 || penY !== sy0) {
              ctx.moveTo(sx0, sy0);
            }
            ctx.lineTo(sx1, sy1);
            penX = sx1;
            penY = sy1;
            count++;
          }
        }
      }
      if (count > 0) ctx.stroke();
    }
  }

  private drawLitPieces(
    ctx: CanvasRenderingContext2D,
    ch: PlotChunk,
    chunkIdx: number,
    edgeColor: string,
    vx0: number,
    vy0: number,
    vx1: number,
    vy1: number,
    cx: number,
    cy: number,
    scale: number,
    halfW: number,
    halfH: number
  ): void {
    const pts = ch.pts;
    const [litRgb, litAlpha] = aeChunkColor(this.lightTheme, this.frame?.key ?? "", ch.layer, ch.color, ch.alpha, ch.own);
    const ownColor = rgbCss(litRgb, litAlpha);
    for (let pi = 0; pi < ch.pieces.length; pi++) {
      const p = ch.pieces[pi];
      if (!this.highlights.has(`${chunkIdx}:${p.info}`)) continue;
      if (p.x1 < vx0 || p.x0 > vx1 || p.y1 < vy0 || p.y0 > vy1) continue;
      const x0 = (pts[p.at] - cx) * scale + halfW;
      const y0 = (pts[p.at + 1] - cy) * scale + halfH;
      if (p.kind === 2) {
        const rad = Math.max(1.5, ch.r * scale);
        ctx.fillStyle = ownColor;
        ctx.beginPath();
        ctx.arc(x0, y0, rad, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = edgeColor;
        ctx.lineWidth = 1.5;
        ctx.stroke();
      } else if (p.kind === 0 && p.n >= 3) {
        ctx.fillStyle = ownColor;
        ctx.beginPath();
        ctx.moveTo(x0, y0);
        for (let k = 1; k < p.n; k++) {
          ctx.lineTo((pts[p.at + k * 2] - cx) * scale + halfW, (pts[p.at + k * 2 + 1] - cy) * scale + halfH);
        }
        ctx.closePath();
        ctx.fill();
        ctx.strokeStyle = edgeColor;
        ctx.lineWidth = 1.5;
        ctx.stroke();
      } else {
        ctx.strokeStyle = ownColor;
        ctx.lineWidth = Math.max(2.5, ch.r * 2 * scale);
        ctx.beginPath();
        ctx.moveTo(x0, y0);
        for (let k = 1; k < p.n; k++) {
          ctx.lineTo((pts[p.at + k * 2] - cx) * scale + halfW, (pts[p.at + k * 2 + 1] - cy) * scale + halfH);
        }
        ctx.stroke();
      }
    }
  }

  private hitTest(sx: number, sy: number): PickHit | null {
    const frame = this.frame;
    if (!frame) return null;
    const rect = this.canvas.getBoundingClientRect();
    const wx = (sx - rect.width * 0.5) / this.scale + this.cx;
    const wy = (sy - rect.height * 0.5) / this.scale + this.cy;
    const tol = 14 / this.scale;

    let best: PickHit | null = null;
    let bestOn = false;
    let bestArea = Infinity;
    let bestLayer = -1;

    for (let ci = 0; ci < frame.chunks.length; ci++) {
      const ch = frame.chunks[ci];
      if (layerHidden(this.masks, ch.layer)) continue;
      const cb = getChunkBbox(ch);
      if (wx < cb[0] - tol || wx > cb[2] + tol || wy < cb[1] - tol || wy > cb[3] + tol) continue;
      const pts = ch.pts;
      for (let pi = 0; pi < ch.pieces.length; pi++) {
        const p = ch.pieces[pi];
        if (wx < p.x0 - tol || wx > p.x1 + tol || wy < p.y0 - tol || wy > p.y1 + tol) continue;
        let dist = Infinity;
        let near: [number, number] | undefined;
        if (p.kind === 2) {
          dist = Math.max(0, Math.hypot(wx - pts[p.at], wy - pts[p.at + 1]) - ch.r);
        } else if (p.kind === 0 && p.n >= 3) {
          if (pointInPoly2D(pts, p.at, p.n, wx, wy)) {
            dist = 0;
          } else {
            for (let i = 0; i < p.n; i++) {
              const j = (i + 1) % p.n;
              const d = segDist2D(wx, wy, pts[p.at + i * 2], pts[p.at + i * 2 + 1], pts[p.at + j * 2], pts[p.at + j * 2 + 1]);
              if (d < dist) dist = d;
            }
          }
        } else if (p.n === 1) {
          dist = Math.max(0, Math.hypot(wx - pts[p.at], wy - pts[p.at + 1]) - ch.r);
        } else {
          for (let i = 1; i < p.n; i++) {
            const [ax, ay, bx, by] = [pts[p.at + (i - 1) * 2], pts[p.at + (i - 1) * 2 + 1], pts[p.at + i * 2], pts[p.at + i * 2 + 1]];
            const d = segDist2D(wx, wy, ax, ay, bx, by);
            if (d < dist) { dist = d; near = segNearest2D(wx, wy, ax, ay, bx, by); }
          }
          dist = Math.max(0, dist - ch.r);
        }
        if (dist > tol) continue;
        const on = dist <= tol * 0.25;
        const area = Math.max(p.x1 - p.x0, 1) * Math.max(p.y1 - p.y0, 1);
        const take =
          !best ||
          (on && !bestOn) ||
          (on === bestOn && (area < bestArea || (area === bestArea && ch.layer >= bestLayer)));
        if (take) {
          bestOn = on;
          bestArea = area;
          bestLayer = ch.layer;
          best = near ? { at: ci, idx: p.info, layer: ch.layer, on: near } : { at: ci, idx: p.info, layer: ch.layer };
        }
      }
    }
    return best;
  }

  private emitToolPointer(phase: "down" | "move" | "up", ev: PointerEvent): void {
    if (!this.cbs.onToolPointer) return;
    const rect = this.canvas.getBoundingClientRect();
    const [xMm, yMm] = this.screenToWorldMm(ev.clientX - rect.left, ev.clientY - rect.top);
    const snappedMm = this.grid.snap && this.grid.stepMm > 0
      ? snapToGridMm(xMm, yMm, this.grid.stepMm)
      : ([xMm, yMm] as [number, number]);
    this.cbs.onToolPointer({
      phase,
      mode: this.toolMode,
      xMm,
      yMm,
      snappedMm,
      button: ev.button,
      shiftKey: ev.shiftKey,
      ctrlKey: ev.ctrlKey,
      altKey: ev.altKey,
    });
  }

  private onPointerDown = (ev: PointerEvent): void => {
    if(this.markup?.event(ev))return;
    this.canvas.setPointerCapture(ev.pointerId);
    this.pointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
    if (this.hand?.down(ev, this.pointers.size)) { this.downKey = this.frame?.key ?? ""; return; }

    // In interactive tool modes, left-button drives the active EDA tool; middle/right button pans.
    if (!this.markup?.drawing && this.toolMode !== "pan" && !this.hand && ev.button === 0 && this.pointers.size === 1) {
      this.toolDragging = true;
      this.toolDownPos = { x: ev.clientX, y: ev.clientY, key: this.frame?.key ?? "" };
      this.dragStart = null;
      this.emitToolPointer("down", ev);
      return;
    }

    if (this.pointers.size === 1) {
      this.downKey = ev.button === 0 ? (this.frame?.key ?? "") : "";
      this.dragStart = { x: ev.clientX, y: ev.clientY, cx: this.cx, cy: this.cy, moved: false };
      this.pinchStart = null;
    } else if (this.pointers.size === 2) {
      const [a, b] = Array.from(this.pointers.values());
      this.pinchStart = {
        dist: Math.hypot(b.x - a.x, b.y - a.y) || 1,
        midX: (a.x + b.x) * 0.5,
        midY: (a.y + b.y) * 0.5,
        scale: this.scale,
        cx: this.cx,
        cy: this.cy,
      };
      this.dragStart = null;
    }
  };

  private onPointerMove = (ev: PointerEvent): void => {
    if(this.markup?.event(ev))return;
    if (this.hand?.move(ev)) { this.pointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY }); return; }
    const rect = this.canvas.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;

    // Track hover world coordinates, crosshair, and violation tooltip even when not dragging
    if (this.toolMode !== "pan" || this.cbs.onHoverWorldMm || this.violations.length > 0) {
      const [xMm, yMm] = this.screenToWorldMm(sx, sy);
      const snappedMm = this.grid.snap && this.grid.stepMm > 0
        ? snapToGridMm(xMm, yMm, this.grid.stepMm)
        : ([xMm, yMm] as [number, number]);
      this.cbs.onHoverWorldMm?.(xMm, yMm, snappedMm);
      if (this.toolMode !== "pan") {
        this.cursorWorldMm = [xMm, yMm];
        this.scheduleDraw();
      }
      if (this.violations.length > 0) {
        const hitV = this.hitTestViolation(sx, sy);
        const nextId = hitV?.id ?? null;
        if (nextId !== this.hoveredViolationId) {
          this.hoveredViolationId = nextId;
          this.scheduleDraw();
        }
      }
    }

    if (this.toolDragging) {
      this.emitToolPointer("move", ev);
      return;
    }

    if (!this.pointers.has(ev.pointerId)) return;
    this.pointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });

    if (this.pointers.size === 2 && this.pinchStart) {
      const [a, b] = Array.from(this.pointers.values());
      const dist = Math.hypot(b.x - a.x, b.y - a.y) || 1;
      const midX = (a.x + b.x) * 0.5;
      const midY = (a.y + b.y) * 0.5;
      const factor = dist / this.pinchStart.dist;
      const minScale = Math.max(1e-7, this.fitScale / 60);
      const maxScale = Math.max(4, this.fitScale * 200);
      const nextScale = Math.max(minScale, Math.min(maxScale, this.pinchStart.scale * factor));
      const ox = this.pinchStart.midX - rect.left - rect.width * 0.5;
      const oy = this.pinchStart.midY - rect.top - rect.height * 0.5;
      const nx = midX - rect.left - rect.width * 0.5;
      const ny = midY - rect.top - rect.height * 0.5;
      this.scale = nextScale;
      this.cx = this.pinchStart.cx + ox / this.pinchStart.scale - nx / nextScale;
      this.cy = this.pinchStart.cy + oy / this.pinchStart.scale - ny / nextScale;
      this.userMoved = true;
      this.cbs.onUserMove?.();
      this.scheduleDraw();
      return;
    }

    if (this.dragStart && this.pointers.size === 1) {
      const dx = ev.clientX - this.dragStart.x;
      const dy = ev.clientY - this.dragStart.y;
      if (Math.hypot(dx, dy) > 3) this.dragStart.moved = true;
      if (this.dragStart.moved) {
        this.cx = this.dragStart.cx - dx / this.scale;
        this.cy = this.dragStart.cy - dy / this.scale;
        this.userMoved = true;
        this.cbs.onUserMove?.();
        this.scheduleDraw();
      }
    }
  };

  private onPointerUp = (ev: PointerEvent): void => {
    if(this.markup?.event(ev))return;
    const own = this.hand?.up(ev);
    if (own) {
      this.pointers.delete(ev.pointerId);
      if (own === "tap" && this.downKey === (this.frame?.key ?? "")) this.cbs.onPick?.(this.hitTest(...this.hand!.at(ev)));
      return;
    }
    if (this.toolDragging) {
      const down = this.toolDownPos;
      this.toolDownPos = null;
      this.toolDragging = false;
      this.pointers.delete(ev.pointerId);
      this.emitToolPointer("up", ev);
      // In Edit `select` mode, a stationary left-click on a schematic sheet symbol enters that sub-sheet.
      if (
        ev.type === "pointerup" &&
        ev.button === 0 &&
        this.toolMode === "select" &&
        !this.markup?.drawing &&
        down &&
        Math.hypot(ev.clientX - down.x, ev.clientY - down.y) <= 3 &&
        this.cbs.onSheet &&
        this.sheetHits.length > 0 &&
        this.frame &&
        down.key === this.frame.key
      ) {
        const now = performance.now();
        if (!this.navigatingFrom || now - this.navigatingFrom.at >= 600 || this.navigatingFrom.key !== this.frame.key) {
          const rect = this.canvas.getBoundingClientRect();
          const sx = ev.clientX - rect.left;
          const sy = ev.clientY - rect.top;
          const hit = this.hitTest(sx, sy);
          const [xMm, yMm] = this.screenToWorldMm(sx, sy);
          const sheetId = pickSheetHit(this.sheetHits, xMm * 1000, yMm * 1000);
          if (sheetId && shouldEnterSheetOnClick(false, hit?.layer ?? null)) {
            this.navigatingFrom = { key: this.frame.key, at: now };
            this.cbs.onSheet(sheetId);
          }
        }
      }
      return;
    }

    const wasClick = ev.type === "pointerup" && ev.button === 0 && this.dragStart && !this.dragStart.moved && this.pointers.size === 1;
    this.pointers.delete(ev.pointerId);
    if (this.pointers.size < 2) this.pinchStart = null;
    if (this.pointers.size === 0) this.dragStart = null;

    if (wasClick && !this.markup?.drawing) {
      const curKey = this.frame?.key ?? "";
      if (this.downKey && curKey && this.downKey !== curKey) return;
      const now = performance.now();
      if (this.navigatingFrom && now - this.navigatingFrom.at < 600 && this.navigatingFrom.key === curKey) return;
      const rect = this.canvas.getBoundingClientRect();
      const sx = ev.clientX - rect.left;
      const sy = ev.clientY - rect.top;
      if (this.hand?.tapped([sx, sy])) return;
      if (this.hand?.editsWith(this.toolMode)) { this.emitToolPointer("down", ev); this.emitToolPointer("up", ev); return; }
      if (this.cbs.onViolationClick) {
        const vHit = this.hitTestViolation(sx, sy);
        if (vHit) {
          this.activeViolationId = vHit.id;
          this.scheduleDraw();
          this.cbs.onViolationClick(vHit);
          return;
        }
      }
      if (this.cbs.onLeaseClick) {
        const lHit = this.hitTestLease(sx, sy);
        if (lHit) {
          this.cbs.onLeaseClick(lHit);
          return;
        }
      }
      const hit = this.hitTest(sx, sy);
      if (this.cbs.onSheet && this.sheetHits.length > 0 && this.frame) {
        const [xMm, yMm] = this.screenToWorldMm(sx, sy);
        const sheetId = pickSheetHit(this.sheetHits, xMm * 1000, yMm * 1000);
        if (sheetId && shouldEnterSheetOnClick(false, hit?.layer ?? null)) {
          this.navigatingFrom = { key: curKey, at: now };
          this.cbs.onSheet(sheetId);
          return;
        }
      }
      if (this.cbs.onPick) {
        this.cbs.onPick(hit);
      }
    }
  };

  private onWheel = (ev: WheelEvent): void => {
    ev.preventDefault();
    const rect = this.canvas.getBoundingClientRect();
    const sx = ev.clientX - rect.left - rect.width * 0.5;
    const sy = ev.clientY - rect.top - rect.height * 0.5;
    const rawDelta = ev.deltaMode === 1 ? ev.deltaY * 16 : ev.deltaMode === 2 ? ev.deltaY * 400 : ev.deltaY;
    const factor = Math.max(0.5, Math.min(2.0, Math.exp(-rawDelta * 0.0018)));
    const minScale = Math.max(1e-7, this.fitScale / 60);
    const maxScale = Math.max(4, this.fitScale * 200);
    const nextScale = Math.max(minScale, Math.min(maxScale, this.scale * factor));
    this.cx += sx / this.scale - sx / nextScale;
    this.cy += sy / this.scale - sy / nextScale;
    this.scale = nextScale;
    this.userMoved = true;
    this.cbs.onUserMove?.();
    this.scheduleDraw();
  };

  private onDblClick = (ev: MouseEvent): void => {
    if (this.markup?.drawing || (this.hand && this.hand.mode !== "move")) return;
    if (this.toolMode !== "pan" && this.toolMode !== "select") return;
    const now = performance.now();
    if (this.navigatingFrom && now - this.navigatingFrom.at < 600) return;
    const rect = this.canvas.getBoundingClientRect();
    const sx = ev.clientX - rect.left;
    const sy = ev.clientY - rect.top;
    if (this.cbs.onSheet && this.sheetHits.length > 0 && this.frame) {
      const [xMm, yMm] = this.screenToWorldMm(sx, sy);
      const sheetId = pickSheetHit(this.sheetHits, xMm * 1000, yMm * 1000);
      if (sheetId) {
        this.navigatingFrom = { key: this.frame.key, at: now };
        this.cbs.onSheet(sheetId);
        return;
      }
    }
    if (this.hitTest(sx, sy)) return;
    this.fit();
  };

  destroy(): void {
    if (this.rafId) cancelAnimationFrame(this.rafId);
    this.resizeObs.disconnect();
    this.canvas.removeEventListener("pointerdown", this.onPointerDown);
    this.canvas.removeEventListener("pointermove", this.onPointerMove);
    this.canvas.removeEventListener("pointerup", this.onPointerUp);
    this.canvas.removeEventListener("pointercancel", this.onPointerUp);
    this.canvas.removeEventListener("wheel", this.onWheel);
    this.canvas.removeEventListener("dblclick", this.onDblClick);
    this.layerCanvas.width = 0;
    this.layerCanvas.height = 0;
    this.markup?.destroy();
    this.hand?.destroy();
    this.canvas.remove();
  }
}
