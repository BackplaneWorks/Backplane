import { describe, expect, test } from "bun:test";
import { actRequest, addRequest, codeRequest, parseAccount, parseAccountsPage, safeSignInUrl, sameView, stepOf } from "../src/accounts-model";

// Answers shaped as the hub's (native/host/src/settings/accounts_phone.rs, google/phone.rs, data/ext.rs `for_browser`).
const PAGE = {
  web: true,
  providers: [
    { provider: "claude", title: "Claude", add: "Add a Claude account", accounts: [
      { id: "p1", provider: "claude", label: "Work", email: "sam@example.com", state: "connected", line: "connected", tone: "ok", limits: "5h  42% used", hold: "", open: true },
      { id: "p2", provider: "claude", label: "Spare", email: "", state: "expired", line: "sign-in expired", tone: "bad", limits: "", hold: "", open: true },
    ] },
    { provider: "claude-sync", title: "Claude (sync)", add: "", accounts: [] },
    { provider: "codex", title: "Codex", add: "Add a Codex account", accounts: [] },
    { provider: "google", title: "Google", add: "Add Google account", accounts: [], note: "" },
  ],
  own: [{ id: "", provider: "claude", label: "This hub's Claude sign-in", email: "", state: "connected", line: "connected", tone: "ok", limits: "", hold: "", open: false }],
  error: "",
  note: "Accounts sign in on the hub.",
};

const codexWaiting = { account: { id: "c1", provider: "codex", title: "Codex", label: "Codex 1", state: "connecting", line: "signing in", tone: "warn", limits: [], actions: [{ label: "Cancel sign-in", action: "cancel", danger: false }],
  signin: { attempt: "a1", state: "waiting", url: "https://auth.openai.com/codex/device", code: "ABCD-1234", paste: false, text: "Open the link, sign in, and enter this code there.", error: "", busy: true, done: false } } };
const claudeWaiting = { account: { id: "p2", provider: "claude", title: "Claude", label: "Spare", state: "connecting", line: "signing in", tone: "warn", limits: [], actions: [{ label: "Cancel sign-in", action: "cancel", danger: false }],
  signin: { attempt: "a2", state: "waiting", url: "https://claude.ai/oauth/authorize?code=true&state=s", code: "", paste: true, text: "Open the link and sign in. The page then shows a code: copy it and paste it here.", error: "", busy: true, done: false } } };

describe("accounts page", () => {
  test("lists each provider's accounts, the hub's own sign-ins, and which groups may be added to", () => {
    const p = parseAccountsPage(PAGE);
    expect(p.providers.map((g) => g.provider)).toEqual(["claude", "claude-sync", "codex", "google"]);
    expect(p.providers.map((g) => g.add !== "")).toEqual([true, false, true, true]);
    expect(p.providers[0].accounts.map((a) => [a.label, a.line, a.tone])).toEqual([["Work", "connected", "ok"], ["Spare", "sign-in expired", "bad"]]);
    expect(p.own[0].open).toBe(false);
    expect(p.providers[0].accounts[0].open).toBe(true);
  });
  test("preserves an own Codex CLI row with no email or usage bars alongside saved Codex accounts", () => {
    const reason = "Codex uses a custom provider that does not require OpenAI sign-in";
    const saved = { id: "c1", provider: "codex", label: "Work", email: "work@example.com", state: "connected", line: "connected", tone: "ok", limits: "", hold: "", open: true };
    const p = parseAccountsPage({
      ...PAGE,
      providers: PAGE.providers.map((g) => (g.provider === "codex" ? { ...g, accounts: [saved] } : g)),
      own: [{ id: "", provider: "codex", label: "This hub's Codex sign-in", email: "", state: "unchecked", line: reason, tone: "dim", limits: "", hold: "", bars: [], open: false }],
    });
    expect(p.own).toHaveLength(1);
    expect(p.own[0]).toMatchObject({ provider: "codex", label: "This hub's Codex sign-in", email: "", state: "unchecked", line: reason, tone: "dim", bars: [], open: false });
    const codex = p.providers.find((g) => g.provider === "codex");
    expect(codex?.accounts).toHaveLength(1);
    expect(codex?.accounts[0]).toMatchObject({ id: "c1", label: "Work", email: "work@example.com", state: "connected", open: true });
  });
});

describe("a sign-in on a remote hub", () => {
  test("an unchanged answer redraws nothing, so a poll never empties the box being pasted into", () => {
    expect(sameView(parseAccount(claudeWaiting), parseAccount(JSON.parse(JSON.stringify(claudeWaiting))))).toBe(true);
    const err = JSON.parse(JSON.stringify(claudeWaiting)); err.account.signin.error = "That code was not accepted.";
    expect(sameView(parseAccount(claudeWaiting), parseAccount(err))).toBe(false);
  });
});

describe("what leaves the page", () => {
  test("requests are the hub's data/1 account.act", () => {
    expect(addRequest("codex")).toEqual({ provider: "codex", action: "add" });
    expect(addRequest("google")).toEqual({ provider: "google", action: "add" });
    expect(actRequest({ id: "p1", provider: "claude" }, "signin")).toEqual({ profile: "p1", provider: "claude", action: "signin" });
    expect(codeRequest({ id: "p2", provider: "claude" }, "  abc#def  ")).toEqual({ profile: "p2", provider: "claude", action: "code", code: "abc#def" });
  });
  test("an empty box or more than one line sends nothing", () => {
    expect(codeRequest({ id: "p2", provider: "claude" }, "   ")).toBeNull();
    expect(codeRequest({ id: "p2", provider: "claude" }, "a\nb")).toBeNull();
  });
  test("only a provider's https page (or this computer) is ever opened", () => {
    expect(safeSignInUrl("https://auth.openai.com/codex/device")).toBe("https://auth.openai.com/codex/device");
    expect(safeSignInUrl("http://127.0.0.1:4000/auth?x=1")).toBe("http://127.0.0.1:4000/auth?x=1");
    for (const bad of ["javascript:alert(1)", "data:text/html,x", "http://example.com/x", "file:///etc/passwd", "https://user:pw@example.com/", "", "not a url", "//example.com"]) {
      expect(safeSignInUrl(bad)).toBe("");
    }
    const evil = JSON.parse(JSON.stringify(codexWaiting)); evil.account.signin.url = "javascript:alert(1)";
    expect(stepOf(parseAccount(evil)!.signin).kind).toBe("starting");
  });
});
