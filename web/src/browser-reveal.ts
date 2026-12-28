/**
 * When a thread's Browser opens by itself. The same rule as the desktop client's (native/gpui/src/screens/browser_reveal.rs): the hub's tabs info
 * (`browser.tabs.<thread>`) says when an agent last showed the page (`shown`), so a window that comes to the thread later opens its Browser too.
 * A Browser the person left in a thread stays shut there until they open it again.
 */
import { parseBrowserTabs } from "./viewers/browser-input";

export const REVEAL_KEY = "bp.browser.reveal";
const MAX = 256;

/** The last show this browser answered, and whether the person left the Browser there. */
type Seen = [shown: number, left: boolean];

/** When an agent last showed the page (ms), 0 for never or a hub that does not say. */
export function shownAt(tabs: string): number {
  if (!tabs) return 0;
  try {
    const n = (JSON.parse(tabs) as { shown?: unknown } | null)?.shown;
    return typeof n === "number" && n > 0 ? n : 0;
  } catch {
    return 0;
  }
}

/** Whether a waiting question's card offers the Browser: a web page is open and the pane is not on it. */
export function browserOffered(tabs: string, open: boolean): boolean {
  return !open && /^https?:\/\//.test(parseBrowserTabs(tabs).tabs.find((x) => x.active)?.url ?? "");
}

export class BrowserReveal {
  private readonly seen = new Map<string, Seen>();
  /** The thread on screen, and whether its Browser was open at the last look. */
  private at = { thread: "", open: false };

  constructor(private readonly store?: Pick<Storage, "getItem" | "setItem">) {
    try {
      const rows: unknown = JSON.parse(store?.getItem(REVEAL_KEY) ?? "[]");
      if (Array.isArray(rows)) {
        for (const r of rows.slice(-MAX)) {
          if (Array.isArray(r) && typeof r[0] === "string" && typeof r[1] === "number") this.seen.set(r[0], [r[1], r[2] === true]);
        }
      }
    } catch { /* nothing kept */ }
  }

  left(thread: string): boolean {
    return this.seen.get(thread)?.[1] ?? false;
  }

  /** Another thread, or the same one drawn anew: what was open before says nothing about the person. */
  went(): void {
    this.at = { thread: "", open: false };
  }

  /** The thread on screen, its tabs info and whether its Browser is open: true when it is to open now (once for each show). */
  step(thread: string, tabs: string, open: boolean): boolean {
    if (!thread) return false;
    const was = this.at.thread === thread && this.at.open;
    const [seen, wasLeft] = this.seen.get(thread) ?? [0, false];
    const shown = shownAt(tabs);
    this.at = { thread, open };
    const left = open ? false : was || wasLeft;
    if (shown > seen || left !== wasLeft) this.keep(thread, [Math.max(shown, seen), left]);
    return shown > seen && !open && !left;
  }

  private keep(thread: string, s: Seen): void {
    this.seen.delete(thread);
    this.seen.set(thread, s);
    while (this.seen.size > MAX) this.seen.delete(this.seen.keys().next().value as string);
    try {
      this.store?.setItem(REVEAL_KEY, JSON.stringify([...this.seen].map(([k, v]) => [k, ...v])));
    } catch { /* storage full or off: kept for this page only */ }
  }
}
