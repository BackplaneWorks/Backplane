// Interactive per-layer PCB routing floorplanner Canvas2D renderer & controller for Web UI.
// Matches native/gpui/src/screens/mgmt_plan_canvas.rs in visual styling, 10-step back-to-front
// paint order, hit testing, pan/zoom synchronization, and direct vertex/midpoint/keyboard steering.
import { t } from "./i18n";
import { isImeEvent } from "./dom";
import { kicadLabel } from "./viewers/kicad-icons";
import {
  planAllCanvasLayers,
  planBandStrokePx,
  planBusColor,
  planDefaultLayerPair,
  planFitCamera,
  planFormatNetName,
  planHitTest,
  planInsertVertex,
  planLayerDisplayTitle,
  planLayoutLabels,
  planNormBounds,
  planPanCamera,
  planPartsInBounds,
  planPlaceCorridorPills,
  planPlacementColor,
  planPourLabelPoint,
  planPxToWorld,
  planRailColor,
  planRemoveVertex,
  planResizeBounds,
  planShowPlacementTag,
  planWorldToPx,
  planZoomCamera,
  type PlanBand,
  type PlanBoardGeom,
  type PlanCamera,
  type PlanCopperLayer,
  type PlanHit,
  type PlanLayer,
  type PlanPlacement,
  type PlanRegion,
} from "./mgmt-model";

export type PlanViewMode = "canvas" | "split" | "list";
export type PlanGridMode = "pair" | "all" | "single";
export type PlanDrawTool = "select" | "group" | "zone";

export interface PlanCanvasStateSnapshot {
  seed?: boolean;
  gridMode: PlanGridMode;
  syncZoom: boolean;
  shownLayers: string[];
  selectedId: string;
  board: PlanBoardGeom;
  bands: PlanBand[];
  regions: PlanRegion[];
  placements?: PlanPlacement[];
  layers: PlanLayer[];
  copperLayers?: PlanCopperLayer[];
  drawTool?: PlanDrawTool;
  zoneRail?: string;
}

export interface PlanCanvasCallbacks {
  onSelect: (id: string) => void;
  onFocusItem: (id: string) => void;
  onDragEnd?: () => void;
  onCommitFields: (id: string, fields: Record<string, unknown>) => void;
  onAddOps?: (ops: Array<Record<string, unknown>>) => void;
  onDeleteItem?: (id: string) => void;
  onCancelDrawTool?: () => void;
  onApproveLayer: (layer: string, approve: boolean) => void;
  onQuickApprove: (ids: string[], approve: boolean) => void;
}

const SUBSTRATE_BG = "#111917";
const BOARD_FILL = "#16201d";
const EDGE_STROKE = "rgba(212, 224, 219, 0.92)";
const PART_FILL_SIG = "rgba(31, 45, 40, 0.72)";
const PART_STROKE = "rgba(75, 97, 89, 0.85)";
const PART_STROKE_PWR = "rgba(154, 176, 167, 0.82)";
const PART_OVERHANG = "rgba(98, 125, 114, 0.88)";
const REFDES_COLOR = "rgba(198, 218, 210, 0.86)";
const REFDES_COLOR_PWR = "rgba(234, 244, 240, 0.92)";
const VIA_STROKE = "#edf5f2";
const HANDLE_ACTIVE = "#f59e0b";
const HANDLE_BG = "#eef5f2";
const BAD_RED = "#ef4444";

function hexToRgba(hex: string, alpha: number): string {
  const h = hex.trim().replace(/^#/, "");
  if (h.length === 6) {
    const r = parseInt(h.slice(0, 2), 16);
    const g = parseInt(h.slice(2, 4), 16);
    const b = parseInt(h.slice(4, 6), 16);
    if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) {
      return `rgba(${r}, ${g}, ${b}, ${alpha})`;
    }
  }
  return `rgba(20, 184, 166, ${alpha})`;
}

function bandAlphas(state: string, selected: boolean, hovered: boolean): { glow: number; body: number; core: number; bad: boolean } {
  let glow = 0.14;
  let body = 0.45;
  let core = 0.85;
  let bad = false;
  switch (state) {
    case "approved":
    case "routing":
      glow = 0.16; body = 0.51; core = 0.91; break;
    case "edited":
      glow = 0.20; body = 0.56; core = 0.95; break;
    case "routed":
    case "verified":
      glow = 0.08; body = 0.26; core = 0.59; break;
    case "rejected":
    case "failed":
      glow = 0.05; body = 0.13; core = 0.27; break;
    case "blocked":
      glow = 0.18; body = 0.48; core = 0.88; bad = true; break;
  }
  if (selected) {
    glow = Math.min(0.35, glow + 0.10);
    body = Math.min(0.71, body + 0.12);
    core = 1.0;
  } else if (hovered) {
    glow = Math.min(0.28, glow + 0.06);
    body = Math.min(0.63, body + 0.07);
  }
  return { glow, body, core, bad };
}

function regionAlphas(state: string, selected: boolean, hovered: boolean): { fill: number; edge: number; bad: boolean } {
  let fill = 0.57;
  let edge = 0.89;
  let bad = false;
  switch (state) {
    case "approved":
    case "routing":
      fill = 0.64; edge = 0.95; break;
    case "edited":
      fill = 0.68; edge = 0.97; break;
    case "routed":
    case "verified":
      fill = 0.30; edge = 0.64; break;
    case "rejected":
    case "failed":
      fill = 0.11; edge = 0.30; break;
    case "blocked":
      fill = 0.55; edge = 0.96; bad = true; break;
  }
  if (selected) {
    fill = Math.min(0.80, fill + 0.11);
    edge = 1.0;
  } else if (hovered) {
    fill = Math.min(0.74, fill + 0.06);
    edge = Math.min(1.0, edge + 0.08);
  }
  return { fill, edge, bad };
}

function layerStatusBadge(l: PlanLayer): { key: string; label: string; tone: string } {
  const items = l.items ?? [];
  if (items.some((i) => i.state === "blocked" || i.state === "failed")) return { key: "gpui.mgmt.plan.st.blocked", label: "Blocked", tone: "bad" };
  if (items.some((i) => i.state === "routing")) return { key: "gpui.mgmt.plan.st.routing", label: "Routing", tone: "accent" };
  if (items.some((i) => i.state === "proposed" || i.state === "edited")) return { key: "gpui.mgmt.plan.st.awaiting", label: "Awaiting review", tone: "warn" };
  if (items.length > 0 && items.every((i) => i.state === "routed" || i.state === "verified")) return { key: "gpui.mgmt.plan.st.routed", label: "Routed", tone: "ok" };
  if (items.length > 0 && items.every((i) => i.state === "approved" || i.state === "routed" || i.state === "verified")) return { key: "gpui.mgmt.plan.st.approved", label: "Approved", tone: "accent" };
  return { key: "gpui.mgmt.plan.st.empty", label: "Empty", tone: "faint" };
}

interface CardSlot {
  layer: string;
  el: HTMLElement;
  canvas: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
  legendEl: HTMLElement;
  okBtn: HTMLButtonElement | null;
  noBtn: HTMLButtonElement | null;
  statusEl: HTMLElement;
  titleEl: HTMLElement;
  subtitleEl: HTMLElement;
  hoverHudEl: HTMLElement;
  ro: ResizeObserver;
}

export class PlanFloorplannerCanvas {
  public readonly root: HTMLElement;
  private cb: PlanCanvasCallbacks;
  private state: PlanCanvasStateSnapshot | null = null;
  private cards = new Map<string, CardSlot>();
  private renderedLayerKey = "";

  private sharedCam: PlanCamera | null = null;
  private layerCams = new Map<string, PlanCamera>();
  private hover: { layer: string; hit: PlanHit } | null = null;
  private selectedVertex: { id: string; idx: number } | null = null;
  private drag:
    | { layer: string; kind: "pan"; lastX: number; lastY: number }
    | { layer: string; kind: "vertex"; id: string; isPlane: boolean; idx: number; pts: Array<[number, number]>; origPts: Array<[number, number]>; moved: boolean }
    | { layer: string; kind: "placement_move"; id: string; startWx: number; startWy: number; origBounds: [number, number, number, number]; bounds: [number, number, number, number]; moved: boolean }
    | { layer: string; kind: "placement_resize"; id: string; corner: number; origBounds: [number, number, number, number]; bounds: [number, number, number, number]; moved: boolean }
    | { layer: string; kind: "draw_box"; tool: PlanDrawTool; startWx: number; startWy: number; curWx: number; curWy: number }
    | null = null;
  private downPos: { x: number; y: number } | null = null;
  private rafPending = 0;

  constructor(cb: PlanCanvasCallbacks) {
    this.cb = cb;
    this.root = document.createElement("div");
    this.root.className = "bp-plan-canvas-grid";
    this.root.tabIndex = 0;
    this.root.setAttribute("data-testid", "mgmt-plan-canvas-grid");
    this.root.addEventListener("keydown", (e) => this.onKeyDown(e));
  }

  public isDragging(): boolean {
    return this.drag !== null;
  }

  public fitAll(): void {
    this.sharedCam = null;
    this.layerCams.clear();
    this.scheduleDraw();
  }

  public destroy(): void {
    if (this.rafPending) {
      cancelAnimationFrame(this.rafPending);
      this.rafPending = 0;
    }
    for (const card of this.cards.values()) {
      card.ro.disconnect();
    }
    this.cards.clear();
    this.root.replaceChildren();
  }

  private visibleLayers(s: PlanCanvasStateSnapshot): PlanLayer[] {
    const all = planAllCanvasLayers(s.layers, s.copperLayers);
    if (all.length === 0) return [];
    if (s.gridMode === "all") return all;
    if (s.gridMode === "single") {
      const target =
        s.shownLayers.find((n) => all.some((l) => l.layer === n)) ??
        planDefaultLayerPair(all)[0] ??
        all[0]?.layer;
      const found = all.find((l) => l.layer === target);
      return found ? [found] : [];
    }
    const pairNames =
      s.shownLayers.length > 0 && s.shownLayers.every((n) => all.some((l) => l.layer === n))
        ? s.shownLayers.slice(0, 2)
        : planDefaultLayerPair(all);
    const out: PlanLayer[] = [];
    for (const name of pairNames) {
      const found = all.find((l) => l.layer === name);
      if (found) out.push(found);
    }
    return out.length > 0 ? out : all.slice(0, 2);
  }

  public update(snapshot: PlanCanvasStateSnapshot, twoCols: boolean): void {
    this.state = snapshot;
    const vis = this.visibleLayers(snapshot);
    this.root.classList.toggle("two-cols", twoCols && vis.length > 1);
    const key = vis.map((l) => l.layer).join("|");
    if (key !== this.renderedLayerKey) {
      this.renderedLayerKey = key;
      for (const card of this.cards.values()) card.ro.disconnect();
      this.cards.clear();
      this.root.replaceChildren();
      for (const l of vis) {
        const slot = this.buildCard(l);
        this.cards.set(l.layer, slot);
        this.root.appendChild(slot.el);
      }
    } else {
      for (const l of vis) {
        const slot = this.cards.get(l.layer);
        if (slot) this.syncCardHeaderAndLegend(slot, l);
      }
    }
    this.scheduleDraw();
  }

  private effectiveBbox(board: PlanBoardGeom): [number, number, number, number] {
    const bb = board.bbox;
    if (!bb || bb.length !== 4 || Math.abs(bb[2] - bb[0]) < 0.5 || Math.abs(bb[3] - bb[1]) < 0.5) {
      return [0, 0, 100, 70];
    }
    return bb;
  }

  private getCam(layer: string, w: number, h: number): PlanCamera {
    const s = this.state;
    const raw = s?.syncZoom ? this.sharedCam : this.layerCams.get(layer) ?? null;
    if (raw && raw.touched) return raw;
    return planFitCamera(s ? this.effectiveBbox(s.board) : [0, 0, 100, 70], w, h, 14);
  }

  private setCam(layer: string, cam: PlanCamera): void {
    if (this.state?.syncZoom) {
      this.sharedCam = cam;
    } else {
      this.layerCams.set(layer, cam);
    }
  }

  private buildCard(l: PlanLayer): CardSlot {
    const el = document.createElement("section");
    el.className = "bp-plan-card";
    el.setAttribute("data-testid", `mgmt-plan-card-${l.layer}`);

    const head = document.createElement("div");
    head.className = "bp-plan-card-head";
    const headTop = document.createElement("div");
    headTop.className = "bp-plan-card-head-top";

    const bar = document.createElement("span");
    const isPower = l.role === "power" || ((l.items?.length ?? 0) > 0 && (l.items ?? []).every((i) => i.kind === "plane"));
    bar.className = "bp-plan-card-bar " + (isPower ? "pwr" : "sig");

    const titleEl = document.createElement("span");
    titleEl.className = "bp-plan-card-title";
    const statusEl = document.createElement("span");
    statusEl.className = "bp-plan-status-badge";

    const okBtn = document.createElement("button");
    okBtn.type = "button";
    okBtn.className = "bp-mgmt-btn bp-plan-mini-btn";
    kicadLabel(okBtn, "check", t("android.hub.machines.approve", "Approve"), 12);
    okBtn.title = t("gpui.mgmt.plan.layer", "Approve layer");
    okBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      this.cb.onApproveLayer(l.layer, true);
    });

    const noBtn = document.createElement("button");
    noBtn.type = "button";
    noBtn.className = "bp-mgmt-btn bp-plan-mini-btn";
    kicadLabel(noBtn, "error", t("gpui.mgmt.plan.reject", "Reject"), 12);
    noBtn.title = t("gpui.mgmt.plan.rejectlayer", "Reject layer");
    noBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      this.cb.onApproveLayer(l.layer, false);
    });

    headTop.append(bar, titleEl, statusEl, okBtn, noBtn);
    const subtitleEl = document.createElement("div");
    subtitleEl.className = "bp-plan-card-sub";
    head.append(headTop, subtitleEl);

    const wrap = document.createElement("div");
    wrap.className = "bp-plan-card-canvas-wrap";
    const canvas = document.createElement("canvas");
    canvas.className = "bp-plan-card-canvas";
    canvas.setAttribute("data-testid", `mgmt-plan-canvas-${l.layer}`);
    const hoverHudEl = document.createElement("div");
    hoverHudEl.className = "bp-plan-hover-hud bp-hidden";
    wrap.append(canvas, hoverHudEl);

    const legendEl = document.createElement("div");
    legendEl.className = "bp-plan-legend bp-hidden";

    el.append(head, wrap, legendEl);

    const ctx = canvas.getContext("2d")!;
    const ro = new ResizeObserver(() => this.scheduleDraw());
    ro.observe(wrap);

    this.attachPointerListeners(canvas, l.layer);

    const slot: CardSlot = {
      layer: l.layer,
      el,
      canvas,
      ctx,
      legendEl,
      okBtn,
      noBtn,
      statusEl,
      titleEl,
      subtitleEl,
      hoverHudEl,
      ro,
    };
    this.syncCardHeaderAndLegend(slot, l);
    return slot;
  }

  private syncCardHeaderAndLegend(slot: CardSlot, l: PlanLayer): void {
    slot.titleEl.textContent = planLayerDisplayTitle(l.layer, this.state?.copperLayers, this.state?.layers) || l.title || l.layer;
    const sub = l.subtitle || l.stackup || "";
    slot.subtitleEl.textContent = sub;
    slot.subtitleEl.classList.toggle("bp-hidden", !sub);

    const items = l.items ?? [];
    const isSeed = this.state?.seed === true;
    const st = isSeed ? { key: "gpui.mgmt.plan.preview", label: "Preview", tone: "accent" } : layerStatusBadge(l);
    const hasAwaiting = !isSeed && items.some((i) => i.state === "proposed" || i.state === "edited");
    slot.statusEl.className = `bp-plan-card-status tone-${st.tone === "warn" ? "dim" : st.tone}`;
    slot.statusEl.textContent = items.length > 0 ? t(st.key, st.label) : "";
    slot.statusEl.classList.toggle("bp-hidden", items.length === 0 || hasAwaiting);

    if (slot.okBtn) slot.okBtn.classList.toggle("bp-hidden", !hasAwaiting);
    if (slot.noBtn) slot.noBtn.classList.toggle("bp-hidden", !hasAwaiting);

    const regions = (this.state?.regions ?? []).filter((r) => r.layer === l.layer);
    if (regions.length === 0) {
      slot.legendEl.classList.add("bp-hidden");
      slot.legendEl.replaceChildren();
    } else {
      slot.legendEl.classList.remove("bp-hidden");
      const frag = document.createDocumentFragment();
      // Deduplicate multi-island rails in the legend (e.g. `VBUS ×5`) while preserving order.
      const byNet = new Map<string, { first: PlanRegion; ids: string[] }>();
      for (const r of regions) {
        const key = r.rail || r.net || r.id;
        const entry = byNet.get(key);
        if (entry) entry.ids.push(r.id);
        else byNet.set(key, { first: r, ids: [r.id] });
      }
      for (const [netName, grp] of byNet) {
        const r = grp.first;
        const chip = document.createElement("button");
        chip.type = "button";
        const isSel = grp.ids.includes(this.state?.selectedId ?? "");
        chip.className = "bp-plan-legend-chip" + (isSel ? " active" : "");
        const sw = document.createElement("span");
        sw.className = "bp-plan-legend-sw";
        sw.style.background = planRailColor(r.net || r.id, r.color || "");
        const fmt = planFormatNetName(netName);
        const tx = document.createElement("span");
        tx.textContent = grp.ids.length > 1 ? `${fmt.name} ×${grp.ids.length}` : fmt.name;
        chip.append(sw, tx);
        if (fmt.sheet) {
          const sh = document.createElement("span");
          sh.className = "bp-dim";
          sh.textContent = fmt.sheet;
          chip.appendChild(sh);
        }
        chip.title = netName;
        chip.addEventListener("click", () => {
          const curIdx = grp.ids.indexOf(this.state?.selectedId ?? "");
          const nextId = grp.ids[(curIdx + 1) % grp.ids.length];
          this.cb.onSelect(nextId);
          this.cb.onFocusItem(nextId);
        });
        frag.appendChild(chip);
      }
      slot.legendEl.replaceChildren(frag);
    }
  }

  private attachPointerListeners(canvas: HTMLCanvasElement, layer: string): void {
    canvas.addEventListener("contextmenu", (e) => e.preventDefault());
    canvas.addEventListener("dblclick", () => this.fitAll());

    canvas.addEventListener("pointerdown", (e) => {
      const s = this.state;
      if (!s) return;
      this.root.focus({ preventScroll: true });
      const rect = canvas.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      const w = Math.max(1, rect.width);
      const h = Math.max(1, rect.height);
      const cam = this.getCam(layer, w, h);
      const placements = s.placements ?? [];
      const hit = planHitTest(s.bands, s.regions, layer, s.selectedId, cam, w, h, mx, my, placements);

      if (e.button === 2) {
        if (hit?.kind === "vertex") {
          const pts = this.getItemPts(hit.id, hit.isPlane);
          const nextPts = planRemoveVertex(pts, hit.idx, hit.isPlane);
          if (nextPts) {
            this.selectedVertex = null;
            this.cb.onCommitFields(hit.id, { [hit.isPlane ? "outline" : "path"]: nextPts });
          }
        }
        return;
      }

      if (e.button !== 0) return;
      canvas.setPointerCapture(e.pointerId);
      this.downPos = { x: e.clientX, y: e.clientY };

      const tool = s.drawTool ?? "select";
      if (tool !== "select") {
        const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
        this.drag = { layer, kind: "draw_box", tool, startWx: wx, startWy: wy, curWx: wx, curWy: wy };
        this.scheduleDraw();
        return;
      }

      if (hit?.kind === "placement_handle") {
        const pl = placements.find((p) => p.id === hit.id);
        const orig = planNormBounds(pl?.bounds);
        if (orig) {
          this.selectedVertex = null;
          this.drag = { layer, kind: "placement_resize", id: hit.id, corner: hit.corner, origBounds: orig, bounds: [...orig], moved: false };
          this.scheduleDraw();
        }
      } else if (hit?.kind === "vertex") {
        const pts = this.getItemPts(hit.id, hit.isPlane);
        const origPts = pts.map((p) => [p[0], p[1]] as [number, number]);
        this.selectedVertex = { id: hit.id, idx: hit.idx };
        this.drag = { layer, kind: "vertex", id: hit.id, isPlane: hit.isPlane, idx: hit.idx, pts: pts.map((p) => [p[0], p[1]]), origPts, moved: false };
        this.scheduleDraw();
      } else if (hit?.kind === "midpoint") {
        const curPts = this.getItemPts(hit.id, hit.isPlane);
        const origPts = curPts.map((p) => [p[0], p[1]] as [number, number]);
        const newPts = planInsertVertex(curPts, hit.segIdx, hit.pos, hit.isPlane);
        const insertedIdx = hit.isPlane && hit.segIdx + 1 >= curPts.length ? newPts.length - 1 : Math.min(hit.segIdx + 1, newPts.length - 1);
        this.selectedVertex = { id: hit.id, idx: insertedIdx };
        this.patchLocalItem(hit.id, hit.isPlane, newPts);
        this.drag = { layer, kind: "vertex", id: hit.id, isPlane: hit.isPlane, idx: insertedIdx, pts: newPts, origPts, moved: true };
        this.scheduleDraw();
      } else if (hit?.kind === "placement") {
        const pl = placements.find((p) => p.id === hit.id);
        const orig = planNormBounds(pl?.bounds);
        this.selectedVertex = null;
        if (pl && !pl.locked && orig) {
          const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
          this.drag = { layer, kind: "placement_move", id: hit.id, startWx: wx, startWy: wy, origBounds: orig, bounds: [...orig], moved: false };
        } else {
          this.drag = { layer, kind: "pan", lastX: mx, lastY: my };
        }
      } else {
        this.selectedVertex = null;
        this.drag = { layer, kind: "pan", lastX: mx, lastY: my };
      }
    });

    canvas.addEventListener("pointermove", (e) => {
      const s = this.state;
      if (!s) return;
      const rect = canvas.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      const w = Math.max(1, rect.width);
      const h = Math.max(1, rect.height);

      if (this.drag && this.drag.layer === layer) {
        if (this.drag.kind === "pan") {
          const cam = this.getCam(layer, w, h);
          this.setCam(layer, planPanCamera(cam, mx - this.drag.lastX, my - this.drag.lastY));
          this.drag.lastX = mx;
          this.drag.lastY = my;
          this.scheduleDraw();
          return;
        }
        if (this.drag.kind === "draw_box") {
          const cam = this.getCam(layer, w, h);
          const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
          this.drag.curWx = wx;
          this.drag.curWy = wy;
          this.scheduleDraw();
          return;
        }
        if (this.drag.kind === "placement_move") {
          if (this.downPos && Math.hypot(e.clientX - this.downPos.x, e.clientY - this.downPos.y) < 1.5 && !this.drag.moved) return;
          const cam = this.getCam(layer, w, h);
          const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
          const dx = wx - this.drag.startWx;
          const dy = wy - this.drag.startWy;
          const r = (v: number) => Math.round(v * 1000) / 1000;
          const nb: [number, number, number, number] = [
            r(this.drag.origBounds[0] + dx), r(this.drag.origBounds[1] + dy),
            r(this.drag.origBounds[2] + dx), r(this.drag.origBounds[3] + dy),
          ];
          this.drag.moved = true;
          this.drag.bounds = nb;
          this.patchLocalPlacement(this.drag.id, nb);
          this.scheduleDraw();
          return;
        }
        if (this.drag.kind === "placement_resize") {
          if (this.downPos && Math.hypot(e.clientX - this.downPos.x, e.clientY - this.downPos.y) < 1.5 && !this.drag.moved) return;
          const cam = this.getCam(layer, w, h);
          const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
          const nb = planResizeBounds(this.drag.origBounds, this.drag.corner, wx, wy);
          this.drag.moved = true;
          this.drag.bounds = nb;
          this.patchLocalPlacement(this.drag.id, nb);
          this.scheduleDraw();
          return;
        }
        if (this.downPos && Math.hypot(e.clientX - this.downPos.x, e.clientY - this.downPos.y) < 1.5 && !this.drag.moved) {
          return;
        }
        const cam = this.getCam(layer, w, h);
        const [wx, wy] = planPxToWorld(cam, mx, my, w, h);
        const rounded: [number, number] = [Math.round(wx * 1000) / 1000, Math.round(wy * 1000) / 1000];
        this.drag.moved = true;
        this.drag.pts[this.drag.idx] = rounded;
        const copy = this.drag.pts.map((p) => [p[0], p[1]] as [number, number]);
        this.patchLocalItem(this.drag.id, this.drag.isPlane, copy);
        this.scheduleDraw();
        return;
      }

      const cam = this.getCam(layer, w, h);
      const hit = planHitTest(s.bands, s.regions, layer, s.selectedId, cam, w, h, mx, my, s.placements ?? []);
      const prevId = this.hover?.hit ? ("id" in this.hover.hit ? this.hover.hit.id : "") : "";
      const prevKind = this.hover?.hit.kind ?? "";
      const nextId = hit ? hit.id : "";
      this.hover = hit ? { layer, hit } : null;
      canvas.style.cursor = hit ? "pointer" : "crosshair";
      if (prevId !== nextId || (hit?.kind ?? "") !== prevKind) {
        this.syncHoverHud(layer);
        this.scheduleDraw();
      }
    });

    canvas.addEventListener("pointerleave", () => {
      if (this.hover?.layer === layer) {
        this.hover = null;
        this.syncHoverHud(layer);
        this.scheduleDraw();
      }
    });

    const cancelActiveDrag = (): void => {
      const d = this.drag;
      if (!d || d.layer !== layer) return;
      this.drag = null;
      this.downPos = null;
      if (d.kind === "vertex" && d.moved) {
        const copy = d.origPts.map((p) => [p[0], p[1]] as [number, number]);
        this.patchLocalItem(d.id, d.isPlane, copy);
      } else if ((d.kind === "placement_move" || d.kind === "placement_resize") && d.moved) {
        this.patchLocalPlacement(d.id, [...d.origBounds]);
      }
      this.cb.onDragEnd?.();
      this.scheduleDraw();
    };
    canvas.addEventListener("pointercancel", cancelActiveDrag);
    canvas.addEventListener("lostpointercapture", cancelActiveDrag);

    canvas.addEventListener("pointerup", (e) => {
      const s = this.state;
      const d = this.drag;
      const down = this.downPos;
      this.drag = null;
      this.downPos = null;
      if (canvas.hasPointerCapture(e.pointerId)) {
        canvas.releasePointerCapture(e.pointerId);
      }
      if (d && d.kind === "vertex" && d.layer === layer) {
        if (d.moved) {
          this.cb.onCommitFields(d.id, { [d.isPlane ? "outline" : "path"]: d.pts });
        } else {
          this.cb.onDragEnd?.();
          this.scheduleDraw();
        }
        return;
      }
      if (d && (d.kind === "placement_move" || d.kind === "placement_resize") && d.layer === layer) {
        if (d.moved) {
          this.cb.onCommitFields(d.id, { bounds: d.bounds });
        } else {
          this.cb.onSelect(d.id);
          this.cb.onDragEnd?.();
          this.scheduleDraw();
        }
        return;
      }
      if (d && d.kind === "draw_box" && d.layer === layer && s) {
        const r = (v: number) => Math.round(v * 1000) / 1000;
        const x0 = r(Math.min(d.startWx, d.curWx));
        const y0 = r(Math.min(d.startWy, d.curWy));
        const x1 = r(Math.max(d.startWx, d.curWx));
        const y1 = r(Math.max(d.startWy, d.curWy));
        if (Math.abs(x1 - x0) >= 1.5 && Math.abs(y1 - y0) >= 1.5) {
          if (d.tool === "group") {
            const parts = planPartsInBounds(s.board, [x0, y0, x1, y1]);
            const n = (s.placements?.length ?? 0) + 1;
            const name = parts[0] ? `${parts[0]} group` : `Group ${n}`;
            const col = planPlacementColor(name);
            this.cb.onAddOps?.([{ op: "add", kind: "placement", item: { name, parts, bounds: [x0, y0, x1, y1], color: col } }]);
          } else if (d.tool === "zone") {
            const rail = s.zoneRail || "+3V3";
            const col = planRailColor(rail);
            const pid = `p_ui_${Date.now() % 100000}`;
            this.cb.onAddOps?.([{
              op: "add", kind: "plane",
              item: { id: pid, net: rail, layer, color: col, status: "proposed", outline: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] },
            }]);
          }
          this.cb.onCancelDrawTool?.();
        }
        this.scheduleDraw();
        return;
      }
      if (s && down && Math.hypot(e.clientX - down.x, e.clientY - down.y) < 4.5) {
        const rect = canvas.getBoundingClientRect();
        const mx = e.clientX - rect.left;
        const my = e.clientY - rect.top;
        const w = Math.max(1, rect.width);
        const h = Math.max(1, rect.height);
        const cam = this.getCam(layer, w, h);
        const hit = planHitTest(s.bands, s.regions, layer, s.selectedId, cam, w, h, mx, my, s.placements ?? []);
        if (hit && (hit.kind === "band" || hit.kind === "region")) {
          this.cb.onSelect(hit.id);
          this.cb.onFocusItem(hit.id);
          return;
        }
        if (hit && hit.kind === "placement") {
          this.cb.onSelect(hit.id);
          return;
        }
        if (!hit && s.selectedId) {
          this.cb.onSelect("");
          return;
        }
      }
      this.cb.onDragEnd?.();
    });

    canvas.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const rect = canvas.getBoundingClientRect();
        const mx = e.clientX - rect.left;
        const my = e.clientY - rect.top;
        const w = Math.max(1, rect.width);
        const h = Math.max(1, rect.height);
        const cam = this.getCam(layer, w, h);
        const factor = Math.max(0.65, Math.min(1.55, 1 - e.deltaY * 0.002));
        this.setCam(layer, planZoomCamera(cam, factor, mx, my, w, h));
        this.scheduleDraw();
      },
      { passive: false },
    );
  }

  private patchLocalItem(id: string, isPlane: boolean, pts: Array<[number, number]>): void {
    const s = this.state;
    if (!s) return;
    if (isPlane) {
      const r = s.regions.find((x) => x.id === id);
      if (r) { r.outline = pts; r.edited = true; if (r.state === "proposed") r.state = "edited"; }
    } else {
      const b = s.bands.find((x) => x.id === id);
      if (b) { b.path = pts; b.edited = true; if (b.state === "proposed") b.state = "edited"; }
    }
  }

  private patchLocalPlacement(id: string, bounds: [number, number, number, number]): void {
    const s = this.state;
    if (!s || !s.placements) return;
    const pl = s.placements.find((x) => x.id === id);
    if (pl) { pl.bounds = bounds; if (pl.state === "proposed") pl.state = "edited"; }
  }

  private getItemPts(id: string, isPlane: boolean): Array<[number, number]> {
    const s = this.state;
    if (!s) return [];
    if (isPlane) {
      return (s.regions.find((r) => r.id === id)?.outline ?? []).map((p) => [p[0], p[1]]);
    }
    return (s.bands.find((b) => b.id === id)?.path ?? []).map((p) => [p[0], p[1]]);
  }

  private syncHoverHud(layer: string): void {
    const slot = this.cards.get(layer);
    const s = this.state;
    if (!slot || !s) return;
    if (!this.hover || this.hover.layer !== layer) {
      slot.hoverHudEl.classList.add("bp-hidden");
      slot.hoverHudEl.textContent = "";
      return;
    }
    const hid = this.hover.hit.id;
    const band = s.bands.find((b) => b.id === hid);
    const region = s.regions.find((r) => r.id === hid);
    const placement = (s.placements ?? []).find((p) => p.id === hid);
    let txt = "";
    if (band) {
      const imp = band.impedance ? ` · ${band.impedance}` : "";
      const l1 = `${planFormatNetName(band.name || hid).name} · ${band.nets ?? 0}n · ${(band.width ?? 1.5).toFixed(2)}mm${imp}`;
      const names = (band.net_names ?? []).map((n) => planFormatNetName(n).name);
      const l2 = names.length > 0 ? (names.length <= 4 ? names.join(", ") : `${names.slice(0, 4).join(", ")}, +${names.length - 4}`) : "";
      txt = l2 ? `${l1}\n${l2}` : l1;
    } else if (region) {
      const fmt = planFormatNetName(region.rail || region.net || hid);
      const parts = [fmt.sheet ? `${fmt.name} (${fmt.sheet})` : fmt.name];
      if (typeof region.area_mm2 === "number") parts.push(`${region.area_mm2.toFixed(1)} mm²`);
      if (region.reference) parts.push(region.reference);
      txt = parts.join(" · ");
    } else if (placement) {
      const ps = placement.parts ?? [];
      const bb = planNormBounds(placement.bounds);
      const dim = bb ? ` · ${Math.abs(bb[2] - bb[0]).toFixed(1)}×${Math.abs(bb[3] - bb[1]).toFixed(1)}mm` : "";
      const l1 = `${placement.name || hid} · ${ps.length}p${dim}`;
      const l2 = ps.length > 0 ? (ps.length <= 6 ? ps.join(", ") : `${ps.slice(0, 6).join(", ")}, +${ps.length - 6}`) : "";
      txt = l2 ? `${l1}\n${l2}` : l1;
    }
    if (!txt) {
      slot.hoverHudEl.classList.add("bp-hidden");
    } else {
      slot.hoverHudEl.classList.remove("bp-hidden");
      slot.hoverHudEl.style.whiteSpace = "pre";
      slot.hoverHudEl.textContent = txt;
    }
  }

  private onKeyDown(e: KeyboardEvent): void {
    if (isImeEvent(e)) return;
    const s = this.state;
    if (!s) return;
    if (e.key === "0" || e.key === "Home") {
      e.preventDefault();
      this.fitAll();
      return;
    }
    if (e.key === "Escape") {
      if ((s.drawTool ?? "select") !== "select") {
        this.drag = null;
        this.cb.onCancelDrawTool?.();
        this.scheduleDraw();
        return;
      }
      this.selectedVertex = null;
      this.cb.onSelect("");
      return;
    }
    if (!s.selectedId) return;
    const placement = (s.placements ?? []).find((p) => p.id === s.selectedId);
    if (placement) {
      const k = e.key.toLowerCase();
      if (k === "l") {
        e.preventDefault();
        this.cb.onCommitFields(s.selectedId, { locked: !placement.locked });
      } else if ((e.key === "Delete" || e.key === "Backspace") && !placement.locked) {
        e.preventDefault();
        this.cb.onDeleteItem?.(s.selectedId);
      }
      return;
    }
    const band = s.bands.find((b) => b.id === s.selectedId);
    const region = s.regions.find((r) => r.id === s.selectedId);
    const locked = Boolean(band?.locked ?? region?.locked);
    const k = e.key.toLowerCase();
    if (k === "a") {
      e.preventDefault();
      this.cb.onQuickApprove([s.selectedId], true);
    } else if (k === "r") {
      e.preventDefault();
      this.cb.onQuickApprove([s.selectedId], false);
    } else if (k === "l") {
      e.preventDefault();
      this.cb.onCommitFields(s.selectedId, { locked: !locked });
    } else if (k === "w" && band && !locked) {
      e.preventDefault();
      const delta = e.shiftKey ? -0.25 : 0.25;
      const nw = Math.round(Math.max(0.15, Math.min(25, (band.width ?? 1.5) + delta)) * 100) / 100;
      this.cb.onCommitFields(s.selectedId, { width: nw });
    } else if ((e.key === "Delete" || e.key === "Backspace") && !locked && this.selectedVertex?.id === s.selectedId) {
      e.preventDefault();
      const isPlane = Boolean(region);
      const pts = this.getItemPts(s.selectedId, isPlane);
      const next = planRemoveVertex(pts, this.selectedVertex.idx, isPlane);
      if (next) {
        this.selectedVertex = null;
        this.cb.onCommitFields(s.selectedId, { [isPlane ? "outline" : "path"]: next });
      }
    }
  }

  private scheduleDraw(): void {
    if (this.rafPending) return;
    this.rafPending = requestAnimationFrame(() => {
      this.rafPending = 0;
      this.drawAll();
    });
  }

  private drawAll(): void {
    const s = this.state;
    if (!s) return;
    const aspect = Math.max(
      0.45,
      Math.min(1.25, Math.abs(this.effectiveBbox(s.board)[3] - this.effectiveBbox(s.board)[1]) / Math.max(1, Math.abs(this.effectiveBbox(s.board)[2] - this.effectiveBbox(s.board)[0]))),
    );
    for (const slot of this.cards.values()) {
      const wrap = slot.canvas.parentElement;
      if (!wrap) continue;
      const cssW = Math.max(120, Math.round(wrap.clientWidth));
      const cssH = Math.max(210, Math.min(440, Math.round(cssW * aspect)));
      slot.canvas.style.height = `${cssH}px`;
      const dpr = Math.max(1, window.devicePixelRatio || 1);
      const pw = Math.round(cssW * dpr);
      const ph = Math.round(cssH * dpr);
      if (slot.canvas.width !== pw || slot.canvas.height !== ph) {
        slot.canvas.width = pw;
        slot.canvas.height = ph;
      }
      slot.ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      this.drawLayer(slot.ctx, slot.layer, cssW, cssH, s);
    }
  }

  private drawLayer(ctx: CanvasRenderingContext2D, layer: string, w: number, h: number, s: PlanCanvasStateSnapshot): void {
    const cam = this.getCam(layer, w, h);
    const toPx = (x: number, y: number): [number, number] => planWorldToPx(cam, x, y, w, h);

    const traceRing = (ring: Array<[number, number]>, close = true) => {
      for (let i = 0; i < ring.length; i++) {
        const [px, py] = toPx(ring[i][0], ring[i][1]);
        if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
      }
      if (close) ctx.closePath();
    };
    const tracePolys = (polys: Array<Array<[number, number]>>) => {
      ctx.beginPath();
      for (const poly of polys) traceRing(poly, true);
    };

    // 1. Dark PCB substrate
    ctx.fillStyle = SUBSTRATE_BG;
    ctx.fillRect(0, 0, w, h);

    // 2. Board interior (#16201d)
    const outline = (s.board.outline ?? []).filter((p) => p.length >= 3);
    ctx.fillStyle = BOARD_FILL;
    if (outline.length > 0) {
      tracePolys(outline);
      ctx.fill("evenodd");
    } else {
      const bb = this.effectiveBbox(s.board);
      const [x0, y0] = toPx(bb[0], bb[1]);
      const [x1, y1] = toPx(bb[2], bb[3]);
      ctx.fillRect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
    }

    // 2.5. Component-group placement regions (dashed tinted zones under parts on signal layers; subtle outline only on power layers unless selected)
    const placements = s.placements ?? [];
    const layerRegions = s.regions.filter((r) => r.layer === layer);
    const hasPours = layerRegions.length > 0;
    const hovHit = this.hover?.layer === layer ? this.hover.hit : null;
    for (const pl of placements) {
      const bb = planNormBounds(pl.bounds);
      if (!bb) continue;
      const sel = s.selectedId === pl.id;
      const hov = hovHit?.id === pl.id;
      if (hasPours && !sel && !hov) continue;
      const col = planPlacementColor(pl.name || pl.id, pl.color || "");
      const [x0, y0] = toPx(bb[0], bb[1]);
      const [x1, y1] = toPx(bb[2], bb[3]);
      const rx = Math.min(x0, x1), ry = Math.min(y0, y1), rw = Math.max(2, Math.abs(x1 - x0)), rh = Math.max(2, Math.abs(y1 - y0));
      ctx.fillStyle = hexToRgba(col, sel ? 0.16 : hov ? 0.12 : 0.028);
      ctx.fillRect(rx, ry, rw, rh);
      ctx.setLineDash([5, 3]);
      ctx.lineWidth = sel ? 1.8 : hov ? 1.25 : 0.9;
      ctx.strokeStyle = sel ? "rgba(255,255,255,0.92)" : hexToRgba(col, hov ? 0.82 : 0.28);
      ctx.strokeRect(rx, ry, rw, rh);
      ctx.setLineDash([]);
    }

    // 3. Power plane pours (on this layer, clipped to board outline, beneath components)
    if (hasPours) {
      ctx.save();
      if (outline.length > 0) {
        tracePolys(outline);
        ctx.clip("evenodd");
      }
      for (const r of layerRegions) {
        const outer = r.outline ?? [];
        if (outer.length < 3) continue;
        const sel = s.selectedId === r.id;
        const hov = hovHit?.id === r.id;
        const al = regionAlphas(r.state || "proposed", sel, hov);
        const col = planRailColor(r.net || r.id, r.color || "");
        ctx.beginPath();
        traceRing(outer, true);
        for (const hole of r.holes ?? []) if (hole.length >= 3) traceRing(hole, true);
        ctx.fillStyle = hexToRgba(col, al.fill);
        ctx.fill("evenodd");
        ctx.beginPath();
        traceRing(outer, true);
        ctx.lineWidth = sel || al.bad ? 2 : 1.1;
        ctx.lineJoin = "round";
        ctx.strokeStyle = al.bad ? BAD_RED : sel ? "#ffffff" : hexToRgba(col, al.edge * 0.85);
        ctx.stroke();
        if (r.net && (sel || hov)) {
          const lp = planPourLabelPoint(outer, r.holes ?? []);
          if (lp) {
            const [lx, ly] = toPx(lp[0], lp[1]);
            ctx.fillStyle = "rgba(244, 250, 247, 0.92)";
            ctx.font = "bold 10px ui-monospace, 'SFMono-Regular', Menlo, monospace";
            ctx.textAlign = "center";
            ctx.textBaseline = "middle";
            ctx.fillText(r.net, lx, ly);
          }
        }
      }
      ctx.restore();
    }

    // 4. Crisp Edge.Cuts outline
    ctx.strokeStyle = EDGE_STROKE;
    ctx.lineWidth = 1.25;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    if (outline.length > 0) {
      tracePolys(outline);
      ctx.stroke();
    } else {
      const bb = this.effectiveBbox(s.board);
      const [x0, y0] = toPx(bb[0], bb[1]);
      const [x1, y1] = toPx(bb[2], bb[3]);
      ctx.strokeRect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
    }

    // 5. Component courtyard/body outlines (subtle dark fill on signal layers, crisp bright outline over power pours)
    const parts = s.board.parts ?? [];
    if (!hasPours) {
      ctx.fillStyle = PART_FILL_SIG;
      for (const p of parts) {
        if (p.o) continue;
        const [x0, y0] = toPx(p.b[0], p.b[1]);
        const [x1, y1] = toPx(p.b[2], p.b[3]);
        const bw = Math.abs(x1 - x0);
        const bh = Math.abs(y1 - y0);
        if (bw >= 3 && bh >= 3) ctx.fillRect(Math.min(x0, x1), Math.min(y0, y1), bw, bh);
      }
    }
    ctx.lineWidth = hasPours ? 0.95 : 0.9;
    ctx.strokeStyle = hasPours ? PART_STROKE_PWR : PART_STROKE;
    ctx.setLineDash([]);
    ctx.beginPath();
    for (const p of parts) {
      if (p.o) continue;
      const [x0, y0] = toPx(p.b[0], p.b[1]);
      const [x1, y1] = toPx(p.b[2], p.b[3]);
      ctx.rect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
    }
    ctx.stroke();

    ctx.lineWidth = 0.95;
    ctx.strokeStyle = PART_OVERHANG;
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    for (const p of parts) {
      if (!p.o) continue;
      const [x0, y0] = toPx(p.b[0], p.b[1]);
      const [x1, y1] = toPx(p.b[2], p.b[3]);
      ctx.rect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
    }
    ctx.stroke();
    ctx.setLineDash([]);

    // 6. Collision-free refdes labels (avoiding corridor pills)
    const layerBands = s.bands.filter((b) => b.layer === layer);
    const pills = planPlaceCorridorPills(layerBands, cam, w, h, s.selectedId, hovHit?.id ?? "");
    const pillBoxes: Array<[number, number, number, number]> = pills.map((p) => [
      p.cx - p.pw * 0.5 - 1,
      p.cy - p.ph * 0.5 - 1,
      p.cx + p.pw * 0.5 + 1,
      p.cy + p.ph * 0.5 + 1,
    ]);
    const pinnedRefs: string[] = [];
    for (const b of layerBands) {
      for (const r of b.from ?? []) pinnedRefs.push(r);
      for (const r of b.to ?? []) pinnedRefs.push(r);
    }
    ctx.fillStyle = hasPours ? REFDES_COLOR_PWR : REFDES_COLOR;
    ctx.font = `${hasPours ? "bold " : ""}9.5px ui-monospace, 'SFMono-Regular', Menlo, monospace`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    for (const lbl of planLayoutLabels(parts, cam, w, h, pinnedRefs, pillBoxes)) {
      ctx.fillText(lbl.text, lbl.cx, lbl.cy);
    }

    // 6.5. Collision-avoiding placement group tag pills (drawn BEFORE corridors so bus ribbons & net badges stay on top)
    const placedTagBoxes: Array<[number, number, number, number]> = [...pillBoxes];
    const sortedPls = [...placements].sort((a, b) => {
      const pa = s.selectedId === a.id || hovHit?.id === a.id ? 1 : 0;
      const pb = s.selectedId === b.id || hovHit?.id === b.id ? 1 : 0;
      return pb - pa;
    });
    for (const pl of sortedPls) {
      const bb = planNormBounds(pl.bounds);
      if (!bb) continue;
      const sel = s.selectedId === pl.id;
      const hov = hovHit?.id === pl.id;
      if (hasPours && !sel && !hov) continue;
      if (!planShowPlacementTag(pl, sel, hov)) continue;
      const name = pl.name || "";
      const [x0, y0] = toPx(bb[0], bb[1]);
      const [x1, y1] = toPx(bb[2], bb[3]);
      const rx = Math.min(x0, x1);
      const ry = Math.min(y0, y1);
      const rw = Math.abs(x1 - x0);
      const rh = Math.abs(y1 - y0);
      if (rw < 38 || rh < 20) continue;
      const col = planPlacementColor(name, pl.color || "");
      const tag = pl.locked ? `${name} 🔒` : name;
      ctx.font = "bold 9px ui-monospace, 'SFMono-Regular', Menlo, monospace";
      const tw = Math.min(rw - 4, Math.ceil(ctx.measureText(tag).width) + 10);
      const th = 14;
      const bx0 = rx + 2;
      const by0 = ry + 2;
      const box: [number, number, number, number] = [bx0 - 1, by0 - 1, bx0 + tw + 1, by0 + th + 1];
      if (!sel && !hov && placedTagBoxes.some((o) => !(box[2] <= o[0] || box[0] >= o[2] || box[3] <= o[1] || box[1] >= o[3]))) {
        continue;
      }
      placedTagBoxes.push(box);
      ctx.fillStyle = "rgba(17, 25, 23, 0.86)";
      ctx.fillRect(bx0, by0, tw, th);
      ctx.lineWidth = 1;
      ctx.strokeStyle = sel ? "#ffffff" : hexToRgba(col, 0.72);
      ctx.strokeRect(bx0, by0, tw, th);
      ctx.fillStyle = sel ? "#ffffff" : col;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(tag, bx0 + tw * 0.5, by0 + th * 0.5 + 0.5, tw - 4);
    }

    // 7. Bundle fan-out flightline guides (visible enough to sell "bundle" like the reference)
    for (const b of layerBands) {
      const guides = b.guides ?? [];
      if (guides.length === 0) continue;
      const active = s.selectedId === b.id || hovHit?.id === b.id;
      const col = planBusColor(b.name || b.id, b.color || "");
      ctx.strokeStyle = hexToRgba(col, active ? 0.55 : 0.30);
      ctx.lineWidth = active ? 1.15 : 0.85;
      ctx.beginPath();
      for (const seg of guides) {
        const [x1, y1] = toPx(seg[0], seg[1]);
        const [x2, y2] = toPx(seg[2], seg[3]);
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2, y2);
      }
      ctx.stroke();
    }

    // 8 & 9. Multi-pass rounded-cap signal bus corridors + diamond vias
    for (const b of layerBands) {
      const pts = b.path ?? [];
      if (pts.length < 2) continue;
      const sel = s.selectedId === b.id;
      const hov = hovHit?.id === b.id;
      const al = bandAlphas(b.state || "proposed", sel, hov);
      const col = planBusColor(b.name || b.id, b.color || "");
      const wpx = planBandStrokePx(b.width ?? 1.5, cam.scale);

      const tracePath = () => {
        ctx.beginPath();
        for (let i = 0; i < pts.length; i++) {
          const [px, py] = toPx(pts[i][0], pts[i][1]);
          if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
        }
      };

      ctx.lineCap = "round";
      ctx.lineJoin = "round";

      // Pass 1: outer halo glow
      tracePath();
      ctx.strokeStyle = hexToRgba(col, al.glow);
      ctx.lineWidth = wpx + 6;
      ctx.stroke();

      if (al.bad || sel) {
        tracePath();
        ctx.strokeStyle = al.bad ? BAD_RED : "rgba(255,255,255,0.75)";
        ctx.lineWidth = wpx + 2.5;
        ctx.stroke();
      }

      // Pass 2: corridor envelope
      tracePath();
      ctx.strokeStyle = hexToRgba(col, al.body);
      ctx.lineWidth = wpx;
      ctx.stroke();

      // Pass 3: crisp inner spine
      tracePath();
      ctx.strokeStyle = hexToRgba(col, al.core);
      ctx.lineWidth = Math.max(1.8, Math.min(5, wpx * 0.34));
      ctx.stroke();

      // 9. Crisp white-outlined diamond vias (Lukas Henkel cluster style)
      for (const v of b.vias ?? []) {
        const [vx, vy] = toPx(v[0], v[1]);
        const r = 3.8;
        ctx.beginPath();
        ctx.moveTo(vx, vy - r);
        ctx.lineTo(vx + r, vy);
        ctx.lineTo(vx, vy + r);
        ctx.lineTo(vx - r, vy);
        ctx.closePath();
        ctx.fillStyle = "rgba(17, 25, 23, 0.95)";
        ctx.fill();
        ctx.lineWidth = 1.35;
        ctx.strokeStyle = sel ? "#ffffff" : VIA_STROKE;
        ctx.stroke();
      }
    }

    // 10. Collision-avoiding corridor pills (clean Lukas Henkel floating numerals; crisp border when selected)
    for (const pill of pills) {
      const r = 4;
      const x = pill.cx - pill.pw * 0.5;
      const y = pill.cy - pill.ph * 0.5;
      ctx.beginPath();
      ctx.roundRect(x, y, pill.pw, pill.ph, r);
      ctx.fillStyle = pill.sel ? "rgba(17, 25, 23, 0.96)" : "rgba(17, 25, 23, 0.78)";
      ctx.fill();
      if (pill.sel) {
        ctx.lineWidth = 1.25;
        ctx.strokeStyle = "#ffffff";
        ctx.stroke();
      }
      ctx.fillStyle = "#f4faf7";
      ctx.font = "bold 10.5px ui-monospace, 'SFMono-Regular', Menlo, monospace";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(pill.text, pill.cx, pill.cy + 0.5);
    }

    // 11. Selected item vertex & midpoint handles
    if (s.selectedId) {
      const paintHandles = (pts: Array<[number, number]>, closed: boolean) => {
        const segs = closed ? pts.length : Math.max(0, pts.length - 1);
        for (let i = 0; i < segs; i++) {
          const a = pts[i];
          const b = pts[(i + 1) % pts.length];
          const [hx, hy] = toPx((a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5);
          const isHov = hovHit?.kind === "midpoint" && hovHit.id === s.selectedId && hovHit.segIdx === i;
          const sz = isHov ? 9 : 7.5;
          ctx.fillStyle = "rgba(22, 32, 29, 0.92)";
          ctx.fillRect(hx - sz * 0.5, hy - sz * 0.5, sz, sz);
          ctx.lineWidth = 1;
          ctx.strokeStyle = isHov ? HANDLE_ACTIVE : "#94a3b8";
          ctx.strokeRect(hx - sz * 0.5, hy - sz * 0.5, sz, sz);
        }
        for (let i = 0; i < pts.length; i++) {
          const [vx, vy] = toPx(pts[i][0], pts[i][1]);
          const isSelV = this.selectedVertex?.id === s.selectedId && this.selectedVertex.idx === i;
          const isHovV = hovHit?.kind === "vertex" && hovHit.id === s.selectedId && hovHit.idx === i;
          const sz = isSelV || isHovV ? 9.5 : 7.5;
          ctx.fillStyle = isSelV || isHovV ? HANDLE_ACTIVE : HANDLE_BG;
          ctx.fillRect(vx - sz * 0.5, vy - sz * 0.5, sz, sz);
          ctx.lineWidth = 1.2;
          ctx.strokeStyle = SUBSTRATE_BG;
          ctx.strokeRect(vx - sz * 0.5, vy - sz * 0.5, sz, sz);
        }
      };
      for (const b of layerBands) {
        if (b.id === s.selectedId && !b.locked) paintHandles(b.path ?? [], false);
      }
      for (const r of layerRegions) {
        if (r.id === s.selectedId && !r.locked) paintHandles(r.outline ?? [], true);
      }
      for (const pl of placements) {
        if (pl.id === s.selectedId && !pl.locked) {
          const bb = planNormBounds(pl.bounds);
          if (bb) {
            const corners: Array<[number, number]> = [[bb[0], bb[1]], [bb[2], bb[1]], [bb[2], bb[3]], [bb[0], bb[3]]];
            for (let i = 0; i < corners.length; i++) {
              const [vx, vy] = toPx(corners[i][0], corners[i][1]);
              const isHov = hovHit?.kind === "placement_handle" && hovHit.id === s.selectedId && hovHit.corner === i;
              const sz = isHov ? 9.5 : 7.5;
              ctx.fillStyle = isHov ? HANDLE_ACTIVE : HANDLE_BG;
              ctx.fillRect(vx - sz * 0.5, vy - sz * 0.5, sz, sz);
              ctx.lineWidth = 1.2;
              ctx.strokeStyle = SUBSTRATE_BG;
              ctx.strokeRect(vx - sz * 0.5, vy - sz * 0.5, sz, sz);
            }
          }
        }
      }
    }

    // 11.5. Live draw-box preview
    if (this.drag && this.drag.kind === "draw_box" && this.drag.layer === layer) {
      const [x0, y0] = toPx(Math.min(this.drag.startWx, this.drag.curWx), Math.min(this.drag.startWy, this.drag.curWy));
      const [x1, y1] = toPx(Math.max(this.drag.startWx, this.drag.curWx), Math.max(this.drag.startWy, this.drag.curWy));
      const col = this.drag.tool === "zone" ? planRailColor(s.zoneRail || "+3V3") : "#38bdf8";
      ctx.fillStyle = hexToRgba(col, 0.28);
      ctx.fillRect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
      ctx.setLineDash([4, 3]);
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = col;
      ctx.strokeRect(Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0));
      ctx.setLineDash([]);
    }
  }
}
