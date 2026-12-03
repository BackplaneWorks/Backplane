// Right viewer rail: 72px wide, 48px vertical items, 2px left accent bar when active.
// Renders verbatim from the hub's `viewer.rail` model (PR #1367 / #1376):
// hub order, disabled entry dimmed via --rail-disabled / --rail-disabled-icon with hub `why`,
// tools group separated by --rail-rule at bottom, layout entries (e.g. Split) omitted from the rail
// and read by pane-header layout controls instead.
import { trs } from "./i18n";

export type RailBadgeTone = "accent" | "bad" | "warn" | "ok" | "dim";

export interface RailBadge {
  text?: string;
  tone: RailBadgeTone;
}

export interface RailEntry {
  id: string;
  label: string;
  icon: string;
  group?: string;
  key?: string;
  state: "on" | "off" | "disabled";
  why?: string;
  present?: boolean;
  fold?: boolean;
  under?: string;
  badge?: RailBadge;
}

export interface RailBadgeSpec {
  kind: "dot" | "pill";
  text: string;
  tone: RailBadgeTone;
}

const VALID_TONES = new Set<RailBadgeTone>(["accent", "bad", "warn", "ok", "dim"]);
const TONE_PRIORITY: Record<RailBadgeTone, number> = { bad: 4, warn: 3, accent: 2, ok: 1, dim: 0 };

/** Normalize a hub-supplied `badge` into a dot (empty text) or pill (non-empty text). */
export function railBadgeSpec(badge?: RailBadge): RailBadgeSpec | null {
  if (!badge) return null;
  const tone: RailBadgeTone = VALID_TONES.has(badge.tone) ? badge.tone : "accent";
  const text = typeof badge.text === "string" ? badge.text.trim() : "";
  return { kind: text ? "pill" : "dot", text, tone };
}

/** Pick the highest-priority badge among off-screen rail items (`bad` > `warn` > `accent` > `ok` > `dim`). */
export function pickOffscreenBadge(
  items: ReadonlyArray<Pick<RailEntry, "id" | "state" | "badge">>
): { id: string; spec: RailBadgeSpec } | null {
  let best: { id: string; spec: RailBadgeSpec; prio: number } | null = null;
  for (const it of items) {
    if (it.state === "disabled") continue;
    const spec = railBadgeSpec(it.badge);
    if (!spec) continue;
    const prio = TONE_PRIORITY[spec.tone];
    if (!best || prio > best.prio) {
      best = { id: it.id, spec, prio };
    }
  }
  return best ? { id: best.id, spec: best.spec } : null;
}

/** True when any folded sub-view with `under === ownerId` (e.g. Gerbers under Board) is active. */
export function railOwnerActive(
  rawItems: ReadonlyArray<RailEntry>,
  ownerId: string,
  activeId = ""
): boolean {
  return rawItems.some(
    (it) =>
      it.under === ownerId &&
      it.state !== "disabled" &&
      (it.state === "on" || (activeId !== "" && it.id === activeId))
  );
}

/** Sub-views folded under an owner page (e.g. `under === "board"` -> `[gerbers]`). */
export function railUnderEntries(rawItems: ReadonlyArray<RailEntry>, ownerId: string): RailEntry[] {
  return rawItems.filter((it) => it.under === ownerId);
}

/** Rail entries drawn as buttons on the right rail (drops legacy `commands`, `layout` actions like Split, and `fold: true` rows). */
export function visibleRailEntries(items: RailEntry[]): RailEntry[] {
  return items.filter((it) => it.id !== "commands" && it.group !== "layout" && it.id !== "split" && it.fold !== true);
}

/** Layout action entry (e.g. `split`, group `"layout"`) kept on the wire for pane-header layout controls. */
export function railLayoutEntry(items: RailEntry[], id = "split"): RailEntry | undefined {
  return items.find((it) => it.id === id);
}

const SVG_NS = "http://www.w3.org/2000/svg";

// Minimal crisp 18x18 stroke icons matching GPUI's Lucide set
const ICON_PATHS: Record<string, string[]> = {
  terminal: ["M4 17l6-6-6-6", "M12 19h8"],
  search: ["M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16z", "M21 21l-4.3-4.3"],
  "circuit-board": ["M3 3h18v18H3z", "M9 3v6h6", "M9 21v-6", "M15 9a2 2 0 1 0 0-4 2 2 0 0 0 0 4z", "M9 15a2 2 0 1 0 0-4 2 2 0 0 0 0 4z"],
  cpu: ["M6 6h12v12H6z", "M9 2v4", "M15 2v4", "M9 18v4", "M15 18v4", "M2 9h4", "M2 15h4", "M18 9h4", "M18 15h4"],
  box: ["M21 16V8l-9-5-9 5v8l9 5 9-5z", "M3.3 7L12 12l8.7-5", "M12 22V12"],
  gauge: ["M12 14l4-4", "M3.3 19a10 10 0 1 1 17.4 0"],
  "file-stack": ["M16 2H6v12h10V2z", "M20 6v12H10", "M4 18h10v4H4z"],
  "layout-panel-left": ["M3 3h18v18H3z", "M10 3v18"],
  layers: ["M12 2L2 7l10 5 10-5-10-5z", "M2 12l10 5 10-5", "M2 17l10 5 10-5"],
  wrench: ["M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"],
  folder: ["M3 6h6l2 2h10v11H3z"],
  diff: ["M12 5v10", "M7 10h10", "M7 19h10"],
  "circle-check": ["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M9 12l2 2 4-4"],
  globe: ["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M2 12h20", "M12 2a15 15 0 0 1 0 20 15 15 0 0 1 0-20z"],
};

function makeIcon(name: string): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "18");
  svg.setAttribute("height", "18");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.75");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("stroke-linejoin", "miter");
  svg.setAttribute("aria-hidden", "true");
  const paths = ICON_PATHS[name] ?? ICON_PATHS.folder;
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

const RAIL_R2_STYLE_ID = "bp-rail-r2-css";
const RAIL_R2_CSS = `
.bp-rail-pages-shell {
  position: relative;
  flex: 1 1 auto;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.bp-rail-btn > .bp-rail-badge {
  top: 3px;
  right: 5px;
  min-width: 16px;
  height: 15px;
  padding: 0 4px;
  font-size: 10px;
  line-height: 1;
}
.bp-rail-btn > .bp-rail-dot {
  top: 6px;
  right: 12px;
  width: 6px;
  height: 6px;
}
.bp-rail-edge { display: none; }
@media (max-width: 600px) {
  .bp-rail-pages-shell {
    flex-direction: row;
    align-items: center;
    overflow: hidden;
  }
  .bp-rail-btn > .bp-rail-badge {
    top: 2px;
    right: 3px;
    min-width: 14px;
    height: 13px;
    padding: 0 3px;
    font-size: 9px;
  }
  .bp-rail-btn > .bp-rail-dot {
    top: 4px;
    right: 6px;
    width: 5px;
    height: 5px;
  }
  .bp-rail-edge:not([hidden]) {
    position: absolute;
    top: 0;
    bottom: 0;
    z-index: 4;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    border: 0;
    padding: 0 5px;
    cursor: pointer;
    color: var(--text);
    font-family: var(--mono);
  }
  .bp-rail-edge-right {
    right: 0;
    padding-left: 20px;
    background: linear-gradient(to right, transparent 0%, var(--bg) 42%, var(--bg) 100%);
  }
  .bp-rail-edge-left {
    left: 0;
    padding-right: 20px;
    background: linear-gradient(to left, transparent 0%, var(--bg) 42%, var(--bg) 100%);
  }
  .bp-rail-edge-chev {
    font-size: 14px;
    line-height: 1;
    font-weight: 700;
    color: var(--text);
  }
  .bp-rail-edge-pill {
    min-width: 15px;
    height: 14px;
    padding: 0 3px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-size: 9px;
    line-height: 1;
    font-weight: 700;
    border-radius: 2px;
    box-sizing: border-box;
  }
  .bp-rail-edge-pill.bp-rail-tone-bad { background: var(--bad); color: #fff; border: 1px solid var(--bad); }
  .bp-rail-edge-pill.bp-rail-tone-warn { background: var(--bg); color: var(--warn); border: 1.5px solid var(--warn); }
  .bp-rail-edge-pill.bp-rail-tone-accent { background: color-mix(in srgb, var(--accent) 18%, var(--bg)); color: var(--accent); border: 1px solid color-mix(in srgb, var(--accent) 55%, transparent); }
  .bp-rail-edge-pill.bp-rail-tone-ok { background: var(--ok); color: #fff; border: 1px solid var(--ok); }
  .bp-rail-edge-pill.bp-rail-tone-dim { background: var(--raise); color: var(--dim); border: 1px solid var(--rule); }
  .bp-rail-edge-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
  }
  .bp-rail-edge-dot.bp-rail-tone-ok { background: var(--ok); }
  .bp-rail-edge-dot.bp-rail-tone-accent { background: var(--accent); }
  .bp-rail-edge-dot.bp-rail-tone-bad { background: var(--bad); }
  .bp-rail-edge-dot.bp-rail-tone-warn { background: var(--warn); }
  .bp-rail-edge-dot.bp-rail-tone-dim { background: var(--dim); }
}
`;

function ensureRailR2Styles(): void {
  if (typeof document === "undefined" || !document.head) return;
  if (document.getElementById(RAIL_R2_STYLE_ID)) return;
  const style = document.createElement("style");
  style.id = RAIL_R2_STYLE_ID;
  style.textContent = RAIL_R2_CSS;
  document.head.appendChild(style);
}

export class RailView {
  private el: HTMLElement;
  private rawItems: RailEntry[] = [];
  private items: RailEntry[] = [];
  private activeId = "";
  private onPress: (id: string) => void;
  private pagesRo: ResizeObserver | null = null;

  constructor(container: HTMLElement, onPress: (id: string) => void) {
    ensureRailR2Styles();
    this.el = container;
    this.onPress = onPress;
    this.render();
  }

  public setItems(items: RailEntry[]): void {
    // Draw the hub's `viewer.rail` list, omitting legacy `commands`, `layout` actions, and `fold: true` rows.
    this.rawItems = items;
    this.items = visibleRailEntries(items);
    this.render();
  }

  public setActive(id: string): void {
    this.activeId = id;
    this.render();
  }

  private renderButton(item: RailEntry): HTMLButtonElement {
    const isDisabled = item.state === "disabled";
    const isOn =
      !isDisabled &&
      (item.state === "on" ||
        (this.activeId !== "" && item.id === this.activeId) ||
        railOwnerActive(this.rawItems, item.id, this.activeId));
    const isPresent = !isDisabled && !isOn && item.present === true;
    const label = trs(item.label);
    const why = item.why ? trs(item.why) : "";

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className =
      "bp-rail-btn" + (isOn ? " active" : "") + (isPresent ? " present" : "") + (isDisabled ? " disabled" : "");
    btn.disabled = isDisabled;
    btn.setAttribute("aria-pressed", isOn ? "true" : "false");
    const badge = !isDisabled ? railBadgeSpec(item.badge) : null;
    if (isDisabled) {
      btn.title = why || label;
      if (why) btn.setAttribute("data-why", why);
    } else {
      const baseTitle = item.key ? `${label} (${item.key.toUpperCase()})` : label;
      const lines = [baseTitle];
      if (item.id === "review") lines.push(trs("BOM, Checks, Comments, Release"));
      if (badge) {
        if (item.id === "review" && badge.kind === "pill") {
          lines.push(badge.tone === "bad" ? `${badge.text} ${trs("checks failing")}` : `${badge.text} ${trs("checks")}`);
        } else if (item.id === "diff" && badge.kind === "pill") {
          lines.push(`${badge.text} ${trs("files changed")}`);
        } else if (item.id === "terminal" && badge.kind === "dot" && badge.tone === "ok") {
          lines.push(trs("A terminal is running"));
        } else if (item.id === "browser" && badge.kind === "dot" && badge.tone === "ok") {
          lines.push(trs("A page is open"));
        } else if (badge.kind === "pill") {
          lines.push(badge.text);
        }
      }
      btn.title = lines.join("\n");
    }
    btn.setAttribute("data-rail-id", item.id);
    btn.setAttribute("data-testid", `rail-${item.id}`);

    const iconWrap = document.createElement("span");
    iconWrap.className = "bp-rail-icon-wrap";
    iconWrap.appendChild(makeIcon(item.icon));
    btn.appendChild(iconWrap);
    if (badge) {
      const b = document.createElement("span");
      b.className = (badge.kind === "pill" ? "bp-rail-badge" : "bp-rail-dot") + ` bp-rail-tone-${badge.tone}`;
      b.setAttribute("aria-hidden", "true");
      b.setAttribute("data-testid", `rail-badge-${item.id}`);
      b.setAttribute("data-tone", badge.tone);
      if (badge.kind === "pill") b.textContent = badge.text;
      btn.appendChild(b);
    }
    const lbl = document.createElement("span");
    lbl.className = "bp-rail-lbl";
    lbl.textContent = label;
    btn.appendChild(lbl);

    if (!isDisabled) {
      btn.addEventListener("click", () => this.onPress(item.id));
    }
    return btn;
  }

  public render(): void {
    const pages = this.items.filter((x) => x.group !== "tools");
    const tools = this.items.filter((x) => x.group === "tools");

    const pagesShell = document.createElement("div");
    pagesShell.className = "bp-rail-pages-shell";

    const pagesWrap = document.createElement("div");
    pagesWrap.className = "bp-rail-pages";
    const pageButtons: { item: RailEntry; btn: HTMLButtonElement }[] = [];
    let prevGroup: string | undefined;
    for (const item of pages) {
      if (prevGroup !== undefined && item.group !== prevGroup) {
        const sep = document.createElement("div");
        sep.className = "bp-rail-rule";
        pagesWrap.appendChild(sep);
      }
      prevGroup = item.group;
      const btn = this.renderButton(item);
      pageButtons.push({ item, btn });
      pagesWrap.appendChild(btn);
    }

    const leftEdge = document.createElement("button");
    leftEdge.type = "button";
    leftEdge.className = "bp-rail-edge bp-rail-edge-left";
    leftEdge.setAttribute("data-testid", "rail-overflow-left");
    leftEdge.setAttribute("aria-label", trs("More tabs left"));
    leftEdge.hidden = true;

    const rightEdge = document.createElement("button");
    rightEdge.type = "button";
    rightEdge.className = "bp-rail-edge bp-rail-edge-right";
    rightEdge.setAttribute("data-testid", "rail-overflow-right");
    rightEdge.setAttribute("aria-label", trs("More tabs right"));
    rightEdge.hidden = true;

    let leftTargetBtn: HTMLButtonElement | null = null;
    let rightTargetBtn: HTMLButtonElement | null = null;

    leftEdge.addEventListener("click", () => {
      if (leftTargetBtn) {
        leftTargetBtn.scrollIntoView({ behavior: "smooth", inline: "center", block: "nearest" });
      } else {
        pagesWrap.scrollBy({ left: -Math.max(120, Math.round(pagesWrap.clientWidth * 0.7)), behavior: "smooth" });
      }
    });
    rightEdge.addEventListener("click", () => {
      if (rightTargetBtn) {
        rightTargetBtn.scrollIntoView({ behavior: "smooth", inline: "center", block: "nearest" });
      } else {
        pagesWrap.scrollBy({ left: Math.max(120, Math.round(pagesWrap.clientWidth * 0.7)), behavior: "smooth" });
      }
    });

    const renderEdge = (
      edge: HTMLButtonElement,
      dir: "left" | "right",
      visible: boolean,
      offscreen: { item: RailEntry; btn: HTMLButtonElement }[]
    ): HTMLButtonElement | null => {
      edge.hidden = !visible;
      if (!visible) return null;
      const picked = pickOffscreenBadge(offscreen.map((x) => x.item));
      edge.replaceChildren();
      const chev = document.createElement("span");
      chev.className = "bp-rail-edge-chev";
      chev.textContent = dir === "left" ? "‹" : "›";
      if (picked) {
        const ind = document.createElement("span");
        ind.className =
          (picked.spec.kind === "pill" ? "bp-rail-edge-pill" : "bp-rail-edge-dot") +
          ` bp-rail-tone-${picked.spec.tone}`;
        if (picked.spec.kind === "pill") ind.textContent = picked.spec.text;
        if (dir === "left") edge.append(chev, ind);
        else edge.append(ind, chev);
        return offscreen.find((x) => x.item.id === picked.id)?.btn ?? null;
      }
      edge.append(chev);
      return null;
    };

    const syncFade = (): void => {
      const canLeft = pagesWrap.scrollLeft > 2;
      const canRight = pagesWrap.scrollLeft + pagesWrap.clientWidth < pagesWrap.scrollWidth - 2;
      pagesWrap.classList.toggle("bp-fade-left", canLeft);
      pagesWrap.classList.toggle("bp-fade-right", canRight);
      const viewLeft = pagesWrap.scrollLeft;
      const viewRight = pagesWrap.scrollLeft + pagesWrap.clientWidth;
      const clippedLeft = canLeft
        ? pageButtons.filter((x) => x.btn.offsetLeft + x.btn.offsetWidth < viewLeft + 12)
        : [];
      const clippedRight = canRight
        ? pageButtons.filter((x) => x.btn.offsetLeft + x.btn.offsetWidth > viewRight - 12)
        : [];
      leftTargetBtn = renderEdge(leftEdge, "left", canLeft, clippedLeft);
      rightTargetBtn = renderEdge(rightEdge, "right", canRight, clippedRight);
    };
    pagesWrap.addEventListener("scroll", syncFade, { passive: true });
    this.pagesRo?.disconnect();
    this.pagesRo = null;
    if (typeof ResizeObserver !== "undefined") {
      this.pagesRo = new ResizeObserver(syncFade);
      this.pagesRo.observe(pagesWrap);
    }

    pagesShell.append(pagesWrap, leftEdge, rightEdge);

    const frag = document.createDocumentFragment();
    frag.appendChild(pagesShell);

    if (tools.length > 0) {
      const toolsWrap = document.createElement("div");
      toolsWrap.className = "bp-rail-tools";
      for (const item of tools) {
        toolsWrap.appendChild(this.renderButton(item));
      }
      frag.appendChild(toolsWrap);
    }

    this.el.replaceChildren(frag);
    syncFade();
    requestAnimationFrame(syncFade);
  }
}
