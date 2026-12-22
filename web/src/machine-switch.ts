// The sidebar's machine switcher: one control over the list that says which machines' work is shown and, open, changes it. The machines are the
// hub's chips (`sidebar.sections` `machines`, the desktop's own: labels no two machines share); a pick goes back as `machine`. A browser is always
// on the hub that served it, so linking another machine or hub is Settings, Machines.
import { t } from "./i18n";

export interface MachineChip {
  /** "" every machine, "@here" the hub's own, else the machine's name: what is sent, never what is drawn. */
  value: string;
  label: string;
  on: boolean;
  away: boolean;
  hint: string;
}

const PICK_KEY = "bp.machine.pick";
export const HERE = "@here";

/** The hub's chips; none when no machine is linked (one machine is nothing to choose from). */
export function machineChips(raw: unknown): MachineChip[] {
  if (!Array.isArray(raw)) return [];
  const s = (v: unknown): string => (typeof v === "string" ? v : "");
  const list = raw
    .filter((m): m is Record<string, unknown> => !!m && typeof m === "object")
    .map((m) => ({ value: s(m.value), label: s(m.label), on: m.on === true, away: m.away === true, hint: s(m.hint) }))
    .filter((m) => m.label !== "");
  return list.length < 2 ? [] : list;
}

/** What the closed control says: the machine shown, all of them, or with none linked the hub itself. */
export function switcherShown(chips: MachineChip[], hostName: string): { label: string; away: boolean } {
  if (chips.length === 0) return { label: hostName || t("gpui.this.computer", "This computer"), away: false };
  const on = chips.find((m) => m.on && m.value !== "");
  return on ? { label: on.label, away: on.away } : { label: t("machines.switch.all", "All machines"), away: false };
}

export function loadMachinePick(): string {
  try { return globalThis.localStorage?.getItem(PICK_KEY) ?? ""; } catch { return ""; }
}
export function saveMachinePick(value: string): void {
  try {
    if (value) globalThis.localStorage?.setItem(PICK_KEY, value);
    else globalThis.localStorage?.removeItem(PICK_KEY);
  } catch { /* no storage */ }
}

export interface MachineSwitchCallbacks {
  onPick: (value: string) => void;
  /** Settings, Machines: `add` at the part that links one. */
  onManage: (add: boolean) => void;
}

function icon(paths: string[], cls: string): SVGSVGElement {
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", cls);
  svg.setAttribute("aria-hidden", "true");
  for (const d of paths) {
    const p = document.createElementNS(NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}
const LAPTOP = ["M4 5h16v11H4z", "M2 20h20"];
const CHEVRON = ["M6 9l6 6 6-6"];
const CHECK = ["M5 12l5 5L20 7"];

export class MachineSwitch {
  public readonly button = document.createElement("button");
  public readonly menu = document.createElement("div");
  private chips: MachineChip[] = [];
  private hostName = "";
  private open = false;

  constructor(private readonly cb: MachineSwitchCallbacks) {
    this.button.type = "button";
    this.button.className = "bp-machine-switch";
    this.button.setAttribute("data-testid", "machine-switch");
    this.button.setAttribute("aria-haspopup", "menu");
    this.menu.popover = "auto";
    this.menu.className = "bp-app-menu bp-machine-menu";
    this.menu.setAttribute("role", "menu");
    this.menu.setAttribute("data-testid", "machine-menu");
    this.button.popoverTargetElement = this.menu;
    this.menu.addEventListener("beforetoggle", (e) => {
      const open = (e as ToggleEvent).newState === "open";
      this.open = open;
      this.button.setAttribute("aria-expanded", String(open));
      if (!open) return;
      this.drawMenu();
      placeUnder(this.menu, this.button);
    });
    this.menu.addEventListener("toggle", (e) => {
      if ((e as ToggleEvent).newState === "open") (this.menu.querySelector<HTMLElement>('[aria-checked="true"]') ?? this.menu.querySelector("button"))?.focus();
    });
    this.menu.addEventListener("keydown", (e) => menuKeys(this.menu, e));
    this.draw();
  }

  public setHostName(name: string): void { this.hostName = name; this.draw(); }
  public setMachines(raw: unknown): void { this.chips = machineChips(raw); this.draw(); }
  public refreshLocale(): void { this.draw(); }

  private draw(): void {
    const { label, away } = switcherShown(this.chips, this.hostName);
    const name = document.createElement("span");
    name.className = "bp-here-name";
    name.textContent = label;
    this.button.replaceChildren(icon(LAPTOP, "bp-machine-icon"), name);
    if (away) { const off = this.word(t("fleet.offline", "Offline")); off.classList.add("bp-warn"); this.button.append(off); }
    this.button.append(icon(CHEVRON, "bp-machine-chev"));
    this.button.setAttribute("aria-label", `${t("machines.switch.show", "Show work on")}: ${label}`);
    if (this.open) this.drawMenu();
  }

  private word(text: string): HTMLElement {
    const w = document.createElement("small");
    w.className = "bp-machine-word";
    w.textContent = text;
    return w;
  }

  private drawMenu(): void {
    const rows: HTMLElement[] = [];
    const rule = (): HTMLElement => {
      const hr = document.createElement("div");
      hr.className = "bp-machine-rule";
      hr.setAttribute("role", "separator");
      return hr;
    };
    if (this.chips.length > 0) {
      const head = document.createElement("div");
      head.className = "bp-machine-head";
      head.textContent = t("machines.switch.show", "Show work on");
      rows.push(head);
      for (const m of this.chips) {
        const all = m.value === "";
        const b = this.row(all ? t("machines.switch.all", "All machines") : m.label, m.on ? icon(CHECK, "bp-machine-check") : null, () => this.cb.onPick(m.value));
        b.setAttribute("role", "menuitemradio");
        b.setAttribute("aria-checked", String(m.on));
        b.setAttribute("data-testid", `machine-${all ? "all" : m.label}`);
        b.classList.toggle("bp-away", m.away);
        // the full name where the label is a shorter one
        if (!all && m.value !== HERE && m.value !== m.label) b.title = m.value;
        const note = m.away ? t("fleet.offline", "Offline") : m.value === HERE ? t("machines.switch.this", "This hub") : "";
        if (note) b.append(this.word(note));
        rows.push(b);
      }
      rows.push(rule());
    }
    const add = this.row(t("machines.switch.add", "Add a hub…"), icon(["M12 5v14", "M5 12h14"], "bp-machine-check"), () => this.cb.onManage(true));
    add.setAttribute("data-testid", "machine-add");
    const manage = this.row(t("machines.switch.manage", "Machine settings…"), null, () => this.cb.onManage(false));
    manage.setAttribute("data-testid", "machine-manage");
    rows.push(add, manage);
    this.menu.replaceChildren(...rows);
  }

  private row(label: string, mark: SVGSVGElement | null, act: () => void): HTMLButtonElement {
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("role", "menuitem");
    const slot = document.createElement("i");
    slot.className = "bp-machine-slot";
    if (mark) slot.append(mark);
    const name = document.createElement("b");
    name.className = "bp-machine-name";
    name.textContent = label;
    b.append(slot, name);
    b.addEventListener("click", () => { this.menu.hidePopover(); act(); });
    return b;
  }
}

/** A popover under its control, inside the window. */
export function placeUnder(menu: HTMLElement, anchor: HTMLElement): void {
  const r = anchor.getBoundingClientRect();
  menu.style.top = `${Math.round(r.bottom + 3)}px`;
  menu.style.left = `${Math.round(r.left)}px`;
  requestAnimationFrame(() => {
    const over = menu.getBoundingClientRect().right - (window.innerWidth - 8);
    if (over > 0) menu.style.left = `${Math.max(8, Math.round(r.left - over))}px`;
  });
}

/** Arrow keys, Home and End in an open menu (Escape and a press outside are the popover's own). */
export function menuKeys(menu: HTMLElement, e: KeyboardEvent): void {
  const items = Array.from(menu.querySelectorAll<HTMLButtonElement>("button:not([hidden])"));
  const at = items.indexOf(document.activeElement as HTMLButtonElement);
  const to = e.key === "ArrowDown" ? (at + 1) % items.length : e.key === "ArrowUp" ? (at - 1 + items.length) % items.length
    : e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : -1;
  if (to < 0 || items.length === 0) return;
  e.preventDefault();
  items[to].focus();
}
