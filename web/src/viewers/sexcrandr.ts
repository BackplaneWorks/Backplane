import { t, trs } from "../i18n";
import type { HubClient } from "../ws";

interface Reply {
  phase: string;
  shots?: string[];
  step?: number;
  total?: number;
  job?: string;
  blob?: string;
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

// Only an explicit capability miss selects the old mesh. A busy GPU or a broken
// connection keeps the studio visible and retryable.
export function studio(parent: HTMLElement, hub: HubClient, thread: string, pcb: string) {
  const box = document.createElement("div");
  box.className = "bp-studio";
  const bar = document.createElement("div");
  bar.className = "bp-solid-bar";
  const camera = document.createElement("select");
  camera.setAttribute("aria-label", t("sexcrandr.phone.shot", "Camera"));
  const refresh = document.createElement("button");
  refresh.className = "bp-v-btn";
  refresh.textContent = trs("Refresh");
  const save = document.createElement("a");
  save.className = "bp-v-btn";
  save.textContent = t("common.save", "Save") + " PNG";
  save.hidden = true;
  const viewport = document.createElement("div");
  const image = document.createElement("img");
  image.draggable = false;
  const status = document.createElement("span");
  status.role = "status";
  bar.append("SexyRendr", camera, refresh, save);
  viewport.append(image, status);
  box.append(bar, viewport);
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

  let dead = false, job = "", url = "";
  const download = new AbortController();
  const request = (action: string, extra = {}) =>
    hub.rpc<Reply>("sexcrandr.pane", { action, thread, pcb, ...extra });
  function cancel() {
    if (job) void request("cancel", { job }).catch(() => {});
    job = "";
  }
  async function render(): Promise<boolean> {
    if (dead || refresh.disabled) return true;
    refresh.disabled = camera.disabled = true;
    save.hidden = true;
    image.hidden = true;
    status.textContent = captureProgress({ phase: "prepare" });
    try {
      const caps = await request("status");
      if (dead || caps.phase === "unavailable") return false;
      if (caps.phase !== "ready") throw Error();
      if (!camera.length) for (const shot of caps.shots ?? ["hero"]) {
        camera.add(new Option(t("sexcrandr.phone." + shot, t("viewer.c.view." + shot, shot)), shot));
      }
      let r = await request("start", { shot: camera.value, mode: "pathtrace", high: true });
      job = r.job ?? "";
      if (dead || r.phase === "unavailable") return false;
      if (r.phase === "busy") { status.textContent = captureProgress(r); return true; }
      if (!job) throw Error();
      while (!dead && r.phase !== "done") {
        if (r.phase === "unavailable") return false;
        if (["failed", "cancelled", "board"].includes(r.phase)) throw Error();
        status.textContent = captureProgress(r);
        await new Promise(resolve => setTimeout(resolve, 400));
        if (dead) return true;
        r = await request("poll", { job });
      }
      if (dead) return true;
      if (!r.blob || !/^\/blob\/[a-zA-Z0-9_-]+$/.test(r.blob)) throw Error();
      status.textContent = t("sexcrandr.phone.download", "Downloading…");
      const response = await fetch(r.blob, {signal: download.signal});
      if (!response.ok) throw Error();
      const png = await response.blob();
      if (dead) return true;
      if (url) URL.revokeObjectURL(url);
      url = URL.createObjectURL(png);
      image.src = save.href = url;
      save.download = `${pcb.split(/[\\/]/).pop()}-${camera.value}.png`;
      image.alt = "SexyRendr · " + camera.selectedOptions[0].text;
      image.hidden = save.hidden = false;
      fit();
      status.textContent = "";
    } catch {
      status.textContent = t("sexcrandr.phone.error", "Render failed");
    } finally {
      cancel();
      refresh.disabled = camera.disabled = false;
    }
    return true;
  }
  return {
    start(fallback: () => void) {
      const run = () => void render().then(ok => { if (!dead && !ok) fallback(); });
      refresh.onclick = camera.onchange = run;
      run();
    },
    fit,
    destroy() { dead = true; download.abort(); cancel(); if (url) URL.revokeObjectURL(url); box.remove(); },
  };
}
