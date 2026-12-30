// Pictures of a draft go to the hub while the message is still being written (hub feature `attachPictures`, files/waiting.rs), one after
// the other and in pieces. The hub answers each piece with how much it holds, so after a cut line the upload goes on from there by itself.
const FIRST = 256 << 10, LEAST = 64 << 10, MOST = 2 << 20;
/** How long a piece should take: short enough to lose little to a cut and to show how it goes, long enough that asking costs nothing. */
const PIECE_MS = 4_000;
const LONGEST_PAUSE = 15_000;

export interface PieceAnswer { status: number; have?: number; attached?: string; text?: string }
export interface UploadLine {
  post(query: string, body: Blob | null, signal: AbortSignal, moved: (bytes: number) => void): Promise<PieceAnswer>;
  /** After a failure: `ms`, or less when the line is back. */
  pause(ms: number, signal: AbortSignal): Promise<void>;
  now(): number;
}

export class PictureUpload {
  /** Bytes known to be there, and those on their way. */
  sent = 0;
  state: "up" | "there" | "refused" | "gone" = "up";
  readonly stop = new AbortController();
  private waiters: Array<() => void> = [];

  constructor(readonly thread: string, readonly key: string, readonly name: string, readonly mime: string, readonly blob: Blob) {}

  get query(): string {
    const e = encodeURIComponent;
    return `/attach?thread=${e(this.thread)}&key=${this.key}&name=${e(this.name)}&mime=${e(this.mime)}`;
  }
  /** What `message.send` names it by. */
  get named(): { key: string; name: string; mime: string; bytes: number } {
    return { key: this.key, name: this.name, mime: this.mime, bytes: this.blob.size };
  }
  /** When it is up, refused or taken out. */
  settled(): Promise<void> {
    return this.state === "up" ? new Promise((ok) => this.waiters.push(ok)) : Promise.resolve();
  }
  settle(state: "there" | "refused" | "gone"): void {
    this.state = state;
    for (const w of this.waiters.splice(0)) w();
  }
}

/** The hub will not take it, now or later: a hub or a thread that has no uploads. The message carries the picture then. */
const refused = (status: number) => status >= 400 && status < 500 && status !== 408 && status !== 429;

export class PictureUploads {
  private readonly queue: PictureUpload[] = [];
  private busy = false;
  /** The piece on its way. */
  private piece: AbortController | null = null;

  constructor(private readonly line: UploadLine, private readonly changed: (u: PictureUpload) => void = () => {}) {}

  add(u: PictureUpload): PictureUpload {
    this.queue.push(u);
    void this.run();
    return u;
  }

  /** The hub no longer has it (a draft of days ago): from the start, under the same key. */
  again(u: PictureUpload): void {
    if (u.state === "gone" || this.queue.includes(u)) return;
    u.state = "up";
    this.add(u);
  }

  /** Taken out of the draft: the upload ends, and the hub drops what it has. */
  drop(u: PictureUpload): void {
    if (u.state === "gone") return;
    u.settle("gone");
    u.stop.abort();
    void this.line.post(`${u.query}&drop=1`, null, new AbortController().signal, () => {}).catch(() => { /* its own sweep takes it */ });
  }

  /** Whether a picture is still going up. */
  going(): boolean { return this.queue.some((u) => u.state === "up"); }

  /** The page has a new connection: a piece still on the old line may hang there for long. It is asked for anew. */
  lineIsNew(): void { this.piece?.abort(); }

  private async run(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      for (let u = this.queue[0]; u; u = this.queue[0]) {
        if (u.state === "up") await this.upload(u);
        this.queue.shift();
      }
    } finally { this.busy = false; }
  }

  private async upload(u: PictureUpload): Promise<void> {
    const { signal } = u.stop, size = u.blob.size;
    let have = 0, piece = FIRST, pause = 1_000, asked = false;
    while (u.state === "up") {
      try {
        // the first thing after a failure: how much is there (an empty body only asks)
        const body = asked ? u.blob.slice(have, have + piece) : null;
        const start = this.line.now();
        const one = this.piece = new AbortController();
        const r = await this.line.post(`${u.query}&of=${size}&at=${have}`, body, AbortSignal.any([signal, one.signal]), (n) => {
          u.sent = Math.min(size, have + n);
          this.changed(u);
        });
        if (u.state !== "up") return;
        if (refused(r.status)) { u.settle("refused"); break; }
        // an older hub in its place takes the piece for a whole file
        if (r.status === 200 && r.have === undefined) { u.settle("refused"); break; }
        if (r.status !== 200 || typeof r.have !== "number") throw new Error(`upload: ${r.status}`);
        if (body && r.have <= have) throw new Error("upload: not taken");
        have = u.sent = r.have;
        this.changed(u);
        if (have >= size) { u.settle("there"); break; }
        asked = true;
        if (body) {
          pause = 1_000;
          piece = Math.round(Math.max(LEAST, Math.min(MOST, body.size * PIECE_MS / Math.max(1, this.line.now() - start))));
        }
      } catch {
        if (u.state !== "up") return;
        asked = false;
        piece = Math.max(LEAST, piece >> 1);
        await this.line.pause(pause, signal);
        pause = Math.min(LONGEST_PAUSE, pause * 2);
      }
    }
    this.changed(u);
  }
}

/** A question how much is there, or that a picture is dropped, is a few bytes: without an answer for so long it went over a line that is gone. */
const ASK_MS = 10_000;

/** The browser's line. XMLHttpRequest, because fetch does not tell how far a body has gone. `back` calls its argument when the hub is there again. */
export function browserLine(back: (fn: () => void) => () => void, limit: (body: Blob | null) => number = (body) => body ? 60_000 : ASK_MS): UploadLine {
  return {
    now: () => performance.now(),
    post: (query, body, signal, moved) => new Promise((ok, fail) => {
      const x = new XMLHttpRequest();
      const stop = () => x.abort();
      const end = (run: () => void) => () => { signal.removeEventListener("abort", stop); run(); };
      x.open("POST", query);
      x.timeout = limit(body);
      x.upload.onprogress = (e) => moved(e.loaded);
      x.onload = end(() => {
        let j: { have?: unknown; attached?: unknown; text?: unknown } = {};
        try { j = JSON.parse(x.responseText) ?? {}; } catch { /* the status says it */ }
        const { have, attached, text } = j;
        ok({ status: x.status, ...(typeof have === "number" ? { have } : {}), ...(typeof attached === "string" ? { attached } : {}), ...(typeof text === "string" ? { text } : {}) });
      });
      x.onerror = x.ontimeout = x.onabort = end(() => fail(new Error("upload: the line")));
      if (signal.aborted) { fail(new Error("upload: stopped")); return; }
      signal.addEventListener("abort", stop);
      x.send(body);
    }),
    pause: (ms, signal) => new Promise((ok) => {
      const done = () => { window.clearTimeout(timer); off(); signal.removeEventListener("abort", done); ok(); };
      const timer = window.setTimeout(done, ms);
      const off = back(done);
      signal.addEventListener("abort", done);
    }),
  };
}

export function pictureKey(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("");
}
