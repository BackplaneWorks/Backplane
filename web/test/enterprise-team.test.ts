import { describe, expect, it, mock } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

// the words people see: a key that is missing from the catalog fails here
const words = (await Bun.file(new URL("../../i18n/en.msg", import.meta.url)).text()).split("\n").map((l) => l.match(/^([a-z][a-z0-9.]*) = (.*)$/)).filter((m) => m !== null);
mock.module("virtual:i18n", () => ({ CATALOGS: { en: Object.fromEntries(words.map((m) => [m[1], m[2]])) } }));

const {
  SHOWN_TABS,
  createEnterpriseTeamPanel,
  formatAge,
  formatMoney,
  isSafePortalUrl,
  isUnauthenticated,
  notAllowedLine,
  noticeForAnswer,
  opForTab,
  orderState,
  parseAreaAnswer,
  parseHome,
  parseOrders,
} = await import("../src/enterprise-team");

async function until(ok: () => boolean): Promise<void> {
  for (let i = 0; i < 100 && !ok(); i++) await Bun.sleep(1);
  expect(ok()).toBe(true);
}

describe("enterprise-team", () => {
  it("exposes only proven tabs (orders, home) and maps read-only ops", () => {
    expect(SHOWN_TABS).toEqual(["orders", "home"]);
    expect(opForTab("orders")).toBe("orders.list");
    expect(opForTab("home")).toBe("home.get");
  });

  it("preserves titles and org names containing 'boat' (trim only)", () => {
    expect(notAllowedLine("Boatworks")).toBe("Not allowed by Boatworks.");
    expect(notAllowedLine("  Boatworks  ", "  Admin only  ")).toBe("Not allowed by Boatworks. Admin only");
    const { orders } = parseOrders({
      orders: [{ id: "o1", title: "Boat controller", state: "draft" }],
    });
    expect(orders[0].title).toBe("Boat controller");
  });

  it("formats totalCents and currency matching team.rs money() rules", () => {
    expect(formatMoney(123_405, "usd")).toBe("1234.05 USD");
    expect(formatMoney(-5, "EUR")).toBe("-0.05 EUR");
    expect(formatMoney(500, "JPY")).toBe("500 JPY");
    expect(formatMoney(1200, "KRW")).toBe("1200 KRW");
    expect(formatMoney(50000, "VND")).toBe("50000 VND");
    expect(formatMoney(990, "CLP")).toBe("990 CLP");

    const { orders } = parseOrders({
      orders: [{ id: "o1", title: "Sensor", totalCents: 12500, currency: "USD", state: "ordered" }],
    });
    expect(orders[0].price).toBe("125.00 USD");
  });

  it("draws waitingOn first, then state from team.order.* keys", () => {
    expect(orderState({ state: "ordered", buyItStatus: "quoted", waitingOn: "payment" })).toEqual({
      label: "Approved, waiting for payment",
      tone: "warn",
    });
    expect(orderState({ state: "pending_approval", waitingOn: "requester" })).toEqual({
      label: "Approved, waiting for the requester",
      tone: "warn",
    });
    expect(orderState({ state: "pending_approval", waitingOn: "request" })).toEqual({
      label: "Not sent for approval yet",
      tone: "warn",
    });
    expect(orderState({ state: "pending_approval", waitingOn: "approver" })).toEqual({
      label: "Waiting for approval",
      tone: "warn",
    });
    expect(orderState({ state: "cancelled", buyItStatus: "refunded" })).toEqual({
      label: "Refunded",
      tone: "text",
    });
    expect(orderState({ state: "in_fabrication" })).toEqual({
      label: "In fabrication",
      tone: "text",
    });
  });

  it("translates Agent home states and shows cost only when canStart or canCreate", () => {
    const running = parseHome({
      home: { name: "alex-home", state: "online", message: "Ready", canStart: false },
      billing: "hourly",
    });
    expect(running?.stateLabel).toBe("Running");
    expect(running?.stateTone).toBe("ok");
    expect(running?.billingLine).toBe("");

    const stopped = parseHome({
      home: { name: "alex-home", state: "stopped", canStart: true },
      billing: "hourly",
    });
    expect(stopped?.stateLabel).toBe("Off");
    expect(stopped?.billingLine).toContain("billed");

    const creatable = parseHome({
      home: null,
      canCreate: true,
      billing: "included",
    });
    expect(creatable?.hasHome).toBe(false);
    expect(creatable?.billingLine).toContain("included");
  });

  it("hides panel when unauthenticated (signed_out without 401) and shows expired on 401", async () => {
    const unauth = parseAreaAnswer({ state: "signed_out", http: 0, message: "" });
    expect(isUnauthenticated(unauth)).toBe(true);
    expect(noticeForAnswer(unauth, 1_700_000_000_000)).toBeNull();

    const expired = parseAreaAnswer({ state: "signed_out", http: 401, message: "Your Enterprise sign-in has ended." });
    expect(isUnauthenticated(expired)).toBe(false);
    expect(noticeForAnswer(expired, 1_700_000_000_000)?.tone).toBe("bad");

    installFakeDom();
    const read = mock().mockResolvedValue({ state: "signed_out", http: 0, message: "", data: null });
    const panel = createEnterpriseTeamPanel(read);
    await Promise.resolve();
    await Promise.resolve();
    expect(panel.root.hidden).toBe(true);
  });

  it("keeps active tab and avoids re-fetching when re-attached across settings redraws", async () => {
    installFakeDom();
    const read = mock()
      .mockResolvedValueOnce({ state: "ok", http: 200, data: { orders: [] } })
      .mockResolvedValueOnce({ state: "ok", http: 200, data: { home: null } });

    const host1 = document.createElement("section");
    const panel = createEnterpriseTeamPanel(read);
    host1.append(panel.root);
    await Promise.resolve();
    expect(read).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenLastCalledWith("orders.list");

    // User switches to Agent home tab
    panel.selectTab("home");
    await Promise.resolve();
    expect(panel.activeTab()).toBe("home");
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenLastCalledWith("home.get");

    // settings.ts redraws the page and re-attaches the same panel.root
    const host2 = document.createElement("section");
    host2.append(panel.root);
    expect(panel.activeTab()).toBe("home");
    expect(read).toHaveBeenCalledTimes(2);

    // Opened again: read again, and nothing of the last answer stays while it loads
    read.mockResolvedValueOnce({ state: "signed_out", http: 0, message: "", data: null });
    panel.refresh();
    expect(panel.root.querySelector("[data-testid='enterprise-state-banner']")).toBeNull();
    expect(panel.root.textContent).not.toContain("agent home yet");
    await until(() => panel.root.hidden);
    // and a later sign-in shows it
    read.mockResolvedValueOnce({ state: "ok", http: 200, data: { home: null } });
    panel.refresh();
    await until(() => (panel.root.textContent ?? "").includes("agent home yet"));
    expect(panel.root.hidden).toBe(false);

    // Sign-out / account change resets tab and hides panel
    panel.reset();
    expect(panel.activeTab()).toBe("orders");
    expect(panel.root.hidden).toBe(true);
  });

  it("validates portal URLs and formats offline age", () => {
    expect(isSafePortalUrl("https://enterprise.example.com/#/purchasing")).toBe(true);
    expect(isSafePortalUrl("http://127.0.0.1:8080/#/purchasing")).toBe(true);
    expect(isSafePortalUrl("javascript:alert(1)")).toBe(false);
    expect(isSafePortalUrl("http://evil.example.com")).toBe(false);
    expect(formatAge(1_700_000_570_000, 1_700_000_600_000)).toBe("just now");
  });
});
