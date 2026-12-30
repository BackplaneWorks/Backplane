// The owner-granted page is ephemeral. The public home mirror never supplies its controls.
import { t, trs } from "./i18n";

export interface SetupButton { label: string; action: string; value: string; destination?: string; machineName?: string; on?: boolean }
interface Field { name: string; hint?: string; value?: string; secret?: boolean; vault?: boolean }
export interface SetupRow { label: string; machine?: string; vmId?: string; provider?: string; scope?: string; deviceCode?: string;
  readiness?: {checks?: {label:string;done:boolean|null;buttons?:SetupButton[]}[];moves?:string[];stays?:string[]};
  note?: string; fields?: Field[]; buttons?: SetupButton[]; step?: string; phase?: string; tone?: string; progress?: number; sub?: boolean; intro?: boolean; head?: boolean }
export interface SetupPage { rows: SetupRow[]; busy?: boolean }
export interface SetupRequest {action: string; value: string; destination: string; fields: Record<string,string>}
export interface MachineSetupApi {
  allowed(): boolean;
  page(): Promise<SetupPage>;
  act(request: SetupRequest): Promise<{destination: string}>;
  terminal(link: string, name: string): void;
}

export function pendingActionLabel(action: string, value = ""): string | null {
  switch (action) {
    case "machine-home":
    case "machine-home-replace":
    case "alwayson-move":
    case "alwayson-move-replace":
      return trs("Moving…");
    case "machine-home-reclaim":
      return trs("Reclaiming…");
    case "machine-home-preflight":
      return trs("Checking…");
    case "machine-enterprise-sync":
      return trs("Syncing…");
    case "fleet-update-start":
      return trs("Updating…");
    case "secret-save":
      return value.startsWith("@signin") ? trs("Sending…") : null;
    case "machine-signin":
    case "machine-signin-sync":
      return trs("Starting…");
    case "machine-signin-install":
      return trs("Installing…");
    case "machine-signin-open":
      return trs("Checking…");
    case "enterprise-connect":
    case "enterprise-vm-connect":
    case "enterprise-autolink-reconnect":
      return trs("Connecting…");
    default:
      return null;
  }
}

export function setupRequest(button: SetupButton, fields: Record<string,string>): SetupRequest {
  const manualPair = button.action === "machine-pair" && button.value === "" && button.destination === "";
  const destination = manualPair ? fields.maddr?.trim() : button.destination;
  if (!destination) throw Error("Choose a destination machine.");
  if (button.action === "machine-pair" && button.value && destination !== button.value)
    throw Error("Pairing destination mismatch.");
  if (["enterprise-vm-connect","enterprise-vm-disconnect","machine-signin-open","machine-steps-hide","alwayson-move","alwayson-move-replace","machine-home-replace","machine-home-preflight","machine-enterprise-sync"].includes(button.action)
      && button.value !== destination) throw Error("Machine destination mismatch.");
  return {action:button.action,value:button.value,destination,fields};
}

function element(tag: string, cls: string, text = ""): HTMLElement {
  const el = document.createElement(tag);
  el.className = cls;
  el.textContent = text;
  return el;
}

export function setupStatus(row: SetupRow): string {
  const phase = row.phase ?? "";
  const cloud: Record<string,string> = {available:"Available",connecting:"Connecting",failed:"Failed",paired:"Paired"};
  const agent: Record<string,string> = {absent:"Not installed",installing:"Installing",installed:"Installed","signing-in":"Signing in",
    "device-code":"Waiting for browser",oauth:"Waiting for browser",verifying:"Verifying","signed-in":"Signed in",failed:"Failed"};
  const transfer: Record<string,string> = {moving:"Moving",retrying:"Reconnecting",blocked:"Update required",signin:"Sign-in required"};
  return (row.vmId ? cloud[phase] : row.provider ? agent[phase] : transfer[phase]) ?? "";
}

/** Keep one emphasized action while the provider panel is open. An in-flight browser approval takes precedence. */
export function setupRows(rows: SetupRow[]): SetupRow[] {
  if (!rows.some(row => row.provider)) return rows;
  const offered = rows.flatMap(row => (row.buttons ?? []).filter(b => b.on && !(row.scope === "machine" && row.provider === "claude")));
  const primary = offered.find(b => b.action === "open-url") ?? offered.find(b => b.action === "machine-signin-sync") ?? offered[0];
  return rows.map(row => ({...row,buttons:row.buttons?.map(b => b.on && b !== primary ? {...b,on:false} : b)}));
}

export class MachineSetup {
  readonly root = element("section","bp-settings-section bp-machine-setup");
  private checklist = element("div","bp-settings-row-detail bp-machines-lead");
  private rows = element("div","bp-machine-setup-rows");
  private notice = element("div","bp-settings-row-detail bp-bad");
  private names = new Map<string,string>();
  private stopped = false;
  private revision = 0;
  private timer = 0;
  private acting = false;
  private fingerprint = "";
  private onVisibility = (): void => {
    if (this.stopped) return;
    if (document.hidden) {
      clearTimeout(this.timer);
      this.timer = 0;
    } else if (!this.acting) {
      void this.refresh();
    }
  };
  constructor(private api: MachineSetupApi) {
    this.root.dataset.testid = "owner-machine-setup";
    this.notice.setAttribute("role","alert");
    this.root.append(this.notice,this.checklist,this.rows);
    document.addEventListener("visibilitychange", this.onVisibility);
    void this.refresh();
  }
  dispose(): void {
    this.stopped = true;
    ++this.revision;
    clearTimeout(this.timer);
    this.timer = 0;
    document.removeEventListener("visibilitychange", this.onVisibility);
    this.rows.replaceChildren();
    this.root.remove();
    this.fingerprint = "";
  }
  private async refresh(): Promise<void> {
    const revision = ++this.revision;
    clearTimeout(this.timer);
    try {
      if (!this.api.allowed()) throw Error("Machines access expired.");
      const page = await this.api.page();
      if (this.stopped || revision !== this.revision) return;
      if (!this.api.allowed()) throw Error("Machines access expired.");
      this.checklist.textContent = page.rows.some(row => row.step) ? "" : [
        t("web.machines.hint"),
        t("web.machines.hint.move.note"),
        t("web.machines.hint.move.stays", undefined, {here:trs("this computer")}),
      ].join(" ");
      this.names = new Map(page.rows.filter(row => row.machine).map(row => [row.machine!,row.label]));
      const display = setupRows(page.rows.filter(row => !(!row.sub && row.label === "Fleet updates" && row.buttons?.some(b => b.action === "fleet-update-start"))));
      const fingerprint = JSON.stringify(display);
      if (this.fingerprint !== fingerprint) {
        // Keep an unchanged form (and its input) when a different provider changes status.
        const previous = new Map(Array.from(this.rows.children).map(node => [node, this.rendered.get(node)]));
        for (const [index,row] of display.entries()) {
          const signature = JSON.stringify(row);
          const existing = Array.from(previous).find(([,v]) => v === signature)?.[0];
          const node = existing ?? this.form(row);
          previous.delete(node);
          this.rendered.set(node,signature);
          if (this.rows.children[index] !== node) this.rows.insertBefore(node,this.rows.children[index] ?? null);
        }
        for (const node of previous.keys()) node.remove();
        this.fingerprint = fingerprint;
      }
      this.notice.textContent = "";
      if (!document.hidden) {
        this.timer = window.setTimeout(() => void this.refresh(), page.busy ? 1200 : 4000);
      }
    } catch (err) {
      if (this.stopped || revision !== this.revision) return;
      this.rows.replaceChildren();
      this.checklist.textContent = "";
      this.fingerprint = "";
      this.notice.textContent = err instanceof Error ? err.message : String(err);
      const retry = document.createElement("button");
      retry.textContent = trs("Retry");
      retry.onclick = () => void this.refresh();
      this.notice.append(" ",retry);
    }
  }
  private rendered = new WeakMap<Element,string>();

  private form(row: SetupRow): HTMLElement {
    const form = document.createElement("form");
    form.className = "bp-setup-form" + (row.sub ? " bp-machines-sub" : "");
    form.onsubmit = e => {
      e.preventDefault();
      form.querySelector<HTMLButtonElement>("button[type=submit]")?.click();
    };
    form.autocomplete = "off";
    if (row.vmId) form.dataset.vmId = row.vmId;
    if (row.phase) form.dataset.phase = row.phase;
    if (row.provider) form.dataset.provider = row.provider;
    const content = element("div","bp-settings-row-info");
    const title = element("div",row.intro || row.head ? "bp-settings-subhead" : "bp-settings-row-title",trs(row.label));
    if (row.step) title.prepend(element("span","bp-machines-mark",row.step === "done" ? "✓" : "○"));
    const heading = element("div","bp-setup-heading");
    heading.append(title);
    const status = setupStatus(row);
    if (status) heading.append(element("span","bp-setup-status",trs(status)));
    content.append(heading);
    const code = row.phase === "device-code" ? row.deviceCode : undefined;
    const note = (row.note ?? "").split("\n").filter(line =>
      !(code && line.includes(code)) && !(row.readiness && /^(Moves to |Stays on )/.test(line))).map(trs).join("\n");
    if (note) {
      const detail = element("div","bp-settings-row-detail" + (row.tone === "bad" ? " bp-bad" : row.tone === "warn" ? " bp-warn" : row.tone === "ok" ? " bp-ok" : ""),note);
      if (row.tone === "ok") detail.style.color = "var(--ok, #3fb950)";
      else if (row.tone === "warn") detail.style.color = "var(--warn, #d29922)";
      content.append(detail);
    }
    if (typeof row.progress === "number" && Number.isFinite(row.progress)) {
      const pct = Math.max(0, Math.min(1, row.progress)) * 100;
      const track = element("div","bp-move-progress");
      track.setAttribute("role","progressbar");
      track.setAttribute("aria-valuemin","0");
      track.setAttribute("aria-valuemax","100");
      track.setAttribute("aria-valuenow",String(Math.round(pct)));
      track.style.cssText = "margin-top:6px;height:4px;width:100%;max-width:360px;background:var(--raise,#2a2d35);border-radius:2px;overflow:hidden;";
      const fill = element("div","bp-move-progress-fill");
      const fillBg = row.phase === "retrying" ? "var(--warn,#eab308)" : "var(--accent,#3b82f6)";
      fill.style.cssText = `height:100%;width:${pct.toFixed(1)}%;background:${fillBg};transition:width 180ms ease;`;
      track.append(fill);
      content.append(track);
    }
    if (row.scope === "synced" && row.provider === "claude" && !row.note)
      content.append(element("div","bp-settings-row-detail",t("machines.setup.ui.sync")));
    const controls = element("div","bp-setup-controls");
    const inputs = new Map<string,HTMLInputElement>();
    for (const f of row.fields ?? []) {
      const label = document.createElement("label");
      label.textContent = trs(f.hint || f.name);
      const input = document.createElement("input");
      input.name = f.name;
      input.spellcheck = false;
      input.type = f.secret || f.vault || ["fcode","mcode","sicode","sikeys"].includes(f.name) ? "password" : "text";
      if (input.type !== "password") input.value = f.value ?? "";
      label.append(input); controls.append(label); inputs.set(f.name,input);
    }
    const failure = element("div","bp-settings-row-detail bp-bad");
    failure.setAttribute("role","alert");
    const submit = row.buttons?.find(b => ["machine-pair","secret-save"].includes(b.action));
    const makeButton = (b: SetupButton, nested = false) => {
      const button = document.createElement("button");
      button.type = b === submit && inputs.size ? "submit" : "button";
      button.className = b.on && !nested && !(row.provider === "claude" && row.scope === "machine") ? "primary" : "bp-setup-button";
      button.textContent = trs(b.action === "alwayson-move" ? "Move Uberbot" : b.action === "machine-home" && b.value === "back" ? "Move back" : b.label);
      button.title = trs(b.label);
      button.onclick = async event => {
        event.preventDefault();
        if (this.stopped || this.acting) return;
        if (!this.api.allowed()) { await this.refresh(); return; }
        for (const alert of this.rows.querySelectorAll<HTMLElement>('[role="alert"]')) alert.textContent = "";
        try {
          if (b.action === "open-url") {
            const url = new URL(b.value);
            if (url.protocol !== "https:" || url.username || url.password) throw Error("Invalid sign-in address.");
            window.open(url.href,"_blank","noopener,noreferrer"); return;
          }
          if (b.action === "copy") { await navigator.clipboard.writeText(b.value); return; }
          if (b.action === "settings-page") {
            const target = b.value.toLowerCase();
            const nav = Array.from(document.querySelectorAll<HTMLButtonElement>(".bp-settings-nav button"))
              .find(el => el.textContent?.trim().toLowerCase().includes(target));
            nav?.click();
            return;
          }
          if (b.action === "machine-terminal-open") {
            if (!b.destination || b.value !== b.destination) throw Error("Terminal destination mismatch.");
            this.api.terminal(b.destination,b.machineName || this.names.get(b.destination) || b.destination); return;
          }
          const fields = Object.fromEntries(Array.from(inputs,([k,input])=>[k,input.value]));
          const request = setupRequest(b,nested ? {} : fields);
          const origLabel = button.textContent ?? "";
          const pending = pendingActionLabel(b.action, b.value);
          this.acting = true;
          ++this.revision; clearTimeout(this.timer);
          button.disabled = true;
          button.setAttribute("aria-busy","true");
          button.classList.add("bp-btn-busy");
          if (pending) button.textContent = pending;
          this.rows.setAttribute("inert","");
          const isSigninSecret = b.action === "secret-save" && b.value.startsWith("@signin");
          if (!isSigninSecret) {
            for (const input of inputs.values()) if (input.type === "password") input.value = "";
          }
          try {
            const result = await this.api.act(request);
            if (this.stopped) return;
            if (result.destination !== request.destination) throw Error("The hub replied for a different machine.");
            if (isSigninSecret) {
              for (const input of inputs.values()) if (input.type === "password") input.value = "";
            }
            await this.refresh();
          } finally {
            button.disabled = false;
            button.removeAttribute("aria-busy");
            button.classList.remove("bp-btn-busy");
            if (pending) button.textContent = origLabel;
          }
        } catch (err) {
          if (this.stopped) return;
          // A revoked session loses its privileged rows even when the action itself was refused.
          const message = err instanceof Error ? err.message : String(err);
          await this.refresh();
          if (!this.stopped) {
            if (Array.from(this.rows.querySelectorAll(".bp-settings-row-detail.bp-bad")).some(el => el.textContent?.trim() === message.trim())) return;
            if (this.root.contains(failure)) failure.textContent = message;
            else if (!this.notice.textContent) this.notice.textContent = message;
          }
        } finally {
          this.acting = false; this.rows.removeAttribute("inert");
        }
      };
      return button;
    };
    if (code) {
      const box = element("div","bp-device-code");
      box.append(element("code","",code));
      const copy = row.buttons?.find(b => b.action === "copy" && b.value === code);
      if (copy) box.append(makeButton({...copy,label:"Copy"}));
      content.append(box);
    }
    for (const check of row.readiness?.checks ?? []) {
      const line = element("div","bp-ready-check");
      const state = check.done === true ? "Ready" : check.done === false ? "Needs attention" : "Unknown";
      line.dataset.state = state;
      line.append(element("span","",trs(check.label)),element("span","bp-check-state",trs(state)));
      for (const fix of check.buttons ?? []) line.append(makeButton(fix,true));
      content.append(line);
    }
    if (row.readiness) {
      const groups = element("div","bp-transfer-groups");
      for (const [label,items] of [["Moves",row.readiness.moves],["Stays",row.readiness.stays]] as const) {
        if (!items?.length) continue;
        const group = element("div","");
        group.append(element("strong","",trs(label)),element("div","bp-settings-row-detail",items.map(trs).join(" · ")));
        groups.append(group);
      }
      content.append(groups);
    }
    for (const b of row.buttons ?? []) {
      if (code && b.action === "copy" && b.value === code) continue;
      controls.append(makeButton(b));
    }
    if (!row.note?.includes("Move back") && row.buttons?.some(b => b.action === "machine-home" && b.value === "back"))
      content.append(element("div","bp-settings-row-detail",t("machines.setup.ui.moveback")));
    form.append(content,controls,failure);
    return form;
  }
}
