// Right viewer rail: 72px wide, 48px vertical items, 2px left accent bar when active.
// Renders verbatim from the hub's `viewer.rail` model (PR #1367 / #1376):
// hub order, disabled entry dimmed via --rail-disabled / --rail-disabled-icon with hub `why`,
// tools group separated by --rail-rule at bottom, layout entries (e.g. Split) omitted from the rail
// and read by pane-header layout controls instead.
import { trs } from "./i18n";
import { isImeEvent } from "./dom";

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

/** The pages that show a file. A project of several boards has them through its System page, without their own rail entries. */
export function isFilePage(kind: string): boolean {
  return kind === "board" || kind === "schematic" || kind === "3d" || kind === "mech";
}

/** Whether a press on `id` closes the pane. After a board or the assembly was opened from the System page, a press goes back to it. */
export function railShows(pane: { page?: () => string } | null, open: string, id: string): boolean {
  if (open !== id) return false;
  const shown = pane?.page?.() || id;
  return id !== "system" || shown === "system";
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

const DESIGN_PAGES: Record<string, string> = { kicad_pcb: "board", kicad_sch: "schematic" };

/**
 * Whether a design step (`EntryItem` of kind "step": its text is the step's record, `f` its files as "A\tpath") can change which pages there are: it has a
 * board or a schematic and the list shows no such page yet, or one was removed. Every other step leaves the list as it is, so a busy turn asks once per page.
 */
export function stepAffectsRail(entry: { kind: string; text: string }, items: ReadonlyArray<RailEntry>): boolean {
  if (entry.kind !== "step") return false;
  let files: unknown;
  try { files = (JSON.parse(entry.text) as { f?: unknown }).f; } catch { return false; }
  if (!Array.isArray(files)) return false;
  return files.some((line) => {
    const [how, path = ""] = String(line).split("\t");
    const page = DESIGN_PAGES[path.slice(path.lastIndexOf(".") + 1)];
    if (!page) return false;
    return how === "D" || !items.some((it) => it.id === page && it.state !== "disabled" && !it.fold);
  });
}

/** True when a hub `info` payload updates any live rail signal (Diff, Review/Checks, Browser, Terminal). */
export function infoAffectsRail(info: Record<string, unknown> | null | undefined): boolean {
  if (!info || typeof info !== "object") return false;
  for (const key of Object.keys(info)) {
    if (
      key.startsWith("rail.") ||
      key.startsWith("kicad.checks.") ||
      key.startsWith("browser.tabs.") ||
      key.startsWith("term.")
    ) {
      return true;
    }
  }
  return false;
}

/** True when a hub frame changes terminal or live rail badge state and should trigger `viewer.rail` refresh. */
export function frameAffectsRail(frame: Record<string, unknown> | null | undefined): boolean {
  if (!frame || typeof frame !== "object") return false;
  const t = frame.t;
  if (t === "info") {
    return infoAffectsRail(frame.info as Record<string, unknown> | undefined);
  }
  if (t === "d" && frame.k === "term") {
    return typeof frame.state === "string" && frame.state.length > 0;
  }
  return t === "term.open" || t === "term.close" || t === "term.exit" || t === "term.state";
}

/** True when the visible rail contains only `tools` entries (e.g. bot room with Terminal alone), so desktop collapses the 72px column to a corner button. */
export function isToolsOnlyRail(items: ReadonlyArray<RailEntry>): boolean {
  const visible = visibleRailEntries(items);
  return visible.length > 0 && visible.every((it) => it.group === "tools");
}

/** True when opening `kind` on a threadless `project-home-<id>` host requires `viewer.rail {project, ensure: true}` first. */
export function projectRailNeedsEnsure(kind: string): boolean {
  return kind === "diff" || kind === "browser" || kind === "terminal";
}

/** Resolve which hub target (`project`, `room`, or `thread`) owns the right rail for the current view. */
export function resolveRailTarget(state: {
  homeProjectId?: string;
  selectedSwarmId?: string;
  selectedThreadId?: string;
}): { kind: "project" | "room" | "thread"; id: string } | null {
  if (state.homeProjectId) return { kind: "project", id: state.homeProjectId };
  if (state.selectedSwarmId) return { kind: "room", id: state.selectedSwarmId };
  if (state.selectedThreadId) return { kind: "thread", id: state.selectedThreadId };
  return null;
}

/** Build `viewer.rail` RPC params with `rail.project` version-skew gating: older hubs receive `{thread: "project-home-<id>"}`. */
export function buildProjectRailParams(
  projectId: string,
  page: string,
  prefer: string,
  hasProjectRail: boolean
): Record<string, unknown> {
  if (!hasProjectRail) {
    return { thread: `project-home-${projectId}`, page, system: true }; // `system`: this page can show the System row
  }
  return { project: projectId, page, system: true, ...(prefer ? { prefer } : {}) };
}

/** Rail entries drawn as buttons on the right rail (drops legacy `commands`, `layout` actions like Split, and `fold: true` rows). */
export function visibleRailEntries(items: readonly RailEntry[]): RailEntry[] {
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

export class RailView {
  private el: HTMLElement;
  private rawItems: RailEntry[] = [];
  private items: RailEntry[] = [];
  private activeId = "";
  private secondaryActiveId = "";
  private poppedId = "";
  private onPress: (id: string) => void;
  private onSplit?: (id: string) => void;
  private pagesRo: ResizeObserver | null = null;

  constructor(container: HTMLElement, onPress: (id: string) => void, onSplit?: (id: string) => void) {
    this.el = container;
    this.onPress = onPress;
    this.onSplit = onSplit;
    this.render();
  }

  /** `waiting`: the buttons are still to come, and the bar keeps its place (a phone's bar has none while it is empty). */
  public setItems(items: RailEntry[], waiting = false): void {
    this.el.classList.toggle("bp-rail-wait", waiting);
    // Draw the hub's `viewer.rail` list, omitting legacy `commands`, `layout` actions, and `fold: true` rows.
    this.rawItems = items;
    this.items = visibleRailEntries(items);
    this.render();
  }

  public setActive(id: string, secondaryId = ""): void {
    this.activeId = id;
    this.secondaryActiveId = secondaryId;
    // Clear stale hub-reported `state: "on"` when closing the viewer so no rail row stays stuck active.
    if (!id) {
      this.rawItems = this.rawItems.map((it) => (it.state === "on" ? { ...it, state: "off" } : it));
      this.items = visibleRailEntries(this.rawItems);
    }
    this.render();
  }

  /** The page shown in a popped-out window (viewer-popout.ts): its button is marked, and pressing it brings that window up. */
  public setPopped(id: string): void {
    if (id === this.poppedId) return;
    this.poppedId = id;
    this.render();
  }

  private renderButton(item: RailEntry): HTMLButtonElement {
    const isDisabled = item.state === "disabled";
    const isOn =
      !isDisabled &&
      this.activeId !== "" &&
      (item.id === this.activeId || railOwnerActive(this.rawItems, item.id, this.activeId));
    const isSecondary =
      !isDisabled &&
      !isOn &&
      this.secondaryActiveId !== "" &&
      (item.id === this.secondaryActiveId || railOwnerActive(this.rawItems, item.id, this.secondaryActiveId));
    const isPresent = !isDisabled && !isOn && (isSecondary || (this.activeId !== "" && item.present === true));
    const label = trs(item.label);
    const why = item.why ? trs(item.why) : "";

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className =
      "bp-rail-btn" + (isOn ? " active" : "") + (isPresent ? " present" : "") + (isDisabled ? " disabled" : "");
    btn.disabled = isDisabled;
    btn.setAttribute("aria-pressed", isOn || isSecondary ? "true" : "false");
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
    const isPopped =
      !isDisabled &&
      this.poppedId !== "" &&
      (item.id === this.poppedId || this.rawItems.some((it) => it.under === item.id && it.id === this.poppedId));
    if (isPopped) {
      btn.classList.add("popped");
      btn.setAttribute("data-popped", "true");
      btn.setAttribute("data-popped-kind", this.poppedId);
      btn.title = `${btn.title}\n${trs("In its own window")}`;
    }
    btn.setAttribute("data-rail-id", item.id);
    btn.setAttribute("data-testid", `rail-${item.id}`);

    const iconWrap = document.createElement("span");
    iconWrap.className = "bp-rail-icon-wrap";
    iconWrap.appendChild(makeIcon(item.icon));
    if (badge) {
      const b = document.createElement("span");
      b.className = (badge.kind === "pill" ? "bp-rail-badge" : "bp-rail-dot") + ` bp-rail-tone-${badge.tone}`;
      b.setAttribute("aria-hidden", "true");
      b.setAttribute("data-testid", `rail-badge-${item.id}`);
      b.setAttribute("data-tone", badge.tone);
      if (badge.kind === "pill") b.textContent = badge.text;
      iconWrap.appendChild(b);
    }
    btn.appendChild(iconWrap);
    const lbl = document.createElement("span");
    lbl.className = "bp-rail-lbl";
    lbl.textContent = label;
    btn.appendChild(lbl);

    if (!isDisabled && this.onSplit && !isOn) {
      const plus = document.createElement("span");
      plus.className = "bp-rail-split-plus";
      plus.setAttribute("role", "button");
      plus.tabIndex = 0;
      btn.setAttribute("aria-label", label);
      plus.setAttribute("data-testid", `rail-split-${item.id}`);
      plus.title = `${trs("Split")} ${label}`;
      plus.setAttribute("aria-label", plus.title);
      plus.textContent = "+";
      plus.addEventListener("keydown", (e) => {
        if (isImeEvent(e)) return;
        if (e.key !== "Enter" && e.key !== " ") return;
        e.preventDefault();
        if (!e.repeat) plus.click();
      });
      plus.addEventListener("click", (ev) => {
        ev.stopPropagation();
        ev.preventDefault();
        this.onSplit?.(item.id);
      });
      btn.appendChild(plus);
    }

    if (!isDisabled) {
      btn.addEventListener("click", () => this.onPress(item.id));
    }
    return btn;
  }

  private replaceButtons(frag: DocumentFragment): void {
    const active = document.activeElement;
    const id = active?.matches(":focus-visible") && this.el.contains(active)
      ? active.closest<HTMLElement>("[data-rail-id]")?.dataset.railId : null;
    this.el.replaceChildren(frag);
    if (!id) return;
    const button = this.el.querySelector<HTMLElement>(`[data-rail-id="${CSS.escape(id)}"]`);
    button?.focus({ preventScroll: true });
    if (active?.classList.contains("bp-rail-split-plus")) {
      button?.querySelector<HTMLElement>(".bp-rail-split-plus")?.focus({ preventScroll: true });
    }
  }

  public render(): void {
    const pages = this.items.filter((x) => x.group !== "tools");
    const tools = this.items.filter((x) => x.group === "tools");
    const toolsOnly = pages.length === 0 && tools.length > 0;
    this.el.classList.toggle("bp-rail-tools-only", toolsOnly);
    this.el.classList.toggle("bp-rail-can-split", Boolean(this.onSplit && this.activeId));

    const frag = document.createDocumentFragment();
    this.pagesRo?.disconnect();
    this.pagesRo = null;

    if (!toolsOnly) {
      if (pages.length > 0) {
        const cap = document.createElement("div");
        cap.className = "bp-rail-cap";
        cap.setAttribute("aria-hidden", "true");
        frag.appendChild(cap);
      }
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
        const isHorizontal =
          typeof getComputedStyle === "function" && getComputedStyle(pagesWrap).flexDirection === "row";
        if (!isHorizontal) {
          pagesWrap.classList.remove("bp-fade-left", "bp-fade-right");
          leftEdge.hidden = true;
          rightEdge.hidden = true;
          leftTargetBtn = null;
          rightTargetBtn = null;
          return;
        }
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
      if (typeof ResizeObserver !== "undefined") {
        this.pagesRo = new ResizeObserver(syncFade);
        this.pagesRo.observe(pagesWrap);
      }

      // Dedicated flex slots flanking pagesWrap so overflow badge pills never cover adjacent tabs.
      pagesShell.append(leftEdge, pagesWrap, rightEdge);
      frag.appendChild(pagesShell);

      if (tools.length > 0) {
        const toolsWrap = document.createElement("div");
        toolsWrap.className = "bp-rail-tools";
        for (const item of tools) {
          toolsWrap.appendChild(this.renderButton(item));
        }
        frag.appendChild(toolsWrap);
      }

      this.replaceButtons(frag);
      syncFade();
      requestAnimationFrame(syncFade);
      return;
    }

    const toolsWrap = document.createElement("div");
    toolsWrap.className = "bp-rail-tools";
    for (const item of tools) {
      toolsWrap.appendChild(this.renderButton(item));
    }
    frag.appendChild(toolsWrap);
    this.replaceButtons(frag);
  }
}
