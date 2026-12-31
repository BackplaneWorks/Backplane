// The System page on the web: a project's multi-board systems as a list (host kicad/system.rs, `viewer.files`' `systems`). The hub decides what
// is missing, what lies outside the project's folder and what can be opened. The schematic is drawn here from its blocks and connections, laid
// out as the editor does (kicad-blood multiboard_view/layout.rs); the 3D assembly opens on the Mech page.
import { t, trs } from "../i18n";
import type { PaneHandle } from "./panes";

export interface SystemBoard {
  title: string;
  path: string;
  /** Its path from the project's folder; "" when it cannot be opened from here. */
  rel?: string;
  placed?: number;
  missing?: boolean;
  outside?: boolean;
}
export interface SystemBlock { id: string; title: string; at: [number, number]; size: [number, number]; entries: { ref: string; value: string; pins: number }[] }
export interface SystemLink { id: string; label: string; kind: string; from: [string, string]; to: [string, string]; pins: [string, string, string][] }
export interface BoardSystem {
  /** The assembly's path from the project's folder; "" when it cannot be opened from here. */
  asm_rel?: string;
  blocks?: SystemBlock[];
  links?: SystemLink[];
  title: string;
  sch: string;
  asm: string;
  asm_missing?: boolean;
  unread?: { file: string; why: string }[];
  boards?: SystemBoard[];
}

/** What is wrong with a system, a line each: files that cannot be read, an assembly that is not there. The boards say it in their own rows. */
export function systemTroubles(s: BoardSystem): string[] {
  const out = (s.unread || []).map((u) => {
    const why = u.why === "cut" ? t("gpui.c.system.cut", "the file is not complete")
      : u.why === "other" ? t("gpui.c.system.other", "it is not a multi-board file KiCad can read")
      : t("gpui.c.system.closed", "it cannot be opened");
    return t("gpui.c.system.unread", "{file} could not be read: {why}", { file: u.file, why });
  });
  if (s.asm_missing) out.push(t("gpui.c.system.asm.missing", "The 3D assembly is missing: {file}", { file: s.asm }));
  return out;
}

/** What a board's row says at its end, and whether a press opens it. */
export function boardState(b: SystemBoard): { text: string; opens: boolean } {
  if (b.missing) return { text: t("gpui.c.system.missing", "Missing"), opens: false };
  if (b.outside) return { text: t("gpui.c.system.outside", "Outside this project's folder"), opens: false };
  return { text: "", opens: !!b.rel };
}

// The editor's own measures (kicad-blood multiboard_view/layout.rs), in millimetres on the sheet.
const TITLE = 12.5, ROW = 11.5, FIRST = 22, STEP = 15, COLUMN = 20, BESIDE = 48;

/** A block's height: its connectors need room below the title. */
export const blockHeight = (b: SystemBlock): number => Math.max(b.size[1], 24 + STEP * b.entries.length);
const portAt = (b: SystemBlock, entry: number, right: boolean): [number, number] => [right ? b.at[0] + b.size[0] : b.at[0], b.at[1] + FIRST + STEP * entry];

interface End { block: number; entry: number; right: boolean }
/** Which connectors a connection joins and the side it leaves each on: towards the other board, or to the right within a column. */
export function linkEnds(s: BoardSystem, l: SystemLink): { from: End; to: End; column: boolean } | null {
  const blocks = s.blocks || [];
  const find = ([id, ref]: [string, string]) => {
    const block = blocks.findIndex((b) => b.id === id);
    const entry = block < 0 ? -1 : blocks[block].entries.findIndex((e) => e.ref === ref);
    return entry < 0 ? null : { block, entry };
  };
  const a = find(l.from), z = find(l.to);
  if (!a || !z) return null;
  const x = blocks[a.block].at[0], y = blocks[z.block].at[0];
  const column = Math.abs(x - y) < COLUMN;
  const right = column || x <= y;
  return { from: { ...a, right }, to: { ...z, right: column || !right }, column };
}

/** Count only earlier connections with two known ends and the same routing direction. */
function routes(s: BoardSystem) {
  const blocks = s.blocks || [];
  let along = 0, across = 0;
  return (s.links || []).map((link) => {
    const e = linkEnds(s, link);
    if (!e) return null;
    const a = portAt(blocks[e.from.block], e.from.entry, e.from.right), z = portAt(blocks[e.to.block], e.to.entry, e.to.right);
    const before = e.column ? along++ : across++;
    // the editor keeps these gaps in pixels; here they are what they come to at its usual zoom (3.8 pixels a millimetre)
    const mid = e.column ? Math.max(a[0], z[0]) + 9.5 + 3.2 * before : (a[0] + z[0]) / 2 + (before - 1) * 3.2;
    const points: [number, number][] = [a, [mid, a[1]], [mid, z[1]], z];
    return { points, column: e.column };
  });
}

export function linkPath(s: BoardSystem, index: number): [number, number][] | null {
  return routes(s)[index]?.points ?? null;
}

const svg = (tag: string, attrs: Record<string, string | number>, text?: string): SVGElement => {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  if (text !== undefined) el.textContent = text;
  return el;
};

/** The multi-board schematic as a picture: a block for each board, its connectors in rows, the connections between them. */
export function drawSystem(s: BoardSystem): SVGElement | null {
  const blocks = s.blocks || [], links = s.links || [];
  if (!blocks.length) return null;
  const paths = routes(s);
  const beside = paths.some((p) => p?.column) ? BESIDE : 0;
  const x0 = Math.min(...blocks.map((b) => b.at[0])) - 6, y0 = Math.min(...blocks.map((b) => b.at[1])) - 6;
  let x1 = Math.max(...blocks.map((b) => b.at[0] + b.size[0])) + 6 + beside;
  const y1 = Math.max(...blocks.map((b) => b.at[1] + blockHeight(b))) + 6;
  for (const p of paths) {
    if (p) x1 = Math.max(x1, p.points[1][0] + (p.column ? BESIDE - 10 : 6));
  }
  const root = svg("svg", { class: "bp-system-draw", viewBox: `${x0} ${y0} ${x1 - x0} ${y1 - y0}`, role: "img", "aria-label": s.title });
  const clip = (text: string, mm: number, size: number) => { const n = Math.max(1, Math.floor(mm / (size * 0.56))); return text.length > n ? text.slice(0, n - 1) + "…" : text; };
  for (const b of blocks) {
    const [x, y] = b.at, w = b.size[0];
    const g = svg("g", {});
    g.append(svg("title", {}, b.title), svg("rect", { class: "bp-system-block", x, y, width: w, height: blockHeight(b), rx: 1 }));
    g.append(svg("line", { class: "bp-system-rule", x1: x, x2: x + w, y1: y + TITLE, y2: y + TITLE }));
    g.append(svg("text", { class: "bp-system-block-title", x: x + 3, y: y + 7.6 }, clip(b.title, w - 6, 3.8)));
    b.entries.forEach((e, i) => {
      const mid = portAt(b, i, false)[1];
      const row = svg("g", {});
      row.append(svg("title", {}, [e.ref, e.value].filter(Boolean).join("  ")));
      row.append(svg("rect", { class: "bp-system-row", x: x + 3, y: mid - ROW / 2, width: Math.max(1, w - 6), height: ROW }));
      row.append(svg("text", { x: x + 5, y: mid - 1 }, clip(`${e.ref} (${e.pins}P)`, w - 10, 3.2)), svg("text", { class: "bp-system-dim", x: x + 5, y: mid + 3.6 }, clip(e.value, w - 10, 3.2)));
      g.append(row);
    });
    root.append(g);
  }
  links.forEach((l, i) => {
    const route = paths[i];
    if (!route) return;
    const { points: at, column } = route;
    const g = svg("g", { class: "bp-system-link" });
    g.append(svg("title", {}, [l.label || l.id, ...l.pins.map(([from, to, net]) => `${from} → ${to}${net ? `  ${net}` : ""}`)].join("\n")));
    g.append(svg("polyline", { points: at.map((p) => p.join(",")).join(" ") }));
    const room = column ? BESIDE - 14 : Math.abs(at[0][0] - at[3][0]) - 4;
    if (room > 8) g.append(svg("text", column ? { x: at[1][0] + 2, y: (at[1][1] + at[2][1]) / 2 + 1 } : { x: (at[0][0] + at[3][0]) / 2, y: Math.min(at[0][1], at[3][1]) - 2, "text-anchor": "middle" }, clip(l.label || l.id, room, 3.2)));
    root.append(g);
    for (const [x, y] of [at[0], at[3]]) root.append(svg("circle", { class: "bp-system-port", cx: x, cy: y, r: 1.3 }));
  });
  return root;
}

const line = (cls: string, text: string): HTMLElement => {
  const el = document.createElement("div");
  el.className = cls;
  el.textContent = text;
  return el;
};

export function mountSystemPane(stage: HTMLElement, load: () => Promise<BoardSystem[]>, openBoard: (rel: string) => void, openAssembly: (rel: string) => void): PaneHandle {
  const root = document.createElement("div");
  root.className = "bp-system";
  root.setAttribute("data-testid", "viewer-system");
  root.append(line("bp-system-note", trs("Loading…")));
  stage.append(root);
  let gone = false;
  load().then((all) => {
    if (gone) return;
    root.replaceChildren();
    if (!all.length) {
      root.append(line("bp-system-note", t("hub.view.system.none", "No multi-board system in this project")));
      return;
    }
    for (const s of all) {
      const box = document.createElement("section");
      box.append(line("bp-system-title", s.title), line("bp-system-path", [s.sch, s.asm].filter(Boolean).join(" · ")));
      if (s.asm_rel) {
        const open = document.createElement("button");
        open.type = "button";
        open.className = "bp-system-asm";
        open.textContent = t("gpui.c.system.assembly", "3D assembly");
        open.addEventListener("click", () => openAssembly(s.asm_rel!));
        box.append(open);
      }
      const picture = drawSystem(s);
      if (picture) box.append(picture);
      for (const w of systemTroubles(s)) box.append(line("bp-system-warn", w));
      if (!(s.boards || []).length && !(s.unread || []).length) box.append(line("bp-system-note", t("gpui.c.system.no.boards", "This system has no boards yet")));
      for (const b of s.boards || []) {
        const state = boardState(b);
        const row = document.createElement("button");
        row.type = "button";
        row.className = "bp-system-board" + (b.missing ? " is-missing" : "");
        row.disabled = !state.opens;
        const name = document.createElement("span");
        name.className = "bp-system-name";
        name.append(line("", (b.placed || 0) > 1 ? `${b.title} ×${b.placed}` : b.title), line("bp-system-path", b.path));
        row.append(name, line("bp-system-state", state.text));
        if (state.opens) row.addEventListener("click", () => openBoard(b.rel!));
        box.append(row);
      }
      root.append(box);
    }
  }, (err: unknown) => {
    if (!gone) root.replaceChildren(line("bp-system-warn", err instanceof Error ? err.message : String(err)));
  });
  return { destroy() { gone = true; root.remove(); } };
}
