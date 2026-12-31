// The Mech page's file picker and the strip under its header: the hub's catalog (host solidcraft/catalog.rs, `mech.list`'s
// `catalog`, the same picture GPUI gets as `viewer.mech`) drawn as it is. The hub decides what each file is, the order, the groups,
// which are folded and the file on show; this file only lays them out (the row logic is pure and tested: web/test/mech-picker.test.ts).
import { t, trs } from "../i18n";
import { isImeEvent } from "../dom";
import { GLYPH_PATHS } from "../sidebar";

export interface MechRef {
  value: string;
  label: string;
  role?: string;
  kind?: string;
  icon?: string;
  state?: string;
  uses?: number;
  /** A link: the file as the design names it, and the file it is in the project (an export, when `value` is its design). */
  written?: string;
  file?: string;
}
export interface MechFile {
  value: string;
  label: string;
  dir?: string;
  role?: string;
  kind?: string;
  icon?: string;
  group?: string;
  note?: string;
  error?: string;
  on?: boolean;
  folded?: boolean;
}
export interface MechCatalog {
  parts?: MechFile[];
  rel?: string;
  name?: string;
  role?: string;
  kind?: string;
  icon?: string;
  info?: string;
  err?: string;
  say?: string;
  note?: string;
  summary?: string;
  single?: boolean;
  trail?: MechRef[];
  links?: MechRef[];
  usedBy?: MechRef[];
}

export type PickRow =
  | { t: "head"; label: string; count: number; shut: boolean; foldable: boolean }
  | { t: "item"; file: MechFile }
  | { t: "more"; n: number };

/** The most files a group lists before "type to find the rest" (as GPUI's PICK_GROUP_MAX). */
export const PICK_GROUP_MAX = 120;

/** The picker's rows in the hub's order: each group under its heading; a folded group (exports, build outputs) shows its heading (and
 * how many it holds or match) only until opened, unless it holds the file on show. As GPUI's `pick_rows` (native/gpui/src/screens/viewer.rs). */
export function pickRows(parts: MechFile[], query: string, opened: ReadonlySet<string>): PickRow[] {
  const q = query.trim().toLowerCase();
  const hit = parts.filter(
    (p) => !q || p.value.toLowerCase().includes(q) || p.label.toLowerCase().includes(q) || (p.kind || "").toLowerCase() === q
  );
  const out: PickRow[] = [];
  let i = 0;
  while (i < hit.length) {
    const g = hit[i].group || "";
    let j = i;
    while (j < hit.length && (hit[j].group || "") === g) j++;
    // exports and build outputs stay folded under their heading (with how many match) while a search is typed too: the designs lead
    const foldable = Boolean(hit[i].folded);
    const shut = foldable && !opened.has(g) && !hit.slice(i, j).some((p) => p.on);
    if (g) out.push({ t: "head", label: g, count: j - i, shut, foldable });
    if (!shut) {
      for (const f of hit.slice(i, Math.min(j, i + PICK_GROUP_MAX))) out.push({ t: "item", file: f });
      if (j - i > PICK_GROUP_MAX) out.push({ t: "more", n: j - i - PICK_GROUP_MAX });
    }
    i = j;
  }
  return out;
}

/** The folder most files are in ("mech"): a row says its folder only when it is another one. */
export function commonDir(parts: MechFile[]): string {
  const n = new Map<string, number>();
  for (const p of parts) n.set(p.dir || "", (n.get(p.dir || "") || 0) + 1);
  let best = "";
  let most = 0;
  for (const [d, c] of n) if (c > most) [best, most] = [d, c];
  return best;
}

/** A path cut in its middle to `max` characters, keeping the file's name whole (as GPUI's `middle`). */
export function middle(path: string, max: number): string {
  const chars = Array.from(path);
  if (chars.length <= max || max < 8) return path;
  const file = path.split("/").pop() || "";
  const keepEnd = Math.max(Math.floor(max / 2), Math.min(max - 4, Array.from(file).length + 1));
  return chars.slice(0, max - keepEnd - 1).join("") + "…" + chars.slice(chars.length - keepEnd).join("");
}

const EXTRA_PATHS: Record<string, string[]> = {
  "file-stack": [
    "M10 3h10a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H10a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z",
    "M6 7v11a1 1 0 0 0 1 1h10",
    "M3 11v10a1 1 0 0 0 1 1h9",
  ],
  file: ["M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z", "M14 2v4a2 2 0 0 0 2 2h4"],
  wrench: [
    "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z",
  ],
  "chevron-right": ["M9 18l6-6-6-6"],
  "chevron-down": ["M6 9l6 6 6-6"],
  link: ["M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71", "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"],
};
const SVG_NS = "http://www.w3.org/2000/svg";
/** A Lucide icon by the hub's name (the desktop's assets/icons.json), `box` when unknown. */
export function mechIcon(name: string | undefined, size = 14, cls = ""): SVGSVGElement {
  const paths = EXTRA_PATHS[name || ""] || GLYPH_PATHS[name || ""] || GLYPH_PATHS.box;
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  if (cls) svg.setAttribute("class", cls);
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}
/** A kind in words as a small mono tag ("ASSEMBLY"): what a file is is never said by colour alone. */
function kindTag(kind: string, warn = false): HTMLElement {
  return el("span", "bp-mech-kind" + (warn ? " is-warn" : ""), trs(kind).toUpperCase());
}

export interface MechPickerState {
  open: boolean;
  query: string;
  opened: Set<string>;
  refsOpen: boolean;
}
export function newMechPickerState(): MechPickerState {
  return { open: false, query: "", opened: new Set(), refsOpen: false };
}

/** The header's picker: the file on show (icon, name, kind) as a button that opens a searchable, grouped list. None for one file. */
export function renderMechPicker(cat: MechCatalog, st: MechPickerState, pick: (value: string) => void, redraw: () => void): HTMLElement | null {
  const parts = cat.parts || [];
  const cur = parts.find((p) => p.on);
  const wrap = el("div", "bp-mech-picker");
  const btn = el("button", "bp-v-btn bp-mech-current" + (st.open ? " is-on" : ""));
  btn.type = "button";
  btn.dataset.testid = "mech-picker";
  btn.setAttribute("aria-haspopup", "listbox");
  btn.setAttribute("aria-expanded", st.open ? "true" : "false");
  btn.title = cat.rel || "";
  btn.append(mechIcon(cur?.icon || cat.icon, 13), el("span", "bp-mech-current-name", cat.name || cur?.label || ""));
  if (cat.kind) btn.append(kindTag(cat.kind, cat.role === "broken"));
  if (parts.length <= 1) {
    btn.disabled = true;
    btn.classList.add("is-single");
    wrap.append(btn);
    return wrap;
  }
  btn.append(mechIcon("chevron-down", 12, "bp-mech-chev"));
  btn.addEventListener("click", () => {
    st.open = !st.open;
    st.refsOpen = false;
    redraw();
  });
  wrap.append(btn);
  if (!st.open) return wrap;

  const pop = el("div", "bp-mech-menu");
  pop.setAttribute("role", "listbox");
  const search = el("input", "bp-mech-search");
  search.type = "search";
  search.placeholder = t("gpui.c.boards.find.ph", "Name or path");
  search.value = st.query;
  search.setAttribute("aria-label", t("gpui.c.boards.find.ph", "Name or path"));
  pop.append(search);
  const sumEl = el("div", "bp-mech-summary", cat.summary || "");
  pop.append(sumEl);
  const list = el("div", "bp-mech-list");
  pop.append(list);
  const usual = commonDir(parts);
  let active = -1;
  let items: { row: HTMLElement; value: string }[] = [];
  const fill = (): void => {
    list.replaceChildren();
    items = [];
    const rows = pickRows(parts, st.query, st.opened);
    // the file on show, pinned above the groups while nothing is typed (it may sit deep in a long group)
    const cur = !st.query.trim() ? parts.find((p) => p.on) : undefined;
    if (cur) {
      const h = el("div", "bp-mech-group");
      h.append(el("span", "", t("gpui.mech.current", "Current").toUpperCase()));
      list.append(h);
      const r = el("div", "bp-mech-row is-on bp-mech-current-row");
      r.append(mechIcon(cur.icon, 14, "bp-mech-row-icon"), el("div", "bp-mech-row-text bp-mech-row-name", cur.label));
      if (cur.kind) r.append(kindTag(cur.kind, cur.role === "broken"));
      r.append(mechIcon("check", 12, "bp-mech-check"));
      list.append(r);
    }
    for (const r of rows) {
      if (r.t === "head") {
        const h = el("div", "bp-mech-group" + (r.foldable ? " is-foldable" : ""));
        if (r.foldable) h.append(mechIcon(r.shut ? "chevron-right" : "chevron-down", 10));
        h.append(el("span", "", trs(r.label).toUpperCase()), el("span", "bp-mech-count", String(r.count)));
        if (r.foldable) {
          h.setAttribute("role", "button");
          h.tabIndex = 0;
          const flip = () => {
            if (!st.opened.delete(r.label)) st.opened.add(r.label);
            fill();
          };
          h.addEventListener("click", flip);
          h.addEventListener("keydown", (e) => {
            if (!isImeEvent(e) && (e.key === "Enter" || e.key === " ")) {
              e.preventDefault();
              flip();
            }
          });
        }
        list.append(h);
      } else if (r.t === "more") {
        list.append(el("div", "bp-mech-more", t("gpui.mech.more", "{n} more: type to find them", { n: r.n })));
      } else {
        const f = r.file;
        const warn = f.role === "broken";
        const row = el("div", "bp-mech-row" + (f.on ? " is-on" : "") + (warn ? " is-warn" : ""));
        row.setAttribute("role", "option");
        row.setAttribute("aria-selected", f.on ? "true" : "false");
        row.dataset.value = f.value;
        row.title = f.value;
        const text = el("div", "bp-mech-row-text");
        text.append(el("div", "bp-mech-row-name", f.label));
        const sub = [f.dir && f.dir !== usual ? middle(f.dir, 40) : "", f.note || ""].filter(Boolean).join(" · ");
        if (sub) text.append(el("div", "bp-mech-row-sub", sub));
        row.append(mechIcon(f.icon, 14, "bp-mech-row-icon"), text);
        if (f.kind) row.append(kindTag(f.kind, warn));
        if (f.on) row.append(mechIcon("check", 12, "bp-mech-check"));
        row.addEventListener("click", () => choose(f.value));
        list.append(row);
        items.push({ row, value: f.value });
      }
    }
    if (items.length === 0) list.append(el("div", "bp-mech-more", t("gpui.mech.nomatch", "No file matches")));
    // what the search found, or the project in brief
    list.scrollTop = 0;
    sumEl.textContent = st.query.trim() ? t("gpui.mech.matches", "{n} of {total} files", { n: items.length, total: parts.length }) : cat.summary || "";
    active = -1;
  };
  const choose = (value: string): void => {
    st.open = false;
    st.query = "";
    pick(value);
  };
  const mark = (i: number): void => {
    items[active]?.row.classList.remove("is-active");
    active = Math.max(0, Math.min(items.length - 1, i));
    items[active]?.row.classList.add("is-active");
    items[active]?.row.scrollIntoView({ block: "nearest" });
  };
  search.addEventListener("input", () => {
    st.query = search.value;
    fill();
  });
  search.addEventListener("keydown", (e) => {
    if (isImeEvent(e)) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      mark(active + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      mark(active - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const it = items[active >= 0 ? active : 0];
      if (it) choose(it.value);
    } else if (e.key === "Escape") {
      e.preventDefault();
      st.open = false;
      redraw();
    }
  });
  fill();
  wrap.append(pop);
  queueMicrotask(() => search.focus());
  const away = (e: MouseEvent): void => {
    if (!wrap.contains(e.target as Node)) {
      document.removeEventListener("mousedown", away, true);
      if (st.open) {
        st.open = false;
        redraw();
      }
    }
  };
  document.addEventListener("mousedown", away, true);
  return wrap;
}

/** Under the header: the way down from the top-level assembly to the file on show (each step opens that design), its kind, the files it
 * is built from and the designs that use it, and a line about it; a design that does not open says why, with the file. */
export function renderMechStrip(cat: MechCatalog, st: MechPickerState, pick: (value: string) => void, redraw: () => void): HTMLElement | null {
  if (!cat.rel) return null;
  // one file that holds nothing and nothing holds, opened fine: the header already says its name and kind
  if (cat.single && !cat.err && !(cat.links || []).length && !(cat.usedBy || []).length) return null;
  const strip = el("div", "bp-mech-strip");
  const row = el("div", "bp-mech-strip-row");
  const crumbs = el("nav", "bp-mech-trail");
  crumbs.setAttribute("aria-label", t("gpui.mech.in.assembly", "In this assembly"));
  const trail = cat.trail || [];
  trail.forEach((c, i) => {
    const last = i === trail.length - 1;
    if (i > 0) crumbs.append(mechIcon("chevron-right", 11, "bp-mech-sep"));
    const b = el(last ? "span" : "button", "bp-mech-crumb" + (last ? " is-current" : ""));
    if (b instanceof HTMLButtonElement) {
      b.type = "button";
      b.title = t("gpui.mech.open.parent", "Open {name}", { name: c.label });
      b.addEventListener("click", () => pick(c.value));
    }
    b.append(mechIcon(c.icon, 12), el("span", "bp-mech-crumb-name", c.label));
    crumbs.append(b);
  });
  if (cat.kind) crumbs.append(kindTag(cat.kind, cat.role === "broken"));
  // what it holds, after its kind on the same row (a design that does not open says why in the page's card instead)
  if (cat.info && cat.role !== "broken") crumbs.append(el("span", "bp-mech-info", cat.info));
  row.append(crumbs);
  const links = cat.links || [];
  const used = cat.usedBy || [];
  if (links.length + used.length > 0) {
    const wrap = el("div", "bp-mech-refs-wrap");
    const b = el("button", "bp-v-btn bp-mech-refs" + (st.refsOpen ? " is-on" : ""));
    b.type = "button";
    b.setAttribute("aria-expanded", st.refsOpen ? "true" : "false");
    const missing = links.filter((l) => l.state === "missing").length;
    b.append(
      mechIcon("link", 11),
      el(
        "span",
        "",
        links.length
          ? t("gpui.mech.links", "{n} files in it", { n: links.length })
          : t("gpui.mech.usedin", "Used in {n}", { n: used.length })
      )
    );
    if (missing) b.append(el("span", "bp-mech-bad", t("gpui.mech.missing", "{n} missing", { n: missing })));
    b.append(mechIcon(st.refsOpen ? "chevron-down" : "chevron-right", 11));
    b.addEventListener("click", () => {
      st.refsOpen = !st.refsOpen;
      st.open = false;
      redraw();
    });
    wrap.append(b);
    if (st.refsOpen) {
      const menu = el("div", "bp-mech-menu bp-mech-refs-menu");
      for (const [head, rows] of [
        [t("gpui.mech.in.assembly", "In this assembly"), links],
        [t("gpui.mech.used.in", "Used in"), used],
      ] as const) {
        if (!rows.length) continue;
        const h = el("div", "bp-mech-group");
        h.append(el("span", "", head.toUpperCase()), el("span", "bp-mech-count", String(rows.length)));
        menu.append(h);
        for (const r of rows) {
          const gone = r.state === "missing";
          const it = el(gone ? "div" : "button", "bp-mech-row" + (gone ? " is-gone" : ""));
          if (it instanceof HTMLButtonElement) {
            it.type = "button";
            it.addEventListener("click", () => {
              st.refsOpen = false;
              pick(r.value);
            });
          } else it.title = t("gpui.mech.gone", "Not found: {path}", { path: r.value });
          const text = el("div", "bp-mech-row-text");
          text.append(el("div", "bp-mech-row-name", r.label));
          it.append(mechIcon(gone ? "circle-x" : r.icon, 13, "bp-mech-row-icon"), text);
          if ((r.uses || 0) > 1) it.append(el("span", "bp-mech-count", `×${r.uses}`));
          const tag =
            r.state === "missing"
              ? t("gpui.mech.state.missing", "Missing")
              : r.state === "stale"
                ? t("gpui.mech.state.stale", "Changed since saved")
                : r.kind || "";
          if (tag) it.append(kindTag(tag, gone || r.state === "stale"));
          menu.append(it);
        }
      }
      wrap.append(menu);
      const away = (e: MouseEvent): void => {
        if (!wrap.contains(e.target as Node)) {
          document.removeEventListener("mousedown", away, true);
          if (st.refsOpen) {
            st.refsOpen = false;
            redraw();
          }
        }
      };
      document.addEventListener("mousedown", away, true);
    }
    row.append(wrap);
  }
  strip.append(row);
  // (a design that does not open says so once, in the page's card with the ways on; the strip keeps only where it sits)
  if (cat.err && cat.role !== "broken") {
    const e = el("div", "bp-mech-error");
    e.setAttribute("role", "alert");
    e.append(mechIcon("circle-alert", 13), el("span", "", cat.err));
    strip.append(e);
  }
  return strip;
}
