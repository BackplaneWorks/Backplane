// The hub's own update (Settings › About): what it is doing, how much of the download is here, and what may be pressed. The hub decides all of it
// (`update.status`, native/host/src/present/settings.rs `update_look`); this draws it.
import { t, trs } from "./i18n";

export type HubUpdateAct = "check" | "cancel" | "now" | "later";
export interface HubUpdate {
  current: string;
  state: string;
  line: string;
  /** The line's catalog key and arguments; "" for words of the hub's own (why an update failed). */
  key?: string;
  args?: Record<string, string | number>;
  /** 0 to 1 while a download runs. */
  progress?: number | null;
  tone?: string;
  buttons?: { label: string; action: string; on?: boolean }[];
}

const ACTS: Record<string, HubUpdateAct> = { "update-check": "check", "update-cancel": "cancel", "update-now": "now", "update-later": "later" };

export function hubUpdateLine(u: HubUpdate): string {
  return u.key ? t(u.key, u.line, u.args) : trs(u.line);
}

/** How soon to ask again, in ms: each second while something moves, seldom while it waits for something else, 0 when only a press changes it. */
export function hubUpdatePoll(state: string): number {
  if (state === "checking" || state === "downloading" || state === "verifying") return 1000;
  return state === "waiting" || state === "installing" ? 3000 : 0;
}

/** The buttons this page knows how to press. */
export function hubUpdateButtons(u: HubUpdate): { label: string; act: HubUpdateAct; primary: boolean }[] {
  return (u.buttons ?? []).flatMap((b) => (ACTS[b.action] ? [{ label: b.label, act: ACTS[b.action], primary: b.on === true }] : []));
}

export function renderHubUpdate(u: HubUpdate, busy: boolean, problem: string, onAct: (act: HubUpdateAct) => void): HTMLElement {
  const el = (tag: string, cls: string, text = ""): HTMLElement => {
    const n = document.createElement(tag);
    n.className = cls;
    if (text) n.textContent = text;
    return n;
  };
  const card = el("section", "bp-fleet-card bp-hub-update");
  card.setAttribute("data-testid", "hub-update");
  card.setAttribute("data-state", u.state);
  const head = el("div", "bp-fleet-head");
  const info = el("div", "bp-fleet-head-info");
  const line = el("div", `bp-fleet-note${u.tone === "bad" ? " bp-bad" : ""}`, hubUpdateLine(u));
  line.setAttribute("data-testid", "hub-update-line");
  info.append(el("div", "bp-fleet-title", t("gpui.appupdate.hub", "Hub: Backplane {version}", { version: u.current })), line);
  if (typeof u.progress === "number" && Number.isFinite(u.progress)) {
    const pct = Math.max(0, Math.min(100, Math.floor(u.progress * 100)));
    const bar = el("div", "bp-ob-progress");
    bar.setAttribute("role", "progressbar");
    bar.setAttribute("aria-valuemin", "0");
    bar.setAttribute("aria-valuemax", "100");
    bar.setAttribute("aria-valuenow", String(pct));
    const fill = el("div", "bp-ob-progress-fill");
    fill.style.width = `${pct}%`;
    bar.append(fill);
    info.append(bar);
  }
  if (problem) info.append(el("div", "bp-fleet-note bp-bad", problem));
  const actions = el("div", "bp-fleet-actions");
  for (const b of hubUpdateButtons(u)) {
    const btn = el("button", `bp-btn${b.primary ? " primary" : ""}`, trs(b.label)) as HTMLButtonElement;
    btn.type = "button";
    btn.disabled = busy;
    btn.setAttribute("data-testid", `hub-update-${b.act}`);
    btn.addEventListener("click", () => onAct(b.act));
    actions.append(btn);
  }
  head.append(info, actions);
  card.append(head);
  return card;
}
