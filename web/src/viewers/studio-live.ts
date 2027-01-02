// SexyRendr as a live camera: the hub renders, this sends the moves and shows each JPEG.
import { t } from "../i18n";
import { mediaCopyButton } from "../media-copy";
import type { HubClient } from "../ws";
import type { Standins, Tell } from "./sexcrandr";
import { kicadIcon, type KicadIconName } from "./kicad-icons";
import { labels } from "./labels";

export type Move = [string, ...(string | number | boolean)[]];

interface Reply {
  phase: string;
  session?: string;
  seq?: number;
  jpeg?: string;
  w?: number;
  h?: number;
  samples?: number;
  ortho?: boolean;
  shot?: string;
  step?: number;
  total?: number;
  png?: string;
  updating?: boolean;
  /** The update under way that can still be cancelled; 0 once the renderer loads its scene. */
  update?: number;
  missing?: boolean;
  standins?: Standins | null;
}

/** Append a move, folding it into the last one of its kind: a slow link sends one long drag, not a queue. */
export function foldMove(queue: Move[], move: Move): void {
  const last = queue[queue.length - 1];
  if (last && last[0] === move[0]) {
    if (move[0] === "orbit" || move[0] === "pan") {
      last[1] = (last[1] as number) + (move[1] as number);
      last[2] = (last[2] as number) + (move[2] as number);
      return;
    }
    if (move[0] === "zoom") {
      const by = Math.max(0.01, Math.min(100, (last[1] as number) * (move[1] as number)));
      queue[queue.length - 1] = ["zoom", by, move[2]!, move[3]!];
      return;
    }
    if (move[0] === "size" || move[0] === "shot") {
      queue[queue.length - 1] = move;
      return;
    }
  }
  queue.push(move);
}

/** Render size for a pane: device pixels, at most 1920×1200 of them, same aspect. */
export function renderSize(w: number, h: number, dpr: number): [number, number] {
  const k = Math.min(dpr, 1920 / Math.max(1, w), 1200 / Math.max(1, h));
  return [Math.max(128, Math.round(w * k)), Math.max(128, Math.round(h * k))];
}

const SHOTS: [string, string, string][] = [
  ["hero", "viewer.c.view.iso", "Iso"], ["top", "viewer.c.view.top", "Top"], ["bottom", "viewer.c.view.bottom", "Bottom"],
  ["front", "viewer.c.view.front", "Front"], ["right", "viewer.c.view.right", "Right"],
  ["back", "viewer.c.view.back", "Back"], ["left", "viewer.c.view.left", "Left"],
  ["closeup", "sexcrandr.shot.closeup", "Close-up"], ["corner", "sexcrandr.shot.corner", "Corner"], ["edge", "sexcrandr.shot.edge", "Edge"],
];
const TOGGLES: [string, string, string][] = [
  ["components", "sexcrandr.components", "Components"], ["silk", "sexcrandr.silk", "Silkscreen"],
  ["mask", "gpui.order.spec.mask", "Solder mask"], ["mat", "sexcrandr.mat", "Cutting mat"], ["dof", "sexcrandr.dof", "Depth of field"],
];

const bytes = (b64: string) => Uint8Array.from(atob(b64), c => c.charCodeAt(0));

export function liveStudio(parent: HTMLElement, hub: HubClient, thread: string, pcb: string, progress: (r: Reply) => string, standins: (s?: Standins | null) => string, tell: Tell = () => {}) {
  const box = document.createElement("div");
  box.className = "bp-studio bp-studio-live";
  const bar = document.createElement("div");
  bar.className = "bp-solid-bar";
  const words = labels(() => layout());
  const button = (label: () => string, icon?: KicadIconName, bare = false) => {
    const el = document.createElement("button");
    el.type = "button";
    el.className = "bp-v-btn";
    if (icon) el.append(kicadIcon(icon));
    const text = new Text();
    if (!bare) el.append(text);
    words.set(() => {
      if (bare) { el.title = label(); el.setAttribute("aria-label", label()); } else text.data = label();
    });
    return el;
  };
  const stage = document.createElement("div");
  stage.tabIndex = 0;
  const canvas = document.createElement("canvas");
  const status = document.createElement("span");
  status.setAttribute("role", "status");
  stage.append(canvas, status);

  let dead = false, session = "", seen = 0, sending = false, opened = false, shown = false, update = 0;
  // Until the first picture the pane shows something else and says this in its own row.
  function say(text: string, pending = false) {
    status.textContent = text;
    if (!dead) tell({ text, pending, shown });
  }
  let onUnavailable = () => {};
  const queue: Move[] = [];
  const request = (action: import("../methods").Sent<"sexcrandr.pane">["action"], extra: Record<string, unknown> = {}, wait?: number) =>
    hub.rpc<Reply>("sexcrandr.pane", { action, thread, pcb, ...extra }, wait);

  async function pump() {
    if (sending || dead || !session || !opened) return;
    sending = true;
    while (queue.length && session && !dead) {
      const moves = queue.splice(0, 32);
      try { await request("input", { session, moves }); } catch { break; }
    }
    sending = false;
  }
  function move(m: Move) {
    foldMove(queue, m);
    void pump();
  }

  const fitView = () => move(["fit"]);
  const fitButton = button(() => t("viewer.fit", "Fit"), "fit");
  fitButton.onclick = fitView;
  bar.append(fitButton);
  const shots = new Map<string, HTMLButtonElement>();
  const menu = document.createElement("div");
  menu.className = "bp-studio-menu";
  menu.popover = "auto";
  let shot = "hero";
  for (const [id, key, label] of SHOTS) {
    const el = button(() => t(key, label));
    el.setAttribute("aria-pressed", "false");
    el.onclick = () => {
      if (menu.matches(":popover-open")) menu.hidePopover();
      move(["shot", id]);
      stage.focus();
    };
    shots.set(id, el);
  }
  const ortho = button(() => t("viewer.c.proj.ortho", "Ortho"), "ortho");
  ortho.setAttribute("aria-pressed", "false");
  ortho.onclick = () => move(["set", "ortho", ortho.getAttribute("aria-pressed") !== "true"]);
  const more = button(() => t("common.more", "More"), "more", true);
  more.popoverTargetElement = menu;
  more.setAttribute("aria-expanded", "false");
  menu.ontoggle = () => more.setAttribute("aria-expanded", String(menu.matches(":popover-open")));
  const toggles = new Map<string, HTMLButtonElement>();
  for (const [id, key, label] of TOGGLES) {
    const el = button(() => t(key, label), "visible");
    el.setAttribute("aria-pressed", "true");
    el.onclick = () => {
      const on = el.getAttribute("aria-pressed") !== "true";
      el.setAttribute("aria-pressed", String(on));
      el.querySelector("svg")?.replaceWith(kicadIcon(on ? "visible" : "hidden"));
      move(["set", id, on]);
    };
    toggles.set(id, el);
  }
  menu.append(...toggles.values());

  // PNG: a full quality still from this camera, then Save or Copy.
  const files = document.createElement("div");
  files.className = "bp-mp-files";
  const render = button(() => t("common.save", "Save") + " PNG", "download");
  const save = document.createElement("a");
  let still: Blob | undefined, stillAt = 0, camera = 0;
  let waiting = undefined as ((ok: boolean) => void) | undefined;
  const copy = mediaCopyButton("bp-v-btn", () => still ?? "", "render.png", true, kicadIcon("copy"));
  copy.hidden = true;
  async function takeStill(): Promise<boolean> {
    if (still && stillAt === camera) return true;
    if (waiting || !session) return false;
    status.textContent = progress({ phase: "encode" });
    render.disabled = true;
    stillAt = camera;
    const answered = new Promise<boolean>(resolve => { waiting = resolve; });
    const asked = await request("png", { session }).then(() => true, () => false);
    const ok = asked && await answered;
    waiting = undefined;
    render.disabled = false;
    if (!dead) status.textContent = ok ? "" : t("sexcrandr.phone.savefailed", "Could not save the image.");
    return ok;
  }
  async function arrived(path: string) {
    if (!waiting) return;
    if (path === "rendering") return;
    try {
      if (!/^\/blob\/[a-zA-Z0-9_-]+$/.test(path)) throw Error();
      const response = await fetch(path);
      if (!response.ok) throw Error();
      still = await response.blob();
      waiting?.(true);
    } catch { waiting?.(false); }
  }
  render.onclick = async () => {
    if (!await takeStill() || !still || dead) return;
    const url = URL.createObjectURL(still);
    save.href = url;
    save.download = `${pcb.split(/[\\/]/).pop()?.replace(/\.kicad_pcb$/i, "")}-${shot}.png`;
    save.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
    copy.hidden = false;
  };
  files.append(render, copy);
  bar.append(more, ortho, files);
  box.append(bar, menu, stage);
  parent.append(box);

  const layout = () => {
    bar.style.flexWrap = "nowrap";
    for (const el of shots.values()) bar.insertBefore(el, more);
    for (const [id, el] of [...shots].reverse()) {
      if (!["closeup", "corner", "edge"].includes(id) && bar.scrollWidth <= bar.clientWidth) break;
      menu.prepend(el);
    }
    bar.style.flexWrap = "";
    const rect = more.getBoundingClientRect();
    menu.style.right = Math.max(0, innerWidth - rect.right) + "px";
    menu.style.top = rect.bottom + "px";
  };
  more.addEventListener("click", layout);
  const size = () => renderSize(stage.clientWidth, stage.clientHeight, devicePixelRatio || 1);
  let sizing = 0;
  const resize = new ResizeObserver(() => {
    layout();
    clearTimeout(sizing);
    sizing = window.setTimeout(() => { if (opened) move(["size", ...size()]); }, 160);
  });
  resize.observe(stage);

  // Left drag orbits; right, middle or Shift drag pans; two fingers pinch and pan.
  const pointers = new Map<number, { x: number; y: number; pan: boolean }>();
  stage.onpointerdown = e => {
    stage.focus();
    stage.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, pan: e.button !== 0 || e.shiftKey });
    e.preventDefault();
  };
  const lift = (e: PointerEvent) => { pointers.delete(e.pointerId); };
  stage.onlostpointercapture = lift;
  stage.onpointercancel = lift;
  stage.oncontextmenu = e => e.preventDefault();
  stage.onpointermove = e => {
    const p = pointers.get(e.pointerId);
    if (!p) return;
    const rect = stage.getBoundingClientRect();
    const dx = e.clientX - p.x, dy = e.clientY - p.y;
    const other = [...pointers].find(([id]) => id !== e.pointerId)?.[1];
    if (other) {
      const before = Math.hypot(p.x - other.x, p.y - other.y), after = Math.hypot(e.clientX - other.x, e.clientY - other.y);
      if (before > 8 && after > 8) {
        const cx = (e.clientX + other.x) / 2 - rect.left - rect.width / 2, cy = (e.clientY + other.y) / 2 - rect.top - rect.height / 2;
        move(["zoom", after / before, cx / rect.height, cy / rect.height]);
      }
      move(["pan", dx / 2 / rect.height, dy / 2 / rect.height]);
    } else if (p.pan) move(["pan", dx / rect.height, dy / rect.height]);
    else move(["orbit", dx, dy]);
    p.x = e.clientX;
    p.y = e.clientY;
  };
  stage.ondblclick = fitView;
  stage.addEventListener("wheel", e => {
    e.preventDefault();
    const rect = stage.getBoundingClientRect();
    const delta = e.deltaMode === 1 ? e.deltaY * 30 : e.deltaY;
    move(["zoom", Math.max(0.2, Math.min(5, Math.exp(-delta * (e.ctrlKey ? 0.01 : 0.0015)))),
      (e.clientX - rect.left - rect.width / 2) / rect.height, (e.clientY - rect.top - rect.height / 2) / rect.height]);
  }, { passive: false });
  box.onkeydown = e => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const key = e.key.toLowerCase();
    const arrow = { arrowleft: [-1, 0], arrowright: [1, 0], arrowup: [0, -1], arrowdown: [0, 1] }[key];
    if (arrow) {
      const [x, y] = arrow as [number, number];
      move(e.shiftKey ? ["pan", x * 0.04, y * 0.04] : ["orbit", x * 28, y * 33]);
    } else if (key === "=" || key === "+") move(["zoom", 1.2, 0, 0]);
    else if (key === "-") move(["zoom", 1 / 1.2, 0, 0]);
    else if (key === "home" || key === "f") fitView();
    else if (key === "o") ortho.click();
    else if (/^[0-6]$/.test(key)) move(["shot", SHOTS[Number(key)]![0]]);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  async function show(r: Reply) {
    if (r.jpeg) {
      const image = await createImageBitmap(new Blob([bytes(r.jpeg)], { type: "image/jpeg" }));
      if (dead) { image.close(); return; }
      if (canvas.width !== image.width || canvas.height !== image.height) { canvas.width = image.width; canvas.height = image.height; }
      canvas.getContext("2d")?.drawImage(image, 0, 0);
      image.close();
      canvas.dataset.samples = String(r.samples ?? 0);
      if (!r.samples) { camera++; copy.hidden = true; }
      opened = shown = true;
      void pump();
    }
    shot = r.shot ?? shot;
    for (const [id, el] of shots) {
      el.classList.toggle("is-on", id === r.shot);
      el.setAttribute("aria-pressed", String(id === r.shot));
    }
    ortho.setAttribute("aria-pressed", String(!!r.ortho));
    ortho.classList.toggle("is-on", !!r.ortho);
    if (r.png) void arrived(r.png);
    update = r.updating ? r.update ?? 0 : 0;
    const pending = !r.missing && (!opened || update > 0);
    // a still being saved has the line here to itself
    if (waiting) { if (!dead) tell({ text: status.textContent ?? "", pending, shown }); }
    else {
      canvas.hidden = !!r.missing;
      say(r.missing ? t("android.viewer.noboard", "No board in this project yet")
        : r.updating ? t("fleet.updating", "Updating…")
        : r.phase === "frame" ? standins(r.standins) : progress(r), pending);
    }
  }

  const pause = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));
  async function follow() {
    let failures = 0;
    while (!dead) {
      try {
        if (!session) {
          say(progress({ phase: "prepare" }), true);
          const [width, height] = size();
          const r = await request("live", { width, height, shot });
          if (dead) { if (r.session) void request("cancel", { session: r.session }).catch(() => {}); return; }
          if (r.phase === "unavailable") { onUnavailable(); return; }
          if (!r.session) {
            say(r.phase === "board" ? t("android.viewer.noboard", "No board in this project yet") : progress(r), r.phase !== "board");
            await pause(3000);
            continue;
          }
          session = r.session;
          seen = 0;
          opened = false;
          for (const [id, el] of toggles) if (el.getAttribute("aria-pressed") !== "true") foldMove(queue, ["set", id, false]);
        }
        const r = await request("frame", { session, seen });
        if (dead) return;
        if (r.phase === "unavailable") { onUnavailable(); return; }
        if (r.phase === "gone" || r.phase === "failed") {
          session = "";
          opened = false;
          waiting?.(false);
          if (r.phase === "failed" && ++failures > 2) {
            say(t("sexcrandr.phone.error", "Render failed"));
            return;
          }
          continue;
        }
        if (r.phase === "same") continue;
        seen = r.seq ?? seen;
        await show(r);
      } catch {
        // The hub went away: its session is over with that connection.
        if (dead) return;
        await pause(1000);
      }
    }
  }

  return {
    start(unavailable: () => void) { onUnavailable = unavailable; layout(); void follow(); },
    fit: fitView,
    // After a save the picture there is stays, and its camera works on. A session that has no picture yet, also one opened again, ends.
    cancel() {
      if (!shown || !opened || !session) return false;
      if (update) void request("cancel", { session, update }).catch(() => {});
      return true;
    },
    destroy() {
      dead = true;
      words.stop();
      clearTimeout(sizing);
      resize.disconnect();
      waiting?.(false);
      if (session) void request("cancel", { session }).catch(() => {});
      box.remove();
    },
  };
}
