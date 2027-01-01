// The choice of 3D renderer over a board's view: the regular view, or SexyRendr when the hub has it.
// Part of the kicad-editor.js chunk, like the render studio itself, so the pane carries none of it.

import { t } from "../i18n";
import type { HubClient } from "../ws";
import { labels } from "./labels";
import { studio } from "./sexcrandr";

type Who = "regular" | "sexyrendr";

/** The renderer chosen for boards in 3D, where the browser could not keep it: for every pane of this page. */
let chosen: Who | null = null;
/** The boards (thread and path) whose render was cancelled: coming back to one starts none. */
const stopped = new Set<string>();

/** Who draws a board in 3D, kept on this browser: the regular view until the person chooses SexyRendr. */
function kept(): Who {
  if (chosen) return chosen;
  try {
    return localStorage.getItem("bp.board3d") === "sexyrendr" ? "sexyrendr" : "regular";
  } catch {
    return "regular";
  }
}

function keep(who: Who): void {
  chosen = who;
  try {
    localStorage.setItem("bp.board3d", who);
    chosen = null;
  } catch {}
}

/** SexyRendr asked for from another page: the choice, also for a board whose render was cancelled. */
export function chooseSexy(thread: string, pcb: string): void {
  keep("sexyrendr");
  stopped.delete(`${thread}|${pcb}`);
}

/** What the pane does for the choice. */
export interface Board3dPane {
  hub: HubClient;
  thread: string;
  pcb: string;
  /** The regular view: SexyRendr lies over it, and the buttons go above it. */
  view: HTMLElement;
  /** SexyRendr covers the regular view now, or no longer does. True when the regular view was saying something. */
  covered(on: boolean): boolean;
  /** The regular view is made again. */
  again(): void;
}

/** The choice, offered when the hub says it can render. The regular view stays below and is what shows until SexyRendr has a picture, or when it is cancelled or fails. */
export function board3d({ hub, thread, pcb, view, covered, again }: Board3dPane) {
  const at = `${thread}|${pcb}`;
  let capture: ReturnType<typeof studio> | null = null;
  let over: HTMLElement | null = null;
  let shown = false, unsaid = false, gone = false;
  const words = labels();
  const button = (id: string, label: () => string, press: () => void) => {
    const el = document.createElement("button");
    el.type = "button";
    el.className = "bp-v-btn";
    words.set(() => { el.textContent = label(); });
    el.setAttribute("data-testid", "board3d-" + id);
    el.onclick = press;
    return el;
  };
  const say = document.createElement("span");
  say.setAttribute("role", "status");
  const regular = button("regular", () => t("sexcrandr.regular", "Regular 3D"), () => { keep("regular"); drop(); });
  const sexy = button("sexyrendr", () => "SexyRendr", () => { keep("sexyrendr"); if (!capture) begin(); });
  const cancel = button("cancel", () => t("common.cancel", "Cancel"), () => {
    if (capture?.cancel()) return;
    stopped.add(at);
    drop();
  });
  const retry = button("retry", () => t("tools.retry", "Retry"), () => { drop(); begin(); });
  const row = document.createElement("div");
  row.className = "bp-board3d-choice";
  row.append(regular, sexy, say, cancel, retry);

  function state(text: string, pending = false, failed = false): void {
    for (const [el, on] of [[regular, !over], [sexy, !!over]] as const) {
      el.classList.toggle("is-on", on);
      el.setAttribute("aria-pressed", String(on));
    }
    say.textContent = text;
    cancel.hidden = !pending;
    retry.hidden = !failed;
  }
  function clear(): void {
    capture?.destroy();
    capture = null;
    over?.remove();
    over = null;
    shown = false;
  }
  function drop(text = "", failed = false): void {
    clear();
    if (unsaid) { again(); return; }
    covered(false);
    state(text, false, failed);
  }
  function begin(): void {
    if (gone) return; // the pane was made again meanwhile, with a choice of its own
    stopped.delete(at);
    const box = over = document.createElement("div");
    box.className = "bp-board3d-over";
    view.append(box);
    state(t("sexcrandr.phone.render", t("mech.rendering", "Rendering…")), true);
    capture = studio(box, hub, thread, pcb, s => {
      if (over !== box) return;
      if (s.shown !== shown) {
        shown = s.shown;
        // what the regular view says below is said again when it is back
        if (covered(s.shown)) unsaid = true;
        box.classList.toggle("is-shown", s.shown);
      }
      // what a picture on show says it says itself
      state(s.shown && !s.pending ? "" : s.text, s.pending, !s.shown && !s.pending && !!s.text);
    });
    capture.start(() => {
      if (over === box) drop(t("sexcrandr.phone.unavailable", "This hub needs SexyRendr, KiCad and the scene preparation tools."), true);
    });
  }
  void hub.rpc<{ phase?: string }>("sexcrandr.pane", { action: "status", quick: true, thread, pcb }).then(has => {
    if (gone || has?.phase !== "ready") return;
    state("");
    view.before(row);
    if (kept() === "sexyrendr" && !stopped.has(at)) begin();
  }, () => {});
  return {
    /** Whether SexyRendr covers the regular view. What that says meanwhile is not shown: `missed` has it made again afterwards. */
    get shown() { return shown; },
    missed() { unsaid = true; },
    fit: () => capture?.fit(),
    destroy() { gone = true; words.stop(); clear(); },
  };
}
