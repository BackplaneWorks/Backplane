import { t, trs } from "./i18n";

export const MAX_PROPOSAL_ITEMS = 24;

export interface ProposalItem {
  key: string;
  label: string;
  page: string;
  current: string;
  proposed: string;
  reason: string;
}

export interface Proposal {
  askId: string;
  reason: string;
  from: string;
  expires: number;
  stale: boolean;
  items: ProposalItem[];
}

export interface RawAskLike {
  id?: string;
  state?: string;
  proposal?: unknown;
}

function keyOk(k: unknown): k is string {
  if (typeof k !== "string" || k.length === 0 || k.length > 120) return false;
  return !/[,|:\s\x00-\x1f\x7f]/.test(k);
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

export function parseProposal(ask: RawAskLike | null | undefined): Proposal | null {
  if (!ask || typeof ask.id !== "string" || !ask.id) return null;
  if (ask.state && ask.state !== "open") return null;
  const raw = ask.proposal;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const p = raw as Record<string, unknown>;
  const rawItems = Array.isArray(p.items) ? p.items : [];
  const seen = new Set<string>();
  const items: ProposalItem[] = [];
  for (const entry of rawItems) {
    if (!entry || typeof entry !== "object") continue;
    const o = entry as Record<string, unknown>;
    if (!keyOk(o.key) || seen.has(o.key)) continue;
    seen.add(o.key);
    const label = str(o.label);
    items.push({
      key: o.key,
      label: label || o.key,
      page: str(o.page),
      current: str(o.current),
      proposed: str(o.proposed),
      reason: str(o.reason),
    });
    if (items.length >= MAX_PROPOSAL_ITEMS) break;
  }
  if (items.length === 0) return null;
  return {
    askId: ask.id,
    reason: str(p.reason),
    from: str(p.from),
    expires: typeof p.expires === "number" && Number.isFinite(p.expires) ? Math.max(0, Math.floor(p.expires)) : 0,
    stale: p.stale === true,
    items,
  };
}

export function firstProposal(asks: RawAskLike[]): Proposal | null {
  for (const a of asks) {
    const p = parseProposal(a);
    if (p) return p;
  }
  return null;
}

export class ProposalState {
  private off = new Map<string, Set<string>>();
  private refused: { askId: string; msg: string } | null = null;

  public isOn(askId: string, key: string): boolean {
    return !(this.off.get(askId)?.has(key) ?? false);
  }

  public toggle(askId: string, key: string): void {
    if (this.refused?.askId === askId) this.refused = null;
    let set = this.off.get(askId);
    if (!set) {
      set = new Set();
      this.off.set(askId, set);
    }
    if (!set.delete(key)) {
      set.add(key);
    }
  }

  public setRefused(askId: string, msg: string): void {
    this.refused = { askId, msg };
  }

  public clearRefused(): void {
    this.refused = null;
  }

  public refusedFor(askId: string): string | null {
    return this.refused && this.refused.askId === askId ? this.refused.msg : null;
  }

  public selected(p: Proposal): string[] {
    return p.items.filter((i) => this.isOn(p.askId, i.key)).map((i) => i.key);
  }

  public prune(openIds: Set<string>): void {
    for (const id of Array.from(this.off.keys())) {
      if (!openIds.has(id)) this.off.delete(id);
    }
    if (this.refused && !openIds.has(this.refused.askId)) {
      this.refused = null;
    }
  }
}

export function acceptAnswer(p: Proposal, state: ProposalState): string | null {
  if (p.stale) return null;
  const sel = state.selected(p);
  if (sel.length === 0) return null;
  if (sel.length === p.items.length) return "accept";
  return `accept:${sel.join(",")}`;
}

export function declineAnswer(): string {
  return "decline";
}

export function primaryLabel(p: Proposal, state: ProposalState): string {
  const n = state.selected(p).length;
  if (p.items.length === 1) return t("gpui.proposal.accept", "Accept");
  if (n === p.items.length) return t("gpui.proposal.accept.all", "Accept all");
  return t("gpui.proposal.accept.n", "Accept {n}", { n });
}

export function minutesLeft(expires: number, nowSec: number): number | null {
  if (expires <= 0 || nowSec >= expires) return null;
  return Math.ceil((expires - nowSec) / 60);
}

const SVG_NS = "http://www.w3.org/2000/svg";

function makeIcon(paths: string[], size = 16): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.9");
  svg.setAttribute("aria-hidden", "true");
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

export class ProposalModalController {
  private state = new ProposalState();
  private root: HTMLElement | null = null;
  private current: Proposal | null = null;
  private onAnswer: (askId: string, answer: string) => void;
  private onKeyDown: (e: KeyboardEvent) => void;

  constructor(onAnswer: (askId: string, answer: string) => void) {
    this.onAnswer = onAnswer;
    this.onKeyDown = (e: KeyboardEvent) => {
      if (!this.current) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        this.state.clearRefused();
        this.onAnswer(this.current.askId, declineAnswer());
      } else if (e.key === "Enter") {
        const ans = acceptAnswer(this.current, this.state);
        if (ans) {
          e.preventDefault();
          e.stopPropagation();
          this.state.clearRefused();
          this.onAnswer(this.current.askId, ans);
        }
      }
    };
  }

  public sync(asks: RawAskLike[]): void {
    const openIds = new Set(asks.filter((a) => !a.state || a.state === "open").map((a) => a.id ?? "").filter(Boolean));
    this.state.prune(openIds);
    const p = firstProposal(asks);
    this.current = p;
    if (!p) {
      this.unmount();
      return;
    }
    this.render(p);
  }

  public setError(askId: string, msg: string): boolean {
    if (!this.current || this.current.askId !== askId) return false;
    this.state.setRefused(askId, msg);
    this.render(this.current);
    return true;
  }

  public destroy(): void {
    this.unmount();
  }

  private unmount(): void {
    this.state.clearRefused();
    if (this.root) {
      this.root.remove();
      this.root = null;
      document.removeEventListener("keydown", this.onKeyDown, true);
    }
  }

  private render(p: Proposal): void {
    if (!this.root) {
      this.root = document.createElement("div");
      this.root.className = "bp-proposal-backdrop";
      this.root.setAttribute("data-testid", "proposal-modal");
      this.root.setAttribute("role", "dialog");
      this.root.setAttribute("aria-modal", "true");
      document.body.appendChild(this.root);
      document.addEventListener("keydown", this.onKeyDown, true);
    }

    const many = p.items.length > 1;
    const dialog = document.createElement("div");
    dialog.className = "bp-proposal-dialog";

    const head = document.createElement("div");
    head.className = "bp-proposal-head";
    const headIc = document.createElement("span");
    headIc.className = "bp-proposal-head-ic";
    headIc.appendChild(makeIcon(["M4 21v-7", "M4 10V3", "M12 21v-9", "M12 8V3", "M20 21v-5", "M20 12V3", "M1 14h6", "M9 8h6", "M17 16h6"], 16));
    const title = document.createElement("div");
    title.className = "bp-proposal-title";
    title.textContent = many ? t("gpui.proposal.title.many", "Suggested settings") : t("gpui.proposal.title", "Suggested setting");
    head.append(headIc, title);
    if (p.from) {
      const from = document.createElement("div");
      from.className = "bp-proposal-from";
      from.textContent = t("gpui.proposal.from", "from {who}", { who: p.from });
      head.appendChild(from);
    }
    dialog.appendChild(head);

    const body = document.createElement("div");
    body.className = "bp-proposal-body";
    if (p.reason) {
      const reason = document.createElement("div");
      reason.className = "bp-proposal-reason";
      reason.textContent = p.reason;
      body.appendChild(reason);
    }

    p.items.forEach((it, idx) => {
      const on = this.state.isOn(p.askId, it.key);
      const toggleable = many && !p.stale;
      const row = document.createElement(toggleable ? "button" : "div");
      if (row instanceof HTMLButtonElement) row.type = "button";
      row.className = "bp-proposal-item" + (toggleable ? " is-toggleable" : "") + (!on && toggleable ? " is-off" : "");
      row.setAttribute("data-testid", `proposal-item-${idx}`);

      if (toggleable) {
        const chk = document.createElement("span");
        chk.className = "bp-proposal-chk" + (on ? " on" : "");
        if (on) chk.appendChild(makeIcon(["M20 6L9 17l-5-5"], 12));
        row.appendChild(chk);
        row.addEventListener("click", () => {
          this.state.toggle(p.askId, it.key);
          this.render(p);
        });
      }

      const words = document.createElement("div");
      words.className = "bp-proposal-words";

      const iHead = document.createElement("div");
      iHead.className = "bp-proposal-item-head";
      const lbl = document.createElement("span");
      lbl.className = "bp-proposal-item-lbl";
      lbl.textContent = trs(it.label);
      iHead.appendChild(lbl);
      if (it.page) {
        const pg = document.createElement("span");
        pg.className = "bp-proposal-item-page";
        pg.textContent = trs(it.page);
        iHead.appendChild(pg);
      }
      words.appendChild(iHead);

      const vals = document.createElement("div");
      vals.className = "bp-proposal-vals";
      const cur = document.createElement("span");
      cur.className = "bp-proposal-plate";
      cur.textContent = it.current ? trs(it.current) : t("agy.gcp.none", "not set");
      const arr = document.createElement("span");
      arr.className = "bp-proposal-arrow";
      arr.appendChild(makeIcon(["M9 18l6-6-6-6"], 14));
      const prop = document.createElement("span");
      prop.className = "bp-proposal-plate proposed";
      prop.textContent = it.proposed ? trs(it.proposed) : t("agy.gcp.none", "not set");
      vals.append(cur, arr, prop);
      words.appendChild(vals);

      if (it.reason) {
        const why = document.createElement("div");
        why.className = "bp-proposal-item-why";
        why.textContent = it.reason;
        words.appendChild(why);
      }

      row.appendChild(words);
      body.appendChild(row);
    });
    dialog.appendChild(body);

    const foot = document.createElement("div");
    foot.className = "bp-proposal-foot";
    const meta = document.createElement("div");
    const refused = p.stale ? null : this.state.refusedFor(p.askId);
    meta.className = "bp-proposal-meta" + (refused ? " is-error" : "");
    const nowSec = Math.floor(Date.now() / 1000);
    if (refused) {
      meta.textContent = refused;
    } else if (p.stale) {
      meta.textContent = t("gpui.proposal.stale", "These settings changed since this was suggested. Ask again for a fresh one.");
    } else {
      const m = minutesLeft(p.expires, nowSec);
      const parts: string[] = [];
      if (many) parts.push(t("gpui.proposal.selected", "{n} of {m} selected", { n: this.state.selected(p).length, m: p.items.length }));
      if (m !== null) parts.push(t("gpui.proposal.expires", "Expires in {n} min", { n: m }));
      meta.textContent = parts.join(" · ");
    }
    foot.appendChild(meta);

    if (p.stale) {
      const closeBtn = document.createElement("button");
      closeBtn.type = "button";
      closeBtn.className = "bp-proposal-btn";
      closeBtn.setAttribute("data-testid", "proposal-close");
      closeBtn.textContent = t("common.close", "Close");
      closeBtn.addEventListener("click", () => {
        this.state.clearRefused();
        this.onAnswer(p.askId, declineAnswer());
      });
      foot.appendChild(closeBtn);
    } else {
      const decBtn = document.createElement("button");
      decBtn.type = "button";
      decBtn.className = "bp-proposal-btn";
      decBtn.setAttribute("data-testid", "proposal-decline");
      decBtn.textContent = t("android.hub.ask.decline", "Decline");
      decBtn.addEventListener("click", () => {
        this.state.clearRefused();
        this.onAnswer(p.askId, declineAnswer());
      });

      const accBtn = document.createElement("button");
      accBtn.type = "button";
      accBtn.className = "bp-proposal-btn primary";
      accBtn.setAttribute("data-testid", "proposal-accept");
      const ans = acceptAnswer(p, this.state);
      accBtn.textContent = primaryLabel(p, this.state);
      accBtn.disabled = ans === null;
      accBtn.addEventListener("click", () => {
        const v = acceptAnswer(p, this.state);
        if (v) {
          this.state.clearRefused();
          this.onAnswer(p.askId, v);
        }
      });
      foot.append(decBtn, accBtn);
    }

    dialog.appendChild(foot);
    this.root.replaceChildren(dialog);
  }
}
