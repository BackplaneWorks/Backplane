import { describe, expect, it } from "vitest";
import {
  SHOWN_TABS,
  formatAge,
  isSafePortalUrl,
  notAllowedLine,
  noticeForAnswer,
  opForTab,
  parseAreaAnswer,
  parseHome,
  parseOrders,
} from "./enterprise-team";

describe("enterprise-team", () => {
  it("exposes only proven tabs (orders, home) and maps read-only ops", () => {
    expect(SHOWN_TABS).toEqual(["orders", "home"]);
    expect(opForTab("orders")).toBe("orders.list");
    expect(opForTab("home")).toBe("home.get");
    expect(opForTab("members")).toBe("teams.overview");
    expect(opForTab("libraries")).toBe("libraries.get");
  });

  it("formats canonical Not allowed by <org> wording and strips boat branding", () => {
    expect(notAllowedLine("Acme Hardware")).toBe("Not allowed by Acme Hardware.");
    expect(notAllowedLine("Acme Hardware", "Your organization does not allow this for your account.")).toBe(
      "Not allowed by Acme Hardware.",
    );
    expect(notAllowedLine("Acme Hardware", "Admin role required")).toBe(
      "Not allowed by Acme Hardware. Admin role required",
    );
    expect(notAllowedLine("", "")).toBe("Your organization does not allow this for your account.");
    expect(notAllowedLine("Acme", "Boat policy blocked")).toBe("Not allowed by Acme.");
  });

  it("handles all six AreaState values plus HTTP 202 approval waiting", () => {
    const now = 1_700_000_600_000;

    expect(noticeForAnswer(parseAreaAnswer({ state: "ok", http: 200, data: [] }), now)).toBeNull();

    const wait = noticeForAnswer(parseAreaAnswer({ state: "ok", http: 202, data: { id: "o1" } }), now);
    expect(wait?.tone).toBe("warn");
    expect(wait?.showCached).toBe(true);

    const exp = noticeForAnswer(parseAreaAnswer({ state: "signed_out", http: 401 }), now);
    expect(exp?.tone).toBe("bad");

    const off = noticeForAnswer(
      parseAreaAnswer({
        state: "offline",
        http: 503,
        fetched_at: now - 180_000,
        data: { orders: [] },
      }),
      now,
    );
    expect(off?.tone).toBe("warn");
    expect(off?.showCached).toBe(true);
    expect(off?.showRetry).toBe(true);
    expect(off?.detail).toContain("3");

    const denied = noticeForAnswer(
      parseAreaAnswer({ state: "not_allowed", org: "Acme Hardware", http: 403, message: "Purchasing only" }),
      now,
    );
    expect(denied?.headline).toBe("Not allowed by Acme Hardware.");
    expect(denied?.detail).toBe("Not allowed by Acme Hardware. Purchasing only");
    expect(denied?.tone).toBe("bad");
    expect(denied?.showCached).toBe(false);

    const notOffered = noticeForAnswer(parseAreaAnswer({ state: "not_offered", http: 404 }), now);
    expect(notOffered?.tone).toBe("dim");
  });

  it("parses orders.list and home.get payloads and validates safe portal URLs", () => {
    const { orders, portalUrl } = parseOrders({
      portal_url: "https://enterprise.example.com/#/purchasing",
      orders: [
        { id: "o1", title: "sensor-rev2", stateLabel: "Pending approval", approvalState: "waiting" },
      ],
    });
    expect(portalUrl).toBe("https://enterprise.example.com/#/purchasing");
    expect(orders).toHaveLength(1);
    expect(orders[0].title).toBe("sensor-rev2");
    expect(orders[0].portalUrl).toBe("https://enterprise.example.com/#/purchasing");

    const home = parseHome({
      home: { name: "alex-home", state: "stopped", vmTier: "standard", message: "Sleeping" },
      billing: "hourly",
      requested: false,
    });
    expect(home?.name).toBe("alex-home");
    expect(home?.state).toBe("stopped");
    expect(home?.billing).toBe("hourly");

    expect(isSafePortalUrl("https://enterprise.example.com/#/purchasing")).toBe(true);
    expect(isSafePortalUrl("http://127.0.0.1:8080/#/purchasing")).toBe(true);
    expect(isSafePortalUrl("javascript:alert(1)")).toBe(false);
    expect(isSafePortalUrl("http://evil.example.com")).toBe(false);
    expect(formatAge(nowOrZero(1_700_000_600_000 - 30_000), 1_700_000_600_000)).toBe("just now");
  });
});

function nowOrZero(n: number): number {
  return n;
}
