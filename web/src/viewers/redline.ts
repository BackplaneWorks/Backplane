type Point = [number, number];
type Mark = { tool: string; color: number; intent: string; points: Point[] };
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
  payload: Camera & { marks: Mark[]; note: string },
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

export class Redline {
  private bar = document.createElement("div");
  private note = document.createElement("input");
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
  private preview = false;
  private error = "";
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
      if (e.key === "Enter" && e.target === this.note && !e.isComposing)
        void this.send();
      if (e.key === "Escape" && !this.busy) {
        this.open = false;
        this.refresh();
      }
    });
    this.refresh();
  }
  get drawing() {
    return this.open;
  }
  reset() {
    this.marks = [];
    this.past = [];
    this.future = [];
    this.pending = undefined;
    this.pointer = undefined;
    this.error = "";
    this.preview = false;
    this.note.value = "";
    this.open = false;
    this.refresh();
  }
  destroy() {
    this.bar.remove();
    this.canvas.parentElement?.classList.remove("bp-mark-active");
  }
  private change(next: Mark[]) {
    this.past.push(this.marks);
    this.marks = next;
    this.future = [];
    this.pending = undefined;
    this.refresh();
  }
  private commit() {
    if (this.pending) this.change([...this.marks, this.pending]);
  }
  private async send() {
    if (this.busy || this.pending || !this.marks.length) return;
    const c = this.camera();
    this.busy = true;
    this.error = "";
    this.refresh();
    try {
      await this.post({ ...c, marks: this.marks, note: this.note.value });
      if (this.camera().key === c.key) this.reset();
    } catch (e) {
      this.error = e instanceof Error ? e.message : String(e);
    } finally {
      this.busy = false;
      this.refresh();
    }
  }
  private refresh() {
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
      el.textContent = label;
      el.onclick = act;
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
      return;
    }
    const poly = this.pending?.tool === "Polygon";
    for (const tool of [
      "Pen",
      "Arrow",
      "Ellipse",
      "Box",
      "Polygon",
      "Pin",
      "Pan",
    ])
      button(
        tool,
        () => {
          this.tool = tool;
          this.refresh();
        },
        tool === this.tool,
        poly,
      );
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
    };
    b.append(select);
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
      el.title = label;
      el.style.setProperty("--ink", "#" + color.toString(16));
    }
    button(
      "Undo",
      () => {
        if (this.pending) {
          if (this.pending.points.pop() && !this.pending.points.length)
            this.pending = undefined;
        } else {
          this.future.push(this.marks);
          this.marks = this.past.pop()!;
        }
        this.refresh();
      },
      false,
      !this.pending && !this.past.length,
    );
    button(
      "Redo",
      () => {
        this.past.push(this.marks);
        this.marks = this.future.pop()!;
        this.refresh();
      },
      false,
      !!this.pending || !this.future.length,
    );
    button(
      "Clear",
      () => this.change([]),
      false,
      !this.marks.length && !this.pending,
    );
    button("×", () => {
      this.open = false;
      this.refresh();
    }).title = "Hide markup";
    const row = document.createElement("div");
    row.className = "bp-mark-row";
    const message = document.createElement("span");
    message.textContent =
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
      for (const mark of this.marks) {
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
        preview.append(line);
      }
      b.append(preview);
    }
  }
  event(e: PointerEvent) {
    if (!this.open || this.tool === "Pan") return false;
    const rect = this.canvas.getBoundingClientRect();
    const c = this.camera();
    const p = world(c, [e.clientX - rect.left, e.clientY - rect.top]);
    if (e.type === "pointerdown") {
      if (e.button !== 0) return false;
      if (this.busy || this.pointer !== undefined) return true;
      this.canvas.setPointerCapture(e.pointerId);
      this.pointer = e.pointerId;
      this.pending ??= {
        tool: this.tool,
        intent: this.intent,
        color: this.color,
        points: [],
      };
      this.pending.points.push(p);
    }
    if (this.pointer !== e.pointerId || !this.pending) return false;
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
    for (const mark of [
      ...this.marks,
      ...(this.pending ? [this.pending] : []),
    ]) {
      const points = mark.points.map((p) => project(c, p));
      const [x, y] = points[0],
        [u, v] = points.at(-1)!;
      const ink = "#" + mark.color.toString(16);
      ctx.beginPath();
      if (mark.tool === "Pin") {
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
        ctx.fillStyle = ink + "24";
        ctx.fill("evenodd");
      }
      ctx.strokeStyle = "#101722";
      ctx.lineWidth = 6;
      ctx.stroke();
      ctx.strokeStyle = ink;
      ctx.lineWidth = 3;
      ctx.stroke();
      if (mark === this.pending && mark.tool === "Polygon")
        for (const p of points) {
          ctx.beginPath();
          ctx.arc(...p, 4, 0, 2 * Math.PI);
          ctx.fillStyle = ink;
          ctx.fill();
        }
    }
    ctx.restore();
  }
}
