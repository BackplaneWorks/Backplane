// Pure view-preset and Board/Schematic history-strip helpers for the web viewer pane.
// Mirrors native/gpui/src/viewers/solid.rs (solid_tools / Camera::named) and
// data/1 `viewer.refs` / `viewer.compare`.

export type SolidViewName =
  | "fit"
  | "iso"
  | "top"
  | "bottom"
  | "front"
  | "right"
  | "back"
  | "left";

export const SOLID_VIEW_PRESETS: ReadonlyArray<{ id: SolidViewName; label: string }> = [
  { id: "fit", label: "Fit" },
  { id: "iso", label: "Iso" },
  { id: "top", label: "Top" },
  { id: "bottom", label: "Bottom" },
  { id: "front", label: "Front" },
  { id: "right", label: "Right" },
  { id: "back", label: "Back" },
  { id: "left", label: "Left" },
];

/** Camera (yaw, pitch) in radians matching native/gpui/src/viewers/solid.rs Camera::named. */
export function solidViewAngles(view: SolidViewName): { yaw: number; pitch: number } {
  switch (view) {
    case "top":
      return { yaw: 0, pitch: Math.PI * 0.499 };
    case "bottom":
      return { yaw: 0, pitch: -Math.PI * 0.499 };
    case "front":
      return { yaw: 0, pitch: 0 };
    case "right":
      return { yaw: Math.PI * 0.5, pitch: 0 };
    case "back":
      return { yaw: Math.PI, pitch: 0 };
    case "left":
      return { yaw: -Math.PI * 0.5, pitch: 0 };
    case "iso":
    case "fit":
    default:
      return { yaw: 0.6, pitch: 0.7 };
  }
}

export interface ViewerRef {
  kind: string;
  label: string;
  commit: string;
}

/**
 * Match an incoming hub compare plot key against the exact expected prefix (`<kind>|<root>|diff\n`),
 * commit hash (`oldParts[2]`), and file path (`lines[1]`) so neither a delayed frame from an earlier
 * Compare A nor a late frame for another sheet at the same commit can satisfy Compare B.
 */
export function matchesCompareKey(
  key: string,
  prefix: string,
  commit: string,
  expectedFile: string
): boolean {
  if (!key || !prefix || !commit || !expectedFile) return false;
  if (!key.startsWith(prefix)) return false;
  const lines = key.slice(prefix.length).split("\n");
  const oldParts = (lines[0] || "").split("\t");
  if (oldParts[0] !== "git" || oldParts[2] !== commit) return false;
  const keyFile = lines[1] || oldParts.slice(4).join("\t");
  if (!keyFile) return false;
  const normKey = keyFile.replace(/\\/g, "/");
  const normExp = expectedFile.replace(/\\/g, "/");
  if (normExp.startsWith("/") || /^[A-Za-z]:\//.test(normExp)) {
    return normKey === normExp;
  }
  return normKey === normExp || normKey.endsWith(`/${normExp}`);
}

/**
 * Pure state machine for the Board / Schematic bottom history strip.
 * `index === -1` means Live working tree; `0..refs.length - 1` selects a saved ref
 * (ordered newest-first as returned by `viewer.refs`).
 */
export class HistoryStripState {
  refs: ViewerRef[] = [];
  index = -1; // -1 = Live
  lastCommit = "";
  highlightEdits = false;
  playing = false;

  setRefs(refs: ViewerRef[]): void {
    this.refs = refs;
    if (this.index >= refs.length) {
      this.index = -1;
      this.highlightEdits = false;
    }
  }

  isLive(): boolean {
    return this.index < 0 || this.index >= this.refs.length;
  }

  activeRef(): ViewerRef | null {
    return this.isLive() ? null : this.refs[this.index];
  }

  /** Step older (+1) or newer (-1 towards Live). Returns true if selection changed. */
  step(delta: -1 | 1): boolean {
    if (this.refs.length === 0) return false;
    const prev = this.index;
    if (delta > 0) {
      this.index = Math.min(this.refs.length - 1, this.index + 1);
    } else {
      this.index = Math.max(-1, this.index - 1);
    }
    if (this.index === -1) {
      this.playing = false;
      this.highlightEdits = false;
    } else {
      this.lastCommit = this.refs[this.index].commit;
      this.highlightEdits = true;
    }
    return this.index !== prev;
  }

  selectCommit(commit: string): boolean {
    if (!commit) {
      return this.goLive();
    }
    const idx = this.refs.findIndex((r) => r.commit === commit);
    if (idx < 0) return false;
    const changed = this.index !== idx || !this.highlightEdits;
    this.index = idx;
    this.lastCommit = commit;
    this.highlightEdits = true;
    return changed;
  }

  goLive(): boolean {
    const changed = this.index !== -1 || this.playing || this.highlightEdits;
    this.index = -1;
    this.playing = false;
    this.highlightEdits = false;
    return changed;
  }

  /**
   * Toggle Highlight edits (compare diff on/off).
   * Turning ON compares against `lastCommit` (or newest ref); turning OFF returns to Live
   * so the canvas always reflects the toggle state rather than changing only a banner.
   */
  toggleHighlight(): boolean {
    if (this.highlightEdits) {
      this.goLive();
      return false;
    }
    if (this.refs.length === 0) return false;
    const targetIdx = this.lastCommit
      ? this.refs.findIndex((r) => r.commit === this.lastCommit)
      : 0;
    this.index = targetIdx >= 0 ? targetIdx : 0;
    this.lastCommit = this.refs[this.index].commit;
    this.highlightEdits = true;
    return true;
  }

  /** Payload for `viewer.compare` when comparing, or null when Live. `bits: 0` compares all layers. */
  compareRequest(): { commit: string; bits: number } | null {
    const ref = this.activeRef();
    if (!ref || !this.highlightEdits) return null;
    return { commit: ref.commit, bits: 0 };
  }
}

export const WEB_VIEWER_MIN_PX = 340;
export const WEB_THREAD_MIN_PX = 320;

export function clampWebViewerWidth(
  windowW: number,
  pointerX: number,
  railW: number,
  sidebarW: number,
  minViewer = WEB_VIEWER_MIN_PX,
  minThread = WEB_THREAD_MIN_PX
): number {
  const maxW = Math.max(minViewer, Math.floor(windowW - railW - sidebarW - minThread));
  const wanted = Math.round(windowW - railW - pointerX);
  return Math.max(minViewer, Math.min(maxW, wanted));
}

export function resolveWebViewerFullscreen(
  current: boolean,
  want: boolean | undefined,
  activeKind: string
): boolean {
  if (activeKind !== "mech") return false;
  return want ?? !current;
}

// A plain KiCad 3D watch also subscribes to the 2D board. Only offer
// pieces the decoder still holds. The 3D mesh has its own token.
export function plotOffer(page: string, pcb: boolean, force: boolean, supported: boolean, cache: ReadonlyMap<string, unknown>): string[] | undefined {
  if (force || !supported) return undefined;
  if (page === "board" || page === "schematic" || page === "gerbers" || (page === "3d" && pcb)) {
    return Array.from(cache.keys());
  }
  return undefined;
}

/** A phone: a narrow page, or a touch screen that is not a large one. */
export function phoneHand(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(max-width: 700px), (pointer: coarse) and (max-width: 1000px)").matches;
}
