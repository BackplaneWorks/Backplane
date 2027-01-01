// Settings → AI providers → Accounts in the browser: sign the connected hub in to Claude, Codex and Google with one press each.
// The hub runs the sign-in and keeps the credential (accounts-model.ts says what each answer means); this draws it.
import { copyText } from "./copy-text";
import { t, trs } from "./i18n";
import { isImeEvent } from "./dom";
import { assetUrl } from "./asset-url";
import {
  POLL_MS,
  actRequest,
  addRequest,
  codeRequest,
  ended,
  landed,
  parseAccount,
  parseAccountsPage,
  refusedForBrowser,
  sameView,
  stepOf,
  type AccountRow,
  type AccountView,
  type AccountsPage,
  type ActParams,
} from "./accounts-model";
import type { UsageChart } from "./usage-chart";
import { makeProviderMarkSvg, providerBadge } from "./provider-mark";

export interface AccountsCallbacks {
  page: () => Promise<unknown>;
  view: (profile: string) => Promise<unknown>;
  act: (params: ActParams) => Promise<unknown>;
  /** the usage charts for a range ("5h", "24h", "7d"); absent when the hub has none */
  usage?: (frame: string) => Promise<unknown>;
  /** opens a provider's page; the default is a new tab */
  openUrl?: (url: string) => void;
  copy?: (text: string) => void;
  /** the name of the machine these accounts are on (the hub's own) */
  hubName?: () => string;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

function button(label: string, testid: string, cls: string, press: (b: HTMLButtonElement) => void): HTMLButtonElement {
  const b = el("button", cls, label);
  b.type = "button";
  b.setAttribute("data-testid", testid);
  b.addEventListener("click", () => press(b));
  return b;
}

export class AccountsPanel {
  readonly root: HTMLElement;
  private page: AccountsPage | null = null;
  private openId = "";
  private account: AccountView | null = null;
  private failure = "";
  private managedElsewhere = false;
  private loading = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private visListener: (() => void) | null = null;
  private viewGen = 0;
  private copied = false;
  private chart: UsageChart | null = null;
  private readonly chartPlace = el("div");
  /** the page is on screen: from `load` to `dispose` */
  private up = false;
  /** `begin` was pressed and its sign-in is not on show yet */
  private reveal = false;
  /** what stands over the chart and under it: the chart itself is never moved, so a redraw takes nothing from under the pointer or the keyboard */
  private readonly above = el("div");
  private readonly below = el("div");

  constructor(private readonly cb: AccountsCallbacks) {
    this.root = el("div", "bp-accounts");
    this.root.setAttribute("data-testid", "settings-accounts");
    this.root.append(this.above, this.chartPlace, this.below);
  }

  /** The charts, once their chunk is here; without it (a hub that went away) the page is as it was before them, and the next load asks again. */
  private async charts(): Promise<void> {
    const usage = this.cb.usage; if (!usage || !this.root.isConnected) return;
    if (!this.chart) {
      const url = assetUrl("usage-chart.js"); // a runtime string: the chunk is fetched, never bundled into app.js
      const mod = await (import(/* @vite-ignore */ url) as Promise<typeof import("./usage-chart")>).catch(() => null);
      if (!mod || !this.up || !this.root.isConnected) return; // (another page of Settings was opened meanwhile: this one loads again when it is back)
      if (!this.chart) { this.chart = mod.make({ t, trs, makeProviderMarkSvg, providerBadge }, usage, () => { if (this.page && !this.openId) this.draw(); }); this.chartPlace.append(this.chart.root); }
    }
    await this.chart.load();
  }

  /** Read the list (and the open account) again and draw it. */
  async load(): Promise<void> {
    this.up = true;
    if (this.loading) return;
    this.loading = true;
    if (!this.page) this.draw();
    try {
      this.page = parseAccountsPage(await this.cb.page());
      this.managedElsewhere = false;
      if (this.openId) await this.refresh(true);
    } catch (e) {
      const m = e instanceof Error ? e.message : String(e);
      if (refusedForBrowser(m)) this.managedElsewhere = true; else this.failure = m;
    } finally {
      this.loading = false;
    }
    this.draw();
    if (this.up) this.schedule();
    if (this.page && this.up) void this.charts();
  }

  /** Open one account (a swarm member's sign-in leads here). The page may still be loading: that load then reads this account too. */
  async show(id: string): Promise<void> {
    if (this.openId !== id) await this.open(id);
    this.root.querySelector(`[data-testid="account-open-${CSS.escape(id)}"]`)?.scrollIntoView({ block: "center" });
  }

  /** Setup's Sign in for `provider`, one press: the account that is waiting for it opens and its sign-in starts, or a new one's does. */
  async begin(provider: string): Promise<void> {
    this.reveal = true;
    if (!this.page) await this.load(); // (drawn with the list, or with why there is none)
    const group = this.page?.providers.find((g) => g.provider === provider);
    if (!this.up || !group) return this.reveals();
    const open = this.account;
    if (!open || open.provider !== provider || !stepOf(open.signin).poll) {
      const waits = group.accounts.find((a) => a.open && a.state !== "connected");
      if (waits) {
        if (this.openId !== waits.id || !this.account) { this.openId = ""; await this.open(waits.id); }
        const a = this.account as AccountView | null;
        if (a && a.id === this.openId && !stepOf(a.signin).poll && a.actions.some((x) => x.action === "signin")) await this.press(actRequest(a, "signin"));
      } else if (group.add) await this.press(addRequest(provider));
    }
    this.reveals();
  }

  /** What `begin` opened comes into view, and its first button has the keyboard: once, when there is something to press. */
  private reveals(): void {
    if (!this.reveal || !this.up) return;
    this.root.scrollIntoView({ block: "center" });
    const at = this.root.querySelector<HTMLElement>('[data-testid="account-open-link"]');
    if (!at) return; // the provider's page is not known yet: the next answer draws it
    this.reveal = false;
    at.focus({ preventScroll: true });
  }

  /** Stop asking the hub (Settings closed). */
  dispose(): void {
    this.up = false;
    this.viewGen++;
    this.chart?.dispose();
    this.rest();
  }

  /** No sign-in is watched any more; the charts go on. */
  private rest(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    if (this.visListener) {
      document.removeEventListener("visibilitychange", this.visListener);
      this.visListener = null;
    }
  }

  private schedule(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    if (!this.up || !stepOf(this.account?.signin ?? null).poll) {
      this.rest();
      return;
    }
    if (!this.visListener) {
      this.visListener = () => {
        if (!this.up || !stepOf(this.account?.signin ?? null).poll) {
          this.rest();
          return;
        }
        if (document.hidden) {
          if (this.timer) clearTimeout(this.timer);
          this.timer = null;
        } else {
          void this.refresh(false).then(() => this.schedule());
        }
      };
      document.addEventListener("visibilitychange", this.visListener);
    }
    if (document.hidden) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      // a panel no longer on screen asks nothing more
      if (!this.up || !this.root.isConnected || document.hidden) return;
      void this.refresh(false).then(() => this.schedule());
    }, POLL_MS);
  }

  private async refresh(quiet: boolean): Promise<void> {
    const id = this.openId;
    if (!id) return;
    const gen = this.viewGen;
    const before = this.account;
    try {
      const next = parseAccount(await this.cb.view(id));
      if (!this.up || gen !== this.viewGen || this.openId !== id) return;
      this.take(next);
    } catch (e) {
      if (!this.up || gen !== this.viewGen || this.openId !== id) return;
      // google:new is gone once it is signed in or cancelled: the list says the rest
      this.openId = ""; this.account = null;
      if (!quiet) this.failure = "";
      void e;
    }
    if (ended(before, this.account) || (before && !this.account)) {
      try {
        const page = parseAccountsPage(await this.cb.page());
        if (!this.up) return;
        this.page = page;
      } catch { /* the next load says */ }
      if (!this.up) return;
      this.draw();
      return;
    }
    if (!sameView(before, this.account)) { this.draw(); this.reveals(); }
  }

  private take(a: AccountView | null): void {
    if (a) { this.openId = landed(this.openId, a); this.account = a; }
  }

  private async press(params: ActParams, b?: HTMLButtonElement): Promise<void> {
    if (b) b.disabled = true;
    this.failure = "";
    this.copied = false;
    const gen = ++this.viewGen;
    const before = this.account;
    try {
      const raw = await this.cb.act(params);
      const a = parseAccount(raw);
      if (this.up && gen === this.viewGen && a) { this.openId = a.id; this.account = a; }
      if (this.up && (ended(before, a) || !a)) {
        const page = parseAccountsPage(await this.cb.page());
        if (this.up) this.page = page;
      }
    } catch (e) {
      this.failure = e instanceof Error ? e.message : String(e);
    }
    if (!this.up) return;
    this.draw();
    this.schedule();
  }

  private async open(id: string): Promise<void> {
    this.viewGen++;
    if (this.openId === id) { this.openId = ""; this.account = null; this.rest(); this.draw(); return; }
    this.openId = id; this.account = null; this.failure = ""; this.copied = false;
    await this.refresh(false);
    if (!this.up || this.openId !== id) return;
    this.draw();
    this.schedule();
  }

  private openUrl(url: string): void {
    if (this.cb.openUrl) return this.cb.openUrl(url);
    window.open(url, "_blank", "noopener,noreferrer");
  }

  /** `code`: the button for it says "Copied" once it is. */
  private copy(text: string, code = false): void {
    const done = () => { if (code && this.up) { this.copied = true; this.draw(); } };
    if (this.cb.copy) { this.cb.copy(text); done(); }
    else copyText(text).then(done, () => {});
  }

  private draw(): void {
    let r = this.above;
    r.textContent = ""; this.below.textContent = "";
    // the machine by its name: on a Cloud VM this page is where its agents are signed in, and "this hub" says nothing to someone who has two
    const name = (this.cb.hubName?.() ?? "").trim();
    const head = el("div", "bp-settings-subhead", name ? t("web.accounts.title.on", "Agents on {name}", { name }) : t("web.accounts.title", "Accounts on this hub"));
    head.setAttribute("data-testid", "accounts-head");
    r.appendChild(head);
    if (this.managedElsewhere) {
      r.appendChild(el("div", "bp-settings-row-detail", t("web.settings.providers.browser", "Connect a provider in the Backplane desktop or mobile app under Settings → Accounts.")));
      return;
    }
    r.appendChild(el("div", "bp-settings-row-detail", name
      ? t("web.accounts.note.on", "Sign in AI providers for {name}.", { name })
      : t("web.accounts.note", "Each hub signs in for itself. The sign-in runs on the hub and opens here; nothing is copied from your other machines.")));
    if (this.failure) {
      const n = el("div", "bp-settings-notice bad");
      n.setAttribute("data-testid", "accounts-error");
      n.appendChild(el("div", "bp-settings-row-detail", trs(this.failure)));
      r.appendChild(n);
    }
    if (!this.page) { r.appendChild(el("div", "bp-settings-empty", t("web.accounts.loading", "Loading accounts…"))); return; }
    r = this.below;
    if (this.page.error) r.appendChild(el("div", "bp-settings-row-detail", trs(this.page.error)));
    for (const own of this.page.own) r.appendChild(this.rowOf(own));
    for (const g of this.page.providers) {
      // a group this page may not add to and that has no account says nothing here
      if (!g.add && !g.note && g.accounts.length === 0) continue;
      const bar = el("div", "bp-settings-row bp-accounts-group");
      const info = el("div", "bp-settings-row-info");
      info.appendChild(el("div", "bp-settings-row-title", trs(g.title)));
      if (g.note) info.appendChild(el("div", "bp-settings-row-detail", g.note.includes("google-client-id") ? trs("Google OAuth not configured.") : trs(g.note)));
      bar.appendChild(info);
      if (g.add) {
        const btns = el("div", "bp-set-btns");
        btns.appendChild(button(trs(g.add), `accounts-add-${g.provider}`, "bp-chip", (b) => void this.press(addRequest(g.provider), b)));
        bar.appendChild(btns);
      }
      r.appendChild(bar);
      for (const a of g.accounts) {
        r.appendChild(this.rowOf(a));
        if (a.id === this.openId && this.account) r.appendChild(this.detail(this.account));
      }
      // an account being added is not in the list yet (google:new, or one the answer named first)
      if (this.account && this.openId && this.account.provider === providerOf(g.provider) && !this.page.providers.some((x) => x.accounts.some((a) => a.id === this.openId)) && groupOf(this.account) === g.provider) {
        r.appendChild(this.detail(this.account));
      }
    }
  }

  private rowOf(a: AccountRow): HTMLElement {
    const row = el("div", "bp-settings-row bp-accounts-row");
    row.setAttribute("data-testid", `account-${a.id || `own-${a.provider}`}`);
    const info = el("div", "bp-settings-row-info");
    const wrap = el("div", "bp-settings-row-title-wrap");
    wrap.appendChild(el("span", "bp-settings-row-title", a.label ? trs(a.label) : a.email));
    const pill = el("span", `bp-status-pill ${a.tone === "dim" ? "" : a.tone}`.trim(), trs(a.line));
    pill.setAttribute("data-testid", "account-state");
    wrap.appendChild(pill);
    info.appendChild(wrap);
    // each window with its line over the chart's range; a hub without charts says its windows in one line
    const lines = a.bars.map((b) => [b, b.line ? this.chart?.spark(b.line) ?? null : null] as const).filter((x) => x[1]);
    const sub = [a.email && a.email !== a.label ? a.email : "", a.hold || (lines.length ? "" : a.limits)].filter((x) => x !== "").join(" · ");
    if (sub) info.appendChild(el("div", "bp-settings-row-detail", sub));
    for (const [b, line] of lines) {
      const w = el("div", "bp-usage-win");
      w.append(el("span", "", trs(b.name)), line!, el("span", b.tone === "warn" || b.tone === "bad" ? b.tone : "", this.chart!.said(b.text)));
      info.appendChild(w);
    }
    row.appendChild(info);
    if (a.open) {
      const btns = el("div", "bp-set-btns");
      const label = a.id === this.openId ? t("common.close", "Close") : a.state === "connected" ? t("web.accounts.manage", "Manage") : t("web.accounts.signin", "Sign in");
      btns.appendChild(button(label, `account-open-${a.id}`, a.state === "connected" || a.id === this.openId ? "bp-chip" : "bp-chip active", () => void this.open(a.id)));
      row.appendChild(btns);
    }
    return row;
  }

  private detail(a: AccountView): HTMLElement {
    const box = el("div", "bp-accounts-detail");
    box.setAttribute("data-testid", "account-detail");
    if (a.message) box.appendChild(el("div", "bp-settings-row-detail", trs(a.message)));
    for (const l of a.limits) box.appendChild(el("div", "bp-settings-row-detail", l));
    const s = stepOf(a.signin);
    if (s.kind !== "none") {
      const step = el("div", `bp-settings-notice ${s.kind === "done" ? "" : s.kind === "failed" ? "bad" : "warn"}`.trim());
      step.classList.add("bp-accounts-step");
      step.setAttribute("data-testid", `account-step-${s.kind}`);
      const info = el("div", "bp-settings-row-info");
      info.appendChild(el("div", "bp-settings-row-title", trs(s.text)));
      if (s.code) {
        const code = el("div", "bp-accounts-code", s.code);
        code.setAttribute("data-testid", "account-code");
        info.appendChild(code);
      }
      if (s.error) info.appendChild(el("div", "bp-settings-row-detail bp-accounts-error", trs(s.error)));
      step.appendChild(info);
      const btns = el("div", "bp-set-btns");
      if (s.url) {
        // one press: the code is on the clipboard and the provider's page opens beside this one
        const label = s.code ? t("signin.opencopy", "Open & copy code") : t("web.accounts.open", "Open sign-in page");
        btns.appendChild(button(label, "account-open-link", "bp-chip active", () => {
          if (s.code) this.copy(s.code, true);
          this.openUrl(s.url);
        }));
        if (s.code) btns.appendChild(button(this.copied ? t("web.accounts.copied", "Copied") : t("web.accounts.copycode", "Copy code"), "account-copy-code", "bp-chip", () => this.copy(s.code, true)));
        btns.appendChild(button(t("web.accounts.copylink", "Copy link"), "account-copy-link", "bp-chip", () => this.copy(s.url)));
      }
      step.appendChild(btns);
      box.appendChild(step);
      if (s.box) box.appendChild(this.codeBox(a));
    }
    if (a.actions.length) {
      const btns = el("div", "bp-set-btns bp-accounts-actions");
      for (const x of a.actions) btns.appendChild(button(trs(x.label), `account-act-${x.action}`, "bp-chip", (b) => void this.press(actRequest(a, x.action), b)));
      box.appendChild(btns);
    }
    return box;
  }

  /** The box for what the provider's page ends on. What is typed lives only in the input: it leaves once, with Send, and is emptied. */
  private codeBox(a: AccountView): HTMLElement {
    const rowEl = el("div", "bp-accounts-paste");
    const input = el("input", "bp-skill-input");
    input.type = "password";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.placeholder = a.provider === "google"
      ? t("web.accounts.pasteaddress", "The address the browser ended on")
      : t("web.accounts.pastecode", "The code the page shows");
    input.setAttribute("aria-label", input.placeholder);
    input.setAttribute("data-testid", "account-code-input");
    const send = button(t("web.accounts.send", "Send"), "account-code-send", "bp-chip active", (b) => {
      const req = codeRequest(a, input.value);
      input.value = "";
      if (req) void this.press(req, b);
    });
    input.addEventListener("keydown", (e) => { if (!isImeEvent(e) && e.key === "Enter") { e.preventDefault(); send.click(); } });
    rowEl.append(input, send);
    return rowEl;
  }
}

/** The provider an account of a group has (`claude-sync` accounts are Claude's). */
function providerOf(group: string): string {
  return group === "claude-sync" ? "claude" : group;
}

/** The group an account being added is drawn under. */
function groupOf(a: AccountView): string {
  return a.title === "Claude (sync)" ? "claude-sync" : a.provider;
}
