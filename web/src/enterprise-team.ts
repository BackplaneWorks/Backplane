// Read-only Backplane Enterprise tabs for the paired web client (Settings → Enterprise).
//
// Calls the hub's `enterprise` RPC with `{ op }` ONLY (`orders.list`, `home.get`), matching
// `native/host/src/data/ext.rs` and `native/host/src/data/webpolicy.rs`.
// Uses the `team.*` catalog keys from `i18n/*.msg` so web, desktop, and iOS share identical
// states and `"Not allowed by <org>."` copy.
import { el } from "./dom";
import { t } from "./i18n";

export type AreaState = "ok" | "signed_out" | "offline" | "not_allowed" | "not_offered" | "error";

export type EnterpriseTab = "members" | "libraries" | "orders" | "home";

/**
 * Fixed list of tabs shown in the web client (mirrors desktop `team.rs` `TABS`).
 * Members and Libraries stay hidden until their server & two-hub proofs pass.
 */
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
  status: string;
  approvalState: string;
  totalDisplay: string;
  portalUrl: string;
}

export interface WebAgentHome {
  name: string;
  state: string;
  message: string;
  vmTier: string;
  billing: string;
  requested: boolean;
  refusalMessage: string;
}

export type EnterpriseRpcCall = (method: "enterprise", params: { op: string }) => Promise<unknown>;

function cleanNoBoat(raw: unknown): string {
  if (typeof raw !== "string") return "";
  const s = raw.trim();
  return s.toLowerCase().includes("boat") ? "" : s;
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
    org: cleanNoBoat(r.org),
    state: parseAreaState(r.state),
    message: cleanNoBoat(r.message),
    fetchedAt: typeof r.fetched_at === "number" && Number.isFinite(r.fetched_at) ? r.fetched_at : 0,
    http: typeof r.http === "number" && Number.isFinite(r.http) ? r.http : 0,
    data: r.data ?? null,
  };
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
  const cleanOrg = cleanNoBoat(org);
  const base = cleanOrg
    ? t("team.state.notallowed.org", "Not allowed by {org}.", { org: cleanOrg })
    : t("team.state.notallowed", "Your organization does not allow this for your account.");
  const extra = cleanNoBoat(detail);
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
      return {
        headline: ans.http === 401
          ? t("enterprise.status.expired", "Sign-in expired")
          : t("enterprise.status.disconnected", "Not signed in"),
        detail: ans.message || t("team.state.signedout", "Your Enterprise sign-in has ended. Sign in again to see this."),
        tone: ans.http === 401 ? "bad" : "dim",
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

export function parseOrders(data: unknown): { orders: WebTeamOrder[]; portalUrl: string } {
  const obj = data && typeof data === "object" && !Array.isArray(data) ? (data as Record<string, unknown>) : null;
  const rawList = Array.isArray(data)
    ? data
    : Array.isArray(obj?.orders)
      ? obj.orders
      : [];
  const portalUrl = cleanNoBoat(obj?.portal_url ?? obj?.portalUrl);
  const orders: WebTeamOrder[] = rawList
    .filter((x): x is Record<string, unknown> => Boolean(x && typeof x === "object"))
    .map((item, idx) => {
      const id = cleanNoBoat(item.id) || `ord-${idx}`;
      const title = cleanNoBoat(item.title ?? item.project ?? item.reference) || id;
      const status = cleanNoBoat(item.stateLabel ?? item.status ?? item.state);
      const approvalState = cleanNoBoat(item.approvalState ?? item.approval_state);
      const totalDisplay = cleanNoBoat(item.total_display ?? item.total);
      const itemPortal = cleanNoBoat(item.portalUrl ?? item.portal_url) || portalUrl;
      return { id, title, status, approvalState, totalDisplay, portalUrl: itemPortal };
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
  return {
    name: cleanNoBoat(h?.name ?? d.name),
    state: cleanNoBoat(h?.state ?? h?.status ?? d.state ?? d.status),
    message: cleanNoBoat(h?.message ?? d.message),
    vmTier: cleanNoBoat(h?.vmTier ?? h?.region ?? d.region),
    billing: cleanNoBoat(d.billing),
    requested: Boolean(d.requested),
    refusalMessage: cleanNoBoat(refusal?.message),
  };
}

export function opForTab(tab: EnterpriseTab): string {
  switch (tab) {
    case "members": return "teams.overview";
    case "libraries": return "libraries.get";
    case "orders": return "orders.list";
    case "home": return "home.get";
  }
}

function tabLabel(tab: EnterpriseTab): string {
  switch (tab) {
    case "members": return t("team.tab.members", "Members");
    case "libraries": return "Libraries";
    case "orders": return t("team.tab.orders", "Orders");
    case "home": return t("team.tab.home", "Agent home");
  }
}

/**
 * Mount the read-only Enterprise tabs (Orders, Agent home) into Settings → Enterprise.
 * Calls `enterprise` with `{ op }` only; never sends mutations from the browser.
 */
export function mountEnterpriseTeam(host: HTMLElement, rpc: EnterpriseRpcCall): { refresh: () => void } {
  let activeTab: EnterpriseTab = SHOWN_TABS[0] ?? "orders";
  let reqSeq = 0;

  const wrap = el("div", "bp-ent-team");
  wrap.setAttribute("data-testid", "enterprise-team");

  const tabsRow = el("div", "bp-set-btns");
  tabsRow.setAttribute("role", "tablist");
  const body = el("div", "bp-ent-team-body");
  wrap.append(tabsRow, body);
  host.append(wrap);

  function renderTabs(): void {
    tabsRow.textContent = "";
    for (const tab of SHOWN_TABS) {
      const btn = el("button", tab === activeTab ? "bp-btn primary" : "bp-btn", tabLabel(tab));
      btn.type = "button";
      btn.setAttribute("role", "tab");
      btn.setAttribute("aria-selected", String(tab === activeTab));
      btn.setAttribute("data-testid", `enterprise-tab-${tab}`);
      btn.addEventListener("click", () => {
        if (activeTab === tab) return;
        activeTab = tab;
        renderTabs();
        void load();
      });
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
        const meta = [ord.status, ord.approvalState, ord.totalDisplay].filter(Boolean).join(" · ");
        if (meta) info.append(el("div", "bp-settings-row-detail", meta));
        row.append(info);
        if (isSafePortalUrl(ord.portalUrl)) {
          const a = el("a", "bp-link-btn", t("team.orders.portal", "Open in the web portal"));
          a.href = ord.portalUrl;
          a.target = "_blank";
          a.rel = "noopener noreferrer";
          row.append(a);
        }
        box.append(row);
      }
    }
    if (orders.length === 0 && isSafePortalUrl(portalUrl)) {
      const a = el("a", "bp-link-btn", t("team.orders.portal", "Open in the web portal"));
      a.href = portalUrl;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      box.append(a);
    }
    return box;
  }

  function renderHome(data: unknown): HTMLElement {
    const box = el("div", "bp-ent-home");
    const home = parseHome(data);
    if (!home || (!home.name && !home.state)) {
      const msg = home?.requested
        ? t("team.home.asked", "You asked for an agent home. You are waiting for room.")
        : home?.refusalMessage || t("team.home.none", "You have no agent home yet. It is a cloud machine where your agents keep working while this computer is off.");
      box.append(el("div", "bp-settings-row-detail", msg));
      return box;
    }
    const row = el("div", "bp-settings-row");
    const info = el("div", "bp-settings-row-info");
    if (home.name) info.append(el("div", "bp-settings-row-title", home.name));
    const meta = [home.state, home.vmTier, home.billing, home.message].filter(Boolean).join(" · ");
    if (meta) info.append(el("div", "bp-settings-row-detail", meta));
    row.append(info);
    box.append(row);
    return box;
  }

  async function load(): Promise<void> {
    const seq = ++reqSeq;
    const tab = activeTab;
    body.textContent = "";
    body.append(el("div", "bp-settings-row-detail", t("team.loading", "Loading…")));
    try {
      const raw = await rpc("enterprise", { op: opForTab(tab) });
      if (seq !== reqSeq) return;
      const ans = parseAreaAnswer(raw);
      body.textContent = "";
      const notice = noticeForAnswer(ans, Date.now());
      if (notice) body.append(renderNotice(notice));
      if (ans.state === "ok" || (ans.state === "offline" && ans.data !== null)) {
        if (tab === "orders") body.append(renderOrders(ans.data));
        else if (tab === "home") body.append(renderHome(ans.data));
      }
    } catch {
      if (seq !== reqSeq) return;
      body.textContent = "";
      const off = parseAreaAnswer({ state: "offline", message: "", fetched_at: 0, http: 0, data: null });
      const notice = noticeForAnswer(off, Date.now());
      if (notice) body.append(renderNotice(notice));
    }
  }

  renderTabs();
  void load();

  return { refresh: () => void load() };
}
