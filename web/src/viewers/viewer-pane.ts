// Unified Web Viewer Pane for Backplane: Board, Schematic, 3D (+ worker), Mech, Gerbers.
// A chunk of its own: viewer-lazy.ts fetches it when a pane first opens, and app.ts mounts it through that.
// Panel-C header: `page · file`, Layers, Fit, Follow agent, Close. No KiCad toggle, no Split pane, no compare kinds.
// Shared empty/loading/error states honor the hub's `retryable` flag and send `force: true` on Retry.

import { addWords, folderSilent, onLocaleChange, refusedLine, t, trs } from "../i18n";
import { isImeEvent } from "../dom";
import { assetUrl } from "../asset-url";
import { loadTerminalChunk } from "./viewer-lazy";
// eslint-disable-next-line @typescript-eslint/ban-ts-comment
// @ts-ignore virtual module injected by web/build.ts: the words only this chunk says
import { CATALOGS } from "virtual:i18n";
import type { ViewerHostApi } from "../app";
import { isFilePage, type RailEntry } from "../rail";
import { HeldModel } from "./byte-patch";
import { decodeCbor, decodePlot2DFrame, isPlotFrame, type BloodFfiScenePayload, type CborValue, type Plot2DFrame, type PlotChunk } from "./cbor";
import { mountBrowserPane } from "./browser";
import { mountDiffPane, mountFilesPane, mountReviewPane, type PaneHandle } from "./panes";
import { mountSystemPane, type BoardSystem } from "./system-pane";
import { Plot2DViewer, type LayerMasks } from "./plot2d";
import {
  SheetHierarchyState,
  activeSheetIndex,
  ancestorIndices,
  isLiveSchematicKey,
  parentSheetIndex,
  sheetFileMatches,
  sheetHitsFor,
  sheetTargetFromInfo,
  type SheetRow,
} from "./sheets-model";
import { kicadDocumentPath } from "./kicad-path";
import { kicadLabel } from "./kicad-icons";
import type { KicadWebEditor } from "./kicad-editor";

import { aeLayerSwatchRgb } from "./ae-theme";
import type { studio as StudioFn } from "./sexcrandr";
import type { Solid3DViewer } from "./solid3d";
import type { HandView } from "./mark-hand";

function viewerBoard(selected?: string, project?: string): string {
  return [selected, project].find(path => path && /\.(kicad_pcb|pcbdoc)$/i.test(path)) ?? "";
}

function studioBoard(selected?: string, project?: string): string {
  const board = viewerBoard(selected, project);
  return /\.kicad_pcb$/i.test(board) ? board : "";
}

import { canPopOut } from "../viewer-popout-model";
import { isImportOnlyStep, isSolidCraftCad, SolidCraftWebEmbed, type SolidCraftWebStatus } from "./solidcraft-web";
import { newMechPickerState, renderMechPicker, renderMechStrip, type MechCatalog } from "./mech-picker";
import {
  HistoryStripState,
  matchesCompareKey,
  phoneHand,
  plotOffer,
  SOLID_VIEW_PRESETS,
  type ViewerRef,
} from "./viewer-tools";

addWords(CATALOGS);

// Lazy chunks: a runtime path keeps them out of app.js. A failed load is forgotten, so the next try fetches again.
const lazyMods: Record<string, Promise<unknown> | undefined> = {};
const lazyAttempts: Record<string, number> = {};
function lazyMod<T>(name: string): Promise<T> {
  const attempt = lazyAttempts[name] ?? 0;
  return (lazyMods[name] ??= import(/* @vite-ignore */ assetUrl(name, attempt ? String(attempt) : "")).catch(e => {
    lazyMods[name] = undefined;
    lazyAttempts[name] = attempt + 1;
    throw e;
  })) as Promise<T>;
}
const loadKicadEditorMod = () => lazyMod<typeof import("./kicad-editor")>("kicad-editor.js");
const loadHandMod = () => lazyMod<typeof import("./mark-hand")>("mark-hand.js");
const loadSolid3dMod = () => lazyMod<typeof import("./solid3d")>("solid3d.js");

interface LayerRow {
  layer: number;
  name: string;
  on?: boolean;
  active?: boolean;
}

interface LayersReply {
  own: number;
  focus: string;
  off: number;
  dim: number;
  lift: number;
  layerList?: LayerRow[];
  layerMarks?: LayerRow[];
  layerHead?: string;
  layerMode?: number;
  layerModes?: boolean;
  layerReset?: boolean;
}

type PendingFrame =
  | { kind: "bin"; buf: ArrayBuffer }
  | { kind: "none"; key: string; none: string; retryable: boolean; big: boolean };

const MAX_PENDING_FRAMES = 64;
const MAX_PENDING_BYTES = 16 << 20;

interface ViewerFilesReply {
  root?: string;
  pcb?: string;
  sch?: string;
  cad?: string;
  edaBackends?: string[];
  hasGerbers?: boolean;
  sexcrandr?: boolean;
}

/** A file the Mech page shows: a CAD file, or a multi-board assembly (the hub makes one model of its boards). */
export function isMechFile(path: string): boolean {
  return isSolidCraftCad(path) || path.endsWith(".kicad_mbasm");
}

export interface RailHas {
  board?: boolean;
  schematic?: boolean;
  mech?: boolean;
  gerbers?: boolean;
  system?: boolean;
}

export function pageHasBacking(page: string, has: RailHas): boolean {
  if (has.system === true && isFilePage(page)) return true; // the System page opens its boards and assembly there
  switch (page) {
    case "board":
    case "3d":
      return has.board !== false;
    case "schematic":
      return has.schematic !== false;
    case "split":
      return has.board !== false;
    case "mech":
      return has.mech !== false;
    case "gerbers":
      return has.gerbers !== false;
    case "system":
      return has.system !== false;
    default:
      return true;
  }
}

export interface SplitControlState {
  active: boolean;
  disabled: boolean;
  label: string;
  title: string;
}

/** Pure header state for the Split layout-toggle icon button (driven by the hub's `group == "layout"` rail row). */
export interface GerbersControlState {
  active: boolean;
  label: string;
  title: string;
}

/** Board-header Gerbers toggle state: shown on Board / Gerbers whenever fabrication Gerbers exist. */
export function gerbersControlState(hasGerbers: boolean, activePage: string): GerbersControlState | null {
  if (!hasGerbers && activePage !== "gerbers") return null;
  if (activePage !== "board" && activePage !== "gerbers") return null;
  const label = t("gpui.gerbers", "Gerbers");
  return {
    active: activePage === "gerbers",
    label,
    title: `${label} (G)`,
  };
}

export function splitControlState(entry: RailEntry | undefined, activePage: string): SplitControlState | null {
  if (!entry) return null;
  if (activePage !== "board" && activePage !== "schematic" && activePage !== "3d" && activePage !== "split") {
    return null;
  }
  const active = activePage === "split" || entry.state === "on";
  const disabled = !active && entry.state === "disabled";
  const label = trs(entry.label || "Split");
  const why = entry.why ? trs(entry.why) : "";
  const title = disabled
    ? why || label
    : entry.key
      ? `${label} (${entry.key.toUpperCase()})`
      : label;
  return { active, disabled, label, title };
}

function makeSplitIcon(): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.8");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("stroke-linejoin", "miter");
  svg.setAttribute("aria-hidden", "true");
  for (const d of ["M3 3h18v18H3z", "M10 3v18"]) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

/** Pop out (a box with an arrow leaving it) or, `back`, Dock (the arrow coming into it). */
function makePopIcon(back: boolean): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.8");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("stroke-linejoin", "miter");
  svg.setAttribute("aria-hidden", "true");
  const paths = back
    ? ["M14 4h6v16H4v-6", "M4 4l9 9", "M13 7v6H7"]
    : ["M10 4H4v16h16v-6", "M20 4l-9 9", "M14 4h6v6"];
  for (const d of paths) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

function basename(path: string | undefined): string {
  if (!path) return "";
  const clean = path.replace(/\\/g, "/").replace(/\/+$/, "");
  const idx = clean.lastIndexOf("/");
  return idx >= 0 ? clean.slice(idx + 1) : clean;
}

function pageLabel(page: string): string {
  switch (page) {
    case "board": return t("viewer.board", "Board");
    case "schematic": return t("viewer.schematic", "Schematic");
    case "3d": return t("viewer.solid", "3D");
    case "gerbers": return t("gpui.gerbers", "Gerbers");
    case "split": return t("gpui.split", "Split");
    case "mech": return t("viewer.mech", "Mech");
    case "system": return t("gpui.c.system.title", "System");
    case "files": return t("viewer.files", "Files");
    case "diff": return t("viewer.diff", "Diff");
    case "review": return t("viewer.review", "Review");
    case "browser": return t("bots.tab.browser", "Browser");
    case "terminal": return t("viewer.terminal", "Terminal");
    default: return page ? page.charAt(0).toUpperCase() + page.slice(1) : "";
  }
}

function isLayerPage(p: string): boolean {
  return p === "board" || p === "schematic" || p === "gerbers";
}

function isNonPlotPane(p: string): boolean {
  return p === "files" || p === "diff" || p === "review" || p === "browser" || p === "terminal" || p === "system";
}

/** The renderer chosen for boards in 3D, where the browser could not keep it: for every pane of this page. */
let board3d: "regular" | "sexyrendr" | null = null;

export function mountViewerPane(
  container: HTMLElement,
  api: ViewerHostApi,
  loadSolid: () => Promise<{ Solid3DViewer: typeof Solid3DViewer }> = loadSolid3dMod,
): {
  open: (kind: string, threadId: string, target?: { path?: string; line?: number; files?: () => Promise<ViewerFilesReply> }) => void;
  close: () => void;
  reconcileHas: (has: RailHas) => void;
  refreshHeader: () => void;
  page: () => string;
} {
  const header = document.createElement("div");
  header.className = "bp-vh";

  const titleWrap = document.createElement("div");
  titleWrap.className = "bp-vh-title";
  const pageNameEl = document.createElement("span");
  pageNameEl.className = "bp-vh-page";
  const fileSepEl = document.createElement("span");
  fileSepEl.className = "bp-vh-sep";
  fileSepEl.textContent = "·";
  fileSepEl.hidden = true;
  const fileNameEl = document.createElement("span");
  fileNameEl.className = "bp-vh-file";
  fileNameEl.hidden = true;
  const hostSepEl = document.createElement("span");
  hostSepEl.className = "bp-vh-sep";
  hostSepEl.textContent = "·";
  hostSepEl.hidden = true;
  const hostBtnEl = document.createElement("button");
  hostBtnEl.type = "button";
  hostBtnEl.className = "bp-vh-host";
  hostBtnEl.setAttribute("data-testid", "viewer-host-thread");
  hostBtnEl.hidden = true;
  hostBtnEl.addEventListener("click", () => {
    const info = api.getHostThread?.();
    if (info?.id) api.onOpenThread?.(info.id);
  });
  titleWrap.append(pageNameEl, fileSepEl, fileNameEl, hostSepEl, hostBtnEl);

  const controlsEl = document.createElement("div");
  controlsEl.className = "bp-vh-actions";

  header.append(titleWrap, controlsEl);

  const solidBarEl = document.createElement("div");
  solidBarEl.className = "bp-solid-bar";
  solidBarEl.setAttribute("data-testid", "solid-presets-bar");
  solidBarEl.hidden = true;

  const scInstallBarEl = document.createElement("div");
  scInstallBarEl.className = "bp-sc-install-bar";
  scInstallBarEl.setAttribute("data-testid", "sc-web-install-bar");
  scInstallBarEl.hidden = true;

  const bannerEl = document.createElement("div");
  bannerEl.className = "bp-v-banner";
  bannerEl.hidden = true;

  const stageWrap = document.createElement("div");
  stageWrap.className = "bp-v-stage-wrap";

  const stage = document.createElement("div");
  stage.className = "bp-v-stage";

  const overlayEl = document.createElement("div");
  overlayEl.className = "bp-v-overlay";
  overlayEl.hidden = true;

  const layersPop = document.createElement("div");
  layersPop.className = "bp-v-layers";
  layersPop.hidden = true;

  const infoEl = document.createElement("div");
  infoEl.className = "bp-v-info";
  infoEl.hidden = true;

  const sheetsPop = document.createElement("div");
  sheetsPop.className = "bp-v-layers";
  sheetsPop.setAttribute("data-testid", "viewer-sheets-pop");
  sheetsPop.hidden = true;
  const sheetsPopHead = document.createElement("div");
  sheetsPopHead.className = "bp-v-layers-head";
  const sheetsPopTitle = document.createElement("span");
  sheetsPopHead.append(sheetsPopTitle);
  const sheetsSearchInput = document.createElement("input");
  sheetsSearchInput.type = "search";
  sheetsSearchInput.className = "bp-v-select";
  sheetsSearchInput.style.width = "100%";
  sheetsSearchInput.style.marginBottom = "6px";
  sheetsSearchInput.hidden = true;
  const sheetsPopList = document.createElement("div");
  sheetsPopList.className = "bp-v-layers-list";
  sheetsPop.append(sheetsPopHead, sheetsSearchInput, sheetsPopList);

  stageWrap.append(stage, overlayEl, layersPop, sheetsPop, infoEl);

  const historyBarEl = document.createElement("div");
  historyBarEl.className = "bp-history-bar";
  historyBarEl.setAttribute("data-testid", "viewer-history-bar");
  historyBarEl.hidden = true;

  // Mech: what the file on show is and where it sits (mech-picker.ts renderMechStrip)
  const mechStripEl = document.createElement("div");
  mechStripEl.className = "bp-mech-strip-host";
  mechStripEl.hidden = true;

  // Schematic sub-sheet breadcrumb + Up-to-parent bar (shown when viewing a sub-sheet)
  const sheetStripEl = document.createElement("div");
  sheetStripEl.className = "bp-v-sheet-bar";
  sheetStripEl.setAttribute("data-testid", "viewer-sheet-bar");
  sheetStripEl.hidden = true;

  container.replaceChildren(header, mechStripEl, sheetStripEl, solidBarEl, scInstallBarEl, bannerEl, stageWrap, historyBarEl);

  let threadId = "";
  let page = "";
  let watchGen = 0;
  let forcedWatch = false;
  let watchPending = false;
  let activeKeys = new Set<string>();
  let pendingQueue: PendingFrame[] = [];
  let pendingBytes = 0;
  const heldChunks = new Map<string, { id?: string; chunks: PlotChunk[] }>();
  const recovering = new Set<string>();
  const heldModel = new HeldModel();
  let overflow = false;
  const chunkCache = new Map<string, PlotChunk>();
  let filesInfo: ViewerFilesReply = {};
  let mechParts: string[] = [];
  let selectedMech = "";
  /** The hub's catalog of the project's CAD files (`mech.list`'s `catalog`): kinds, groups, the file on show and where it sits. */
  let mechCat: MechCatalog | null = null;
  const mechUi = newMechPickerState();
  /** The last design that opened here, for "Back to …" from one that does not. */
  let lastGoodMech = "";
  /** The Mech file a person chose in this thread, kept per thread on this browser so a reload opens it again (not the hub's default). */
  const mechKey = (th: string) => `bp.mech.part:${th}`;
  const keptMech = (th: string): string => {
    try {
      return localStorage.getItem(mechKey(th)) || "";
    } catch {
      return "";
    }
  };
  const keepMech = (th: string, rel: string): void => {
    try {
      if (rel) localStorage.setItem(mechKey(th), rel);
    } catch {}
  };
  /** Who draws a board in 3D, kept on this browser: the regular view until the person chooses SexyRendr. */
  const keptBoard3d = (): "regular" | "sexyrendr" => {
    if (board3d) return board3d;
    try {
      return localStorage.getItem("bp.board3d") === "sexyrendr" ? "sexyrendr" : "regular";
    } catch {
      return "regular";
    }
  };
  const keepBoard3d = (who: "regular" | "sexyrendr"): void => {
    board3d = who;
    try {
      localStorage.setItem("bp.board3d", who);
      board3d = null;
    } catch {}
  };
  /** The files the design on show links that the project has (`written` as the design names them, the project path): SolidCraft Web
   * stages them beside it, so its links resolve as they do on disk. Names with folders in them are left to the engine. */
  function mechLinks(): [string, string][] {
    if (!mechCat || mechCat.rel !== selectedMech) return [];
    return (mechCat.links || [])
      .filter((l) => l.state !== "missing" && l.written && !/[\\/]/.test(l.written) && l.file)
      .map((l) => [l.written as string, l.file as string]);
  }
  /** A press in the picker, the trail or the linked files: that file, kept; an agent's earlier viewer_show no longer pins the page. */
  function pickMech(value: string): void {
    if (!value || value === selectedMech) {
      renderHeader();
      return;
    }
    selectedMech = value;
    selectedPath = "";
    keepMech(threadId, value);
    mechUi.open = false;
    mechUi.refsOpen = false;
    renderHeader();
    void startWatch(false);
  }
  let selectedPath = "";
  let filesTarget: { path?: string; line?: number } | undefined;

  // Follow agent state
  let followOn = false;
  let followPaused = false;
  let remoteOffline = "";
  let followSeq = 0;

  // Hub-driven Layers state
  let layersOpen = false;
  let layerOwn = 0;
  let layerFocus = "";
  let layerPresent = 0;
  let lastLayers: LayersReply | null = null;

  // Hierarchical schematic sheet state (matching GPUI/Android/iOS)
  const sheetHierarchy = new SheetHierarchyState();
  // undefined for a plain file, null when a refresh made the choice ambiguous.
  let sheetInstance: SheetRow | null | undefined;
  let sheetNames: string[] = [];
  let sheetTreeRoot = "";
  let sheetsOpen = false;
  let sheetsQuery = "";
  // Stale canvas navigation guard lives in the pane controller (survives `startWatch` recreating `Plot2DViewer`).
  let lastCanvasSheetNavAt = 0;

  sheetsSearchInput.addEventListener("input", () => {
    sheetsQuery = sheetsSearchInput.value;
    renderSheetsListOnly();
  });

  function isHistoricalSchematic(): boolean {
    return !history.isLive() || !isLiveSchematicKey(activePlotKey);
  }

  function activeSheets(): SheetRow[] {
    if (page !== "schematic" || isHistoricalSchematic()) return [];
    const root = filesInfo.root || "";
    const top = sheetTreeRoot || filesInfo.sch || "";
    return sheetHierarchy.sheetsFor(root, selectedPath, top);
  }

  function rememberSheet(sheets: SheetRow[], row: SheetRow | null): void {
    sheetInstance = row;
    sheetNames = row ? ancestorIndices(sheets, row.ordinal).map(i => sheets[i].name) : [];
  }

  function currentSheetIndex(sheets: SheetRow[]): number {
    if (!sheets.length) return -1;
    if (!selectedPath) return 0;
    if (sheetInstance === null) return -1;
    if (sheetInstance && sheets[sheetInstance.ordinal] === sheetInstance) return sheetInstance.ordinal;
    const idx = activeSheetIndex(sheets, selectedPath, sheetInstance?.id, filesInfo.root || "", sheetNames.at(-1), sheetNames);
    if (sheetInstance) rememberSheet(sheets, sheets[idx] ?? null);
    return idx;
  }

  function syncPlotSheetHits(): void {
    if (!plot2d) return;
    if (page !== "schematic" || isHistoricalSchematic()) {
      plot2d.setSheetHits([]);
      return;
    }
    const sheets = activeSheets();
    const idx = currentSheetIndex(sheets);
    plot2d.setSheetHits(idx >= 0 ? sheetHitsFor(sheets, idx) : []);
  }

  function openSheet(idOrPath: string, nameHint = "", fromCanvas = false): void {
    if (page !== "schematic" || isHistoricalSchematic()) return;
    if (fromCanvas) {
      const now = performance.now();
      if (now - lastCanvasSheetNavAt < 600) return;
      lastCanvasSheetNavAt = now;
    }
    const sheets = activeSheets();
    const root = filesInfo.root || "";
    if (!idOrPath) {
      selectedPath = sheetTreeRoot && (!filesInfo.sch || !sheetFileMatches(sheetTreeRoot, filesInfo.sch, root)) ? sheetTreeRoot : "";
      sheetInstance = undefined;
      sheetNames = [];
      sheetsOpen = false;
      sheetsPop.hidden = true;
      clearProbe();
      void startWatch(false);
      return;
    }
    const matched = sheets.find((s) => s.id === idOrPath)
      ?? sheets.find((s) => !s.cycle && sheetFileMatches(s.file, idOrPath, root) && (!nameHint || s.name === nameHint))
      ?? sheets.find((s) => !s.cycle && sheetFileMatches(s.file, idOrPath, root))
      ?? sheets.find((s) => sheetFileMatches(s.file, idOrPath, root));
    if (matched) {
      if (sheets[0] && !sheetTreeRoot) sheetTreeRoot = sheets[0].file;
      selectedPath = matched.ordinal === 0 && (!filesInfo.sch || sheetFileMatches(matched.file, filesInfo.sch, root)) ? "" : matched.file;
      rememberSheet(sheets, matched);
    } else {
      selectedPath = idOrPath;
      sheetInstance = undefined;
      sheetNames = [nameHint];
    }
    sheetsOpen = false;
    sheetsPop.hidden = true;
    clearProbe();
    void startWatch(false);
  }

  function renderSheetsListOnly(): void {
    const sheets = activeSheets();
    const here = currentSheetIndex(sheets);
    const q = sheetsQuery.trim().toLowerCase();
    const words = q ? q.split(/\s+/).filter(Boolean) : [];
    const frag = document.createDocumentFragment();
    for (let i = 0; i < sheets.length; i++) {
      const sh = sheets[i];
      if (words.length > 0 && !words.every((w) => sh.name.toLowerCase().includes(w) || sh.file.toLowerCase().includes(w))) {
        continue;
      }
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-v-layer-name" + (i === here ? " is-on" : "");
      btn.style.display = "block";
      btn.style.width = "100%";
      btn.style.textAlign = "left";
      btn.style.padding = `4px 8px 4px ${words.length > 0 ? 8 : 8 + Math.min(sh.depth, 8) * 12}px`;
      btn.setAttribute("data-testid", `viewer-sheet-row-${i}`);
      btn.textContent = sh.name || basename(sh.file) || t("viewer.sheet.top", "Top sheet");
      if (i === here) btn.style.fontWeight = "600";
      btn.addEventListener("click", () => openSheet(sh.id, sh.name));
      frag.append(btn);
    }
    sheetsPopList.replaceChildren(frag);
  }

  function renderSheetsPopover(): void {
    const sheets = activeSheets();
    if (!sheetsOpen || sheets.length < 2) {
      sheetsPop.hidden = true;
      sheetsPopList.replaceChildren();
      return;
    }
    sheetsPopTitle.textContent = t("gpui.c.sheets.count", `Sheets (${sheets.length})`, { n: sheets.length });
    const showSearch = sheets.length > 10;
    sheetsSearchInput.hidden = !showSearch;
    if (showSearch) {
      sheetsSearchInput.placeholder = t("gpui.c.sheets.find", "Find a sheet");
      if (sheetsSearchInput.value !== sheetsQuery) sheetsSearchInput.value = sheetsQuery;
    }
    renderSheetsListOnly();
    sheetsPop.hidden = false;
  }

  function renderSheetStrip(): void {
    const sheets = activeSheets();
    const here = currentSheetIndex(sheets);
    const parentIdx = parentSheetIndex(sheets, here);
    if (page !== "schematic" || sheets.length < 2 || here <= 0 || parentIdx < 0) {
      sheetStripEl.hidden = true;
      sheetStripEl.replaceChildren();
      return;
    }
    const labelOf = (i: number) => (i === 0 ? sheets[0].name || t("viewer.sheet.top", "Top sheet") : sheets[i].name || basename(sheets[i].file));
    const upBtn = document.createElement("button");
    upBtn.type = "button";
    upBtn.className = "bp-v-btn";
    upBtn.textContent = "↑";
    upBtn.title = t("gpui.mech.open.parent", `Open ${labelOf(parentIdx)}`, { name: labelOf(parentIdx) });
    upBtn.setAttribute("aria-label", upBtn.title);
    upBtn.setAttribute("data-testid", "viewer-sheet-up");
    upBtn.addEventListener("click", () => openSheet(sheets[parentIdx].id, sheets[parentIdx].name));

    const trail = ancestorIndices(sheets, here);
    const frag = document.createDocumentFragment();
    frag.append(upBtn);
    trail.forEach((idx, pos) => {
      if (pos > 0) {
        const sep = document.createElement("span");
        sep.textContent = "›";
        sep.style.opacity = "0.55";
        frag.append(sep);
      }
      const isLast = pos === trail.length - 1;
      if (isLast) {
        const cur = document.createElement("span");
        cur.textContent = labelOf(idx);
        cur.style.fontWeight = "600";
        cur.setAttribute("data-testid", `viewer-sheet-crumb-${idx}`);
        frag.append(cur);
      } else {
        const crumb = document.createElement("button");
        crumb.type = "button";
        crumb.className = "bp-v-btn";
        crumb.textContent = labelOf(idx);
        crumb.setAttribute("data-testid", `viewer-sheet-crumb-${idx}`);
        crumb.addEventListener("click", () => openSheet(sheets[idx].id, sheets[idx].name));
        frag.append(crumb);
      }
    });
    sheetStripEl.replaceChildren(frag);
    sheetStripEl.hidden = false;
  }

  let plot2d: Plot2DViewer | null = null;
  let kicadEditor: KicadWebEditor | null = null;
  let kicadEditMode = true;
  let editAsked = false; // (the person tapped Edit: then it says why it cannot)
  // The drawn frame is the editor's live scene, so a pick indexes its items (a hub plot indexes its own).
  let liveFrame: Plot2DFrame | null = null;
  let sceneReload = 0;
  let activePlotKey = "";
  /** SexyRendr over the regular 3D view of `studioOver`'s board; it covers that view from its first picture on. */
  let capture: ReturnType<typeof StudioFn> | null = null;
  let studioShown = false;
  /** The regular view said something while it was covered: it is made again when it is shown. */
  let solidSaid = false;
  /** The boards whose render was cancelled: coming back to one starts none. */
  const studioStopped = new Set<string>();
  let solid3d: Solid3DViewer | null = null;
  let scWebEmbed: SolidCraftWebEmbed | null = null;
  let scWebStatus: SolidCraftWebStatus | null = null;
  let mechMode: "solidcraft" | "glb" = "solidcraft";
  let scSaving = false;
  let scReady = false;
  let scPollTimer = 0;
  let activePane: PaneHandle | null = null;
  let activeTerm: { setTheme(light: boolean): void; destroy(): void } | null = null;

  // Board / Schematic bottom history strip state (viewer.refs / viewer.compare)
  const history = new HistoryStripState();
  let playTimer = 0;
  let compareMenuOpen = false;
  let compareKeyPrefix = "";
  let compareCommit = "";
  let compareFile = "";
  let activeCompareSig = "";

  document.addEventListener("click", (e) => {
    if (compareMenuOpen && !(e.target instanceof Node && historyBarEl.contains(e.target))) {
      compareMenuOpen = false;
      renderHistoryBar();
    }
    if (sheetsOpen && !(e.target instanceof Node && (sheetsPop.contains(e.target) || header.contains(e.target)))) {
      sheetsOpen = false;
      sheetsPop.hidden = true;
      renderHeader();
    }
  });
  document.addEventListener("keydown", (e) => {
    if (isImeEvent(e)) return;
    if (e.key === "Escape") {
      if (compareMenuOpen) {
        compareMenuOpen = false;
        renderHistoryBar();
      }
      if (sheetsOpen) {
        sheetsOpen = false;
        sheetsPop.hidden = true;
        renderHeader();
      }
    }
  });

  function stopHistoryPlay(): void {
    if (playTimer) {
      window.clearInterval(playTimer);
      playTimer = 0;
    }
    history.playing = false;
  }

  function stopScInstallPoll(): void {
    if (scPollTimer) {
      window.clearInterval(scPollTimer);
      scPollTimer = 0;
    }
  }

  function startScInstallPoll(): void {
    if (scPollTimer) return;
    scPollTimer = window.setInterval(() => {
      if (page !== "mech") {
        stopScInstallPoll();
        return;
      }
      void api.hub
        .rpc<SolidCraftWebStatus>("solidcraft.web.status", {})
        .then((st) => {
          scWebStatus = st;
          if (st.installed) {
            stopScInstallPoll();
            mechMode = "solidcraft";
            void startWatch(false);
          } else if (!st.installing) {
            stopScInstallPoll();
            renderScInstallBar();
          } else {
            renderScInstallBar();
          }
        })
        .catch(() => {});
    }, 1000);
  }

  function renderScInstallBar(): void {
    const show =
      page === "mech" &&
      Boolean(selectedMech) &&
      isSolidCraftCad(selectedMech) &&
      Boolean(scWebStatus) &&
      !scWebStatus!.installed &&
      !scWebStatus!.copy;
    scInstallBarEl.hidden = !show;
    if (!show || !scWebStatus) {
      scInstallBarEl.replaceChildren();
      return;
    }
    const msg = document.createElement("span");
    msg.className = "bp-sc-install-msg";
    const sizeMb = Math.max(1, Math.round((scWebStatus.size || 110_833_494) / (1 << 20)));
    if (scWebStatus.installing) {
      const doneMb = Math.round((scWebStatus.install?.done || 0) / (1 << 20));
      const step = doneMb > 0 ? `${doneMb}/${sizeMb} MB` : (scWebStatus.install?.note || "");
      msg.textContent = t("solidcraft.web.installing", "Installing SolidCraft Web… {step}", { step });
      startScInstallPoll();
    } else {
      const failNote =
        scWebStatus.install?.state === "failed" && scWebStatus.install?.note
          ? ` (${scWebStatus.install.note})`
          : "";
      msg.textContent =
        t("solidcraft.web.install.prompt", "SolidCraft Web ({n} MB) adds full in-browser CAD editing.", {
          n: sizeMb,
        }) + failNote;
    }
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "bp-v-btn is-primary";
    btn.setAttribute("data-testid", "sc-web-install-btn");
    btn.textContent = t("solidcraft.web.install.btn", "Install SolidCraft Web");
    btn.disabled = scWebStatus.installing;
    btn.addEventListener("click", () => {
      if (!scWebStatus || scWebStatus.installing) return;
      scWebStatus = { ...scWebStatus, installing: true, install: { state: "running", note: "Downloading", done: 0, total: scWebStatus.size } };
      renderScInstallBar();
      startScInstallPoll();
      void api.hub
        .rpc<SolidCraftWebStatus>("solidcraft.web.install", { consent: true })
        .then((st) => {
          scWebStatus = st;
          renderScInstallBar();
        })
        .catch((err) => {
          stopScInstallPoll();
          setBanner(err instanceof Error ? err.message : String(err), true);
          if (scWebStatus) scWebStatus = { ...scWebStatus, installing: false };
          renderScInstallBar();
        });
    });
    scInstallBarEl.replaceChildren(msg, btn);
  }

  function renderSolidBar(): void {
    const show = ((page === "3d" || page === "split") && !!solid3d && !studioShown) || (page === "mech" && scWebEmbed === null);
    solidBarEl.hidden = !show;
    if (!show) return;
    if (solidBarEl.childElementCount > 0) return;
    for (const preset of SOLID_VIEW_PRESETS) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-v-btn";
      btn.textContent = preset.label;
      btn.setAttribute("data-testid", `solid-view-${preset.id}`);
      btn.addEventListener("click", () => {
        solid3d?.setView(preset.id);
      });
      solidBarEl.append(btn);
    }
    const wireBtn = document.createElement("button");
    wireBtn.type = "button";
    wireBtn.className = "bp-v-btn";
    wireBtn.textContent = "Wire";
    wireBtn.title = "Toggle wireframe (Off / Overlay / Wireframe only)";
    wireBtn.setAttribute("data-testid", "solid-wire");
    const syncWireBtn = () => {
      const m = solid3d?.getWireframe() ?? "off";
      wireBtn.textContent = m === "off" ? "Wire" : m === "overlay" ? "Wire+" : "Wireframe";
      wireBtn.classList.toggle("is-active", m !== "off");
    };
    wireBtn.addEventListener("click", () => {
      solid3d?.cycleWireframe();
      syncWireBtn();
    });

    const shadeBtn = document.createElement("button");
    shadeBtn.type = "button";
    shadeBtn.className = "bp-v-btn";
    shadeBtn.textContent = "Studio";
    shadeBtn.title = "Cycle shading (Studio PBR / Clay / Normals)";
    shadeBtn.setAttribute("data-testid", "solid-shade");
    const syncShadeBtn = () => {
      const m = solid3d?.getShading() ?? "studio";
      shadeBtn.textContent = m === "studio" ? "Studio" : m === "clay" ? "Clay" : "Normals";
      shadeBtn.classList.toggle("is-active", m !== "studio");
    };
    shadeBtn.addEventListener("click", () => {
      solid3d?.cycleShading();
      syncShadeBtn();
    });

    const resetBtn = document.createElement("button");
    resetBtn.type = "button";
    resetBtn.className = "bp-v-btn";
    resetBtn.textContent = "Reset";
    resetBtn.title = "Reset view, wireframe, and shading";
    resetBtn.setAttribute("data-testid", "solid-reset");
    resetBtn.addEventListener("click", () => {
      solid3d?.setWireframe("off");
      solid3d?.setShading("studio");
      solid3d?.fit();
      syncWireBtn();
      syncShadeBtn();
    });

    const snapBtn = document.createElement("button");
    snapBtn.type = "button";
    snapBtn.className = "bp-v-btn";
    snapBtn.textContent = "Snap view";
    snapBtn.setAttribute("data-testid", "solid-snap");
    snapBtn.addEventListener("click", () => {
      if (!solid3d) return;
      void solid3d.snapPng().then((blob) => {
        if (!blob) return;
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        const base = (currentFileName() || page || "view").replace(/[^a-zA-Z0-9._-]/g, "_");
        a.download = `${base}-snap.png`;
        a.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      });
    });
    solidBarEl.append(wireBtn, shadeBtn, resetBtn, snapBtn);
  }

  async function applyHistorySelection(): Promise<void> {
    if (!threadId || (page !== "board" && page !== "schematic")) return;
    renderHistoryBar();
    const cmp = history.compareRequest();
    if (!cmp) {
      compareKeyPrefix = "";
      compareCommit = "";
      compareFile = "";
      activeCompareSig = "";
      await startWatch(false);
      return;
    }
    sheetsOpen = false;
    sheetsPop.hidden = true;
    renderHeader();
    syncPlotSheetHits();
    const sig = `${page}|${cmp.commit}|${cmp.bits}|${selectedPath}`;
    if (sig === activeCompareSig && activeKeys.size > 0) {
      setBanner(
        history.highlightEdits
          ? `Comparing against ${history.activeRef()?.label || cmp.commit.slice(0, 7)} (edits highlighted)`
          : `Comparing against ${history.activeRef()?.label || cmp.commit.slice(0, 7)}`,
        false
      );
      return;
    }
    const gen = ++watchGen;
    recovering.clear();
    forcedWatch = false;
    activeKeys.clear();
    heldChunks.clear();
    heldModel.clear();
    clearPending();
    watchPending = true;
    compareKeyPrefix = "";
    compareCommit = cmp.commit;
    compareFile = "";
    activeCompareSig = sig;
    try {
      let rawFile = selectedPath || (page === "schematic" ? filesInfo.sch : filesInfo.pcb) || "";
      if (!rawFile) {
        const vf = await api.hub.rpc<ViewerFilesReply>("viewer.files", { thread: threadId });
        if (gen !== watchGen) return;
        filesInfo = vf || {};
        renderHeader();
        rawFile = (page === "schematic" ? filesInfo.sch : filesInfo.pcb) || "";
      }
      if (!rawFile) {
        throw new Error(`Unable to resolve ${page} file path for compare`);
      }
      const res = await api.hub.rpc<{ root?: string }>("viewer.compare", {
        thread: threadId,
        kind: page,
        commit: cmp.commit,
        bits: cmp.bits,
        ...(selectedPath ? { path: selectedPath } : {}),
      });
      if (gen !== watchGen) return;
      const root = typeof res?.root === "string" ? res.root : "";
      const kindNum = page === "schematic" ? "1" : "0";
      compareKeyPrefix = root ? `${kindNum}|${root}|diff\n` : `${kindNum}|`;
      compareCommit = cmp.commit;
      compareFile =
        rawFile.startsWith("/") || /^[A-Za-z]:[\\/]/.test(rawFile) || !root
          ? rawFile
          : `${root.replace(/\/+$/, "")}/${rawFile.replace(/^\/+/, "")}`;
      watchPending = false;
      drainPending();
      setBanner(
        history.highlightEdits
          ? `Comparing against ${history.activeRef()?.label || cmp.commit.slice(0, 7)} (edits highlighted)`
          : `Viewing snapshot: ${history.activeRef()?.label || cmp.commit.slice(0, 7)}`,
        false
      );
    } catch (err) {
      if (gen !== watchGen) return;
      watchPending = false;
      compareKeyPrefix = "";
      compareCommit = "";
      compareFile = "";
      activeCompareSig = "";
      clearPending();
      setBanner(err instanceof Error ? err.message : String(err), true);
    }
  }

  function renderHistoryBar(): void {
    const show = page === "board" || page === "schematic";
    historyBarEl.hidden = !show;
    if (!show) return;

    const left = document.createElement("div");
    left.className = "bp-history-group";

    const prevBtn = document.createElement("button");
    prevBtn.type = "button";
    prevBtn.className = "bp-v-btn";
    prevBtn.textContent = "<";
    prevBtn.title = "Older snapshot";
    prevBtn.setAttribute("aria-label", t("gpui.older", "Older"));
    prevBtn.disabled = history.refs.length === 0 || history.index >= history.refs.length - 1;
    prevBtn.setAttribute("data-testid", "history-prev");
    prevBtn.addEventListener("click", () => {
      stopHistoryPlay();
      if (history.step(1)) void applyHistorySelection();
    });

    const playBtn = document.createElement("button");
    playBtn.type = "button";
    playBtn.className = "bp-v-btn" + (history.playing ? " is-on" : "");
    playBtn.textContent = history.playing ? "⏸" : "▶";
    playBtn.title = history.playing ? "Pause history" : "Play history";
    playBtn.setAttribute("aria-label", history.playing ? t("history.pause", "Pause") : t("native.history.play", "Play"));
    playBtn.disabled = history.refs.length === 0;
    playBtn.setAttribute("data-testid", "history-play");
    playBtn.addEventListener("click", () => {
      if (history.playing) {
        stopHistoryPlay();
        renderHistoryBar();
        return;
      }
      if (history.refs.length === 0) return;
      history.playing = true;
      if (history.isLive()) {
        history.index = history.refs.length - 1;
        void applyHistorySelection();
      } else {
        renderHistoryBar();
      }
      playTimer = window.setInterval(() => {
        if (!history.playing || (page !== "board" && page !== "schematic")) {
          stopHistoryPlay();
          renderHistoryBar();
          return;
        }
        if (history.step(-1)) {
          void applyHistorySelection();
        } else {
          stopHistoryPlay();
          renderHistoryBar();
        }
      }, 1400);
    });

    const nextBtn = document.createElement("button");
    nextBtn.type = "button";
    nextBtn.className = "bp-v-btn";
    nextBtn.textContent = ">";
    nextBtn.title = "Newer snapshot";
    nextBtn.setAttribute("aria-label", t("gpui.newer", "Newer"));
    nextBtn.disabled = history.isLive();
    nextBtn.setAttribute("data-testid", "history-next");
    nextBtn.addEventListener("click", () => {
      stopHistoryPlay();
      if (history.step(-1)) void applyHistorySelection();
    });

    const liveBtn = document.createElement("button");
    liveBtn.type = "button";
    liveBtn.className = "bp-v-btn" + (!remoteOffline && history.isLive() ? " is-on" : "");
    liveBtn.textContent = remoteOffline ? "Offline (stale)" : "Live";
    liveBtn.setAttribute("data-testid", "history-live");
    liveBtn.addEventListener("click", () => {
      stopHistoryPlay();
      if (history.goLive()) {
        setBanner("", false);
        void applyHistorySelection();
      }
    });

    const labelEl = document.createElement("span");
    labelEl.className = "bp-history-label";
    labelEl.setAttribute("data-testid", "history-label");
    const active = history.activeRef();
    labelEl.textContent = active
      ? active.label || active.commit.slice(0, 7)
      : history.refs.length > 0
      ? `${history.refs.length} saved`
      : "";
    labelEl.hidden = !labelEl.textContent;

    left.append(prevBtn, playBtn, nextBtn, liveBtn, labelEl);

    const right = document.createElement("div");
    right.className = "bp-history-group";

    const hlBtn = document.createElement("button");
    hlBtn.type = "button";
    hlBtn.className = "bp-v-btn" + (history.highlightEdits ? " is-on" : "");
    hlBtn.textContent = "Highlight edits";
    hlBtn.disabled = history.refs.length === 0;
    hlBtn.setAttribute("data-testid", "history-highlight");
    hlBtn.addEventListener("click", () => {
      stopHistoryPlay();
      history.toggleHighlight();
      void applyHistorySelection();
    });

    const cmpWrap = document.createElement("div");
    cmpWrap.className = "bp-history-menu-wrap";

    const cmpBtn = document.createElement("button");
    cmpBtn.type = "button";
    cmpBtn.className = "bp-v-btn" + (compareMenuOpen || !history.isLive() ? " is-on" : "");
    cmpBtn.disabled = history.refs.length === 0;
    cmpBtn.setAttribute("data-testid", "history-compare");
    cmpBtn.setAttribute("aria-haspopup", "menu");
    cmpBtn.setAttribute("aria-expanded", String(compareMenuOpen));
    cmpBtn.textContent = active ? `Compare: ${active.label || active.commit.slice(0, 7)} ▾` : "Compare ▾";
    cmpBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      compareMenuOpen = !compareMenuOpen;
      renderHistoryBar();
    });
    cmpWrap.append(cmpBtn);

    if (compareMenuOpen && history.refs.length > 0) {
      const menu = document.createElement("div");
      menu.className = "bp-history-menu";
      menu.setAttribute("role", "menu");
      menu.setAttribute("data-testid", "history-compare-menu");

      const addItem = (label: string, commit: string, selected: boolean) => {
        const item = document.createElement("button");
        item.type = "button";
        item.className = "bp-history-menu-item" + (selected ? " is-active" : "");
        item.setAttribute("role", "menuitem");
        item.setAttribute("data-commit", commit);
        item.textContent = label;
        item.addEventListener("click", () => {
          compareMenuOpen = false;
          stopHistoryPlay();
          if (history.selectCommit(commit)) {
            if (history.isLive()) setBanner("", false);
            void applyHistorySelection();
          } else {
            renderHistoryBar();
          }
        });
        menu.append(item);
      };

      addItem("Live (working tree)", "", history.isLive());
      for (const r of history.refs) {
        addItem(r.label || r.commit.slice(0, 7), r.commit, active?.commit === r.commit);
      }
      cmpWrap.append(menu);
    }

    right.append(hlBtn, cmpWrap);
    historyBarEl.replaceChildren(left, right);
  }

  let refsGen = 0;
  async function loadHistoryRefs(forThread: string): Promise<void> {
    if (!forThread) return;
    const gen = ++refsGen;
    try {
      const res = await api.hub.rpc<{ refs?: ViewerRef[] }>("viewer.refs", { thread: forThread });
      if (gen !== refsGen || forThread !== threadId) return;
      history.setRefs(Array.isArray(res?.refs) ? res.refs : []);
      renderHistoryBar();
    } catch {
      if (gen !== refsGen || forThread !== threadId) return;
      history.setRefs([]);
      renderHistoryBar();
    }
  }

  function isLight(): boolean {
    return document.documentElement.classList.contains("light");
  }

  const themeObs = new MutationObserver(() => {
    const light = isLight();
    plot2d?.setTheme(light);
    solid3d?.setTheme(light);
    scWebEmbed?.setTheme(light);
    activeTerm?.setTheme(light);
    if (!layersPop.hidden) renderLayersPopover();
  });
  themeObs.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });

  // big: a 3D model the hub refused for its size; a browser may not ask for it all the same (webpolicy.rs), so the card says where it can be opened
  function setOverlay(mode: "none" | "loading" | "empty" | "error", text = "", retryable = false, big = false, retry?: () => void): void {
    if (studioShown && mode !== "none") {
      solidSaid = true;
      return;
    }
    if (mode === "none") {
      overlayEl.hidden = true;
      overlayEl.replaceChildren();
      return;
    }
    overlayEl.hidden = false;
    overlayEl.className = `bp-v-overlay is-${mode}`;
    const card = document.createElement("div");
    card.className = "bp-v-state-card";
    const msg = document.createElement("div");
    msg.className = "bp-v-state-msg";
    msg.textContent = folderSilent(text) ?? text;
    card.append(msg);
    if (retryable) {
      const retryBtn = document.createElement("button");
      retryBtn.type = "button";
      retryBtn.className = "bp-v-btn is-primary";
      retryBtn.textContent = t("tools.retry", "Retry");
      retryBtn.addEventListener("click", retry ?? (() => void startWatch(true)));
      card.append(retryBtn);
    }
    if (big) {
      const next = document.createElement("div");
      next.className = "bp-v-state-msg";
      next.setAttribute("data-testid", "viewer-too-big");
      next.textContent = refusedLine();
      card.append(next);
    }
    overlayEl.replaceChildren(card);
  }

  /** A design the hub could not read: what happened in words, the reason (file, line) below it, and the ways on: back to the design
   * shown before it, or the picker. No editor is loaded for it. */
  function showBrokenMech(cat: MechCatalog): void {
    solidBarEl.hidden = true;
    scInstallBarEl.hidden = true;
    overlayEl.hidden = false;
    overlayEl.className = "bp-v-overlay is-error";
    const card = document.createElement("div");
    card.className = "bp-v-state-card bp-mech-broken";
    const head = document.createElement("div");
    head.className = "bp-v-state-msg";
    head.textContent = t("gpui.mech.broken.head", "{name} can't be opened", { name: basename(cat.rel || "") });
    const detail = document.createElement("div");
    detail.className = "bp-mech-broken-detail";
    detail.textContent = (cat.err || "").replace(/^Cannot open [^:]+: /, "");
    const acts = document.createElement("div");
    acts.className = "bp-mech-broken-acts";
    if (lastGoodMech && lastGoodMech !== cat.rel) {
      const back = document.createElement("button");
      back.type = "button";
      back.className = "bp-v-btn is-primary";
      back.textContent = t("gpui.mech.broken.back", "Back to {name}", { name: basename(lastGoodMech) });
      back.addEventListener("click", () => pickMech(lastGoodMech));
      acts.append(back);
    }
    const other = document.createElement("button");
    other.type = "button";
    other.className = "bp-v-btn";
    other.textContent = t("gpui.mech.broken.other", "Open another file");
    other.addEventListener("click", () => {
      mechUi.open = true;
      renderHeader();
    });
    const retry = document.createElement("button");
    retry.type = "button";
    retry.className = "bp-v-btn";
    retry.textContent = t("tools.retry", "Retry");
    // a design mid-write reads again (the catalog re-reads a file whose size or time changed)
    retry.addEventListener("click", () => void startWatch(true));
    acts.append(other, retry);
    card.append(head, detail, acts);
    overlayEl.replaceChildren(card);
  }

  function setBanner(note: string, warn: boolean): void {
    bannerEl.textContent = note;
    bannerEl.style.whiteSpace = warn ? "pre-wrap" : "";
    bannerEl.style.fontFamily = warn && note.includes("\n") ? "monospace" : "";
    bannerEl.hidden = !note;
    bannerEl.classList.toggle("is-warn", warn);
  }

  /** What the Files page's folder is called ("Project", the thread's name, "This thread's copy"): files.git's scope, as the desktop's header says it. */
  let filesScope = "";
  function currentFileName(): string {
    if (selectedPath) return basename(selectedPath);
    if (page === "board" || page === "3d" || page === "split") return basename(viewerBoard(selectedPath, filesInfo.pcb));
    if (page === "schematic") return basename(filesInfo.sch);
    if (page === "mech") return basename(selectedMech);
    if (page === "files") return filesScope;
    return "";
  }

  /** The file this page shows, when it shows a chosen one (a mech part, a linked file): what a pop-out or dock carries over. */
  function currentTargetPath(): string {
    if (page === "mech") return selectedMech || selectedPath;
    return selectedPath;
  }

  function renderHeader(): void {
    stageWrap.classList.toggle("bp-hardware-view", ["board","schematic","gerbers","3d","mech"].includes(page));
    pageNameEl.textContent = pageLabel(page);
    const fname = currentFileName();
    fileSepEl.hidden = !fname;
    fileNameEl.hidden = !fname;
    fileNameEl.textContent = fname;

    const hostInfo = api.getHostThread?.() ?? null;
    const showHost = Boolean(hostInfo && hostInfo.id && hostInfo.title);
    hostSepEl.hidden = !showHost;
    hostBtnEl.hidden = !showHost;
    if (showHost && hostInfo) {
      hostBtnEl.textContent = hostInfo.title;
      hostBtnEl.title = `${t("web.open.thread", "Open thread")}: ${hostInfo.title}`;
    }

    controlsEl.replaceChildren();

    if (
      Array.isArray(filesInfo.edaBackends) &&
      filesInfo.edaBackends.length > 1 &&
      (page === "board" || page === "schematic" || page === "3d" || page === "split")
    ) {
      for (const b of filesInfo.edaBackends) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-v-btn" + (filesInfo.cad === b ? " is-on" : "");
        btn.dataset.edaBackend = b;
        btn.textContent = b === "kicad" ? "KiCad" : b;
        btn.setAttribute("aria-pressed", filesInfo.cad === b ? "true" : "false");
        btn.addEventListener("click", () => {
          if (filesInfo.cad === b || !threadId) return;
          void (async () => {
            try {
              const updated = await api.hub.rpc<ViewerFilesReply>("viewer.eda", {
                thread: threadId,
                backend: b,
              });
              if (updated) filesInfo = updated;
              selectedPath = "";
              renderHeader();
              void startWatch(true);
            } catch (err) {
              setBanner(err instanceof Error ? err.message : String(err), true);
            }
          })();
        });
        controlsEl.append(btn);
      }
    }

    mechStripEl.hidden = true;
    if (page === "mech" && mechCat && (mechCat.parts || []).length > 0) {
      const picker = renderMechPicker(mechCat, mechUi, pickMech, renderHeader);
      if (picker) controlsEl.append(picker);
      const strip = renderMechStrip(mechCat, mechUi, pickMech, renderHeader);
      mechStripEl.replaceChildren(...(strip ? [strip] : []));
      mechStripEl.hidden = !strip;
    } else if (page === "mech" && mechParts.length > 1) {
      // a hub with no catalog: the files by name
      const sel = document.createElement("select");
      sel.className = "bp-v-select";
      sel.setAttribute("aria-label", t("viewer.mech", "Mech"));
      for (const p of mechParts) {
        const opt = document.createElement("option");
        opt.value = p;
        opt.textContent = basename(p);
        opt.selected = p === selectedMech;
        sel.append(opt);
      }
      sel.addEventListener("change", () => pickMech(sel.value));
      controlsEl.append(sel);
    }

    if (isLayerPage(page)) {
      const layersBtn = document.createElement("button");
      layersBtn.type = "button";
      layersBtn.className = "bp-v-btn" + (layersOpen ? " is-on" : "");
      kicadLabel(layersBtn, "layers", lastLayers?.layerHead || "Layers");
      layersBtn.setAttribute("data-testid", "viewer-layers-btn");
      layersBtn.addEventListener("click", () => {
        layersOpen = !layersOpen;
        layersPop.hidden = !layersOpen;
        layersBtn.classList.toggle("is-on", layersOpen);
        if (layersOpen) void syncLayers("", "");
      });
      controlsEl.append(layersBtn);
    }

    const schSheets = activeSheets();
    if (page === "schematic" && schSheets.length > 1) {
      const sheetsBtn = document.createElement("button");
      sheetsBtn.type = "button";
      sheetsBtn.className = "bp-v-btn" + (sheetsOpen ? " is-on" : "");
      sheetsBtn.textContent = t("gpui.c.sheets.count", `Sheets (${schSheets.length})`, { n: schSheets.length });
      sheetsBtn.setAttribute("data-testid", "viewer-sheets-btn");
      sheetsBtn.addEventListener("click", () => {
        sheetsOpen = !sheetsOpen;
        if (sheetsOpen) {
          layersOpen = false;
          layersPop.hidden = true;
          sheetsQuery = "";
        }
        sheetsBtn.classList.toggle("is-on", sheetsOpen);
        renderSheetsPopover();
      });
      controlsEl.append(sheetsBtn);
    } else if (sheetsOpen) {
      sheetsOpen = false;
      sheetsPop.hidden = true;
    }
    renderSheetStrip();

    if (page === "board" || page === "schematic") {
      const editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "bp-v-btn" + (kicadEditMode ? " is-on" : "");
      kicadLabel(editBtn, "select", t("viewer.edit", "Edit"));
      editBtn.title = "Toggle Backplane-eCAD interactive editor";
      editBtn.setAttribute("aria-pressed", String(kicadEditMode));
      editBtn.setAttribute("data-testid", "viewer-kicad-edit-btn");
      editBtn.addEventListener("click", () => {
        kicadEditMode = editAsked = !kicadEditMode;
        if (kicadEditMode) {
          mountKicadEditorIfNeeded();
        } else {
          kicadEditor?.destroy();
          kicadEditor = null;
          liveFrame = null;
          plot2d?.hand?.setEditor(false);
          plot2d?.setToolMode("pan");
          plot2d?.setGhost(null);
          void startWatch(true);
        }
        renderHeader();
      });
      controlsEl.append(editBtn);
    }

    // a design that does not open has no editor and no view to fit: only the picker and the way on
    const mechBroken = page === "mech" && mechCat?.role === "broken" && mechCat.rel === selectedMech;
    if (page === "mech" && selectedMech && isSolidCraftCad(selectedMech) && scWebStatus?.installed && !mechBroken) {
      if (scWebEmbed !== null && !isImportOnlyStep(selectedMech)) {
        const saveBtn = document.createElement("button");
        saveBtn.type = "button";
        saveBtn.className = "bp-v-btn is-primary";
        saveBtn.textContent = scSaving
          ? t("solidcraft.web.saving", "Saving…")
          : t("solidcraft.web.save", "Save");
        saveBtn.disabled = !scReady || scSaving || Boolean(scWebStatus.copy);
        if (scWebStatus.copy) {
          saveBtn.title = t("solidcraft.web.readonly", "Read-only copy: edits cannot be saved.");
        }
        saveBtn.setAttribute("data-testid", "viewer-sc-save");
        saveBtn.addEventListener("click", () => {
          if (!scWebEmbed || !scReady || scSaving || scWebStatus?.copy) return;
          scSaving = true;
          renderHeader();
          scWebEmbed.save();
        });
        controlsEl.append(saveBtn);
      }
      const toggleBtn = document.createElement("button");
      toggleBtn.type = "button";
      toggleBtn.className = "bp-v-btn";
      toggleBtn.textContent =
        scWebEmbed !== null
          ? t("solidcraft.web.preview", "Fast preview")
          : t("solidcraft.web.open", "SolidCraft Web");
      toggleBtn.setAttribute("data-testid", "viewer-sc-toggle");
      toggleBtn.addEventListener("click", () => {
        mechMode = scWebEmbed !== null ? "glb" : "solidcraft";
        void startWatch(false);
      });
      controlsEl.append(toggleBtn);
    }

    if ((page === "board" || page === "schematic" || page === "3d" || page === "mech" || page === "gerbers") && !mechBroken) {
      const fitBtn = document.createElement("button");
      fitBtn.type = "button";
      fitBtn.className = "bp-v-btn";
      kicadLabel(fitBtn, "fit", "Fit");
      fitBtn.setAttribute("data-testid", "viewer-fit-btn");
      fitBtn.addEventListener("click", () => {
        plot2d?.fit();
        solid3d?.fit();
        capture?.fit();
        scWebEmbed?.fit();
      });
      controlsEl.append(fitBtn);
    }

    if ((page === "board" || page === "schematic") && api.hub.hasFeature("follow")) {
      const followBtn = document.createElement("button");
      followBtn.type = "button";
      followBtn.className = "bp-v-btn" + (followOn && !followPaused ? " is-on" : "");
      const followText = followOn
        ? followPaused
          ? t("gpui.follow.paused", "Follow (paused)")
          : "Follow agent"
        : "Follow agent";
      kicadLabel(followBtn, "cross-probe", followText);
      followBtn.setAttribute("data-testid", "viewer-follow-btn");
      followBtn.addEventListener("click", () => void toggleFollow());
      controlsEl.append(followBtn);
    }

    if (page === "mech" && api.setViewerFullscreen) {
      const fsOn = Boolean(api.isViewerFullscreen?.());
      const fsBtn = document.createElement("button");
      fsBtn.type = "button";
      fsBtn.className = "bp-v-btn" + (fsOn ? " is-on" : "");
      fsBtn.textContent = fsOn
        ? t("gpui.c.kicad.exit.full.screen", "Exit full screen")
        : t("gpui.c.kicad.full.screen", "Full screen");
      fsBtn.title = fsOn
        ? t("gpui.c.solidcraft.exit.full.tip", "Restore the chat and sidebar (Esc)")
        : t("gpui.c.solidcraft.full.tip", "Expand SolidCraft to fill the window (Esc to restore)");
      fsBtn.setAttribute("data-testid", "viewer-fullscreen-btn");
      fsBtn.addEventListener("click", () => {
        api.setViewerFullscreen?.(!Boolean(api.isViewerFullscreen?.()));
        renderHeader();
      });
      controlsEl.append(fsBtn);
    }

    const gerbersState = gerbersControlState(Boolean(filesInfo.hasGerbers), page);
    if (gerbersState) {
      const gBtn = document.createElement("button");
      gBtn.type = "button";
      gBtn.className = "bp-v-btn" + (gerbersState.active ? " is-on" : "");
      gBtn.textContent = gerbersState.label;
      gBtn.title = gerbersState.title;
      gBtn.setAttribute("aria-pressed", gerbersState.active ? "true" : "false");
      gBtn.setAttribute("data-testid", "viewer-gerbers-btn");
      gBtn.addEventListener("click", () => {
        const next = page === "gerbers" ? "board" : "gerbers";
        stopHistoryPlay();
        history.goLive();
        layerOwn = 0;
        layerFocus = "";
        layerPresent = 0;
        lastLayers = null;
        page = next;
        void startWatch(false);
      });
      controlsEl.append(gBtn);
    }

    if (["board", "split"].includes(page) && api.openStudio && studioBoard(selectedPath, filesInfo.pcb)) {
      const btn = document.createElement("button");
      btn.className = "bp-v-btn";
      kicadLabel(btn, "3d", "SexyRendr");
      btn.onclick = () => openSexy(studioBoard(selectedPath, filesInfo.pcb));
      controlsEl.append(btn);
    }
    // The browser rail omits the desktop's three-pane Split. Our two panes
    // need just the selected PCB, including on projects with no schematic.
    const board = viewerBoard(selectedPath, filesInfo.pcb);
    const layout = api.getSplitEntry?.() ?? (board ? {id:"split", label:"Split", icon:"split", state:"off" as const} : undefined);
    const splitState = api.toggleSplit ? splitControlState(layout, page) : null;
    if (splitState) {
      const splitBtn = document.createElement("button");
      splitBtn.type = "button";
      splitBtn.className = "bp-v-btn bp-v-icon" + (splitState.active ? " is-on" : "");
      splitBtn.disabled = splitState.disabled;
      splitBtn.title = splitState.title;
      splitBtn.setAttribute("aria-label", splitState.label);
      splitBtn.setAttribute("aria-pressed", splitState.active ? "true" : "false");
      splitBtn.setAttribute("data-testid", "viewer-split-btn");
      splitBtn.appendChild(makeSplitIcon());
      if (!splitState.disabled) {
        splitBtn.addEventListener("click", () => api.toggleSplit?.(board));
      }
      controlsEl.append(splitBtn);
    }

    if (api.popOut && canPopOut(page)) {
      const popBtn = document.createElement("button");
      popBtn.type = "button";
      popBtn.className = "bp-v-btn bp-v-icon";
      const popLabel = t("gpui.c.term.pop", "Pop out");
      popBtn.title = `${popLabel} (${t("web.popout.tip", "a window of its own")})`;
      popBtn.setAttribute("aria-label", popLabel);
      popBtn.setAttribute("data-testid", "viewer-popout-btn");
      popBtn.appendChild(makePopIcon(false));
      popBtn.addEventListener("click", () => api.popOut?.(page, currentTargetPath() ? { path: currentTargetPath() } : undefined));
      controlsEl.append(popBtn);
    }

    api.onPageChange?.(page, pageLabel(page), fname, currentTargetPath());

    // the popped-out window has one exit, its header's Dock back: no ✕ here
    if (api.hideClose) return;
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "bp-v-btn bp-v-close";
    closeBtn.textContent = "✕";
    closeBtn.title = t("common.close", "Close");
    closeBtn.setAttribute("aria-label", t("common.close", "Close"));
    closeBtn.setAttribute("data-testid", "viewer-close-btn");
    closeBtn.addEventListener("click", () => api.closeViewer());
    controlsEl.append(closeBtn);
  }

  function renderLayersPopover(): void {
    if (!lastLayers) {
      layersPop.replaceChildren();
      return;
    }
    const frag = document.createDocumentFragment();

    const head = document.createElement("div");
    head.className = "bp-v-layers-head";
    const title = document.createElement("span");
    title.textContent = lastLayers.layerHead || "Layers";
    head.append(title);
    if (lastLayers.layerReset) {
      const resetBtn = document.createElement("button");
      resetBtn.type = "button";
      resetBtn.className = "bp-v-btn";
      resetBtn.textContent = "Reset";
      resetBtn.addEventListener("click", () => void syncLayers("reset", ""));
      head.append(resetBtn);
    }
    frag.append(head);

    if (lastLayers.layerModes) {
      const modes = document.createElement("div");
      modes.className = "bp-v-layers-modes";
      ["All", "Dim", "Only"].forEach((lbl, idx) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-v-btn" + (lastLayers?.layerMode === idx ? " is-on" : "");
        b.textContent = lbl;
        b.addEventListener("click", () => void syncLayers("mode", String(idx)));
        modes.append(b);
      });
      frag.append(modes);
    }

    const presentColors = plot2d?.presentColors() ?? new Map<number, number>();
    const lightNow = isLight();
    const frameKey = activePlotKey;
    const allRows = (lastLayers.layerList || []).concat(lastLayers.layerMarks || []);
    const list = document.createElement("div");
    list.className = "bp-v-layers-list";
    for (const row of allRows) {
      const rawCol = presentColors.get(row.layer);
      if (rawCol === undefined) continue;
      const col = aeLayerSwatchRgb(lightNow, frameKey, row.layer, rawCol);
      const item = document.createElement("div");
      item.className = "bp-v-layer-row" + (row.active ? " is-focus" : "");

      const chk = document.createElement("input");
      chk.type = "checkbox";
      chk.checked = row.on !== false;
      chk.addEventListener("change", () => void syncLayers("toggle", String(row.layer)));

      const sw = document.createElement("span");
      sw.className = "bp-v-layer-swatch";
      const r = (col >>> 16) & 0xff;
      const g = (col >>> 8) & 0xff;
      const b = col & 0xff;
      sw.style.background = row.on !== false ? `rgb(${r},${g},${b})` : `rgba(${r},${g},${b},0.2)`;

      const lbl = document.createElement("button");
      lbl.type = "button";
      lbl.className = "bp-v-layer-name";
      lbl.textContent = row.name;
      lbl.addEventListener("click", () => void syncLayers("pick", String(row.layer)));

      item.append(chk, sw, lbl);
      list.append(item);
    }
    frag.append(list);
    layersPop.replaceChildren(frag);
  }

  async function syncLayers(action: string, value: string): Promise<void> {
    if (!isLayerPage(page)) return;
    const gen = watchGen;
    try {
      const res = await api.hub.rpc<LayersReply>("viewer.layers", {
        kind: page,
        present: layerPresent,
        off: layerOwn,
        focus: layerFocus,
        ...(action ? { action, value } : {}),
      });
      if (gen !== watchGen || !res) return;
      layerOwn = Number(res.own) || 0;
      layerFocus = typeof res.focus === "string" ? res.focus : "";
      lastLayers = res;
      const masks: LayerMasks = {
        off: Number(res.off) || 0,
        dim: Number(res.dim) || 0,
        lift: typeof res.lift === "number" ? res.lift : 255,
      };
      plot2d?.setLayers(masks);
      renderHeader();
      if (layersOpen) renderLayersPopover();
    } catch {
      // ignore transient layer errors
    }
  }

  async function pauseFollowOnUserMove(): Promise<void> {
    if (!followOn || followPaused || !threadId || !api.hub.hasFeature("follow")) return;
    followPaused = true;
    renderHeader();
    try {
      await api.hub.rpc("viewer.follow", { thread: threadId, action: "pause" });
    } catch {}
  }

  async function toggleFollow(): Promise<void> {
    if (!threadId || !api.hub.hasFeature("follow")) return;
    const action = !followOn ? "on" : followPaused ? "resume" : "off";
    try {
      const res = await api.hub.rpc<{ on?: boolean; paused?: boolean; seq?: number; focus?: { box?: number[] } }>(
        "viewer.follow",
        { thread: threadId, action }
      );
      followOn = !!res.on;
      followPaused = !!res.paused;
      renderHeader();
      if (res.on && !res.paused && res.focus && Array.isArray(res.focus.box) && res.focus.box.length === 4 && (res.seq || 0) > followSeq) {
        followSeq = res.seq || followSeq;
        plot2d?.zoomToBoxMm([res.focus.box[0], res.focus.box[1], res.focus.box[2], res.focus.box[3]]);
      }
    } catch {}
  }

  function clearProbe(): void {
    infoEl.hidden = true;
    infoEl.replaceChildren();
    plot2d?.setHighlights([]);
  }

  /** #2016: the picked track's Optimize actions (its line, or its whole net) on a live board: KiCad's optimizer, the pours refilled, saved. */
  function optimizeButtons(key: string, info: string, on: [number, number] | undefined): HTMLElement | null {
    const [title, ...fields] = info.split(";");
    const path = key.split("|").slice(2).join("|");
    if (title !== "track" || !on || !key.startsWith("0|") || path.startsWith("git\t") || path.startsWith("diff\n")) return null;
    const field = (k: string) => fields.find((f) => f.startsWith(k + "="))?.slice(k.length + 1) || "";
    const net = field("net");
    if (!net) return null;
    const bar = document.createElement("div");
    bar.className = "bp-v-info-rows";
    const note = document.createElement("span");
    note.className = "bp-v-info-chip";
    note.hidden = true;
    const button = (label: string, scope: "line" | "net") => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "bp-v-info-chip";
      b.textContent = label;
      b.addEventListener("click", async () => {
        for (const x of bar.querySelectorAll("button")) (x as HTMLButtonElement).disabled = true;
        try {
          const r = await api.hub.rpc<{ optimized?: number; considered?: number }>("viewer.optimize", { key, thread: threadId, kind: "track", net, layer: field("layer"), at: [on[0] / 1000, on[1] / 1000], scope });
          note.textContent = `${r.optimized ?? 0}/${r.considered ?? 0}`;
        } catch (e) {
          note.textContent = e instanceof Error ? e.message : String(e);
        }
        note.hidden = false;
        for (const x of bar.querySelectorAll("button")) (x as HTMLButtonElement).disabled = false;
      });
      return b;
    };
    bar.append(button(t("gpui.plot.ctx.optimize.track", "Optimize track"), "line"), button(t("gpui.plot.ctx.optimize.net", "Optimize all {net} tracks", { net }), "net"), note);
    return bar;
  }

  function renderProbeCard(info: string): { ref?: string; net?: string } {
    const parts = info.split(";").filter(Boolean);
    const title = parts.shift() || info;
    const rows: Array<[string, string]> = [];
    let ref = "";
    let net = "";
    for (const part of parts) {
      if (part.startsWith("g=")) continue;
      const eq = part.indexOf("=");
      if (eq > 0) {
        const k = part.slice(0, eq);
        const v = part.slice(eq + 1);
        if ((k === "ref" || k === "symbol") && !ref) ref = v;
        if (k === "net" && !net) net = v;
        rows.push([k, v]);
      } else {
        rows.push([part, ""]);
      }
    }

    const head = document.createElement("div");
    head.className = "bp-v-info-head";
    const titleEl = document.createElement("span");
    titleEl.className = "bp-v-info-title";
    titleEl.textContent = title;
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "bp-v-info-x";
    closeBtn.textContent = "×";
    closeBtn.setAttribute("aria-label", "Clear selection");
    closeBtn.addEventListener("click", clearProbe);
    head.append(titleEl, closeBtn);

    const grid = document.createElement("div");
    grid.className = "bp-v-info-rows";
    for (const [k, v] of rows) {
      const chip = document.createElement("span");
      chip.className = "bp-v-info-chip";
      chip.textContent = v ? `${k}: ${v}` : k;
      grid.append(chip);
    }

    infoEl.replaceChildren(head, ...(rows.length > 0 ? [grid] : []));
    if (page === "schematic" && !isHistoricalSchematic()) {
      const sheets = activeSheets();
      const target = sheetTargetFromInfo(info, sheets, currentSheetIndex(sheets), selectedPath || filesInfo.sch || "", filesInfo.root || "");
      if (target) {
        const openRow = document.createElement("div");
        openRow.className = "bp-v-info-rows";
        const openBtn = document.createElement("button");
        openBtn.type = "button";
        openBtn.className = "bp-v-info-chip";
        openBtn.setAttribute("data-testid", "viewer-info-open-sheet");
        openBtn.textContent = t("viewer.sheet.open", "Open sheet");
        openBtn.addEventListener("click", () => openSheet(target.idOrPath, target.name));
        openRow.append(openBtn);
        infoEl.append(openRow);
      }
    }
    infoEl.hidden = false;
    return { ref: ref || undefined, net: net || undefined };
  }

  async function onPick2D(hit: { at: number; idx: number; on?: [number, number] } | null): Promise<void> {
    if (!hit) {
      clearProbe();
      return;
    }
    const key = Array.from(activeKeys)[0] || "";
    if (!key) return;
    const gen = watchGen;
    try {
      const res = await api.hub.rpc<{ info?: string }>("viewer.info", { key, at: hit.at, idx: hit.idx });
      if (gen !== watchGen) return;
      const info = typeof res.info === "string" ? res.info : "";
      if (!info) {
        clearProbe();
        return;
      }
      const { ref, net } = renderProbeCard(info);
      const opt = optimizeButtons(key, info, hit.on);
      if (opt) infoEl.append(opt);
      const queries: Array<[string, string]> = [];
      if (ref) queries.push(["ref", ref]);
      if (net) queries.push(["net", net]);
      const allMatches: [number, number][] = [[hit.at, hit.idx]];
      for (const [name, value] of queries) {
        const probe = await api.hub.rpc<{ matches?: [number, number][] }>("viewer.probe", { key, name, value });
        if (gen !== watchGen) return;
        if (Array.isArray(probe.matches)) {
          for (const m of probe.matches) allMatches.push(m);
        }
      }
      plot2d?.setHighlights(allMatches);
    } catch {
      clearProbe();
    }
  }

  // The modes and marks of a phone are a chunk of their own (mark-hand.ts); this is what it asks this page.
  let handMod: typeof import("./mark-hand") | null = null;
  const hand = (view: HandView | Plot2DViewer) => handMod!.markHand(view, api, () => ({ page, threadId, selectedMech, selectedPath, filesInfo, activePlotKey, activeKeys, watchGen, plot2d, solid3d }), clearProbe, setBanner);

  function clearStage(): void {
    activePane?.destroy();
    activePane = null;
    activeTerm?.destroy();
    activeTerm = null;
    kicadEditor?.destroy();
    kicadEditor = null;
    liveFrame = null;
    activePlotKey = "";
    clearTimeout(sceneReload);
    plot2d?.destroy();
    plot2d = null;
    capture?.destroy();
    capture = null;
    studioShown = solidSaid = false;
    solid3d?.destroy();
    solid3d = null;
    scWebEmbed?.destroy();
    scWebEmbed = null;
    scReady = false;
    scSaving = false;
    scInstallBarEl.hidden = true;
    scInstallBarEl.replaceChildren();
    stage.replaceChildren();
    layersOpen = false;
    layersPop.hidden = true;
    infoEl.hidden = true;
    infoEl.replaceChildren();
    setBanner("", false);
    setOverlay("none");
  }

  function activeKicadDocPath(): string {
    const candidate = page === "schematic"
      ? (/\.kicad_sch$/i.test(selectedPath) ? selectedPath : filesInfo.sch)
      : (/\.kicad_pcb$/i.test(selectedPath) ? selectedPath : filesInfo.pcb);
    return kicadDocumentPath(filesInfo.root, candidate || "");
  }

  function mountKicadEditorIfNeeded(): void {
    if (!kicadEditMode || (page !== "board" && page !== "schematic") || !plot2d) return;
    const root = filesInfo.root || "";
    const docPath = activeKicadDocPath();
    if (!root || !docPath) return;
    const gen = watchGen;
    const targetPlot = plot2d;
    kicadEditor?.destroy();
    kicadEditor = null;
    void loadKicadEditorMod().then(({ KicadWebEditor: Ctor, resolveSheetPath, decodeBloodFfiSceneFrame }) => {
      if (gen !== watchGen || !kicadEditMode || plot2d !== targetPlot) return;
      const litOf = (ids?: Set<number>): Array<[number, number]> => {
        const out: Array<[number, number]> = [];
        if (ids?.size) liveFrame?.chunks.forEach((c, at) => {
          for (const idx of new Set(c.pieces.map((p) => p.info))) if (ids.has(idx)) out.push([at, idx]);
        });
        return out;
      };
      kicadEditor?.destroy();
      const phone = phoneHand();
      const editor: KicadWebEditor = new Ctor({
        narrow: phone,
        dockMarkup: bar => targetPlot.dockMarkup(bar),
        hub: api.hub,
        getRoot: () => filesInfo.root || "",
        getPath: () => activeKicadDocPath(),
        getRootPath: () => kicadDocumentPath(filesInfo.root, filesInfo.sch || ""),
        getDocKind: () => (page === "schematic" ? "schematic" : "pcb"),
        onToolChange: (mode) => plot2d?.setToolMode(mode),
        onGridChange: (opts) => plot2d?.setGrid(opts),
        onLayerMasksChange: (masks) => plot2d?.setLayers(masks),
        onRatsnestToggle: (visible) => plot2d?.setRatsnestVisible(visible),
        onHighlightItems: (ids) => plot2d?.setHighlights(litOf(ids)),
        onOverlayChange: (ov) => plot2d?.setOverlay(ov),
        onFocusBoxMm: (b) => plot2d?.zoomToBoxMm(b),
        onFocusWorldMm: (xMm, yMm) => plot2d?.zoomToBoxMm([xMm - 4, yMm - 4, xMm + 4, yMm + 4]),
        onFitView: () => plot2d?.fit(),
        onGhostChange: (ghost) => plot2d?.setGhost(ghost),
        onViolationsChange: (pins) => plot2d?.setViolations(pins),
        onLeasesChange: (leases) => plot2d?.setLeases(leases),
        onOpenSheet: (sheetFile) => {
          openSheet(resolveSheetPath(activeKicadDocPath(), sheetFile));
        },
        onOpen3D: () => {
          openSexy(studioBoard(selectedPath, filesInfo.pcb));
        },
        // a phone has no room for tools that do nothing: without a scene it keeps the plain viewer, with its modes
        onSceneFailed: (why) => {
          if (!phone || !editor.root.hidden || kicadEditor !== editor) return;
          editor.destroy(); kicadEditor = null; kicadEditMode = false;
          if (editAsked) setBanner(why, true);
          renderHeader();
        },
        onSceneReloaded: (_scene, rawFfi) => {
          if (gen !== watchGen || plot2d !== targetPlot || kicadEditor !== editor) return;
          if (editor.root.hidden) { editor.root.hidden = false; targetPlot.setToolMode("select"); }
          if (!rawFfi || typeof rawFfi !== "object") return;
          const payload = rawFfi as BloodFfiScenePayload;
          if (Array.isArray(payload.primitives) && payload.primitives.length > 0) {
            const frame = decodeBloodFfiSceneFrame(payload, `blood:${docPath}`);
            liveFrame = frame;
            plot2d.setFrame(frame);
            plot2d.hand?.setEditor(true);
            editor.root.dataset.live = "1";
            setOverlay("none");
          }
        },
      });
      kicadEditor = editor;
      stage.appendChild(editor.root);
      if (phone) editor.root.hidden = true; else plot2d.setToolMode("select");
      void kicadEditor.loadScene();
    }).catch(e => {
      if (gen === watchGen) setBanner(String(e), true);
    });
  }

  function drainPending(): void {
    const queued = pendingQueue, dropped = overflow;
    clearPending();
    for (const item of queued) {
      if (item.kind === "bin") handleBinary(item.buf);
      else handlePlotNone(item.key, item.none, item.retryable, item.big);
    }
    if (dropped) for (const key of activeKeys) {
      if (/^[015]\|/.test(key)) recoverPlot(key);
    }
  }

  function clearPending(): void {
    pendingQueue = [];
    pendingBytes = 0;
    overflow = false;
  }

  /** SexyRendr asked for from another page: the choice, also for a board whose render was cancelled. */
  function openSexy(pcb: string): void {
    if (pcb) {
      keepBoard3d("sexyrendr");
      studioStopped.delete(`${threadId}|${pcb}`);
    }
    if (api.openStudio && pcb) api.openStudio(pcb);
    else {
      page = "3d";
      void startWatch(false);
    }
  }

  /** The choice of 3D renderer over a board's view, when the hub has one to choose. The regular view stays below and is what shows until
   * SexyRendr has a picture, or when it is cancelled or fails. */
  async function offerStudio(row: HTMLElement, view: HTMLElement, pcb: string, gen: number): Promise<void> {
    const has = await api.hub.rpc<{ phase?: string }>("sexcrandr.pane", { action: "status", quick: true, thread: threadId, pcb }).catch(() => null);
    if (gen !== watchGen || has?.phase !== "ready") return;
    const at = `${threadId}|${pcb}`;
    const button = (id: string, label: string, press: () => void) => {
      const el = document.createElement("button");
      el.type = "button";
      el.className = "bp-v-btn";
      el.textContent = label;
      el.setAttribute("data-testid", "board3d-" + id);
      el.onclick = press;
      return el;
    };
    const say = document.createElement("span");
    say.setAttribute("role", "status");
    const regular = button("regular", t("sexcrandr.regular", "Regular 3D"), () => { keepBoard3d("regular"); drop(); });
    const sexy = button("sexyrendr", "SexyRendr", () => { keepBoard3d("sexyrendr"); if (!capture) void begin(); });
    const cancel = button("cancel", t("common.cancel", "Cancel"), () => {
      if (capture?.cancel()) return;
      studioStopped.add(at);
      drop();
    });
    const retry = button("retry", t("tools.retry", "Retry"), () => { drop(); void begin(); });
    row.className = "bp-board3d-choice";
    row.append(regular, sexy, say, cancel, retry);
    let over: HTMLElement | null = null;
    const state = (text: string, pending = false, failed = false) => {
      for (const [el, on] of [[regular, !over], [sexy, !!over]] as const) {
        el.classList.toggle("is-on", on);
        el.setAttribute("aria-pressed", String(on));
      }
      say.textContent = text;
      cancel.hidden = !pending;
      retry.hidden = !failed;
    };
    const drop = (text = "", failed = false) => {
      capture?.destroy();
      capture = null;
      over?.remove();
      over = null;
      studioShown = false;
      if (solidSaid) { void startWatch(false); return; }
      renderSolidBar();
      state(text, false, failed);
    };
    const begin = async () => {
      studioStopped.delete(at);
      const box = over = document.createElement("div");
      box.className = "bp-board3d-over";
      view.append(box);
      state(t("sexcrandr.phone.render", t("mech.rendering", "Rendering…")), true);
      const mod = await loadKicadEditorMod().catch(e => String(e));
      if (gen !== watchGen || over !== box) return;
      if (typeof mod === "string") { drop(mod, true); return; }
      capture = mod.studio(box, api.hub, threadId, pcb, s => {
        if (gen !== watchGen || over !== box) return;
        if (s.shown !== studioShown) {
          // what the regular view says below is said again when it is back
          if (s.shown) { solidSaid ||= !overlayEl.hidden; setOverlay("none"); }
          studioShown = s.shown;
          box.classList.toggle("is-shown", s.shown);
          renderSolidBar();
        }
        // what a picture on show says it says itself
        state(s.shown && !s.pending ? "" : s.text, s.pending, !s.shown && !s.pending && !!s.text);
      });
      capture.start(() => {
        if (gen === watchGen && over === box) drop(t("sexcrandr.phone.unavailable", "This hub needs SexyRendr, KiCad and the scene preparation tools."), true);
      });
    };
    state("");
    row.hidden = false;
    if (keptBoard3d() === "sexyrendr" && !studioStopped.has(at)) void begin();
  }

  async function startWatch(force: boolean, files?: () => Promise<ViewerFilesReply>): Promise<void> {
    if (!threadId || !page) return;
    const gen = ++watchGen;
    recovering.clear();
    forcedWatch = force;
    let solidP: Promise<{ ok: true; Ctor: typeof Solid3DViewer } | { ok: false; err: unknown }> | null = null;
    const startSolid = () => loadSolid().then(
      (m) => ({ ok: true as const, Ctor: m.Solid3DViewer }),
      (err) => ({ ok: false as const, err }),
    );
    const solidCtor = async () => {
      const res = await (solidP ?? startSolid());
      if (res.ok) return res.Ctor;
      if (gen === watchGen) setOverlay("error", String(res.err), true);
      return null;
    };
    activeKeys.clear();
    heldChunks.clear();
    heldModel.clear();
    watchPending = false;
    clearPending();
    clearStage();
    renderHeader();
    renderSolidBar();
    renderHistoryBar();
    if ((page === "board" || page === "schematic") && threadId) {
      void loadHistoryRefs(threadId);
    }

    if (isNonPlotPane(page)) {
      // Non-plot panes (Files, Diff, Review, Terminal) use their own data/1 RPCs directly.
      void api.hub.rpc("viewer.watch", { thread: threadId, kind: "" }).catch(() => {});
      if (page === "files") {
        filesScope = "";
        activePane = mountFilesPane(
          stage,
          {
            ...api,
            onPageChange(kind, label, file, path) {
              if (gen !== watchGen) return;
              // A tab switch changes the file without starting a new watch.
              // Keep later header refreshes and reconnects on the active tab.
              if (path !== selectedPath) {
                selectedPath = path;
                filesTarget = path ? { path } : undefined;
                renderHeader();
              } else {
                api.onPageChange?.(kind, label, file, path);
              }
            },
          },
          threadId,
          (kind, relPath) => {
            page = kind;
            selectedPath = relPath;
            if (kind === "mech") selectedMech = relPath;
            void startWatch(false);
          },
          filesTarget,
          (label) => { if (filesScope !== label) { filesScope = label; renderHeader(); } }
        );
      } else if (page === "diff") {
        activePane = mountDiffPane(stage, api, threadId);
      } else if (page === "review") {
        activePane = mountReviewPane(stage, api, threadId);
      } else if (page === "system") {
        // read again at each opening: the files may have changed since
        activePane = mountSystemPane(
          stage,
          async () => {
            const vf = await api.hub.rpc<ViewerFilesReply & { systems?: BoardSystem[] }>("viewer.files", { thread: threadId });
            return vf?.systems || [];
          },
          (rel) => {
            page = "board";
            selectedPath = rel;
            void startWatch(false);
          },
          (rel) => {
            page = "mech";
            selectedPath = rel;
            selectedMech = rel;
            void startWatch(false);
          }
        );
      } else if (page === "browser") {
        activePane = mountBrowserPane(stage, api, threadId, header);
      } else if (page === "terminal") {
        setOverlay("loading", "Loading terminal…");
        void loadTerminalChunk().then(
          (mod) => {
            if (gen !== watchGen) return;
            setOverlay("none");
            if (mod?.mountTerminalPane) {
              activeTerm = mod.mountTerminalPane(stage, api, threadId, isLight());
            } else {
              setOverlay("error", "Terminal chunk missing", true);
            }
          },
          (err: unknown) => {
            if (gen !== watchGen) return;
            setOverlay("error", err instanceof Error ? err.message : String(err), true);
          }
        );
      }
      return;
    }

    setOverlay("loading", "Loading…");

    // Start loading solid3d.js before awaiting viewer.files so both travel together.
    if (page === "3d" || page === "mech" || page === "split") {
      solidP = startSolid();
    }
    // (without it, a phone keeps the plain view until the next opening asks again)
    const handP = phoneHand() && page !== "split" ? loadHandMod().catch(() => null) : null;

    // Fetch project viewer metadata once per thread. For board and schematic,
    // viewer.watch does not need filesInfo before starting, so ask for both at once.
    if (!filesInfo.root) {
      const reqThread = threadId;
      if (page === "board" || page === "schematic") {
        void (files?.() ?? api.hub.rpc<ViewerFilesReply>("viewer.files", { thread: reqThread })).then(
          (vf) => {
            if (gen !== watchGen || reqThread !== threadId) return;
            filesInfo = vf || {};
            renderHeader();
            if (page === "schematic") renderSheetStrip();
            if (kicadEditMode && !kicadEditor && plot2d) mountKicadEditorIfNeeded();
          },
          () => { /* board/schematic plot works without filesInfo */ },
        );
      } else {
        try {
          const vf = await api.hub.rpc<ViewerFilesReply>("viewer.files", { thread: reqThread });
          if (gen !== watchGen || reqThread !== threadId) return;
          filesInfo = vf || {};
          renderHeader();
        } catch {}
      }
    }

    handMod = handP && await handP;
    if (gen !== watchGen) return;
    if (page === "gerbers" && filesInfo.hasGerbers === false) {
      setOverlay("empty", "No Gerbers in this project", false);
      return;
    }

    const light = isLight();
    function createSolidViewer(Ctor: typeof Solid3DViewer, container: HTMLElement): Solid3DViewer {
      const viewer = new Ctor(container, {
        onStatus: (msg, streaming) => {
          if (streaming) {
            setOverlay("none");
            setBanner(msg, false);
          } else if (msg) {
            setOverlay("loading", msg);
          } else {
            setOverlay("none");
            setBanner("", false);
          }
        },
        onUserMove: () => void pauseFollowOnUserMove(),
        hand: handMod && hand,
      });
      viewer.setTheme(light);
      return viewer;
    }
    if (page === "mech") {
      try {
        // an agent's viewer_show (selectedPath) names the file; else the one chosen here (this session, then this browser's last
        // for the thread); the hub's catalog answers with the file it shows: that one if listed, else the project's default
        if (selectedPath && isMechFile(selectedPath)) selectedMech = selectedPath;
        const want = selectedMech || keptMech(threadId);
        const ml = await api.hub.rpc<{ parts?: string[]; primary?: string; catalog?: MechCatalog | null }>("mech.list", {
          thread: threadId,
          path: want,
        });
        if (gen !== watchGen) return;
        mechCat = ml.catalog && Array.isArray(ml.catalog.parts) ? ml.catalog : null;
        if (mechCat) {
          mechParts = (mechCat.parts || []).map((p) => p.value);
          selectedMech = mechCat.rel || "";
          if (selectedPath && isMechFile(selectedPath) && !mechParts.includes(selectedPath)) {
            selectedMech = selectedPath;
            mechParts = [selectedPath, ...mechParts];
          }
        } else {
          mechParts = Array.isArray(ml.parts) ? ml.parts : [];
          if (selectedPath && isMechFile(selectedPath)) {
            selectedMech = selectedPath;
            if (!mechParts.includes(selectedPath)) mechParts = [selectedPath, ...mechParts];
          } else if (!selectedMech || !mechParts.includes(selectedMech)) {
            selectedMech = ml.primary || mechParts[0] || "";
          }
        }
        renderHeader();
      } catch (err) {
        if (gen !== watchGen) return;
        if (mechParts.length === 0) {
          setOverlay("error", err instanceof Error ? err.message : String(err), true);
          return;
        }
      }
      if (!selectedMech) {
        setOverlay("empty", t("gpui.rail.no.mech", "No mechanical parts in this project"), false);
        return;
      }
      // a design the hub could not read: its reason (file and line) in the page, never handed to the editor to fail again; the
      // picker and the strip stay usable above it
      if (mechCat && mechCat.role === "broken" && mechCat.rel === selectedMech) {
        showBrokenMech(mechCat);
        return;
      }
      lastGoodMech = selectedMech;
      if (isSolidCraftCad(selectedMech)) {
        try {
          scWebStatus = await api.hub.rpc<SolidCraftWebStatus>("solidcraft.web.status", {});
        } catch {
          scWebStatus = null;
        }
        if (gen !== watchGen) return;
        if (scWebStatus?.installed && mechMode === "solidcraft") {
          void api.hub.rpc("viewer.watch", { thread: threadId, kind: "" }).catch(() => {});
          solidBarEl.hidden = true;
          scInstallBarEl.hidden = true;
          setOverlay("loading", t("solidcraft.web.loading", "Loading SolidCraft Web…"));
          scReady = false;
          scWebEmbed = new SolidCraftWebEmbed(stage, threadId, selectedMech, light, Boolean(scWebStatus.copy) || isImportOnlyStep(selectedMech), {
            onStage: (scStage, detail, done, total) => {
              if (gen !== watchGen || scReady) return;
              const name = detail || basename(selectedMech);
              let text = t("solidcraft.web.loading", "Loading SolidCraft Web…");
              switch (scStage) {
                case "fetch":
                  text = t("solidcraft.web.stage.fetch", "Loading {name}…", { name });
                  break;
                case "engine":
                  text = t("solidcraft.web.stage.engine.for", "Loading the CAD engine for {name}…", { name: basename(selectedMech) });
                  break;
                case "wasm":
                  if (total > 0) {
                    const pct = Math.min(100, Math.max(0, Math.round((done / total) * 100)));
                    text = t("solidcraft.web.stage.wasm.for", "Loading the CAD engine for {name} ({pct}%)…", { name: basename(selectedMech), pct });
                  } else {
                    text = t("solidcraft.web.stage.engine.for", "Loading the CAD engine for {name}…", { name: basename(selectedMech) });
                  }
                  break;
                case "init":
                  text = t("solidcraft.web.stage.init", "Starting SolidCraft…");
                  break;
                case "links":
                  text = t("solidcraft.web.stage.links", "Loading the files {name} links ({done} of {total})…", { name: basename(selectedMech), done, total });
                  break;
                case "open":
                  text = t("solidcraft.web.stage.open", "Opening {name}…", { name });
                  break;
              }
              setOverlay("loading", text);
            },
            onReady: (_, warning) => {
              if (gen !== watchGen) return;
              scReady = true;
              setOverlay("none");
              setBanner(warning, Boolean(warning));
              renderHeader();
            },
            onSaving: () => {
              if (gen !== watchGen) return;
              scSaving = true;
              renderHeader();
            },
            onSaved: (savedPath) => {
              if (gen !== watchGen) return;
              scSaving = false;
              renderHeader();
              setBanner(t("solidcraft.web.saved", "Saved {name}", { name: basename(savedPath) }), false);
            },
            onError: (op, msg) => {
              if (gen !== watchGen) return;
              scSaving = false;
              renderHeader();
              setBanner(msg, true);
              if (op === "boot") setOverlay("error", msg, true);
            },
          }, mechLinks());
          renderHeader();
          return;
        }
      }
      const SolidCtor = await solidCtor();
      if (!SolidCtor || gen !== watchGen) return;
      solid3d = createSolidViewer(SolidCtor, stage);
      renderHeader();
      renderSolidBar();
      renderScInstallBar();
    } else if (page === "3d" || page === "split") {
      let model = stage;
      if (page === "split") {
        const pair = document.createElement("div");
        pair.className = "bp-pcb-split";
        const board = document.createElement("div");
        model = document.createElement("div");
        pair.append(board, model);
        stage.append(pair);
        plot2d = new Plot2DViewer(board, { onPick: hit => void onPick2D(hit) });
        plot2d.setTheme(light);
      }
      const pcb = studioBoard(selectedPath, filesInfo.pcb);
      const choice = pcb && filesInfo.sexcrandr ? document.createElement("div") : null;
      if (choice) {
        const box = document.createElement("div");
        const view = document.createElement("div");
        box.className = "bp-board3d";
        choice.hidden = true;
        box.append(choice, view);
        model.append(box);
        model = view;
      }
      if (choice) void offerStudio(choice, model, pcb, gen);
      const SolidCtor = await solidCtor();
      if (!SolidCtor || gen !== watchGen) return;
      solid3d = createSolidViewer(SolidCtor, model);
      renderSolidBar();
    } else if (page === "board" || page === "schematic" || page === "gerbers") {
      plot2d = new Plot2DViewer(stage, {
        markupKey: () => activePlotKey,
        hand: handMod && hand,
        onMarkup: page==="gerbers" ? undefined : payload=>api.hub.rpc("viewer.redline",{thread:threadId,...payload}),
        onPick: (hit) => {
          if (hit && liveFrame && kicadEditor?.hasScene()) {
            kicadEditor.selectByIndex(hit.idx);
            plot2d?.setHighlights([[hit.at, hit.idx]]);
            return;
          }
          void onPick2D(hit);
        },
        onSheet: (id) => openSheet(id, "", true),
        onUserMove: () => void pauseFollowOnUserMove(),
        onToolPointer: (ev) => kicadEditor?.handleToolPointer(ev),
        onHoverWorldMm: (xMm, yMm) => kicadEditor?.setCursorWorldMm(xMm, yMm),
        onViolationClick: (pin) => {
          plot2d?.zoomToBoxMm([pin.xMm - 4, pin.yMm - 4, pin.xMm + 4, pin.yMm + 4]);
        },
      });
      plot2d.setTheme(light);
      if (page === "board" || page === "schematic") {
        mountKicadEditorIfNeeded();
      }
    } else {
      setOverlay("empty", `${pageLabel(page)} is not available in this viewer`, false);
      return;
    }

    const params: Record<string, unknown> = { thread: threadId, places: true, patch: true }; // equal parts of a 3D model come once (mesh-worker.ts unfold), a changed one as a patch (byte-patch.ts)
    if (force) params.force = true;

    if (page === "mech") {
      params.kind = "3d";
      params.path = selectedMech;
    } else {
      params.kind = page;
      if (page === "split" && viewerBoard(selectedPath)) params.board = selectedPath;
      if (viewerBoard(selectedPath) && page === "3d") params.path = selectedPath;
      if (selectedPath && (page === "board" || page === "schematic")) {
        params.path = selectedPath;
      }
      if (page === "schematic") {
        params.sheets = true;
        if (sheetTreeRoot) params.tree = sheetTreeRoot;
      }
      if (page === "3d" && !force && solid3d) {
        const kept = solid3d.keptToken();
        if (kept) params.kept = kept;
      }
      const plainBoard = page === "3d" && !!studioBoard(selectedPath, filesInfo.pcb);
      const offer = plotOffer(page, plainBoard, force, api.hub.hasFeature("keptChunks"), chunkCache);
      if (offer) params.keptChunks = offer;
    }

    watchPending = true;
    compareKeyPrefix = "";
    compareCommit = "";
    compareFile = "";
    activeCompareSig = "";
    try {
      const res = await api.hub.rpc<{ keys?: string[] }>("viewer.watch", params);
      if (gen !== watchGen) return;
      activeKeys = new Set(Array.isArray(res.keys) ? res.keys : []);
      watchPending = false;
      drainPending();
    } catch (err) {
      if (gen !== watchGen) return;
      watchPending = false;
      activeKeys.clear();
      clearPending();
      const msg = err instanceof Error ? err.message : String(err);
      const permanent = /no gerbers|not in this project|another machine/i.test(msg);
      setOverlay(permanent ? "empty" : "error", msg, !permanent);
    }
  }

  function handlePlotNone(key: string, none: string, retryable: boolean, big = false): void {
    if (watchPending) {
      if (pendingQueue.length < MAX_PENDING_FRAMES) {
        pendingQueue.push({ kind: "none", key, none, retryable, big });
      }
      return;
    }
    if (!activeKeys.has(key)) {
      if (matchesCompareKey(key, compareKeyPrefix, compareCommit, compareFile)) {
        activeKeys.add(key);
        compareKeyPrefix = "";
        compareCommit = "";
        compareFile = "";
      } else {
        return;
      }
    }
    if (big) { setOverlay("error", none, false, true); return; }
    setOverlay(retryable ? "error" : "empty", none || "Nothing to display", retryable);
  }

  /** `model`: a patch that did not fit: the model on show stays while the whole one is asked for. */
  function recoverPlot(key: string, manual = false, model = false): void {
    if (!activeKeys.has(key)) return;
    heldChunks.delete(key);
    if (!model) setOverlay("error", t("gpui.c.plot.badref", "Invalid geometry reference. Retry to reload this view."),
      true, false, () => recoverPlot(key, true));
    if (!manual && recovering.has(key)) return;
    recovering.add(key);
    const gen = watchGen;
    void api.hub.rpc<{ subscribed: boolean }>("viewer.resync", { key }).catch(() => null).then(reply => {
      // An older hub understands only a forced watch.
      if (!reply?.subscribed && gen === watchGen && recovering.has(key) && (manual || !forcedWatch)) {
        void startWatch(true);
      }
    });
  }

  function handleBinary(buf: ArrayBuffer): void {
    if (!page) return;
    if (watchPending) {
      if (pendingQueue.length < MAX_PENDING_FRAMES && pendingBytes + buf.byteLength <= MAX_PENDING_BYTES) {
        pendingQueue.push({ kind: "bin", buf });
        pendingBytes += buf.byteLength;
      } else overflow = true;
      return;
    }
    const bytes = new Uint8Array(buf);
    if (!isPlotFrame(bytes) && !(bytes.length > 2 && bytes[0] >= 0xa0 && bytes[0] <= 0xb9)) return;
    const decoded = decodeCbor(bytes);
    if (!decoded || typeof decoded !== "object" || Array.isArray(decoded) || decoded instanceof Uint8Array) return;
    let map = decoded as Record<string, CborValue>;
    if (map.t !== "plot") return;
    if (typeof map.offline === "boolean" && typeof map.link === "string") {
      if (threadId.startsWith(`${map.link}~`)) {
        if (map.offline) {
          remoteOffline = typeof map.machine === "string" && map.machine ? map.machine : "Remote machine";
          setBanner(`${remoteOffline} offline — showing last frame, reconnecting…`, false);
          renderHistoryBar();
        } else if (remoteOffline) {
          remoteOffline = "";
          setBanner("", false);
          renderHistoryBar();
        }
      }
      return;
    }
    const key = typeof map.key === "string" ? map.key : "";
    if (!key) return;
    if (!activeKeys.has(key)) {
      if (matchesCompareKey(key, compareKeyPrefix, compareCommit, compareFile)) {
        activeKeys.add(key);
        compareKeyPrefix = "";
        compareCommit = "";
        compareFile = "";
      } else {
        return;
      }
    }
    if (remoteOffline) {
      remoteOffline = "";
      setBanner("", false);
      renderHistoryBar();
    }

    if (page === "split" && key.startsWith("1|")) return;
    if (typeof map.none === "string") {
      handlePlotNone(key, map.none, map.retryable === 1 || (map.retryable as unknown) === true, (map.big as unknown) === true);
      return;
    }

    const frame3d = heldModel.take(bytes, map);
    if (!frame3d) { recoverPlot(key, false, true); return; }
    if (frame3d !== bytes) map = decodeCbor(frame3d) as Record<string, CborValue>;
    if (map.mesh instanceof Uint8Array || map.parts) {
      if (!map.part && !map.parts) recovering.delete(key);
      solid3d?.handleFrame(map);
      solid3d?.hand?.shown();
      return;
    }

    if (!Array.isArray(map.cs)) return;
    const prev = heldChunks.get(typeof map.base === "string" && map.base ? map.base : key);
    const frame = decodePlot2DFrame(map, prev?.chunks ?? [], chunkCache, prev?.id);
    if (!frame) { recoverPlot(key); return; }
    recovering.delete(key);
    heldChunks.set(key, { id: typeof map.plotId === "string" ? map.plotId : undefined, chunks: frame.chunks });
    setOverlay("none");
    setBanner(frame.note, frame.warn);

    if (plot2d) {
      // Redline uses the hub's watched plot even when the editor draws a local blood: scene.
      activePlotKey = frame.key;
      if (liveFrame && kicadEditor?.hasScene() && !key.includes("|diff\n")) {
        // The design changed (an agent, another machine): show it through the live scene, whose items
        // the editor acts on, instead of a plot that numbers them otherwise.
        clearTimeout(sceneReload);
        sceneReload = window.setTimeout(() => void kicadEditor?.loadScene(), 150);
        return;
      }
      liveFrame = null;
      plot2d.setFrame(frame);
      syncPlotSheetHits();
      const present = plot2d.presentMask();
      if (present !== layerPresent && isLayerPage(page)) {
        layerPresent = present;
        void syncLayers("", "");
      }
    }
  }

  const unsubBinary = api.hub.onBinary(handleBinary);
  const unsubFrame = api.hub.onFrame((f) => {
    if (f.t === "hello") {
      sheetHierarchy.resetGenerations();
      if (page === "schematic" && threadId) void startWatch(false);
      return;
    }
    if (f.t === "plot" && typeof f.offline === "boolean" && typeof f.link === "string") {
      if (threadId.startsWith(`${f.link}~`)) {
        if (f.offline) {
          remoteOffline = typeof f.machine === "string" && f.machine ? f.machine : "Remote machine";
          setBanner(`${remoteOffline} offline — showing last frame, reconnecting…`, false);
          renderHistoryBar();
        } else if (remoteOffline) {
          remoteOffline = "";
          setBanner("", false);
          renderHistoryBar();
        }
      }
      return;
    }
    if (f.t === "sheets") {
      const slot = typeof f.slot === "string" ? f.slot : "";
      const root = typeof f.root === "string" ? f.root : "";
      const gen = typeof f.gen === "string" || typeof f.gen === "number" ? f.gen : 0;
      const rows = typeof f.rows === "string" ? f.rows : "";
      const boxes = typeof f.boxes === "string" ? f.boxes : "";
      const refs = typeof f.refs === "string" ? f.refs : "";
      if (sheetHierarchy.receive(slot, root, gen, rows, boxes, refs)) {
        syncPlotSheetHits();
        if (page === "schematic") {
          renderHeader();
          if (sheetsOpen) renderSheetsPopover();
        }
      }
      return;
    }
    if (f.t === "plot" && typeof f.none === "string" && typeof f.key === "string") {
      handlePlotNone(f.key, f.none, f.retryable === true);
    }
  });
  const unsubLocale = onLocaleChange(() => {
    if (page) renderHeader();
  });
  const onKeyDown = (ev: KeyboardEvent): void => {
    if (isImeEvent(ev)) return;
    if (ev.key === "Escape" && page && !infoEl.hidden) {
      clearProbe();
    }
  };
  window.addEventListener("keydown", onKeyDown);

  return {
    open(kind: string, nextThread: string, target?: { path?: string; line?: number; files?: () => Promise<ViewerFilesReply> }) {
      // the thread opened again, as after each reconnect: the terminal looks after its own line, and anew it would lose the chosen shell and take the focus
      if (kind === "terminal" && page === kind && nextThread === threadId && activeTerm) return;
      if (nextThread !== threadId) {
        threadId = nextThread;
        if (remoteOffline) {
          remoteOffline = "";
          setBanner("", false);
        }
        filesInfo = {};
        sheetHierarchy.resetGenerations();
        sheetInstance = undefined;
        sheetNames = [];
        sheetTreeRoot = "";
        sheetsOpen = false;
        sheetsPop.hidden = true;
        sheetStripEl.hidden = true;
        mechParts = [];
        selectedMech = "";
        mechCat = null;
        heldChunks.clear();
    heldModel.clear();
        followOn = false;
        followPaused = false;
        followSeq = 0;
        layerOwn = 0;
        layerFocus = "";
        layerPresent = 0;
        lastLayers = null;
        if (api.hub.hasFeature("follow")) {
          void api.hub
            .rpc<{ on?: boolean; paused?: boolean; seq?: number }>("viewer.follow", { thread: nextThread })
            .then((f) => {
              if (nextThread !== threadId) return;
              followOn = !!f.on;
              followPaused = !!f.paused;
              followSeq = Number(f.seq) || 0;
              if (page) renderHeader();
            })
            .catch(() => {});
        }
      }
      if (kind !== page) {
        stopHistoryPlay();
        history.goLive();
        layerOwn = 0;
        layerFocus = "";
        layerPresent = 0;
        lastLayers = null;
        sheetInstance = undefined;
        sheetNames = [];
        sheetTreeRoot = "";
        sheetsOpen = false;
        sheetsPop.hidden = true;
        sheetStripEl.hidden = true;
      }
      // Rule (3): switching pages sends the destination page's viewer.watch directly (no separate stop first).
      const nextPath = target?.path ?? "";
      if (kind === "schematic" && nextPath !== selectedPath) {
        sheetInstance = undefined;
        sheetNames = [];
        sheetTreeRoot = "";
        sheetsOpen = false;
        sheetsPop.hidden = true;
      }
      page = kind;
      selectedPath = nextPath;
      filesTarget = kind === "files" && target?.path ? { path: target.path, line: target.line } : undefined;
      if (kind === "mech" && selectedPath) selectedMech = selectedPath;
      void startWatch(false, target?.files);
    },
    reconcileHas(has: RailHas) {
      if (page && !pageHasBacking(page, has)) {
        api.closeViewer();
      }
    },
    refreshHeader() {
      if (page) renderHeader();
    },
    page: () => page,
    close() {
      watchGen++;
      watchPending = false;
      stopHistoryPlay();
      stopScInstallPoll();
      compareMenuOpen = false;
      compareKeyPrefix = "";
      compareCommit = "";
      compareFile = "";
      activeCompareSig = "";
      history.goLive();
      solidBarEl.hidden = true;
      scInstallBarEl.hidden = true;
      historyBarEl.hidden = true;
      sheetStripEl.hidden = true;
      sheetsOpen = false;
      sheetsPop.hidden = true;
      sheetInstance = undefined;
      sheetNames = [];
      sheetTreeRoot = "";
      sheetHierarchy.resetGenerations();
      clearPending();
      if (threadId) {
        void api.hub.rpc("viewer.watch", { thread: threadId, kind: "" }).catch(() => {});
      }
      page = "";
      selectedPath = "";
      filesTarget = undefined;
      activeKeys.clear();
      clearStage();
      // Keep listeners alive for subsequent opens; app.ts keeps the mounted controller for the session.
      void unsubBinary;
      void unsubFrame;
      void unsubLocale;
      void themeObs;
    },
  };
}
