// EDA icons for the KiCad toolbars, layer drawer and inspector. One 16 unit grid,
// one stroke weight, currentColor: a button's own colour states apply to its icon.

const SVG_NS = "http://www.w3.org/2000/svg";

const dot = (x: number, y: number, r: number) =>
  `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0z`;

// `s` is stroked, `f` is filled.
interface Glyph { s?: string; f?: string }

const ICONS = {
  // Tools
  select: { s: "M4 2.5l8.5 5.2-3.9.9-2 3.6z" },
  move: { s: "M8 2v12M2 8h12M6 4l2-2 2 2M6 12l2 2 2-2M4 6L2 8l2 2M12 6l2 2-2 2" },
  drag: { s: "M2 12h3l3-6h2" + dot(12, 6, 1.8), f: dot(2.5, 12, 1.2) },
  "rotate-cw": { s: "M12.7 6A5 5 0 1 0 13 9M13 2.5V6H9.5" },
  rotate: { s: "M3.3 6A5 5 0 1 1 3 9M3 2.5V6h3.5" },
  flip: { s: "M8 2v12M6 4.5L2 11.5h4z", f: "M10 4.5l4 7h-4z" },
  mirror: { s: "M2 8h12M4.5 6L11.5 2v4zM4.5 10l7 4v-4z" },
  delete: { s: "M3 4.5h10M6 4.5V2.5h4v2M4.5 4.5l.6 9h5.8l.6-9M6.8 7v4M9.2 7v4" },
  duplicate: { s: "M5.5 5.5h8v8h-8zM10.5 5.5v-3h-8v8h3" },
  undo: { s: "M5.5 3L2.5 6l3 3M2.5 6H10a3.5 3.5 0 0 1 0 7H6" },
  redo: { s: "M10.5 3l3 3-3 3M13.5 6H6a3.5 3.5 0 0 0 0 7h4" },
  save: { s: "M2.5 2.5h8.5l2.5 2.5v8.5h-11zM5 2.5v3.5h5V2.5M4.5 13.5V9h7v4.5" },
  measure: { s: "M2 11l9-9 3 3-9 9zM5 8l1.5 1.5M7 6l1 1M9 4l1.5 1.5" },
  // Schematic
  symbol: { s: "M5 3l7 5-7 5zM1.5 6H5M1.5 10H5M12 8h2.5" },
  power: { s: "M8 13V6M4 6h8M5.5 6L8 2.5 10.5 6" },
  wire: { s: "M3.7 12H8V4h4.3", f: dot(2.8, 12, 1.3) + dot(13.2, 4, 1.3) },
  bus: { s: "M2 12h5V4h7M2 14.2h7.2V6.2H14" },
  junction: { s: "M2 8h12M8 8v6", f: dot(8, 8, 2.2) },
  "no-connect": { s: "M1.5 8H5M5 4l8 8M13 4l-8 8" },
  label: { s: "M2 5h8l4 3-4 3H2zM5 8h3.5" },
  "global-label": { s: "M4.5 4.5h7L15 8l-3.5 3.5h-7L1 8z" },
  "hier-label": { s: "M2 5h6l5 3-5 3H2zM15 3v10" },
  sheet: { s: "M2.5 3h11v10h-11zM2.5 6h11M2.5 9.5H5" },
  "sheet-tree": { s: "M2 2.5h5v3H2zM9 7h5v3H9zM9 11.5h5v2.5H9zM4.5 5.5V13H9M4.5 8.5H9" },
  text: { s: "M3 5V3h10v2M8 3v10M6 13h4" },
  // Board
  track: { s: "M3.9 11.1L8 7h4", f: dot(2.8, 12.2, 1.8) + dot(13, 7, 1.8) },
  via: { s: dot(8, 8, 5.5) + dot(8, 8, 2.2) },
  "diff-pair": { s: "M1.5 10.5H5l4-6h5.5M1.5 13.5h5.1l4-6h3.9" },
  tune: { s: "M1.5 8H4V4h2.5v8H9V4h2.5v4h3" },
  footprint: { s: "M5 2.5h6v11H5zM2 4.5h3M2 8h3M2 11.5h3M11 4.5h3M11 8h3M11 11.5h3" },
  zone: { s: "M2.5 5L8 2.5 13.5 5v6.5L7 13.5l-4.5-3zM5 10.5l5.5-5.5M8 11.5l4-4" },
  refill: { s: "M8 2.5s4 4.3 4 7a4 4 0 0 1-8 0c0-2.7 4-7 4-7zM4.2 9.5h7.6" },
  keepout: { s: dot(8, 8, 5.5) + "M4.1 4.1l7.8 7.8" },
  graphic: { s: "M2.5 13.5l2-5 6.5-6 2.5 2.5-6 6.5zM9.5 4L12 6.5" },
  ratsnest: { s: "M4 11.5L12 4.5M4 4.5l2 1.8M10 9.8l2 1.7", f: dot(3, 12.3, 1.4) + dot(13, 3.7, 1.4) + dot(3, 3.7, 1.4) + dot(13, 12.3, 1.4) },
  net: { s: "M3.7 8h3M8.9 6.9l2.6-2.8M8.9 9.1l2.6 2.8" + dot(8, 8, 1.4), f: dot(2.7, 8, 1.2) + dot(12.3, 3.3, 1.2) + dot(12.3, 12.7, 1.2) },
  "cross-probe": { s: dot(8, 8, 4) + "M8 1.5v4M8 10.5v4M1.5 8h4M10.5 8h4" },
  drc: { s: "M2.5 2.5h8v11h-8zM5 6h3M5 9h2M8.5 10.5l2 2L14.5 8" },
  erc: { s: "M9 1.5L3.5 9H8l-1 5.5L12.5 7H8z" },
  // Panels and view
  layers: { s: "M8 2l6 3-6 3-6-3zM2 8l6 3 6-3M2 11l6 3 6-3" },
  properties: { s: "M2 4h6M12 4h2M2 8h2M8 8h6M2 12h7M13 12h1" + dot(10, 4, 1.6) + dot(6, 8, 1.6) + dot(11, 12, 1.6) },
  bom: { s: "M2.5 2.5h11v11h-11zM2.5 6h11M2.5 9.7h11M6 2.5v11" },
  visible: { s: "M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z" + dot(8, 8, 2) },
  hidden: { s: "M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8zM3 13L13 3" },
  lock: { s: "M3.5 7h9v6.5h-9zM5.5 7V5a2.5 2.5 0 0 1 5 0v2" },
  unlock: { s: "M3.5 7h9v6.5h-9zM5.5 7V5a2.5 2.5 0 0 1 4.8-1" },
  search: { s: dot(7, 7, 4.2) + "M10.2 10.2l3.8 3.8" },
  filter: { s: "M2 3h12L9.5 8.5V13l-3-1.5v-3z" },
  fit: { s: "M2.5 5.5v-3h3M10.5 2.5h3v3M13.5 10.5v3h-3M5.5 13.5h-3v-3M6 6h4v4H6z" },
  "zoom-in": { s: dot(7, 7, 4.2) + "M10.2 10.2l3.8 3.8M7 5v4M5 7h4" },
  "zoom-out": { s: dot(7, 7, 4.2) + "M10.2 10.2l3.8 3.8M5 7h4" },
  grid: { s: "M2.5 2.5h11v11h-11zM6.2 2.5v11M9.8 2.5v11M2.5 6.2h11M2.5 9.8h11" },
  refresh: { s: "M13.2 6.5A5.5 5.5 0 0 0 3.5 5M2.8 9.5A5.5 5.5 0 0 0 12.5 11M3.3 2v3.2h3.2M12.7 14v-3.2H9.5" },
  "3d": { s: "M8 1.8l5.5 3v6.4L8 14.2l-5.5-3V4.8zM2.5 4.8L8 8l5.5-3.2M8 8v6.2" },
  ortho: { s: "M2.5 5.5h8v8h-8zM5.5 5.5v-3h8v8h-3" },
  perspective: { s: "M2 3l12 2.5v5L2 13zM8 4.2v7.6M2 8h12" },
  copy: { s: "M5.5 5.5h8v8h-8zM3.5 10.5h-1v-8h8v1" },
  download: { s: "M8 2v8M5 7.2l3 3 3-3M2.5 13.5h11" },
  more: { f: dot(3.5, 8, 1.3) + dot(8, 8, 1.3) + dot(12.5, 8, 1.3) },
  // States and people
  warning: { s: "M8 2.2l6 11H2zM8 6.5v3", f: dot(8, 11.3, 0.8) },
  error: { s: dot(8, 8, 5.7) + "M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4" },
  check: { s: "M2.5 8.5L6 12l7.5-8" },
  agent: { s: "M3 5.5h10v7H3zM8 5.5V3M1.5 8v2.5M14.5 8v2.5", f: dot(8, 2.4, 1) + dot(6, 9, 1) + dot(10, 9, 1) },
  takeover: { s: "M5 8V4a1 1 0 0 1 2 0v3-4.2a1 1 0 0 1 2 0V7 4a1 1 0 0 1 2 0v5.5a4.5 4.5 0 0 1-4.5 4.5C4 14 3.2 11 2.5 9.2 2.2 8 3.7 7.3 5 9.5" },
} satisfies Record<string, Glyph>;

export type KicadIconName = keyof typeof ICONS;
export const KICAD_ICON_NAMES = Object.keys(ICONS) as KicadIconName[];

/** Path data for a caller that draws its own svg (and for tests). */
export function kicadGlyph(name: KicadIconName): Glyph {
  return ICONS[name];
}

function svgEl<K extends "svg" | "path">(tag: K, attrs: Record<string, string | number | boolean>): SVGElementTagNameMap[K] {
  const el = document.createElementNS(SVG_NS, tag);
  for (const k in attrs) el.setAttribute(k, String(attrs[k]));
  return el;
}

/** Decorative unless `label` is given; a button's own text or aria-label names it otherwise. */
export function kicadIcon(name: KicadIconName, label?: string, size = 16): SVGSVGElement {
  const svg = svgEl("svg", {
    viewBox: "0 0 16 16", width: size, height: size, class: "kicad-icon", focusable: false,
    ...(label ? { role: "img", "aria-label": label } : { "aria-hidden": true }),
  });
  const glyph: Glyph = ICONS[name];
  if (glyph.s) {
    svg.append(svgEl("path", {
      d: glyph.s, fill: "none", stroke: "currentColor", "stroke-width": 1.3, "stroke-linecap": "round", "stroke-linejoin": "round",
    }));
  }
  if (glyph.f) svg.append(svgEl("path", { d: glyph.f, fill: "currentColor" }));
  return svg;
}

/** A button's icon and its words. */
export function kicadLabel(el: HTMLElement, name: KicadIconName, text: string, size = 13): void {
  el.append(kicadIcon(name, undefined, size), " " + text);
}
