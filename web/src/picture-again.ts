import type { ImageUrlCache } from "./snapshot-cache";
import { PicturePending, type PictureState } from "./picture-state";

interface Waiting {
  key: string;
  ask: () => Promise<string>;
  /** The connection this picture was last asked for on; -1 = not asked yet. */
  asked: number;
  failed: boolean;
  url: string;
  /** The connection `url` was answered on: a hub that was started anew knows no address from before. */
  answered: number;
  /** How often the hub has said the file is not finished; the next ask waits longer each time. */
  tries: number;
  timer?: ReturnType<typeof setTimeout>;
}

/** The wait before a picture that is still being made is asked for again: 1 s at first, never more than 30 s. */
export function againIn(tries: number): number { return Math.min(30_000, 1000 * 2 ** Math.min(tries, 5)); }

/** Whether the person can see the element now; a hidden page or a picture scrolled away asks for nothing. */
function seen(img: HTMLImageElement): boolean {
  if (typeof document !== "undefined" && document.hidden) return false;
  const at = (img.nextElementSibling ?? img).getBoundingClientRect?.();
  return !at || typeof window === "undefined" || (at.bottom >= 0 && at.top <= window.innerHeight);
}

/** Puts an address into the element. `address` answers one that the hub on this connection knows. */
type Draw = (img: HTMLImageElement, url: string, address: () => Promise<string>) => void;

/** What the place of a picture says while it is not there. */
type Say = (img: HTMLImageElement, state: PictureState) => void;

/** The pictures of one view that are not there yet. A picture whose ask or download failed is asked for again,
 *  once a connection, until it has loaded; elements that show the same picture share one ask. */
export class Pictures {
  private readonly waiting = new Map<HTMLImageElement, Waiting>();
  private readonly flying = new Map<string, Promise<string>>();
  private connection = 0;

  constructor(private readonly urls: ImageUrlCache, private readonly draw: Draw = (img, url) => { img.src = url; }, private readonly say: Say = () => {}, private readonly shown: (img: HTMLImageElement) => boolean = seen) {}

  /** The address is known without asking; when it no longer loads, the hub is asked. */
  own(key: string, url: string): void {
    this.urls.set(key, url);
  }

  /** `ask` answers the picture's address, or "" when there is none. */
  show(img: HTMLImageElement, key: string, ask: () => Promise<string>): void {
    const w: Waiting = { key, ask, asked: -1, failed: false, url: this.urls.get(key) ?? "", answered: -1, tries: 0 };
    this.waiting.set(img, w);
    img.addEventListener("load", () => { this.forget(img); this.say(img, "ready"); });
    img.addEventListener("error", () => { this.failed(img, w); });
    if (w.url) this.draw(img, w.url, () => this.address(w));
    else void this.load(img, w);
  }

  /** A new connection to the hub is up. */
  connected(): void {
    this.connection++;
    for (const [img, w] of [...this.waiting]) if (w.failed) void this.load(img, w);
  }

  /** The row is gone: its pictures are not asked for again. */
  release(row: HTMLElement): void {
    for (const img of [...this.waiting.keys()]) if (row.contains(img)) this.forget(img);
  }

  clear(): void {
    for (const img of [...this.waiting.keys()]) this.forget(img);
  }

  private forget(img: HTMLImageElement): void {
    clearTimeout(this.waiting.get(img)?.timer);
    this.waiting.delete(img);
  }

  /** The file is not finished: ask again after a while, and only while the picture's place is in view. */
  private later(img: HTMLImageElement, w: Waiting): void {
    this.say(img, "waiting");
    clearTimeout(w.timer);
    const wait = againIn(w.tries++);
    const tick = (): void => {
      if (this.waiting.get(img) !== w) return;
      if (this.shown(img)) void this.load(img, w);
      else w.timer = setTimeout(tick, Math.max(wait, 2000));
    };
    w.timer = setTimeout(tick, wait);
  }

  private failed(img: HTMLImageElement, w: Waiting): void {
    if (this.waiting.get(img) !== w) return;
    w.failed = true;
    // an address kept from before, or a failure heard only after the line was back: this connection has not been asked
    if (w.asked !== this.connection) void this.load(img, w);
    else this.say(img, "gone");
  }

  private async load(img: HTMLImageElement, w: Waiting): Promise<void> {
    w.failed = false;
    w.asked = this.connection;
    let url = "";
    try { url = await this.ask(w); } catch { if (this.waiting.get(img) === w) this.later(img, w); return; }
    if (this.waiting.get(img) !== w) return;
    if (!url) { this.failed(img, w); return; }
    this.draw(img, url, () => this.address(w));
  }

  private async ask(w: Waiting): Promise<string> {
    const connection = this.connection;
    let flying = this.flying.get(w.key);
    if (!flying) {
      flying = w.ask().catch((e: unknown) => { if (e instanceof PicturePending) throw e; return ""; }).finally(() => { this.flying.delete(w.key); });
      this.flying.set(w.key, flying);
    }
    const url = await flying;
    if (url) {
      this.urls.set(w.key, url);
      w.url = url;
      w.answered = connection;
    }
    return url;
  }

  private async address(w: Waiting): Promise<string> {
    return (w.answered !== this.connection && await this.ask(w).catch(() => "")) || w.url;
  }
}
