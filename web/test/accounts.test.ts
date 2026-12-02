import { describe, expect, test } from "bun:test";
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
  safeSignInUrl,
  sameView,
  stepOf,
} from "../src/accounts-model";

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
const googleNew = { account: { id: "google:new", provider: "google", title: "Google", label: "New account", state: "connecting", line: "signing in", tone: "warn", limits: [], actions: [], loopback: true,
  signin: { attempt: "g1", url: "https://accounts.google.com/o/oauth2/v2/auth?client_id=c&state=n", redirect: "http://127.0.0.1:3790/oauth/google", state: "waiting", text: "Allow access on Google's page.", error: "", paste: true, busy: true, done: false, email: "" } } };

describe("accounts page", () => {
  test("lists each provider's accounts, the hub's own sign-ins, and which groups may be added to", () => {
    const p = parseAccountsPage(PAGE);
    expect(p.providers.map((g) => g.provider)).toEqual(["claude", "claude-sync", "codex", "google"]);
    expect(p.providers.map((g) => g.add !== "")).toEqual([true, false, true, true]);
    expect(p.providers[0].accounts.map((a) => [a.label, a.line, a.tone])).toEqual([["Work", "connected", "ok"], ["Spare", "sign-in expired", "bad"]]);
    expect(p.own[0].open).toBe(false);
    expect(p.providers[0].accounts[0].open).toBe(true);
  });
  test("garbage is an empty page, never a throw", () => {
    for (const raw of [null, undefined, 3, "x", [], { providers: "no" }, { providers: [null, { title: "no provider" }] }]) {
      expect(parseAccountsPage(raw).providers).toEqual([]);
    }
    expect(parseAccount(null)).toBeNull();
    expect(parseAccount({ account: { label: "no id" } })).toBeNull();
    expect(parseAccount(PAGE)).toBeNull();
  });
});

describe("a sign-in on a remote hub", () => {
  test("Codex: a device code, copied and opened with one press, and read again until the hub hears it is done", () => {
    const a = parseAccount(codexWaiting)!;
    const s = stepOf(a.signin);
    expect(s).toMatchObject({ kind: "device", url: "https://auth.openai.com/codex/device", code: "ABCD-1234", box: false, poll: true });
    expect(a.actions.map((x) => x.action)).toEqual(["cancel"]);
  });
  test("Claude: the provider's page ends on a code, which goes in the box", () => {
    const s = stepOf(parseAccount(claudeWaiting)!.signin);
    expect(s).toMatchObject({ kind: "paste", box: true, code: "", poll: true });
    expect(s.url.startsWith("https://claude.ai/oauth/authorize")).toBe(true);
  });
  test("Google: the browser ends on an address of this computer; when it does not load, the address goes in the box", () => {
    const a = parseAccount(googleNew)!;
    expect(stepOf(a.signin)).toMatchObject({ kind: "paste", box: true, poll: true });
    expect(codeRequest(a, " http://127.0.0.1:3790/oauth/google?state=n&code=4%2F0A ")).toEqual({ profile: "google:new", provider: "google", action: "code", code: "http://127.0.0.1:3790/oauth/google?state=n&code=4%2F0A" });
  });
  test("starting, done and failed", () => {
    const base = { attempt: "a", state: "starting", url: "", code: "", paste: false, text: "Starting the sign-in on the hub.", error: "", busy: true, done: false };
    expect(stepOf(base)).toMatchObject({ kind: "starting", poll: true, box: false });
    expect(stepOf({ ...base, state: "done", busy: false, done: true, text: "Signed in." })).toMatchObject({ kind: "done", poll: false, url: "", text: "Signed in." });
    expect(stepOf({ ...base, state: "expired", busy: false, text: "The sign-in took too long. Start it again." })).toMatchObject({ kind: "failed", poll: false });
    expect(stepOf(null)).toMatchObject({ kind: "none", poll: false });
    expect(stepOf({ ...base, state: "waiting", url: "https://example.com/x" }).kind).toBe("open");
  });
  test("the status goes live: a sign-in that just ended makes the list read again, and Signed in shows by itself", () => {
    const waiting = parseAccount(codexWaiting)!;
    const done = parseAccount({ account: { ...codexWaiting.account, state: "connected", line: "connected", tone: "ok", signin: { ...codexWaiting.account.signin, state: "done", url: "", code: "", busy: false, done: true, text: "Signed in." } } })!;
    expect(ended(waiting, done)).toBe(true);
    expect(ended(waiting, waiting)).toBe(false);
    expect(ended(done, done)).toBe(false);
    expect(ended(null, waiting)).toBe(false);
    expect(ended(waiting, null)).toBe(true);
    expect([done.line, done.tone]).toEqual(["connected", "ok"]);
    expect(POLL_MS).toBe(2000);
  });
  test("an unchanged answer redraws nothing, so a poll never empties the box being pasted into", () => {
    expect(sameView(parseAccount(claudeWaiting), parseAccount(JSON.parse(JSON.stringify(claudeWaiting))))).toBe(true);
    const err = JSON.parse(JSON.stringify(claudeWaiting)); err.account.signin.error = "That code was not accepted.";
    expect(sameView(parseAccount(claudeWaiting), parseAccount(err))).toBe(false);
  });
  test("a new Google account is google:new until it is signed in, then its own id", () => {
    expect(landed("google:new", parseAccount({ account: { id: "google:ab12", provider: "google" } }))).toBe("google:ab12");
    expect(landed("p1", null)).toBe("p1");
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
  test("a hub from before browser sign-in says so, and the page points at the apps", () => {
    expect(refusedForBrowser("not allowed for browser")).toBe(true);
    expect(refusedForBrowser("that account is gone")).toBe(false);
  });
});
