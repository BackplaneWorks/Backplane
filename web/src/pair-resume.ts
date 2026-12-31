// The hub answers `/` with the pairing page when the session cookie is missing. The cookie is SameSite=Strict, and a browser leaves it
// out of a page load that began at another site's link, and WebKit (every iPhone browser) also out of a page it restores from its history
// and out of the refresh after that. The browser is still paired then: a request from this page carries the cookie, and so does the
// page load this page starts itself.
export interface PairInfo { address?: string; paired?: boolean }

/** Set while a load of `/` that this page started is under way. The app takes it away when it starts (`resumed`). */
const KEY = "bp.pair.resuming";
/** The load was stopped, or the hub is slow: the form is there again after this many ms. */
export const STUCK_MS = 6_000;

type Store = () => Pick<Storage, "getItem" | "setItem" | "removeItem">;

/** True: this browser is paired, go to the app. A load that ended on this page again did not help: stay, and never go round. No storage: stay. */
export function shouldResume(info: PairInfo | null, store: Store): boolean {
  try {
    const s = store(), tried = s.getItem(KEY) !== null;
    if (tried) s.removeItem(KEY); // the person's next refresh may try again
    if (tried || info?.paired !== true) return false;
    s.setItem(KEY, "1");
    return true;
  } catch {
    return false;
  }
}

/** The app is here: the next time this tab gets the pairing page is a new one. */
export function resumed(store: Store): void {
  try { store().removeItem(KEY); } catch { /* no storage: nothing was kept */ }
}

/** What the hub says of this browser; null when it does not answer in time. */
export async function pairInfo(request: typeof fetch = fetch): Promise<PairInfo | null> {
  try {
    const res = await request("/auth/web/info", { credentials: "same-origin", cache: "no-store", signal: AbortSignal.timeout(5_000) });
    return res.ok ? (await res.json()) as PairInfo : null;
  } catch {
    return null;
  }
}
