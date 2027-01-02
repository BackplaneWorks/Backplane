// Read-only Backplane Enterprise tabs for the paired web client (Settings → Enterprise).
//
// Calls the hub's `enterprise` RPC with `{ op }` ONLY (`orders.list`, `home.get`), matching
// `native/host/src/data/ext.rs` and `native/host/src/data/webpolicy.rs`.
// Uses the `team.*` catalog keys from `i18n/*.msg` and mirrors `native/gpui/src/screens/team.rs`
// (`money`, `order_state`, `home`).
import { el } from "./dom";
import { t, trs } from "./i18n";

export type AreaState = "ok" | "signed_out" | "offline" | "not_allowed" | "not_offered" | "error";

export type EnterpriseTab = "orders" | "home";
/** What this page asks the hub: it only reads (web/src/methods.ts has the same two). */
export type EnterpriseOp = "orders.list" | "home.get";

/** The tabs shown, in order. */
export const SHOWN_TABS: readonly EnterpriseTab[] = ["orders", "home"];

export interface AreaAnswer {
  op: string;
  org: string;
  state: AreaState;
  message: string;
  fetchedAt: number;
  http: number;
  data: unknown;
}

export interface StateNotice {
  headline: string;
  detail: string;
  tone: "bad" | "warn" | "dim";
  showCached: boolean;
  showRetry: boolean;
}

export interface WebTeamOrder {
  id: string;
  title: string;
  subtitle: string;
  price: string;
  stateLabel: string;
  stateTone: "warn" | "text";
  portalUrl: string;
}

export interface WebAgentHome {
  hasHome: boolean;
  name: string;
  state: string;
  stateLabel: string;
  stateTone: "ok" | "bad" | "dim" | "warn";
  message: string;
  billingLine: string;
  requested: boolean;
  refusalMessage: string;
}

export type EnterpriseReadFn = (op: EnterpriseOp) => Promise<unknown>;

const ZERO_DECIMAL_CURRENCIES = new Set(["JPY", "KRW", "VND", "CLP"]);

function clean(raw: unknown): string {
  return typeof raw === "string" ? raw.trim() : "";
}

function humanizeToken(raw: string): string {
  const s = raw.trim().replace(/_/g, " ");
  if (!s) return "";
  return s[0].toUpperCase() + s.slice(1);
}

/** Look up `prefix.<raw with _ -> .>` in the i18n catalog, falling back to humanized text (mirrors `team.rs::named`). */
export function named(prefix: string, raw: string): string {
  const s = raw.trim();
  if (!s) return "";
  const norm = s.toLowerCase();
  if (prefix === "team.order") {
    switch (norm) {
      case "draft": return t("team.order.draft", "Draft");
      case "quote_requested": return t("team.order.quote.requested", "Quote requested");
      case "pending_approval": return t("team.order.pending.approval", "Pending approval");
      case "ordered": return t("team.order.ordered", "Ordered");
      case "in_fabrication": return t("team.order.in.fabrication", "In fabrication");
      case "shipped": return t("team.order.shipped", "Shipped");
      case "delivered": return t("team.order.delivered", "Delivered");
      case "on_hold": return t("team.order.on.hold", "On hold");
      case "cancelled": return t("team.order.cancelled", "Cancelled");
    }
  } else if (prefix === "team.home") {
    switch (norm) {
      case "starting": return t("team.home.starting", "Starting");
      case "online": return t("team.home.online", "Running");
      case "reconnecting": return t("team.home.reconnecting", "Reconnecting");
      case "stopping": return t("team.home.stopping", "Stopping");
      case "stopped": return t("team.home.stopped", "Off");
      case "restarting": return t("team.home.restarting", "Restarting");
      case "failed": return t("team.home.failed", "Did not start");
      case "billing": return t("team.home.billing", "Off: plan or payment");
      case "limit": return t("team.home.limit", "Off: monthly limit");
    }
  }
  const key = `${prefix}.${norm.replace(/_/g, ".")}`;
  return t(key, humanizeToken(s));
}

/** Format `totalCents` and `currency` using the exact rules of `team.rs::money`. */
export function formatMoney(cents: number, currency = "USD"): string {
  if (!Number.isFinite(cents)) return "";
  const wholeCents = Math.trunc(cents);
  const cur = (currency || "USD").trim().toUpperCase() || "USD";
  if (ZERO_DECIMAL_CURRENCIES.has(cur)) return `${wholeCents} ${cur}`;
  const sign = wholeCents < 0 ? "-" : "";
  const abs = Math.abs(wholeCents);
  return `${sign}${Math.floor(abs / 100)}.${String(abs % 100).padStart(2, "0")} ${cur}`;
}

export function parseAreaState(raw: unknown): AreaState {
  switch (raw) {
    case "ok":
    case "signed_out":
    case "offline":
    case "not_allowed":
    case "not_offered":
    case "error":
      return raw;
    default:
      return "error";
  }
}

export function parseAreaAnswer(raw: unknown): AreaAnswer {
  if (!raw || typeof raw !== "object") {
    return {
      op: "",
      org: "",
      state: "error",
      message: t("team.state.error", "The Enterprise server answered with an error."),
      fetchedAt: 0,
      http: 0,
      data: null,
    };
  }
  const r = raw as Record<string, unknown>;
  return {
    op: typeof r.op === "string" ? r.op : "",
    org: clean(r.org),
    state: parseAreaState(r.state),
    message: clean(r.message),
    fetchedAt: typeof r.fetched_at === "number" && Number.isFinite(r.fetched_at) ? r.fetched_at : 0,
    http: typeof r.http === "number" && Number.isFinite(r.http) ? r.http : 0,
    data: r.data ?? null,
  };
}

/** True when nobody is signed in (no credentials; not an expired 401 session). */
export function isUnauthenticated(ans: AreaAnswer): boolean {
  if (ans.state !== "signed_out") return false;
  if (ans.http === 401) return false;
  const low = ans.message.toLowerCase();
  return !low.includes("ended") && !low.includes("expired");
}

export function formatAge(fetchedAtMs: number, nowMs: number): string {
  if (fetchedAtMs <= 0 || nowMs <= fetchedAtMs) {
    return t("team.ago.now", "just now");
  }
  const secs = Math.floor((nowMs - fetchedAtMs) / 1000);
  if (secs < 60) return t("team.ago.now", "just now");
  if (secs < 3600) {
    const mins = Math.floor(secs / 60);
    return t("team.ago.minutes", `${mins}m ago`, { n: mins });
  }
  if (secs < 86_400) {
    const hrs = Math.floor(secs / 3600);
    return t("team.ago.hours", `${hrs}h ago`, { n: hrs });
  }
  const days = Math.floor(secs / 86_400);
  return t("team.ago.days", `${days}d ago`, { n: days });
}

export function notAllowedLine(org: string, detail = ""): string {
  const cleanOrg = clean(org);
  const base = cleanOrg
    ? t("team.state.notallowed.org", "Not allowed by {org}.", { org: cleanOrg })
    : t("team.state.notallowed", "Your organization does not allow this for your account.");
  const extra = clean(detail);
  const lower = extra.toLowerCase();
  const isGeneric =
    !extra ||
    lower === "your organization does not allow this for your account." ||
    lower === "not allowed by your organization" ||
    lower === base.toLowerCase();
  return isGeneric ? base : `${base} ${extra}`;
}

export function noticeForAnswer(ans: AreaAnswer, nowMs: number): StateNotice | null {
  const hasData = ans.data !== null && ans.data !== undefined;
  switch (ans.state) {
    case "ok":
      if (ans.http === 202) {
        return {
          headline: t("team.orders.approval", "Waiting for approval"),
          detail: ans.message,
          tone: "warn",
          showCached: hasData,
          showRetry: false,
        };
      }
      return null;

    case "signed_out":
      if (isUnauthenticated(ans)) return null;
      return {
        headline: t("enterprise.status.expired", "Sign-in expired"),
        detail: ans.message || t("team.state.signedout", "Your Enterprise sign-in has ended. Sign in again to see this."),
        tone: "bad",
        showCached: false,
        showRetry: false,
      };

    case "offline": {
      const base = ans.message || t("team.state.offline", "The Enterprise server did not answer.");
      const detail = hasData && ans.fetchedAt > 0
        ? `${base} ${t("team.state.asof", "This is what it said {ago}.", { ago: formatAge(ans.fetchedAt, nowMs) })}`
        : base;
      return {
        headline: t("enterprise.remote.offline", "Offline"),
        detail,
        tone: "warn",
        showCached: hasData,
        showRetry: true,
      };
    }

    case "not_allowed":
      return {
        headline: notAllowedLine(ans.org),
        detail: notAllowedLine(ans.org, ans.message),
        tone: "bad",
        showCached: false,
        showRetry: false,
      };

    case "not_offered":
      return {
        headline: t("team.state.notoffered", "This Enterprise server does not have this yet."),
        detail: ans.message,
        tone: "dim",
        showCached: false,
        showRetry: false,
      };

    case "error":
      return {
        headline: t("enterprise.status.error", "Connection error"),
        detail: ans.message || t("team.state.error", "The Enterprise server answered with an error."),
        tone: "bad",
        showCached: hasData,
        showRetry: true,
      };
  }
}

export function isSafePortalUrl(raw: string): boolean {
  if (!raw || raw.length > 2048) return false;
  try {
    const u = new URL(raw);
    if (u.username || u.password) return false;
    if (u.protocol === "https:") return true;
    if (u.protocol === "http:" && (u.hostname === "127.0.0.1" || u.hostname === "localhost" || u.hostname === "::1")) {
      return true;
    }
    return false;
  } catch {
    return false;
  }
}

/** Draw `waitingOn` first, then `state`, using `team.order.*` keys (mirrors `team.rs::order_state`). */
export function orderState(item: Record<string, unknown>): { label: string; tone: "warn" | "text" } {
  const waitingOn = clean(item.waitingOn);
  const state = clean(item.state || item.status);
  const buyItStatus = clean(item.buyItStatus);
  if (waitingOn === "payment") return { label: t("team.order.unpaid", "Approved, waiting for payment"), tone: "warn" };
  if (waitingOn === "requester") return { label: t("team.order.confirm", "Approved, waiting for the requester"), tone: "warn" };
  if (waitingOn === "request") return { label: t("team.order.ask", "Not sent for approval yet"), tone: "warn" };
  if (waitingOn === "approver") return { label: t("team.orders.approval", "Waiting for approval"), tone: "warn" };
  if (state === "cancelled" && buyItStatus === "refunded") {
    return { label: t("team.order.refunded", "Refunded"), tone: "text" };
  }
  return { label: named("team.order", state), tone: "text" };
}

export function parseOrders(data: unknown): { orders: WebTeamOrder[]; portalUrl: string } {
  const obj = data && typeof data === "object" && !Array.isArray(data) ? (data as Record<string, unknown>) : null;
  const rawList = Array.isArray(data)
    ? data
    : Array.isArray(obj?.orders)
      ? obj.orders
      : [];
  const portalUrl = clean(obj?.portal_url ?? obj?.portalUrl);
  const orders: WebTeamOrder[] = rawList
    .filter((x): x is Record<string, unknown> => Boolean(x && typeof x === "object"))
    .map((item, idx) => {
      const id = clean(item.id) || `ord-${idx}`;
      const title = clean(item.title ?? item.project ?? item.reference) || id;
      const subtitle = [clean(item.orderNumber), clean(item.boardName), clean(item.vendorName)]
        .filter(Boolean)
        .join(" · ");
      const totalCents = typeof item.totalCents === "number" && item.totalCents > 0 ? item.totalCents : 0;
      const currency = clean(item.currency) || "USD";
      const price = totalCents > 0 ? formatMoney(totalCents, currency) : "";
      const st = orderState(item);
      const itemPortal = clean(item.portalUrl ?? item.portal_url) || portalUrl;
      return {
        id,
        title,
        subtitle,
        price,
        stateLabel: st.label,
        stateTone: st.tone,
        portalUrl: itemPortal,
      };
    });
  return { orders, portalUrl };
}

export function parseHome(data: unknown): WebAgentHome | null {
  if (!data || typeof data !== "object" || Array.isArray(data)) return null;
  const d = data as Record<string, unknown>;
  const h = d.home && typeof d.home === "object" && !Array.isArray(d.home)
    ? (d.home as Record<string, unknown>)
    : null;
  const refusal = d.refusal && typeof d.refusal === "object" && !Array.isArray(d.refusal)
    ? (d.refusal as Record<string, unknown>)
    : null;
  const billingRaw = clean(d.billing);
  const canStart = Boolean(h?.canStart);
  const canCreate = Boolean(d.canCreate);
  let billingLine = "";
  if ((h && canStart) || (!h && canCreate)) {
    if (billingRaw === "hourly") billingLine = t("team.home.hourly", "Its hours are billed to your organization while it runs.");
    else if (billingRaw === "included") billingLine = t("team.home.included", "Its hours are included in your plan.");
  }
  const state = clean(h?.state);
  const stateTone: "ok" | "bad" | "dim" | "warn" =
    state === "online" ? "ok" : state === "failed" ? "bad" : state === "stopped" ? "dim" : "warn";
  return {
    hasHome: Boolean(h),
    name: clean(h?.name),
    state,
    stateLabel: named("team.home", state),
    stateTone,
    message: trs(clean(h?.message)),
    billingLine,
    requested: Boolean(d.requested),
    refusalMessage: trs(clean(refusal?.message)),
  };
}

export function opForTab(tab: EnterpriseTab): EnterpriseOp {
  switch (tab) {
    case "orders": return "orders.list";
    case "home": return "home.get";
  }
}

function tabLabel(tab: EnterpriseTab): string {
  switch (tab) {
    case "orders": return t("team.tab.orders", "Orders");
    case "home": return t("team.tab.home", "Agent home");
  }
}

export interface EnterpriseTeamPanel {
  readonly root: HTMLElement;
  activeTab(): EnterpriseTab;
  selectTab(tab: EnterpriseTab): void;
  refresh(): void;
  reset(): void;
}

/**
 * Create one persistent Enterprise panel per Settings window. Re-append `panel.root` on
 * `settings.ts` redraws without re-fetching or resetting the active tab.
 * Calls `enterprise` with `{ op }` only; hides itself when nobody is signed in.
 */
export function createEnterpriseTeamPanel(read: EnterpriseReadFn): EnterpriseTeamPanel {
  let activeTab: EnterpriseTab = SHOWN_TABS[0] ?? "orders";
  let reqSeq = 0;
  let loadedOnce = false;

  const root = el("div", "bp-ent-team");
  root.setAttribute("data-testid", "enterprise-team");
  root.style.marginTop = "12px";
  root.style.paddingTop = "12px";
  root.style.borderTop = "1px solid var(--line)";

  const tabsRow = el("div", "bp-set-btns");
  tabsRow.setAttribute("role", "tablist");
  tabsRow.style.marginBottom = "10px";
  const body = el("div", "bp-ent-team-body");
  root.append(tabsRow, body);

  function renderTabs(): void {
    tabsRow.textContent = "";
    for (const tab of SHOWN_TABS) {
      const btn = el("button", tab === activeTab ? "bp-btn primary" : "bp-btn", tabLabel(tab));
      btn.type = "button";
      btn.setAttribute("role", "tab");
      btn.setAttribute("aria-selected", String(tab === activeTab));
      btn.setAttribute("data-testid", `enterprise-tab-${tab}`);
      btn.addEventListener("click", () => selectTab(tab));
      tabsRow.append(btn);
    }
  }

  function renderNotice(notice: StateNotice): HTMLElement {
    const cls = notice.tone === "bad" ? "bp-settings-notice bad" : notice.tone === "warn" ? "bp-settings-notice warn" : "bp-settings-notice";
    const box = el("div", cls);
    box.setAttribute("data-testid", "enterprise-state-banner");
    box.append(el("div", "bp-settings-row-title", notice.headline));
    if (notice.detail && notice.detail !== notice.headline) {
      box.append(el("div", "bp-settings-row-detail", notice.detail));
    }
    if (notice.showRetry) {
      const retry = el("button", "bp-btn", t("team.retry", "Try again"));
      retry.type = "button";
      retry.addEventListener("click", () => void load());
      box.append(retry);
    }
    return box;
  }

  function renderOrders(data: unknown): HTMLElement {
    const box = el("div", "bp-ent-list");
    const { orders, portalUrl } = parseOrders(data);
    if (orders.length === 0) {
      box.append(el("div", "bp-settings-row-detail", t("team.orders.none", "No orders yet.")));
    } else {
      for (const ord of orders) {
        const row = el("div", "bp-settings-row");
        const info = el("div", "bp-settings-row-info");
        info.append(el("div", "bp-settings-row-title", ord.title));
        const meta = [ord.subtitle, ord.price, ord.stateLabel].filter(Boolean).join(" · ");
        if (meta) {
          const detail = el("div", "bp-settings-row-detail", meta);
          if (ord.stateTone === "warn") detail.style.color = "var(--accent)";
          info.append(detail);
        }
        row.append(info);
        box.append(row);
      }
    }
    if (isSafePortalUrl(portalUrl)) {
      const btns = el("div", "bp-set-btns");
      btns.style.marginTop = "8px";
      const a = el("a", "bp-link-btn", t("team.orders.portal", "Open in the web portal"));
      a.href = portalUrl;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      btns.append(a);
      box.append(btns);
    }
    return box;
  }

  function renderHome(data: unknown): HTMLElement {
    const box = el("div", "bp-ent-home");
    const home = parseHome(data);
    if (!home || !home.hasHome) {
      const msg = home?.requested
        ? t("team.home.asked", "You asked for an agent home. You are waiting for room.")
        : home?.refusalMessage || t("team.home.none", "You have no agent home yet. It is a cloud machine where your agents keep working while this computer is off.");
      box.append(el("div", "bp-settings-row-detail", msg));
      if (home?.billingLine) {
        const cost = el("div", "bp-settings-row-detail", home.billingLine);
        cost.style.color = "var(--dim)";
        box.append(cost);
      }
      return box;
    }
    const row = el("div", "bp-settings-row");
    const info = el("div", "bp-settings-row-info");
    const titleWrap = el("div", "bp-settings-row-title-wrap");
    if (home.name) titleWrap.append(el("span", "bp-settings-row-title", home.name));
    if (home.stateLabel) titleWrap.append(el("span", "bp-status-pill", home.stateLabel));
    info.append(titleWrap);
    if (home.message) info.append(el("div", "bp-settings-row-detail", home.message));
    if (home.billingLine) {
      const cost = el("div", "bp-settings-row-detail", home.billingLine);
      cost.style.color = "var(--dim)";
      info.append(cost);
    }
    row.append(info);
    box.append(row);
    return box;
  }

  async function load(): Promise<void> {
    const seq = ++reqSeq;
    const tab = activeTab;
    loadedOnce = true;
    root.hidden = false;
    body.textContent = "";
    body.append(el("div", "bp-settings-row-detail", t("team.loading", "Loading…")));
    try {
      const raw = await read(opForTab(tab));
      if (seq !== reqSeq) return;
      const ans = parseAreaAnswer(raw);
      if (isUnauthenticated(ans)) {
        body.textContent = "";
        root.hidden = true;
        return;
      }
      root.hidden = false;
      body.textContent = "";
      const notice = noticeForAnswer(ans, Date.now());
      if (notice) body.append(renderNotice(notice));
      if (ans.state === "ok" || (ans.state === "offline" && ans.data !== null)) {
        if (tab === "orders") body.append(renderOrders(ans.data));
        else if (tab === "home") body.append(renderHome(ans.data));
      }
    } catch {
      if (seq !== reqSeq) return;
      root.hidden = false;
      body.textContent = "";
      const off = parseAreaAnswer({ state: "offline", message: "", fetched_at: 0, http: 0, data: null });
      const notice = noticeForAnswer(off, Date.now());
      if (notice) body.append(renderNotice(notice));
    }
  }

  function selectTab(tab: EnterpriseTab): void {
    if (activeTab === tab && loadedOnce) return;
    activeTab = tab;
    renderTabs();
    void load();
  }

  function reset(): void {
    reqSeq++;
    loadedOnce = false;
    activeTab = SHOWN_TABS[0] ?? "orders";
    body.textContent = "";
    root.hidden = true;
    renderTabs();
  }

  renderTabs();
  void load();

  return {
    root,
    activeTab: () => activeTab,
    selectTab,
    refresh: () => void load(),
    reset,
  };
}
