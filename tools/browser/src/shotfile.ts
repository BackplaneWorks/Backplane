// Writes the pages' JPEG frames away from the main loop: a disk that stands
// still for seconds must not hold up a key, a click or an agent's command.
// One write at a time, over all pages. A page has at most one frame waiting,
// its newest, so the last frame of a page that came to rest is always written.
import { renameSync, writeFileSync } from "node:fs";
import { rename, rm, writeFile } from "node:fs/promises";

type Files = { writeFile: (path: string, data: Uint8Array) => Promise<unknown>; rename: (from: string, to: string) => Promise<unknown>; rm: (path: string) => Promise<unknown>; now: (path: string, data: Uint8Array) => void };
const DISK: Files = {
  writeFile, rename,
  rm: (path) => rm(path, { force: true }),
  now: (path, data) => { writeFileSync(path + ".tmp", data); renameSync(path + ".tmp", path); },
};
// told when the frame is in its place (null), or why it is not; never for a dropped one
type Told = (error: unknown) => void;
// without a frame: the page's file is removed
type Job = { path: string; jpg: Uint8Array | null; told: Told; dropped?: boolean };

export class ShotFiles {
  private waiting = new Map<string, Job>();
  private at: Job | null = null;
  private work: Promise<void> | null = null;
  private ended = false;
  constructor(private files: Files = DISK, private log: (msg: string) => void = console.error) {}

  put(path: string, jpg: Uint8Array, told: Told): void {
    if (!this.ended) this.add({ path, jpg, told });
  }

  // The page is closed: its frame is neither written nor told any more.
  drop(path: string): void {
    if (this.waiting.get(path)?.jpg) this.waiting.delete(path);
    if (this.at?.path === path) this.at.dropped = true;
  }

  // The page's file goes too. It waits its turn like a frame: the frame of a page opened anew under this name is not the one removed.
  remove(path: string): Promise<void> {
    this.drop(path);
    return new Promise((done) => this.add({ path, jpg: null, told: () => done() }));
  }

  // The helper ends: no frame is written any more; resolves when the disk is left alone.
  async end(): Promise<void> {
    this.ended = true;
    for (const path of [...this.waiting.keys(), ...(this.at ? [this.at.path] : [])]) this.drop(path);
    await this.work;
  }

  private add(job: Job): void {
    const w = this.waiting.get(job.path);
    // the file it was to remove is replaced or removed by this one
    if (w && !w.jpg) { const told = job.told; job.told = (e) => { w.told(null); told(e); }; }
    // replaced in its place in the line, so a page that moves cannot push back the others
    this.waiting.set(job.path, job);
    this.work ??= this.run();
  }

  private async run(): Promise<void> {
    for (let next; !(next = this.waiting.values().next()).done; ) {
      const job = (this.at = next.value);
      this.waiting.delete(job.path);
      let error: unknown = null;
      if (job.jpg) error = await this.write(job, job.jpg);
      else await this.files.rm(job.path).catch(() => {});
      this.at = null;
      // one that throws must not end the line: no page would get a frame again
      if (!job.jpg || !job.dropped) try { job.told(error); } catch (e) { this.log(`shot: ${e}`); }
    }
    this.work = null;
  }

  private async write(job: Job, jpg: Uint8Array): Promise<unknown> {
    const tmp = job.path + ".tmp";
    let error: unknown = null;
    try {
      await this.files.writeFile(tmp, jpg);
      if (!job.dropped) await this.files.rename(tmp, job.path);
    } catch {
      // no worker for it, or the disk refused: once more the plain way, whose error is the one to tell
      if (!job.dropped) try { this.files.now(job.path, jpg); } catch (e) { error = e; }
    }
    if (job.dropped || error) await this.files.rm(tmp).catch(() => {});
    return error;
  }
}
