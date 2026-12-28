// Accounts in the browser: the hub this page is connected to (often a Cloud Hub VM nobody sits at) is signed in to its providers from here.
// The hub runs each sign-in itself and keeps the credential; this page is given a link, a device code, and a box for the code or address the
// provider's page ends on (data/1 `accounts.page`, `account.view`, `account.act`; native/host/src/settings/accounts_phone.rs words every row).
// Pure: what a hub answer means and what the page does next. accounts.ts draws it.
import type { Sent } from "./methods";

export type Tone = "ok" | "warn" | "bad" | "dim" | "";

export interface AccountRow {
  id: string;
  provider: string;
  label: string;
  email: string;
  state: string;
  line: string;
  tone: Tone;
  limits: string;
  hold: string;
  /** a limit window each: its name and words, and the id of its line in the usage charts ("" from a hub without them) */
  bars: { name: string; text: string; tone: Tone; line: string }[];
  /** false for the hub's own CLI sign-in: a usage row with no page of its own */
  open: boolean;
}

export interface ProviderGroup {
  provider: string;
  title: string;
  /** the Add button's words; "" when this page may not add one (the hub decides) */
  add: string;
  note: string;
  accounts: AccountRow[];
}

export interface AccountsPage {
  providers: ProviderGroup[];
  own: AccountRow[];
  error: string;
  note: string;
}

export interface SignIn {
  attempt: string;
  state: string;
  url: string;
  code: string;
  paste: boolean;
  text: string;
  error: string;
  busy: boolean;
  done: boolean;
}

export interface AccountAction {
  label: string;
  action: string;
  danger: boolean;
}

export interface AccountView {
  id: string;
  provider: string;
  title: string;
  label: string;
  email: string;
  state: string;
  line: string;
  tone: Tone;
  message: string;
  limits: string[];
  hold: string;
  signin: SignIn | null;
  actions: AccountAction[];
}

/** How often an account is read again while its sign-in waits for the person (the phones' pace). */
export const POLL_MS = 2000;

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const tone = (v: unknown): Tone => (v === "ok" || v === "warn" || v === "bad" || v === "dim" ? v : "");

function row(raw: unknown): AccountRow {
  const r = obj(raw);
  return {
    id: str(r.id),
    provider: str(r.provider),
    label: str(r.label),
    email: str(r.email),
    state: str(r.state),
    line: str(r.line),
    tone: tone(r.tone),
    limits: str(r.limits),
    hold: str(r.hold),
    bars: arr(r.bars).map(obj).map((b) => ({ name: str(b.name), text: str(b.text), tone: tone(b.tone), line: str(r.hist) && str(b.window) ? `${str(r.hist)}/${str(b.window)}` : "" })),
    open: r.open !== false && str(r.id) !== "",
  };
}

export function parseAccountsPage(raw: unknown): AccountsPage {
  const p = obj(raw);
  return {
    providers: arr(p.providers).map((g) => {
      const o = obj(g);
      return { provider: str(o.provider), title: str(o.title), add: str(o.add), note: str(o.note), accounts: arr(o.accounts).map(row) };
    }).filter((g) => g.provider !== ""),
    own: arr(p.own).map(row),
    error: str(p.error),
    note: str(p.note),
  };
}

function signin(raw: unknown): SignIn | null {
  if (!raw || typeof raw !== "object") return null;
  const s = obj(raw);
  return {
    attempt: str(s.attempt),
    state: str(s.state),
    url: safeSignInUrl(str(s.url)),
    code: str(s.code),
    paste: s.paste === true,
    text: str(s.text),
    error: str(s.error),
    busy: s.busy === true,
    done: s.done === true,
  };
}

/** The account of an `account.view` or `account.act` answer (`{account}`), or null when the answer is the page (after a remove) or nothing. */
export function parseAccount(raw: unknown): AccountView | null {
  const a = obj(obj(raw).account);
  if (!str(a.id)) return null;
  return {
    id: str(a.id),
    provider: str(a.provider),
    title: str(a.title),
    label: str(a.label),
    email: str(a.email),
    state: str(a.state),
    line: str(a.line),
    tone: tone(a.tone),
    message: str(a.message),
    limits: arr(a.limits).map(str).filter((l) => l !== ""),
    hold: str(a.hold),
    signin: signin(a.signin),
    actions: arr(a.actions).map((x) => { const o = obj(x); return { label: str(o.label), action: str(o.action), danger: o.danger === true }; })
      .filter((x) => x.action !== "" && x.label !== ""),
  };
}

/**
 * A sign-in link this page will open: https, or http to this computer (a provider's page; a test hub's stand-in). Anything else is dropped,
 * so a hub answer can never make the page open a `javascript:` or `data:` address.
 */
export function safeSignInUrl(url: string): string {
  let u: URL;
  try { u = new URL(url); } catch { return ""; }
  if (u.username || u.password) return "";
  if (u.protocol === "https:") return u.href;
  if (u.protocol === "http:" && (u.hostname === "127.0.0.1" || u.hostname === "localhost")) return u.href;
  return "";
}

export type StepKind = "none" | "starting" | "device" | "paste" | "open" | "done" | "failed";

export interface Step {
  kind: StepKind;
  /** the provider's page, opened by one press ("" while the hub is still starting the sign-in) */
  url: string;
  /** a device code to enter on that page: copied by the same press */
  code: string;
  /** the page ends on a code or an address the hub needs back: a box and Send */
  box: boolean;
  text: string;
  error: string;
  /** read the account again in POLL_MS */
  poll: boolean;
}

/**
 * What a sign-in asks of the person now. `device`: the hub shows a code to enter on the provider's page and hears by itself when it is done
 * (Codex). `paste`: the provider's page ends on a code (Claude) or on an address of this computer that may not load (Google): either goes in
 * the box. `open`: only a link so far.
 */
export function stepOf(s: SignIn | null): Step {
  if (!s) return { kind: "none", url: "", code: "", box: false, text: "", error: "", poll: false };
  const base = { url: s.url, code: s.code, text: s.text, error: s.error, poll: s.busy };
  if (s.done) return { ...base, kind: "done", url: "", code: "", box: false, poll: false };
  if (!s.busy) return { ...base, kind: "failed", url: "", code: "", box: false, poll: false };
  if (!s.url) return { ...base, kind: "starting", box: false };
  if (s.code) return { ...base, kind: "device", box: false };
  if (s.paste) return { ...base, kind: "paste", box: true };
  return { ...base, kind: "open", box: false };
}

/** Whether the picture of an account changed: the page is drawn again only then, so a poll never empties the box the person is pasting into. */
export function sameView(a: AccountView | null, b: AccountView | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** A sign-in just ended (it was waiting, now it is not): the list is read again, so its row says Signed in by itself. */
export function ended(before: AccountView | null, after: AccountView | null): boolean {
  return before?.signin?.busy === true && after?.signin?.busy !== true;
}

export type ActParams = Record<string, string> & Sent<"account.act">;

/** Add an account of a provider group: the hub names it and starts its sign-in at once. */
export function addRequest(provider: string): ActParams {
  return { provider, action: "add" };
}

/** A press of one of the hub's buttons for an account. */
export function actRequest(a: Pick<AccountView, "id" | "provider">, action: string): ActParams {
  // the hub sends a browser only the buttons it may press (data/ext.rs `for_browser`)
  return { profile: a.id, provider: a.provider, action: action as ActParams["action"] };
}

/** The code or address typed in the box, sent once. null: nothing to send. */
export function codeRequest(a: Pick<AccountView, "id" | "provider">, typed: string): ActParams | null {
  const code = typed.trim();
  if (!code || /[\r\n]/.test(code)) return null;
  return { profile: a.id, provider: a.provider, action: "code", code };
}

/**
 * The account to show after an answer: a new Google account is `google:new` until it is signed in, then `google:<id>`; every other answer
 * is the account asked for.
 */
export function landed(asked: string, answer: AccountView | null): string {
  return answer?.id || asked;
}

/** A hub that does not let a browser manage accounts (one from before this page): the page then says where accounts are managed. */
export function refusedForBrowser(message: string): boolean {
  return /not allowed for browser|unknown method|no such method/i.test(message);
}
