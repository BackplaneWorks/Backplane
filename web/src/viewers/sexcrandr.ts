import { mediaCopyButton } from "../media-copy";
import { t, trs } from "../i18n";
import type { HubClient } from "../ws";
import { labels } from "./labels";
import { liveStudio } from "./studio-live";

interface Reply {
  phase: string;
  shots?: string[];
  step?: number;
  total?: number;
  job?: string;
  blob?: string;
  revision?: string;
  standins?: Standins | null;
}

/** Parts the scene draws as simple shapes, having no 3D model of them. */
export interface Standins { count: number; refs: string[] }

export function standinsText(s?: Standins | null): string {
  if (!s?.count) return "";
  const parts = s.refs.join(", ") + (s.count > s.refs.length ? "…" : "");
  return t("sexcrandr.standins", "No 3D model, drawn as simple shapes ({n}): {parts}", { n: s.count, parts });
}

// Resolve the requested board before choosing a renderer. Split may start
// from a schematic, but an explicit Altium board must keep its own path.
export function viewerBoard(selected?: string, project?: string): string {
  return [selected, project].find(path => path && /\.(kicad_pcb|pcbdoc)$/i.test(path)) ?? "";
}

export function studioBoard(selected?: string, project?: string): string {
  const board = viewerBoard(selected, project);
  return /\.kicad_pcb$/i.test(board) ? board : "";
}

export function captureProgress(r: Reply): string {
  const detail = r.total && r.step !== undefined ? ` · ${r.step}/${r.total}` : "";
  const key = ["parts", "geometry", "maps", "solder"].includes(r.phase)
    ? "sexcrandr." + r.phase
    : "sexcrandr.phone." + (["busy", "denoise", "encode"].includes(r.phase) ? r.phase : "render");
  const fallback = r.phase === "busy" ? "Renderer busy. Try again shortly." : t("mech.rendering", "Rendering…");
  return t(key, fallback) + detail;
}

const views = ["hero", "top", "bottom", "front", "right", "back", "left"];
export function cameraOrder(shots: string[]): string[] {
  return [...views.filter(v => shots.includes(v)), ...shots.filter(v => !views.includes(v))];
}

function waitVisible(current: () => boolean, signal?: AbortSignal): Promise<void> {
  if (typeof document === "undefined" || !document.hidden || typeof document.addEventListener !== "function" || !current() || signal?.aborted) return Promise.resolve();
  return new Promise<void>(resolve => {
    const done = () => {
      document.removeEventListener?.("visibilitychange", onVis);
      signal?.removeEventListener("abort", done);
      resolve();
    };
    const onVis = () => { if (!document.hidden || !current()) done(); };
    document.addEventListener("visibilitychange", onVis);
    signal?.addEventListener("abort", done, { once: true });
  });
}

// One check at a time. A camera change or a closed pane invalidates an
// outstanding response, even if the user switches back to the same camera.
// Pauses while the tab is hidden and checks at once when visible again.
export async function watchScene(
  current: () => boolean,
  check: () => Promise<Reply>,
  missing: () => void,
  reload: (revision?: string) => void,
  wait = () => new Promise<void>(resolve => setTimeout(resolve, 650)),
  signal?: AbortSignal,
) {
  while (current() && !signal?.aborted) {
    if (typeof document !== "undefined" && document.hidden) {
      await waitVisible(current, signal);
      if (!current() || signal?.aborted) break;
    } else {
      await wait();
      if (!current() || signal?.aborted) break;
      if (typeof document !== "undefined" && document.hidden) continue;
    }
    let reply: Reply;
    try { reply = await check(); } catch { continue; }
    if (!current() || signal?.aborted || reply.phase === "unavailable") break;
    if (reply.phase === "board") missing();
    if (reply.phase === "changed") { reload(reply.revision); break; }
  }
}

/** What a studio tells its pane. `shown`: it has a picture, so it may cover the regular 3D view. `pending`: a render that `cancel` ends. */
export interface StudioState { text: string; pending: boolean; shown: boolean }
export type Tell = (s: StudioState) => void;

/** SexyRendr for a board: a live camera, or preset stills from a hub whose renderer predates one. */
export function studio(parent: HTMLElement, hub: HubClient, thread: string, pcb: string, tell: Tell = () => {}) {
  let view: ReturnType<typeof stills> = liveStudio(parent, hub, thread, pcb, captureProgress, standinsText, tell);
  let dead = false;
  return {
    /** `onFallback`: this hub cannot render the board. */
    start(onFallback: () => void) {
      view.start(() => {
        if (dead) return;
        view.destroy();
        view = stills(parent, hub, thread, pcb, tell);
        view.start(onFallback);
      });
    },
    fit: () => view.fit(),
    /** Ends the render. False when there is no earlier picture to go back to. */
    cancel: () => view.cancel(),
    destroy() { dead = true; view.destroy(); },
  };
}

// A busy GPU or a broken connection keeps the studio visible and retryable.
function stills(parent: HTMLElement, hub: HubClient, thread: string, pcb: string, tell: Tell) {
  const box = document.createElement("div");
  box.className = "bp-studio";
  const bar = document.createElement("div");
  bar.className = "bp-solid-bar";
  const words = labels(layout);
  function button(label: () => string) {
    const el = document.createElement("button");
    el.className = "bp-v-btn";
    words.set(() => { el.textContent = label(); });
    return el;
  }
  const home = button(() => t("viewer.fit", "Fit"));
  home.onclick = fit;
  const projection = button(() => t("viewer.c.proj.ortho", "Ortho"));
  let ortho = false;
  projection.setAttribute("aria-pressed", "false");
  const project = (on: boolean) => {
    ortho = on;
    projection.setAttribute("aria-pressed", String(on));
    projection.classList.toggle("is-on", on);
  };
  projection.onclick = () => { project(!ortho); run(); };
  const more = button(() => "…");
  words.set(() => more.setAttribute("aria-label", t("common.more", "More")));
  const menu = document.createElement("div");
  menu.className = "bp-studio-menu";
  menu.popover = "auto";
  more.popoverTargetElement = menu;
  menu.ontoggle = () => more.setAttribute("aria-expanded", String(menu.matches(":popover-open")));
  const cameras = new Map<string, HTMLButtonElement>();
  let camera = "";
  // the camera and the projection of the picture on show
  let shot = "", flat = false;
  function layout() {
    // Measure translated controls in their actual font, including browser text scaling.
    bar.style.flexWrap = "nowrap";
    for (const el of cameras.values()) bar.insertBefore(el, more);
    for (const [name, el] of [...cameras].reverse()) {
      if (views.includes(name) && bar.scrollWidth <= bar.clientWidth) break;
      menu.prepend(el);
    }
    bar.style.flexWrap = "";
    const rect = more.getBoundingClientRect();
    menu.style.right = Math.max(0, innerWidth - rect.right) + "px";
    menu.style.top = rect.bottom + "px";
  }
  const resize = new ResizeObserver(layout);
  resize.observe(bar);
  more.addEventListener("click", layout);
  const refresh = button(() => trs("Refresh"));
  const save = document.createElement("a");
  save.className = "bp-v-btn";
  words.set(() => { save.textContent = t("common.save", "Save") + " PNG"; });
  let rendered: Blob | undefined;
  const copy = mediaCopyButton("bp-v-btn", () => rendered ?? "", "render.png", true);
  words.set(() => { copy.textContent = t("common.copy", "Copy"); });
  save.hidden = copy.hidden = true;
  const viewport = document.createElement("div");
  const image = document.createElement("img");
  image.draggable = false;
  const status = document.createElement("span");
  status.role = "status";
  const files = document.createElement("div");
  files.className = "bp-mp-files";
  files.append(save, copy);
  bar.append(home, more, projection, refresh, files);
  viewport.append(image, status);
  box.append(bar, menu, viewport);
  viewport.tabIndex = 0;
  parent.append(box);

  let x = 0, y = 0, zoom = 1, drag: number | undefined;
  function paint() { image.style.transform = `translate(${x}px,${y}px) scale(${zoom})`; }
  function fit() { x = y = 0; zoom = 1; paint(); }
  viewport.ondblclick = fit;
  viewport.onwheel = e => {
    e.preventDefault();
    const rect = viewport.getBoundingClientRect();
    const next = Math.max(1, Math.min(12, zoom * Math.exp(-e.deltaY / 450)));
    x += (e.clientX - rect.left - rect.width / 2 - x) * (1 - next / zoom);
    y += (e.clientY - rect.top - rect.height / 2 - y) * (1 - next / zoom);
    zoom = next;
    if (zoom === 1) fit(); else paint();
  };
  viewport.onpointerdown = e => { viewport.setPointerCapture(e.pointerId); drag = e.pointerId; };
  viewport.onlostpointercapture = () => { drag = undefined; };
  viewport.onpointermove = e => {
    if (e.pointerId === drag) { x += e.movementX; y += e.movementY; paint(); }
  };

  let dead = false, job = "", url = "", generation = 0, halted = false;
  function say(text: string, pending = false) {
    status.textContent = text;
    if (!dead) tell({ text, pending, shown: !!url });
  }
  // `prepared`: of the scene the render under way draws; cancelled then, that save of the board is not rendered again
  let revision: string | undefined, prepared: string | undefined;
  let watchAbort: AbortController | null = null;
  let download = new AbortController();
  const request = (action: import("../methods").Sent<"sexcrandr.pane">["action"], extra = {}) =>
    hub.rpc<Reply>("sexcrandr.pane", { action, thread, pcb, ...extra });
  // a cancel the hub has not answered yet: no check for another save before
  let ending: Promise<unknown> = Promise.resolve();
  function cancel() {
    if (job) ending = request("cancel", { job }).then(r => {
      if (!halted || !r.revision) return;
      prepared = r.revision;
      if (!refresh.disabled) revision = prepared;
    }).catch(() => {});
    job = "";
  }
  async function render(live: boolean, attempted?: string): Promise<boolean> {
    if (dead || refresh.disabled) return true;
    watchAbort?.abort();
    watchAbort = null;
    const active = ++generation;
    prepared = undefined;
    halted = false;
    download = new AbortController();
    projection.disabled = refresh.disabled = true;
    for (const el of cameras.values()) el.disabled = true;
    save.hidden = copy.hidden = true;
    image.hidden = !url;
    image.style.opacity = "0.52";
    say(captureProgress({ phase: "prepare" }), true);
    try {
      const caps = await request("status");
      if (dead || caps.phase === "unavailable") return false;
      if (halted || caps.phase !== "ready") throw Error();
      if (!cameras.size) {
        for (const name of cameraOrder(caps.shots ?? ["hero"])) {
          const label = () => name === "hero" ? t("viewer.c.view.iso", "Iso")
            : t("sexcrandr.shot." + name, t("viewer.c.view." + name, name));
          const el = button(label);
          el.disabled = true;
          el.onclick = () => {
            if (menu.matches(":popover-open")) menu.hidePopover();
            viewport.focus();
            camera = name;
            run();
          };
          cameras.set(name, el);
          if (!camera) camera = name;
        }
        layout();
      }
      for (const [name, el] of cameras) {
        el.classList.toggle("is-on", camera === name);
        el.setAttribute("aria-pressed", String(camera === name));
      }
      let r = await request("start", { shot: camera, ortho, mode: "pathtrace", high: true });
      job = r.job ?? "";
      if (dead || r.phase === "unavailable") return false;
      if (r.phase === "busy") { say(captureProgress(r)); return true; }
      if (!job) throw Error();
      while (!dead && r.phase !== "done") {
        prepared = r.revision ?? prepared;
        if (halted) throw Error();
        if (r.phase === "unavailable") return false;
        if (["failed", "cancelled", "board"].includes(r.phase)) throw Error();
        say(captureProgress(r), true);
        await new Promise(resolve => setTimeout(resolve, 400));
        if (dead) return true;
        r = await request("poll", { job });
      }
      prepared = r.revision ?? prepared;
      if (dead) return true;
      if (halted) throw Error();
      if (!r.blob || !/^\/blob\/[a-zA-Z0-9_-]+$/.test(r.blob)) throw Error();
      say(t("sexcrandr.phone.download", "Downloading…"), true);
      const response = await fetch(r.blob, {signal: download.signal});
      if (!response.ok) throw Error();
      const png = await response.blob();
      if (dead) return true;
      if (halted) throw Error();
      if (url) URL.revokeObjectURL(url);
      rendered = png;
      url = URL.createObjectURL(png);
      image.src = save.href = url;
      save.download = `${pcb.split(/[\\/]/).pop()}-${camera}.png`;
      image.alt = "SexyRendr · " + cameras.get(camera)?.textContent;
      image.hidden = save.hidden = copy.hidden = false;
      revision = r.revision;
      if (!live) fit();
      shot = camera;
      flat = ortho;
      say(standinsText(r.standins));
    } catch {
      revision = prepared ?? attempted ?? revision;
      // the picture there was stays, with the camera it has
      if (url) { camera = shot; project(flat); save.hidden = copy.hidden = false; }
      for (const [name, el] of cameras) {
        el.classList.toggle("is-on", camera === name);
        el.setAttribute("aria-pressed", String(camera === name));
      }
      say(halted ? "" : t("sexcrandr.phone.error", "Render failed"));
    } finally {
      cancel();
      image.style.opacity = "";
      projection.disabled = refresh.disabled = false;
      for (const el of cameras.values()) el.disabled = false;
      if (!dead) layout();
      if (!dead && revision !== undefined) {
        watchAbort = new AbortController();
        void watchScene(
          () => !dead && generation === active,
          () => ending.then(() => request("revision", { revision })),
          () => {
            revision = "";
            image.hidden = save.hidden = copy.hidden = true;
            if (url) URL.revokeObjectURL(url);
            url = "";
            rendered = undefined;
            say(t("android.viewer.noboard", "No board in this project yet"));
          },
          next => run(true, next),
          undefined,
          watchAbort.signal,
        );
      }
    }
    return true;
  }
  let fallback: () => void;
  function run(live = false, attempted?: string) { void render(live, attempted).then(ok => { if (!dead && !ok) fallback(); }); }
  box.onkeydown = e => {
    if (e.metaKey || e.ctrlKey || e.altKey || e.repeat) return;
    const key = e.key.toLowerCase();
    if (key === "home" || key === "f") fit();
    else if (key === "o") projection.click();
    else if (key === "r") refresh.click();
    else if (/^[0-6]$/.test(key)) cameras.get(views[Number(key)])?.click();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  return {
    start(onFallback: () => void) {
      fallback = onFallback;
      refresh.onclick = () => run();
      run();
    },
    fit,
    cancel() { halted = true; download.abort(); cancel(); return !!url; },
    destroy() { dead = true; words.stop(); watchAbort?.abort(); watchAbort = null; rendered = undefined; resize.disconnect(); download.abort(); cancel(); if (url) URL.revokeObjectURL(url); box.remove(); },
  };
}
