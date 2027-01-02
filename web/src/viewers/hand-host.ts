// What the modes and marks of a phone (mark-hand.ts) ask the viewer pane: the file on show, where marks go, and what a box holds.
// Part of the mark-hand.js chunk, so the pane itself carries none of it.

import type { ViewerHostApi } from "../app";
import { t } from "../i18n";
import { boxBlock, markBlock, wireMarks, type MarkRect } from "./design-marks";
import { MarkHand, type Boxed, type HandHost, type HandView } from "./mark-hand";
import type { Plot2DViewer } from "./plot2d";
import type { Solid3DViewer } from "./solid3d";

/** The pane as it is now. */
export interface HandFacts {
  page: string; threadId: string; selectedMech: string; selectedPath: string;
  filesInfo: { root?: string; pcb?: string; sch?: string };
  activePlotKey: string; activeKeys: Set<string>; watchGen: number;
  plot2d: Plot2DViewer | null; solid3d: Solid3DViewer | null;
}

function handHost(model: boolean, api: ViewerHostApi, now: () => HandFacts, clearProbe: () => void, setBanner: (text: string, bad: boolean) => void): HandHost {
  const kind = now().page, asPicture = model || kind === "gerbers";
  function file(): string {
    const { page, selectedMech, selectedPath, filesInfo: f } = now();
    const path = model ? (page === "mech" ? selectedMech : selectedPath || f.pcb || "") : selectedPath || (page === "schematic" ? f.sch : f.pcb) || "";
    const root = f.root ? f.root.replace(/\/+$/, "") + "/" : "";
    return root && path.startsWith(root) ? path.slice(root.length) : path;
  }
  const titleOf = (names: string[]) => names.length > 4 ? `${names.slice(0, 4).join(", ")} +${names.length - 4}` : names.join(", ");
  async function boxPlot(r: MarkRect): Promise<Boxed | null> {
    const { plot2d, activePlotKey, watchGen } = now();
    if (!plot2d || !activePlotKey) return null;
    const c = plot2d.camera(), mm = (x: number, y: number) => [c.center[0] + (x - c.size[0] / 2) / c.scale, c.center[1] + (y - c.size[1] / 2) / c.scale];
    const a = mm(r.l, r.t), b = mm(r.r, r.b);
    const got = await api.hub.rpc<Record<"refs" | "symbols" | "labels" | "nets" | "pins" | "tracks" | "vias", string[] | undefined> & { matches?: [number, number][]; truncated?: boolean }>("viewer.box_select",
      { key: activePlotKey, min_x: a[0], min_y: a[1], max_x: b[0], max_y: b[1], ...(c.off ? { layer_bits: ~c.off >>> 0 } : {}) });
    if (watchGen !== now().watchGen) return null;
    clearProbe();
    now().plot2d?.setHighlights(got.matches ?? []);
    const refs = got.refs ?? [], symbols = got.symbols ?? [], parts = refs.length ? refs : symbols.length ? symbols : got.labels?.length ? got.labels : got.nets ?? [];
    return {
      title: titleOf(parts),
      block: boxBlock(`${kind} ${file()}`, [["refs", refs], ["symbols", symbols.filter((s) => !refs.includes(s))], ["labels", got.labels], ["nets", got.nets], ["pins", got.pins], ["tracks", got.tracks], ["vias", got.vias]],
        [`box: ${a[0].toFixed(2)},${a[1].toFixed(2)} → ${b[0].toFixed(2)},${b[1].toFixed(2)} mm`, ...(got.truncated ? ["(the list is cut: the box holds more)"] : [])]),
    };
  }
  async function boxModel(r: MarkRect): Promise<Boxed | null> {
    const { solid3d, activeKeys } = now(), key = Array.from(activeKeys)[0] || "";
    if (!solid3d || !key) return null;
    const [w, h] = solid3d.size();
    const got = await api.hub.rpc<{ hit_bodies?: number[] }>("viewer.mech_select",
      { key, camera_pose: solid3d.hubPose(), min_x: (r.l / w) * 2 - 1, max_x: (r.r / w) * 2 - 1, min_y: 1 - (r.b / h) * 2, max_y: 1 - (r.t / h) * 2 });
    const bodies = got.hit_bodies ?? [];
    return { title: titleOf(bodies.map((i) => t("viewer.c.body.n", "Body {n}", { n: i + 1 }))), block: boxBlock(`mech ${file()}`, [["mesh bodies", bodies.map((i) => `Body ${i + 1}`)]]) };
  }
  const key = (): string => {
    const { threadId, activePlotKey: plot } = now();
    return model ? `${threadId}\n${kind}\n${file()}` : kind === "gerbers" || (/^[01]\|/.test(plot) && !plot.includes("|diff\n")) ? `${threadId}\n${plot}` : "";
  };
  return {
    model, key,
    ...(asPicture && !api.sendPicture ? {} : {
      send: async (book, note) => {
        const { threadId, plot2d, solid3d } = now();
        if (!asPicture && plot2d) {
          const sent = wireMarks(book.marks, note, api.hub.hasFeature("textMarks"));
          await api.hub.rpc("viewer.redline", { thread: threadId, ...plot2d.camera(), ...sent });
          return;
        }
        const marks = book.marks, of = key(); // as they are in the picture, whatever is drawn while it is made
        const png = model ? await solid3d?.hand?.png() : await plot2d?.hand?.png();
        // (the picture goes to the thread that is open: not when that, or the file, changed while it was made)
        if (!png || key() !== of) throw new Error(t("gpui.redline.error", "Could not send the markup"));
        const view = !model ? "Gerber files" : kind === "mech" ? "model" : "3D view";
        await api.sendPicture!([note, markBlock(marks, view, model ? file() : "")].filter(Boolean).join("\n\n"), png);
      },
    }),
    ...(api.hub.hasFeature("boxSelect") && (model ? kind === "mech" : kind !== "gerbers") ? { box: (r: MarkRect) => (model ? boxModel(r) : boxPlot(r)) } : {}),
    boxed: () => now().plot2d?.setHighlights([]),
    ...(api.insertDraft ? { attach: (block: string) => { api.insertDraft!(block); setBanner(t("viewer.box.attached", "Added to the message"), false); window.setTimeout(() => setBanner("", false), 2500); } } : {}),
  };
}

/** A plot, in its own camera. */
function plotView(plot: Plot2DViewer): HandView {
  const c = plot.canvas;
  return {
    canvas: c,
    draw: () => plot.draw(),
    view: () => {
      const w = c.clientWidth, h = c.clientHeight;
      return w && h && plot.frame ? { w, h, x: w / 2 - plot.cx * plot.scale, y: h / 2 - plot.cy * plot.scale, scale: plot.scale * 1000 } : null;
    },
    panBy: (dx, dy) => { plot.cx -= dx / plot.scale; plot.cy -= dy / plot.scale; plot.userMoved = true; plot.scheduleDraw(); },
    keep: () => { const { cx, cy, scale, userMoved } = plot; return () => { Object.assign(plot, { cx, cy, scale, userMoved }); plot.scheduleDraw(); }; },
  };
}

/** The modes and marks over a plot, or over a model (which brings its own view). */
export function markHand(view: HandView | Plot2DViewer, ...pane: [ViewerHostApi, () => HandFacts, () => void, (text: string, bad: boolean) => void]): MarkHand {
  const plot = "camera" in view;
  return new MarkHand(handHost(!plot, ...pane), plot ? plotView(view) : view);
}
