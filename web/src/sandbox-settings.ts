// Settings → Agents → Sandbox (moved to its own module so app.js keeps only SandboxBadge).
import { sandboxFolds } from "./sandbox-folds";
import { isImeEvent } from "./dom";
import { trs } from "./i18n";
import { shieldIcon, type SandboxAct, type SandboxButton, type SandboxPage, type SandboxRow } from "./sandbox";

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
      input.addEventListener("keydown", (e) => { if (!isImeEvent(e) && e.key === "Enter" && r.buttons?.[0]) { e.preventDefault(); void this.press(r.buttons[0], r); } });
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

