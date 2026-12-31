import { isImeEvent } from "../dom";

type Point = [number, number];
type Mark = {
  label?: string;
  stroke_px: number;
  tool: string;
  color: number;
  intent: string;
  points: Point[];
};
type Camera = {
  center: Point;
  scale: number;
  size: Point;
  key: string;
  light: boolean;
  off: number;
  dim: number;
  lift: number;
};
export type PostMarkup = (
  payload: Camera & {
    marks: Mark[];
    note: string;
    preview?: boolean;
    labels?: string[];
  },
) => Promise<unknown>;

export function world(c: Camera, [x, y]: Point): Point {
  return [
    c.center[0] + (x - c.size[0] / 2) / c.scale,
    c.center[1] + (y - c.size[1] / 2) / c.scale,
  ];
}
export function project(c: Camera, [x, y]: Point): Point {
  return [
    (x - c.center[0]) * c.scale + c.size[0] / 2,
    (y - c.center[1]) * c.scale + c.size[1] / 2,
  ];
}

const palette = {
  Issue: 0xff636b,
  Keepout: 0xffce54,
  Placement: 0x48e6c4,
  Pour: 0x78baff,
  Corridor: 0xce96ff,
};
const tools = ["Pen", "Arrow", "Ellipse", "Box", "Polygon", "Pin", "Pan"];
const icons: Record<string, string> = {
  Pen: "✎",
  Arrow: "↗",
  Ellipse: "◯",
  Box: "□",
  Polygon: "⬠",

  Undo: "↶",
  Redo: "↷",
};
export class Redline {
  private bar = document.createElement("div");
  private note = document.createElement("input");
  private moving?: number;
  private drag?: { start: Point; next: Mark[] };
  private width = 0;
  private tool = "Arrow";
  private intent = "Issue";
  private color = 0xff636b;
  private open = false;
  private marks: Mark[] = [];
  private past: Mark[][] = [];
  private future: Mark[][] = [];
  private pending?: Mark;
  private pointer?: number;
  private busy = false;
  private dead = false;
  private preview = false;
  private error = "";
  private hits: string[] = [];
  private revision = 0;
  constructor(
    private canvas: HTMLCanvasElement,
    private camera: () => Camera,
    private repaint: () => void,
    private post: PostMarkup,
  ) {
    canvas.before(this.bar);
    this.note.placeholder = "Describe the change…";
    this.note.setAttribute("aria-label", "Markup note");
    this.note.maxLength = 4096;
    this.bar.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (isImeEvent(e)) return;
      if (e.key === "Enter" && e.target === this.note)
        void this.send();
      if (e.key === "Escape" && !this.busy) {
        this.open = false;
        this.refresh();
      }
    });
    this.canvas.tabIndex = 0;
    this.canvas.addEventListener("keydown", this.keys);
    this.refresh();
  }
  private keys = (e: KeyboardEvent) => {
    if (isImeEvent(e) || !this.open || this.busy || this.pointer !== undefined) return;
    const i = Number(e.key) - 1;
    if (tools[i] && !this.pending) {
      this.moving = undefined;
      this.tool = tools[i];
      this.refresh();
    } else if (
      e.key === "Enter" &&
      this.pending?.tool === "Polygon" &&
      this.pending.points.length >= 3
    )
      this.commit();
    else if (e.key === "Escape") {
      if (this.moving !== undefined) this.moving = undefined;
      else if (this.pending) this.pending = undefined;
      else this.open = false;
      this.refresh();
    } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z")
      this.bar
        .querySelector<HTMLButtonElement>(
          '[aria-label="' + (e.shiftKey ? "Redo" : "Undo") + '"]',
        )
        ?.click();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  get drawing() {
    return this.open;
  }
  reset() {
    this.moving = undefined;
    this.drag = undefined;
    this.revision++;
    this.hits = [];
    this.marks = [];
    this.past = [];
    this.future = [];
    this.pending = undefined;
    this.pointer = undefined;
    this.busy = false;
    this.error = "";
    this.preview = false;
    this.note.value = "";
    this.open = false;
    this.refresh();
  }
  destroy() {
    this.dead = true;
    this.revision++;
    this.canvas.removeEventListener("keydown", this.keys);
    this.bar.remove();
    this.canvas.parentElement?.classList.remove("bp-mark-active");
  }
  private change(next: Mark[]) {
    this.past.push(this.marks);
    this.marks = next;
    this.future = [];
    this.pending = undefined;
    this.inspect();
    this.refresh();
  }
  private inspect() {
    const rev = ++this.revision;
    this.hits = [];
    this.error = "";
    if (!this.preview || !this.marks.length) return;
    void this.post({
      ...this.camera(),
      marks: this.marks,
      note: "",
      preview: true,
    })
      .then((result) => {
        if (rev !== this.revision) return;
        this.hits = (result as { summaries?: string[] })?.summaries ?? [];
        this.bar
          .querySelectorAll(".bp-hit")
          .forEach(
            (node, i) => (node.textContent = this.hits[i] || "No named item"),
          );
      })
      .catch((e) => {
        if (rev === this.revision) {
          this.error = String(e);
          this.refresh();
        }
      });
  }
  private commit() {
    if (this.pending) this.change([...this.marks, this.pending]);
  }
  private async send() {
    if (this.dead || this.busy || this.pending || !this.marks.length) return;
    const c = this.camera();
    const rev = ++this.revision;
    this.busy = true;
    this.error = "";
    this.refresh();
    try {
      await this.post({
        ...c,
        marks: this.marks,
        labels: this.marks.map((m) => m.label ?? ""),
        note: this.note.value,
      });
      if (this.dead || rev !== this.revision) return;
      if (this.camera().key === c.key) this.reset();
    } catch (e) {
      if (this.dead) return;
      const msg = e instanceof Error ? e.message : String(e);
      if (rev !== this.revision) {
        const sheet = c.key.split(/[\\/]/).pop() || c.key;
        this.error = sheet ? `${sheet}: ${msg}` : msg;
        this.refresh();
        return;
      }
      this.error = msg;
    } finally {
      if (!this.dead && rev === this.revision) {
        this.busy = false;
        this.refresh();
      }
    }
  }
  private toolbar?: HTMLElement;
  dock(toolbar?: HTMLElement) {
    this.toolbar = toolbar;
    if (!this.open && toolbar) toolbar.append(this.bar);
    else if (this.bar.parentElement !== this.canvas.parentElement) this.canvas.before(this.bar);
  }
  private refresh() {
    this.dock(this.toolbar);
    const b = this.bar;
    b.replaceChildren();
    b.className = this.open ? "bp-mark" : "bp-mark bp-mark-launch";
    this.canvas.parentElement?.classList.toggle("bp-mark-active", this.open);
    this.canvas.style.cursor =
      this.open && this.tool !== "Pan" ? "crosshair" : "grab";
    this.repaint();
    const button = (
      label: string,
      act: () => void,
      selected = false,
      disabled = false,
    ) => {
      const el = document.createElement("button");
      el.type = "button";
      el.textContent = icons[label] ?? label;
      if (icons[label]) {
        el.setAttribute("aria-label", label);
        el.className = "bp-mark-tool";
        el.title =
          label +
          (tools.includes(label)
            ? "  [" + (tools.indexOf(label) + 1) + "]"
            : "");
      }
      el.onclick = () => {
        if (this.pointer !== undefined) return;
        this.moving = undefined;
        act();
      };
      el.disabled = disabled || this.busy;
      if (selected) el.setAttribute("aria-pressed", "true");
      b.append(el);
      return el;
    };
    if (!this.open) {
      button(this.marks.length ? "Resume markup" : "✎  Mark up", () => {
        this.open = true;
        this.refresh();
      });
      if (this.error) {
        const err = document.createElement("span");
        err.className = "bp-mark-err";
        err.setAttribute("role", "alert");
        err.textContent = this.error;
        b.append(err);
      }
      return;
    }
    const poly = this.pending?.tool === "Polygon";
    for (const tool of tools)
      button(
        tool,
        () => {
          this.tool = tool;
          this.refresh();
          this.canvas.focus();
        },
        tool === this.tool,
        poly,
      );
    const history = document.createElement("div");
    history.className = "bp-mark-group";
    const styles = document.createElement("div");
    styles.className = "bp-mark-group";
    if (poly)
      button(
        "Finish polygon",
        () => this.commit(),
        true,
        (this.pending?.points.length ?? 0) < 3,
      );
    const select = document.createElement("select");
    select.setAttribute("aria-label", "Intent");
    for (const label of ["Issue", "Keepout", "Placement", "Pour", "Corridor"])
      select.add(new Option(label, label, false, this.intent === label));
    select.disabled = this.busy || poly;
    select.onchange = () => {
      this.intent = select.value;
      this.color = palette[this.intent as keyof typeof palette];
      this.refresh();
    };
    select.style.borderColor = "#" + this.color.toString(16);
    styles.append(select);
    const size = button(
      ["Medium", "Bold", "Fine"][this.width],
      () => {
        this.width = (this.width + 1) % 3;
        this.refresh();
      },
      false,
      poly,
    );
    size.title = "Stroke width · " + size.textContent;
    size.setAttribute("aria-label", size.textContent!);
    size.textContent = "";
    const sample = document.createElement("span");
    sample.style.cssText =
      "display:block;width:17px;background:currentColor;height:" +
      [2.6, 4.5, 1.5][this.width] +
      "px";
    size.append(sample);
    styles.append(size);
    for (const [label, color] of Object.entries({
      Coral: 0xff636b,
      Gold: 0xffce54,
      Mint: 0x48e6c4,
      Sky: 0x78baff,
    })) {
      const el = button(
        "",
        () => {
          this.color = color;
          this.refresh();
        },
        color === this.color,
        poly,
      );
      el.setAttribute("aria-label", label);
      el.className = "bp-ink";
      styles.append(el);
      el.title = label + " · override stroke color";
      el.style.setProperty("--ink", "#" + color.toString(16));
    }
    history.append(
      button(
        "Undo",
        () => {
          if (this.pending) {
            if (this.pending.points.pop() && !this.pending.points.length)
              this.pending = undefined;
          } else {
            this.future.push(this.marks);
            this.marks = this.past.pop()!;
            this.inspect();
          }
          this.refresh();
        },
        false,
        !this.pending && !this.past.length,
      ),
    );
    history.append(
      button(
        "Redo",
        () => {
          this.past.push(this.marks);
          this.marks = this.future.pop()!;
          this.inspect();
          this.refresh();
        },
        false,
        !!this.pending || !this.future.length,
      ),
    );
    history.append(
      button(
        "Clear",
        () => this.change([]),
        false,
        !this.marks.length && !this.pending,
      ),
    );
    const close = button("Close", () => {
      this.open = false;
      this.refresh();
    });
    close.title = "Hide markup · Esc";
    history.append(close);
    b.append(styles, history);
    const row = document.createElement("div");
    row.className = "bp-mark-row";
    const message = document.createElement("span");
    message.textContent =
      (this.moving !== undefined
        ? "Drag to move " + this.marks[this.moving].tool + " · Esc cancels"
        : "") ||
      this.error ||
      (poly
        ? "Click vertices · Finish to close"
        : this.marks.length + " marks · mm + PNG");
    message.title = message.textContent;
    this.note.disabled = this.busy;
    if (this.marks.length && !poly && !this.error) {
      row.append(
        button(
          message.textContent,
          () => {
            this.preview = !this.preview;
            this.inspect();
            this.refresh();
          },
          this.preview,
        ),
      );
    } else row.append(message);
    row.append(this.note);
    row.append(
      button(
        this.busy ? "Sending…" : "Send to thread",
        () => void this.send(),
        true,
        !!this.pending || !this.marks.length,
      ),
    );
    b.append(row);
    if (this.preview && this.marks.length) {
      const preview = document.createElement("div");
      preview.className = "bp-mark-review";
      const c = this.camera();
      preview.textContent =
        (c.key.startsWith("1|") ? "Schematic" : "Board") +
        " · " +
        (c.lift === 255 ? "Visible layers" : "Layer " + c.lift) +
        " · PNG + geometry with part and net hits";
      let pin = 0;
      for (const [i, mark] of this.marks.entries()) {
        const line = document.createElement("div");
        const tag = document.createElement("b");
        tag.style.color = "#" + mark.color.toString(16);
        tag.textContent = "● ";
        const coords = mark.points
          .slice(0, 3)
          .map(([x, y]) => x.toFixed(2) + ", " + y.toFixed(2))
          .join(" → ");
        line.append(
          tag,
          mark.tool +
            (mark.tool === "Pin" ? " " + ++pin : "") +
            " · " +
            mark.intent +
            " · " +
            coords +
            (mark.points.length > 3
              ? " … " + mark.points.length + " points"
              : "") +
            " mm",
        );
        const hit = document.createElement("span");
        hit.className = "bp-hit";
        hit.textContent = this.hits[i] ?? "Finding hits…";
        const edit = document.createElement("input");
        edit.maxLength = 45;
        edit.placeholder = "Label";
        edit.setAttribute("aria-label", "Label " + (i + 1));
        edit.value = mark.label ?? "";
        edit.oninput = () => {
          this.marks = this.marks.map((v, j) =>
            j === i ? { ...v, label: edit.value } : v,
          );
          this.repaint();
        };
        line.title = coords + " mm";
        line.className = "bp-mark-line";
        const name = document.createElement("span");
        name.append(tag, mark.tool + " · " + mark.intent);
        line.replaceChildren(
          name,
          hit,
          edit,
          button(
            "Move",
            () => {
              this.moving = i;
              this.preview = false;
              this.refresh();
              this.canvas.focus();
            },
            false,
            !!this.pending,
          ),
          button("Delete", () =>
            this.change(this.marks.filter((_, j) => j !== i)),
          ),
        );
        preview.append(line);
      }
      b.append(preview);
    }
  }
  event(e: PointerEvent) {
    if (!this.open || (this.tool === "Pan" && this.moving === undefined))
      return false;
    const rect = this.canvas.getBoundingClientRect();
    const c = this.camera();
    const p = world(c, [e.clientX - rect.left, e.clientY - rect.top]);
    if (e.type === "pointerdown") {
      if (e.button !== 0) return false;
      if (this.busy || this.pointer !== undefined) return true;
      this.canvas.focus();
      this.canvas.setPointerCapture(e.pointerId);
      this.pointer = e.pointerId;
      if (this.moving !== undefined) {
        this.drag = { start: p, next: this.marks };
        return true;
      }
      this.pending ??= {
        stroke_px: [2.6, 4.5, 1.5][this.width],
        tool: this.tool,
        intent: this.intent,
        color: this.color,
        points: [],
      };
      this.pending.points.push(p);
    }
    if (this.pointer !== e.pointerId) return false;
    if (this.drag && this.moving !== undefined) {
      const [a, b] = this.drag.start;
      const next = this.marks.map(
        (m, i): Mark =>
          i === this.moving
            ? {
                ...m,
                points: m.points.map(
                  ([x, y]): Point => [x + (p[0] - a), y + (p[1] - b)],
                ),
              }
            : m,
      );
      this.drag.next = next;
      if (e.type === "pointerup" || e.type === "pointercancel") {
        this.drag = undefined;
        this.pointer = undefined;
        this.moving = undefined;
        if (e.type === "pointerup") this.change(next);
        else this.refresh();
      } else this.repaint();
      return true;
    }
    if (!this.pending) return false;
    const q = this.pending.points;
    if (e.type === "pointercancel") {
      this.pending = undefined;
      this.pointer = undefined;
      this.refresh();
      return true;
    }
    if (this.tool === "Pen") {
      const [x, y] = q[q.length - 1];
      if (Math.hypot(x - p[0], y - p[1]) * c.scale >= 1.5) q.push(p);
    } else if (this.tool !== "Polygon" && this.tool !== "Pin") q[1] = p;
    if (e.type === "pointerup") {
      this.pointer = undefined;
      if (this.tool === "Polygon") this.refresh();
      else this.commit();
    }
    this.repaint();
    return true;
  }
  paint(ctx: CanvasRenderingContext2D) {
    if (!this.open) return;
    const c = this.camera();
    let n = 0;
    ctx.save();
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    const labels: { x: number; y: number; text: string; ink: string }[] = [];
    const occupied: [number, number, number][] = [];
    for (const mark of [
      ...(this.drag?.next ?? this.marks),
      ...(this.pending ? [this.pending] : []),
    ]) {
      const points = mark.points.map((p) => project(c, p));
      const [x, y] = points[0],
        [u, v] = points.at(-1)!;
      const ink = "#" + mark.color.toString(16);
      ctx.setLineDash([]);
      if (mark.label) labels.push({ x, y, text: mark.label, ink });
      ctx.beginPath();
      if (mark.tool === "Pin") {
        occupied.push([x - 15, y - 15, 30]);
        ctx.arc(x, y, 13, 0, 2 * Math.PI);
        ctx.fillStyle = ink;
        ctx.fill();
        ctx.strokeStyle = "#101722";
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.fillStyle = "#101722";
        ctx.font = "bold 15px system-ui";
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText(String(++n), x, y);
        continue;
      }
      if (mark.tool === "Ellipse")
        ctx.ellipse(
          (x + u) / 2,
          (y + v) / 2,
          Math.abs(u - x) / 2,
          Math.abs(v - y) / 2,
          0,
          0,
          2 * Math.PI,
        );
      else if (mark.tool === "Box") ctx.rect(x, y, u - x, v - y);
      else {
        ctx.moveTo(x, y);
        for (const p of points) ctx.lineTo(...p);
        if (mark.tool === "Polygon") ctx.closePath();
        if (mark.tool === "Arrow") {
          const a = Math.atan2(y - v, x - u);
          for (const t of [a - 0.48, a + 0.48]) {
            ctx.moveTo(u, v);
            ctx.lineTo(u + 15 * Math.cos(t), v + 15 * Math.sin(t));
          }
        }
      }
      if (["Polygon", "Box", "Ellipse"].includes(mark.tool)) {
        ctx.fillStyle = ink + (mark.intent === "Issue" ? "0c" : "1f");
        if (["Placement", "Keepout"].includes(mark.intent))
          ctx.setLineDash([mark.intent === "Keepout" ? 3 : 10, 5]);
        ctx.fill("evenodd");
      }
      ctx.strokeStyle = "#101722";
      if (mark.intent === "Corridor") {
        ctx.strokeStyle = ink + "48";
        ctx.lineWidth = 18;
        ctx.stroke();
        ctx.strokeStyle = "#101722";
      }
      ctx.lineWidth = mark.stroke_px + 2.4;
      ctx.stroke();
      ctx.strokeStyle = ink;
      ctx.lineWidth = mark.stroke_px;
      ctx.stroke();
      if (mark === this.pending && mark.tool === "Polygon")
        for (const p of points) {
          ctx.beginPath();
          ctx.arc(...p, 4, 0, 2 * Math.PI);
          ctx.fillStyle = ink;
          ctx.fill();
        }
    }
    ctx.font = "bold 12px system-ui";
    ctx.textAlign = "left";
    ctx.textBaseline = "middle";
    for (const { x, y, text, ink } of labels) {
      const t = text.slice(0, 18);
      const w = ctx.measureText(t).width + 12;
      for (const [l, v] of [
        [x + 18, y],
        [x - w - 18, y],
        [x - w / 2, y - 28],
        [x - w / 2, y + 28],
      ]) {
        if (
          l < 0 ||
          v < 10 ||
          l + w > c.size[0] ||
          v + 10 > c.size[1] ||
          occupied.some(
            ([a, b, d]) =>
              l < a + d + 2 && l + w + 2 > a && v + 12 > b && v - 12 < b + 30,
          )
        )
          continue;
        occupied.push([l, v - 10, w]);
        ctx.fillStyle = "#101722";
        ctx.fillRect(l, v - 10, w, 20);
        ctx.fillStyle = ink;
        ctx.fillText(t, l + 6, v);
        break;
      }
    }
    ctx.restore();
  }
}
