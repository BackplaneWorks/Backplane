// The OS sandbox on the web: Settings → Agents → Sandbox (the hub's rows, `sandbox.page`) and a thread's shield badge with
// its inspection popover (`sandbox.thread`). The hub decides every word and every state; this file only draws them.
import { sandboxFolds } from "./sandbox-folds";
import { trs } from "./i18n";

const SVG_NS = "http://www.w3.org/2000/svg";
const SHIELD = "M 20 13 C 20 18 16.5 20.5 12.34 21.95 A 1 1 0 0 1 11.67 21.94 C 7.5 20.5 4 18 4 13 L 4 6 A 1 1 0 0 1 5 5 C 7 5 9.5 3.8 11.24 2.28 A 1.17 1.17 0 0 1 12.76 2.28 C 14.51 3.81 17 5 19 5 A 1 1 0 0 1 20 6 Z";
// The same Lucide shields as assets/icons.json, so every client shows one shape per state.
const ICONS: Record<string, string[]> = {
  "shield": [SHIELD],
  "shield-check": [SHIELD, "M 9 12 L 11 14 L 15 10"],
  "shield-alert": [SHIELD, "M 12 8 L 12 12", "M 12 16 L 12.01 16"],
  "shield-x": [SHIELD, "M 14.5 9.5 L 9.5 14.5", "M 9.5 9.5 L 14.5 14.5"],
  "shield-off": [
    "M 2 2 L 22 22",
    "M 5 5 A 1 1 0 0 0 4 6 L 4 13 C 4 18 7.5 20.5 11.67 21.94 A 1 1 0 0 0 12.34 21.95 C 14.69 21.13 16.82 19.98 18.24 18.24",
    "M 9.309 3.652 A 12.252 12.252 0 0 0 11.24 2.28 A 1.17 1.17 0 0 1 12.76 2.28 C 14.51 3.81 17 5 19 5 A 1 1 0 0 1 20 6 L 20 13 A 9.784 9.784 0 0 1 19.92 14.264",
  ],
};

export interface SandboxButton { label: string; action: string; value: string; on?: boolean }
export interface SandboxField { name: string; hint?: string; value?: string }
export interface SandboxRow {
  label: string; note?: string; buttons?: SandboxButton[]; fields?: SandboxField[];
  tone?: string; intro?: boolean; path?: boolean; project?: string; changed?: boolean;
  icon?: string; value?: string; state?: string; mark?: string; finding?: string;
}
export interface SandboxPage { rows?: SandboxRow[]; machine?: string }
export interface SandboxLine { label: string; text: string }
export interface SandboxDenial { path: string; what: string; text: string; allow?: SandboxButton | null; why_not?: string }
export interface SandboxThread {
  label?: string; icon?: string; state?: string; tone?: string; headline?: string; gaps?: string[]; lines?: SandboxLine[];
  machine?: string; project?: string; project_title?: string; source_text?: string; writable?: string[]; pending?: string;
  applies?: string; denials?: SandboxDenial[]; actions?: SandboxButton[];
}
export type SandboxAct = (action: string, value: string, fields: Record<string, string>, project: string) => Promise<SandboxPage>;

export function shieldIcon(name: string, size = 14): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.8");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("bp-sbx-icon");
  for (const d of ICONS[name] ?? ICONS["shield"]) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

function el(tag: string, cls: string, text?: string): HTMLElement {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}
function toneClass(tone?: string): string { return tone === "ok" ? " bp-sbx-ok" : tone === "warn" ? " bp-sbx-warn" : tone === "bad" ? " bp-sbx-bad" : ""; }
function slug(s: string): string { return s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, ""); }

/** Settings → Agents → Sandbox. Keeps the rows the hub last sent and redraws in place after each press. */
export class SandboxSettings {
  private page: SandboxPage | null = null;
  private error = "";
  private busy = false;
  private typed: Record<string, string> = {};
  private host: HTMLElement | null = null;
  private openFolds = new Set<string>();
  private projectQuery = "";

  constructor(private load: () => Promise<SandboxPage>, private act: SandboxAct, private changed: () => void) {}

  /** Ask the hub again (the page was opened, or something else changed the settings). */
  async refresh(): Promise<void> {
    try { this.page = await this.load(); this.error = ""; }
    catch (e) { if (!this.page) this.error = e instanceof Error ? e.message : String(e); }
    this.draw();
  }

  render(): HTMLElement {
    const sec = el("section", "bp-settings-section bp-sbx-settings");
    sec.setAttribute("data-testid", "settings-sandbox");
    this.host = sec;
    this.draw();
    return sec;
  }

  private async press(b: SandboxButton, row: SandboxRow): Promise<void> {
    if (this.busy) return;
    const fields: Record<string, string> = {};
    for (const f of row.fields ?? []) fields[f.name] = (this.typed[f.name] ?? "").trim();
    this.busy = true; this.error = ""; this.draw();
    try {
      this.page = await this.act(b.action, b.value, fields, row.project ?? "");
      for (const f of row.fields ?? []) delete this.typed[f.name];
      this.changed();
    } catch (e) {
      this.error = e instanceof Error ? e.message : String(e);
    }
    this.busy = false;
    this.draw();
  }

  private draw(): void {
    const sec = this.host;
    if (!sec) return;
    const focus = (document.activeElement as HTMLElement | null)?.getAttribute?.("data-sbx-field") ?? "";
    sec.replaceChildren();
    if (!this.page) {
      sec.appendChild(el("div", "bp-settings-empty" + (this.error ? " bp-bad" : ""), this.error || trs("Checking what this machine can enforce…")));
      return;
    }
    if (this.error) {
      const n = el("div", "bp-settings-row bp-sbx-row bp-sbx-bad");
      n.setAttribute("role", "alert");
      n.setAttribute("data-testid", "sandbox-error");
      const info = el("div", "bp-settings-row-info");
      info.append(el("div", "bp-settings-row-title", trs("Not changed")), el("div", "bp-settings-row-detail", this.error));
      n.appendChild(info);
      sec.appendChild(n);
    }
    const { shown, details, projects } = sandboxFolds(this.page.rows ?? []);
    for (const r of shown) sec.appendChild(this.row(r));
    if (projects.length) sec.appendChild(this.fold("projects", trs("Sandbox by project"), projects, true));
    if (details.length) sec.appendChild(this.fold("details", trs("What the sandbox allows"), details, false));
    if (focus) (sec.querySelector(`[data-sbx-field="${focus}"]`) as HTMLInputElement | null)?.focus();
  }

  /** A shut line over rows seldom needed: how many it holds, and a box to find one by name in a long list. Open or shut is kept while the page is. */
  private fold(id: string, label: string, rows: SandboxRow[], find: boolean): HTMLElement {
    const d = document.createElement("details");
    d.className = "bp-settings-adv bp-sbx-fold";
    d.setAttribute("data-testid", "sandbox-fold-" + id);
    d.open = this.openFolds.has(id);
    d.addEventListener("toggle", () => { if (d.open) this.openFolds.add(id); else this.openFolds.delete(id); });
    const line = el("summary", "bp-settings-adv-toggle");
    line.append(el("span", "bp-settings-adv-label", label), el("span", "bp-settings-adv-count", String(rows.filter((r) => r.project || r.note).length)));
    d.appendChild(line);
    const drawn = rows.map((r) => ({ r, e: this.row(r) }));
    if (find && rows.length > 8) {
      const input = document.createElement("input");
      input.type = "search";
      input.className = "bp-input bp-sbx-input";
      input.placeholder = trs("Search projects…");
      input.setAttribute("aria-label", trs("Search projects…"));
      input.value = this.projectQuery;
      const apply = (): void => { const q = input.value.trim().toLowerCase(); for (const x of drawn) x.e.hidden = !!q && !x.r.label.toLowerCase().includes(q); };
      input.addEventListener("input", () => { this.projectQuery = input.value; apply(); });
      apply();
      d.appendChild(input);
    }
    for (const x of drawn) d.appendChild(x.e);
    return d;
  }

  private row(r: SandboxRow): HTMLElement {
    const heading = !r.intro && !(r.buttons?.length) && !(r.fields?.length) && !r.note && !r.mark;
    if (heading) {
      const h = el("div", "bp-sbx-heading", trs(r.label));
      return h;
    }
    const row = el("div", "bp-settings-row bp-sbx-row" + toneClass(r.tone) + (r.path ? " bp-sbx-path" : "") + (r.intro ? " bp-sbx-intro" : ""));
    row.setAttribute("data-testid", "sandbox-row-" + slug(r.path ? "path" : r.project ? "project" : r.label));
    const info = el("div", "bp-settings-row-info");
    const titleWrap = el("div", "bp-settings-row-title-wrap");
    if (r.icon) { const i = shieldIcon(r.icon, 15); titleWrap.appendChild(i); }
    if (r.mark) { const m = el("span", "bp-sbx-mark", r.mark === "done" ? "✓" : r.mark === "partial" ? "◐" : "✕"); m.setAttribute("aria-hidden", "true"); titleWrap.appendChild(m); }
    const title = el("div", "bp-settings-row-title" + (r.path ? " bp-sbx-mono" : ""), r.path || r.project ? r.label : trs(r.label));
    if (r.path) title.title = r.label;
    titleWrap.appendChild(title);
    if (r.value) titleWrap.appendChild(el("span", "bp-sbx-value", r.value));
    if (r.changed) titleWrap.appendChild(el("span", "bp-sbx-own", trs("Own profile")));
    if (r.finding) titleWrap.appendChild(el("span", "bp-sbx-finding", trs(r.finding === "ok" ? "Available" : r.finding === "partial" ? "Partly" : "Missing")));
    info.appendChild(titleWrap);
    if (r.note) info.appendChild(el("div", "bp-settings-row-detail", trs(r.note)));
    for (const f of r.fields ?? []) {
      const input = document.createElement("input");
      input.type = "text";
      input.className = "bp-input bp-sbx-input";
      input.placeholder = f.hint ?? "";
      input.value = this.typed[f.name] ?? f.value ?? "";
      input.spellcheck = false;
      input.autocapitalize = "off";
      input.setAttribute("aria-label", trs(r.label));
      input.setAttribute("data-sbx-field", f.name);
      input.setAttribute("data-testid", "sandbox-field-" + f.name);
      input.addEventListener("input", () => { this.typed[f.name] = input.value; });
      input.addEventListener("keydown", (e) => { if (e.key === "Enter" && r.buttons?.[0]) { e.preventDefault(); void this.press(r.buttons[0], r); } });
      info.appendChild(input);
    }
    row.appendChild(info);
    const bs = r.buttons ?? [];
    if (bs.length > 1) {
      const g = el("div", "bp-chip-group");
      g.setAttribute("role", "group");
      g.setAttribute("aria-label", r.project ? r.label : trs(r.label));
      for (const b of bs) g.appendChild(this.button(b, r, "bp-chip" + (b.on ? " active" : "")));
      row.appendChild(g);
    } else if (bs.length === 1) {
      row.appendChild(this.button(bs[0], r, bs[0].on ? "bp-btn bp-btn-primary bp-sbx-btn" : "bp-btn-line bp-sbx-btn"));
    }
    return row;
  }

  private button(b: SandboxButton, r: SandboxRow, cls: string): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = cls;
    btn.textContent = trs(b.label);
    btn.disabled = this.busy;
    if (bs_pressed(r, b)) btn.setAttribute("aria-pressed", "true");
    btn.setAttribute("data-testid", "sandbox-btn-" + slug(b.action + "-" + (b.action === "setting" ? b.value.split("=")[1] || "default" : b.label)));
    btn.addEventListener("click", () => { void this.press(b, r); });
    return btn;
  }
}
function bs_pressed(r: SandboxRow, b: SandboxButton): boolean { return (r.buttons?.length ?? 0) > 1 && !!b.on; }

export interface SandboxBadgeHooks {
  /** The open thread, or "" when none. */
  thread: () => string;
  load: (thread: string) => Promise<SandboxThread>;
  act: SandboxAct;
  openSettings: () => void;
}

/** The thread header's shield: profile and mechanism at a glance; a press opens what the sandbox allows, in place. */
export class SandboxBadge {
  readonly el: HTMLElement;
  private btn: HTMLButtonElement;
  private pop: HTMLElement;
  private view: SandboxThread | null = null;
  private shown = "";
  private error = "";
  private busy = false;
  private timer: number | undefined;
  private seq = 0;

  constructor(private hooks: SandboxBadgeHooks) {
    this.el = el("div", "bp-menu-wrap bp-sbx-wrap bp-hidden");
    this.btn = document.createElement("button");
    this.btn.type = "button";
    this.btn.className = "bp-btn-ghost bp-top-act bp-sbx-badge";
    this.btn.setAttribute("data-testid", "sandbox-badge");
    this.btn.setAttribute("aria-haspopup", "dialog");
    this.btn.setAttribute("aria-expanded", "false");
    this.pop = el("div", "bp-popover bp-sbx-pop bp-hidden");
    this.pop.setAttribute("role", "dialog");
    this.pop.setAttribute("aria-label", trs("Sandbox"));
    this.pop.setAttribute("data-testid", "sandbox-popover");
    this.el.append(this.btn, this.pop);
    this.btn.addEventListener("click", (e) => {
      e.stopPropagation();
      if (this.isOpen()) this.close(); else { this.open(); void this.refresh(); }
    });
    this.pop.addEventListener("click", (e) => e.stopPropagation());
    document.addEventListener("click", () => this.close());
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && this.isOpen()) { this.close(); this.btn.focus(); } });
  }

  isOpen(): boolean { return !this.pop.classList.contains("bp-hidden"); }
  open(): void { this.pop.classList.remove("bp-hidden"); this.btn.setAttribute("aria-expanded", "true"); this.drawPop(); }
  close(): void { this.pop.classList.add("bp-hidden"); this.btn.setAttribute("aria-expanded", "false"); }

  /** Ask soon; many calls within the wait make one request. */
  soon(ms = 600): void {
    if (this.timer !== undefined) return;
    this.timer = window.setTimeout(() => { this.timer = undefined; void this.refresh(); }, ms);
  }

  async refresh(): Promise<void> {
    const th = this.hooks.thread();
    const n = ++this.seq;
    if (!th) { this.view = null; this.shown = ""; this.close(); this.draw(); return; }
    if (th !== this.shown) { this.view = null; this.error = ""; this.close(); this.draw(); }
    try {
      const v = await this.hooks.load(th);
      if (n !== this.seq) return;
      this.view = v; this.shown = th;
    } catch {
      if (n !== this.seq) return;
      // a hub without the sandbox (or a thread that went away) has no badge: nothing is claimed
      this.view = null; this.shown = th;
    }
    this.draw();
  }

  private draw(): void {
    const v = this.view;
    this.el.classList.toggle("bp-hidden", !v);
    if (!v) return;
    this.btn.className = "bp-btn-ghost bp-top-act bp-sbx-badge" + toneClass(v.tone) + " bp-sbx-" + (v.state || "off");
    this.btn.setAttribute("data-state", v.state || "off");
    const n = v.denials?.length ?? 0;
    const label = el("span", "bp-sbx-badge-label", trs(v.label ?? ""));
    const kids: Node[] = [shieldIcon(v.icon || "shield"), label];
    if (n > 0) kids.push(el("span", "bp-sbx-count", `${n} ${trs("blocked")}`));
    this.btn.replaceChildren(...kids);
    this.btn.title = v.headline ?? "";
    this.btn.setAttribute("aria-label", `${trs("Sandbox")}: ${v.label ?? ""}. ${v.headline ?? ""}`);
    if (this.isOpen()) this.drawPop();
  }

  private async press(b: SandboxButton): Promise<void> {
    if (b.action === "settings-page") { this.close(); this.hooks.openSettings(); return; }
    if (this.busy) return;
    this.busy = true; this.error = ""; this.drawPop();
    try { await this.hooks.act(b.action, b.value, {}, this.view?.project ?? ""); }
    catch (e) { this.error = e instanceof Error ? e.message : String(e); }
    this.busy = false;
    await this.refresh();
    this.drawPop();
  }

  private drawPop(): void {
    const v = this.view;
    this.pop.replaceChildren();
    if (!v) return;
    const head = el("div", "bp-sbx-pop-head" + toneClass(v.tone));
    head.append(shieldIcon(v.icon || "shield", 18), el("div", "bp-sbx-pop-title", trs(v.label ?? "")));
    if (v.machine) head.appendChild(el("span", "bp-sbx-pop-machine", v.machine));
    this.pop.appendChild(head);
    this.pop.appendChild(el("div", "bp-sbx-pop-headline", trs(v.headline ?? "")));
    for (const g of v.gaps ?? []) this.pop.appendChild(el("div", "bp-sbx-pop-gap", g));
    if (this.error) { const e = el("div", "bp-sbx-pop-gap bp-sbx-bad", this.error); e.setAttribute("role", "alert"); this.pop.appendChild(e); }
    const dl = el("dl", "bp-sbx-lines");
    for (const l of v.lines ?? []) { dl.append(el("dt", "", trs(l.label)), el("dd", "", trs(l.text))); }
    if (v.writable?.length) {
      dl.appendChild(el("dt", "", trs("Writable now")));
      const dd = el("dd", "");
      for (const p of v.writable.slice(0, 6)) { const s = el("div", "bp-sbx-mono bp-sbx-clip", p); s.title = p; dd.appendChild(s); }
      if (v.writable.length > 6) dd.appendChild(el("div", "bp-sbx-more", `+${v.writable.length - 6}`));
      dl.appendChild(dd);
    }
    if (v.source_text) dl.append(el("dt", "", trs("Set by")), el("dd", "", v.source_text));
    this.pop.appendChild(dl);
    if (v.denials?.length) {
      this.pop.appendChild(el("div", "bp-sbx-pop-sub", trs("Blocked in this thread")));
      for (const d of v.denials) {
        const row = el("div", "bp-sbx-denial");
        row.setAttribute("data-testid", "sandbox-denial");
        const text = el("div", "bp-sbx-denial-text", d.text);
        text.title = d.path;
        row.appendChild(text);
        if (d.allow) row.appendChild(this.button(d.allow, "bp-btn-line bp-sbx-btn"));
        else if (d.why_not) row.appendChild(el("div", "bp-sbx-denial-why", d.why_not));
        this.pop.appendChild(row);
      }
    }
    if (v.pending) this.pop.appendChild(el("div", "bp-sbx-pop-pending", v.pending));
    else if (v.applies) this.pop.appendChild(el("div", "bp-sbx-pop-applies", trs(v.applies)));
    const acts = el("div", "bp-sbx-pop-acts");
    for (const a of v.actions ?? []) acts.appendChild(this.button(a, "bp-btn-line bp-sbx-btn"));
    this.pop.appendChild(acts);
  }

  private button(b: SandboxButton, cls: string): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = cls;
    btn.textContent = b.label;
    btn.title = b.label;
    btn.disabled = this.busy;
    btn.setAttribute("data-testid", "sandbox-act-" + slug(b.action === "setting" ? "use-" + (b.value.split("=")[1] || "default") : b.action));
    btn.addEventListener("click", () => { void this.press(b); });
    return btn;
  }
}
