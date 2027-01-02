// The pictures and files of unsent messages, kept in the browser beside the drafts (drafts.ts) so a page that is loaded again has them too.
// Without a store (a private window, no room) they are in the page only, as before.
const NAME = "bp.drafts", STORE = "pictures";
const DAYS = 30;
/** Of one draft: more than this stays in the page. */
const MOST = 64 << 20;

export interface KeptPicture { name: string; mime: string; blob: Blob; key?: string }
interface Row { at: number; list: KeptPicture[] }
interface Attached { name: string; mime: string; key?: string; blob?: Blob; file?: File }

const done = <T>(r: IDBRequest<T>) => new Promise<T>((ok, no) => { r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); });

export class DraftPictures {
  private db: Promise<IDBDatabase> | undefined;
  /** What each thread's row holds, once it was read: before that nothing is written, or the page's empty start would wipe it. */
  private held = new Map<string, string>();
  /** Threads whose pictures are in this page only. */
  private loose = new Set<string>();

  /** Signed out: nothing is written any more. */
  private over = false;

  constructor(private factory: IDBFactory | undefined, private now = () => Date.now()) {}

  /** `use` asks at once: a transaction that is asked nothing ends by itself. */
  private async with<T>(use: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
    this.db ??= new Promise((ok, no) => {
      const r = this.factory!.open(NAME, 1);
      r.onupgradeneeded = () => { r.result.createObjectStore(STORE); };
      done(r).then(ok, no);
    });
    const db = await this.db;
    return done(use(db.transaction(STORE, "readwrite").objectStore(STORE)));
  }

  /** What was kept for a thread, the first time this page asks. */
  async read(thread: string): Promise<KeptPicture[]> {
    if (!thread || this.held.has(thread)) return [];
    this.held.set(thread, "?");
    try {
      const first = this.held.size === 1;
      return (await this.with<Row | undefined>((store) => { if (first) this.sweep(store); return store.get(thread); }))?.list ?? [];
    } catch { return []; }
  }

  private sweep(store: IDBObjectStore): void {
    const old = this.now() - DAYS * 86_400_000;
    const r = store.openCursor();
    r.onsuccess = () => {
      const c = r.result;
      if (!c) return;
      if ((c.value as Row).at < old) c.delete();
      c.continue();
    };
  }

  /** A thread's draft has these now. One still being read in comes with the next call. */
  async keep(thread: string, all: readonly Attached[]): Promise<void> {
    if (this.over || !this.held.has(thread)) return;
    const list = all.map(({ name, mime, key, blob, file }) => ({ name, mime, key, blob: file ?? blob! }));
    if (list.some((x) => !x.blob)) return;
    const sign = JSON.stringify(list.map((x) => [x.key, x.name, x.blob.size]));
    if (this.held.get(thread) === sign) return;
    this.held.set(thread, sign);
    const fits = list.reduce((n, x) => n + x.blob.size, 0) <= MOST;
    this.loose.delete(thread);
    if (list.length) this.loose.add(thread);
    try {
      await this.with((store) => (list.length && fits ? store.put({ at: this.now(), list } satisfies Row, thread) : store.delete(thread)) as IDBRequest<unknown>);
      if (fits && this.held.get(thread) === sign) this.loose.delete(thread);
    } catch { /* in this page only */ }
  }

  /** Signed out: every draft's pictures and files go. It is waited for `ms` at most, and a store that fails holds nobody up. */
  async forget(ms = 1_000): Promise<void> {
    this.over = true;
    this.loose.clear();
    await Promise.race([this.with((store) => store.clear()).catch(() => {}), new Promise((ok) => setTimeout(ok, ms))]);
  }

  onlyHere(): boolean { return this.loose.size > 0; }
}
