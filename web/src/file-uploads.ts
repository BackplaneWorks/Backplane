// A video or a PDF of a message goes to the hub whole, in one request (POST /attach, files/attach.rs). A request the line broke is made again
// by itself, from the start; what the hub refuses is the person's at once.

/** So long nothing may move, in ms: never a limit on the whole, a big file over a slow line goes through. */
const STILL = 120_000, MOST_STILL = 4 * STILL;
/** The same once the page has a new connection: the request may hang on a line that is gone. One that moves goes on; and once the browser has taken
 * the whole file nobody sees whether the last of it (megabytes) still moves, so then a new connection says nothing. */
const STILL_NEW = 20_000;
/** Tries in a row that got no further than one before them; then it is the person's. */
const TRIES = 4;
/** What a socket takes at once, with nothing behind it: getting further means more than that. */
const FURTHER = 256 << 10;
/** Questions in a row without an answer before a new try. The browser may hold several lines that are gone, and finds out one by one. */
const ASKS = 8;

export interface FileAnswer { status: number; attached?: string; text?: string }
export interface FileLine {
  post(query: string, body: Blob, signal: AbortSignal, moved: (bytes: number) => void): Promise<FileAnswer>;
  /** Waits for the page's connection. */
  online(signal: AbortSignal): Promise<void>;
  /** A small question over the same road as the file: whether it gets an answer. */
  asks(signal: AbortSignal): Promise<boolean>;
  pause(ms: number, signal: AbortSignal): Promise<void>;
  key(): string;
}

/** A gateway's word for a hub that is not there. All else is the hub's own answer. */
const lineBroke = (status: number) => status === 502 || status === 503 || status === 504;

export class FileUploads {
  private readonly running = new Set<() => void>();

  constructor(private readonly line: FileLine, private readonly lost: () => string) {}

  lineIsNew(): void { for (const f of this.running) f(); }

  /** Where the hub has it. With `signal` it is tried again until that is aborted; without, nobody could stop it: once,
   * and with the longest patience, as nothing would make up for a request ended too early. */
  async send(thread: string, file: File, name: string, signal?: AbortSignal, moved: (bytes: number) => void = () => {}): Promise<string> {
    let furthest = 0, left = TRIES, patience = signal ? STILL : MOST_STILL;
    for (;;) {
      let went = 0;
      // a key of its own each time: a request that is dying takes its file along (attach.rs)
      const query = `/attach?thread=${encodeURIComponent(thread)}&key=${this.line.key()}&name=${encodeURIComponent(name)}`;
      const r = await this.once(query, file, signal, patience, (n) => { went = n; moved(n); }).catch(() => null);
      if (signal?.aborted) throw new Error("upload: stopped");
      if (r && !lineBroke(r.status)) {
        if (r.status === 200 && r.attached) return r.attached;
        throw new Error(r.text || "Upload failed");
      }
      if (went >= file.size) patience = Math.min(MOST_STILL, 2 * patience); // the last of it was perhaps only slow: more time for it
      if (went > furthest + FURTHER) { furthest = went; left = TRIES; } else left--;
      if (!signal || left <= 0) throw new Error(this.lost());
      for (let i = 0, pause = 1_000; i < ASKS; i++, pause = Math.min(15_000, pause * 2)) {
        await this.line.pause(pause, signal);
        moved(0); // nothing is on its way: the bubble says it, also that the page has no connection
        await this.line.online(signal);
        if (signal.aborted) throw new Error("upload: stopped");
        if (await this.line.asks(signal)) break;
      }
    }
  }

  private async once(query: string, file: File, signal: AbortSignal | undefined, patience: number, moved: (bytes: number) => void): Promise<FileAnswer> {
    const one = new AbortController(), body = file.slice(0, file.size, "application/octet-stream");
    let timer: ReturnType<typeof setTimeout> | undefined, last = 0;
    const still = (ms: number) => { clearTimeout(timer); timer = setTimeout(() => one.abort(), ms); };
    const lineIsNew = () => { if (signal && last < file.size) still(STILL_NEW); };
    this.running.add(lineIsNew);
    still(patience);
    try {
      return await this.line.post(query, body, signal ? AbortSignal.any([signal, one.signal]) : one.signal, (n) => {
        if (n <= last) return;
        last = n;
        still(patience);
        moved(n);
      });
    } finally {
      clearTimeout(timer);
      this.running.delete(lineIsNew);
    }
  }
}
