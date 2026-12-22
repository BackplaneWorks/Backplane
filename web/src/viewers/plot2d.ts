import {Redline, type PostMarkup} from "./redline";
// Canvas2D renderer for Backplane 2D plots: Board, Schematic, Gerbers, and Gerber Compare.
// Mirrors native/gpui/src/screens/plotview.rs — hub decides chunk order, colors, and layer masks;
// this renderer is a pure camera + hit-tester with zero idle repaint loops.

import type { Plot2DFrame, PlotChunk } from "./cbor";
import { aeCanvasBgCss, aeChunkColor, aeProbeDimCss } from "./ae-theme";

export interface LayerMasks {
  off: number;
  dim: number;
  /** Layer index to lift on top (255 = NO_LIFT), matching GPUI layers.rs `Masks::lift`. */
  lift: number;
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

/** Liang-Barsky 2D segment clip against `[x0, x1] x [y0, y1]` in screen pixels. */
export function clipSegment2D(
  ax: number, ay: number, bx: number, by: number,
  x0: number, y0: number, x1: number, y1: number
): [number, number, number, number] | null {
  if (!clipSegmentInto(ax, ay, bx, by, x0, y0, x1, y1, _clipOut)) return null;
  return [_clipOut[0], _clipOut[1], _clipOut[2], _clipOut[3]];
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
  /** A stroke's point nearest the click, in plot units (a track's: where Optimize tracks names it). */
  on?: [number, number];
}

export interface Plot2DCallbacks {
  onMarkup?: PostMarkup;
  onPick?: (hit: PickHit | null) => void;
  onUserMove?: () => void;
}

function rgbCss(color: number, alpha: number): string {
  const r = (color >>> 16) & 0xff;
  const g = (color >>> 8) & 0xff;
  const b = color & 0xff;
  return alpha >= 0.999 ? `rgb(${r},${g},${b})` : `rgba(${r},${g},${b},${alpha.toFixed(3)})`;
}

export class Plot2DViewer {
  private markup?:Redline;
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private layerCanvas: HTMLCanvasElement;
  private layerCtx: CanvasRenderingContext2D;
  private frame: Plot2DFrame | null = null;
  private masks: LayerMasks = { off: 0, dim: 0, lift: NO_LIFT };
  private highlights = new Set<string>();
  private lightTheme = false;

  // Camera: world (µm) -> screen CSS px: sx = (wx - cx) * scale + w/2
  private cx = 0;
  private cy = 0;
  private scale = 1e-4;
  private fitScale = 1e-4;
  private fittedKey = "";
  private fitW = 0;
  private fitH = 0;
  private userMoved = false;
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

    if(cbs.onMarkup)this.markup=new Redline(this.canvas,()=>({
      key:this.frame?.key??"",size:[this.canvas.clientWidth,this.canvas.clientHeight],
      scale:this.scale*1000,center:[this.cx/1000,this.cy/1000],light:this.lightTheme,...this.masks,
      off:this.masks.off>>>0,dim:this.masks.dim>>>0
    }),()=>this.scheduleDraw(),cbs.onMarkup);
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

  setFrame(frame: Plot2DFrame | null): void {
    this.frame = frame;
    if (frame && frame.key !== this.fittedKey) {
      this.markup?.reset();
      this.fittedKey = frame.key;
      this.fit();
    } else {
      this.scheduleDraw();
    }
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

  private scheduleDraw(): void {
    if (this.dirty) return;
    this.dirty = true;
    this.rafId = requestAnimationFrame(() => {
      this.dirty = false;
      this.rafId = 0;
      this.draw();
      this.markup?.paint(this.ctx);
    });
  }

  private draw(): void {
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

    // Order chunks exactly like GPUI `viewers::layers::plan`:
    // hidden layers (`off` bitmask) omitted; layers outside 0..31 always shown;
    // `lift` is a layer index (255 = NO_LIFT) painted after all other layers.
    const { off, dim, lift } = this.masks;
    const normalOrder: number[] = [];
    const liftedOrder: number[] = [];
    for (let i = 0; i < frame.chunks.length; i++) {
      const layer = frame.chunks[i].layer;
      if (layer < 32 && ((off >>> layer) & 1) === 1) continue;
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
      const groupAlpha = firstAlpha * (isDim ? LAYER_DIM : 1);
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
    const { off } = this.masks;

    for (let ci = 0; ci < frame.chunks.length; ci++) {
      const ch = frame.chunks[ci];
      if (ch.layer < 32 && ((off >>> ch.layer) & 1) === 1) continue;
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
          best = near ? { at: ci, idx: p.info, on: near } : { at: ci, idx: p.info };
        }
      }
    }
    return best;
  }

  private onPointerDown = (ev: PointerEvent): void => {
    if(this.markup?.event(ev))return;
    this.canvas.setPointerCapture(ev.pointerId);
    this.pointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });

    if (this.pointers.size === 1) {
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
      const rect = this.canvas.getBoundingClientRect();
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
    const wasClick = this.dragStart && !this.dragStart.moved && this.pointers.size === 1;
    this.pointers.delete(ev.pointerId);
    if (this.pointers.size < 2) this.pinchStart = null;
    if (this.pointers.size === 0) this.dragStart = null;

    if (wasClick && this.cbs.onPick) {
      const rect = this.canvas.getBoundingClientRect();
      const hit = this.hitTest(ev.clientX - rect.left, ev.clientY - rect.top);
      this.cbs.onPick(hit);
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

  private onDblClick = (): void => {
    if(!this.markup?.drawing)this.fit();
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
    this.canvas.remove();
  }
}
