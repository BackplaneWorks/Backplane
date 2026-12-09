// Origin Private File System (OPFS) virtual workspace for Backplane Browser WASM mode.
// Provides persistent client-side file storage, recursive folder drag-and-drop import,
// file editing, and pure-TS ZIP export back to disk — zero native hub required.

export interface WorkspaceFileEntry {
  path: string;
  name: string;
  size: number;
  kind: "pcb" | "sch" | "sc" | "step" | "stl" | "glb" | "code" | "doc" | "other";
  modifiedAt: number;
}

export interface StorageDiagnostics {
  backend: "opfs" | "memory";
  supported: boolean;
  usageBytes: number;
  quotaBytes: number;
  fileCount: number;
}

export function classifyFileKind(path: string): WorkspaceFileEntry["kind"] {
  const lower = path.toLowerCase();
  if (lower.endsWith(".kicad_pcb")) return "pcb";
  if (lower.endsWith(".kicad_sch")) return "sch";
  if (lower.endsWith(".sc") || lower.endsWith(".solidcraft")) return "sc";
  if (lower.endsWith(".step") || lower.endsWith(".stp")) return "step";
  if (lower.endsWith(".stl")) return "stl";
  if (lower.endsWith(".glb") || lower.endsWith(".gltf")) return "glb";
  if (lower.endsWith(".md") || lower.endsWith(".txt") || lower.endsWith(".pdf")) return "doc";
  if (
    lower.endsWith(".json") ||
    lower.endsWith(".c") ||
    lower.endsWith(".h") ||
    lower.endsWith(".cpp") ||
    lower.endsWith(".rs") ||
    lower.endsWith(".ts") ||
    lower.endsWith(".js") ||
    lower.endsWith(".py") ||
    lower.endsWith(".kicad_pro") ||
    lower.endsWith(".kicad_prl") ||
    lower.endsWith(".toml") ||
    lower.endsWith(".yaml") ||
    lower.endsWith(".yml")
  ) {
    return "code";
  }
  return "other";
}

export function normalizeRelPath(raw: string): string {
  const parts = raw
    .replace(/\\/g, "/")
    .split("/")
    .map((p) => p.trim())
    .filter((p) => p.length > 0 && p !== ".");
  const safe: string[] = [];
  for (const p of parts) {
    if (p === "..") {
      if (safe.length > 0) safe.pop();
    } else {
      safe.push(p);
    }
  }
  return safe.join("/");
}

const WORKSPACE_ROOT = "backplane-wasm-workspace";

export class OpfsWorkspace {
  private rootDir: FileSystemDirectoryHandle | null = null;
  private mem = new Map<string, { data: Uint8Array; modifiedAt: number }>();
  private backend: "opfs" | "memory" = "memory";
  private projectName = "default-project";
  private listeners = new Set<() => void>();

  getBackend(): "opfs" | "memory" {
    return this.backend;
  }

  getProjectName(): string {
    return this.projectName;
  }

  setProjectName(name: string): void {
    const clean = name.trim().replace(/[^a-zA-Z0-9._-]/g, "-") || "project";
    this.projectName = clean;
    this.emit();
  }

  onChange(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private emit(): void {
    for (const fn of this.listeners) fn();
  }

  async init(): Promise<"opfs" | "memory"> {
    try {
      if (typeof navigator !== "undefined" && navigator.storage && typeof navigator.storage.getDirectory === "function") {
        const opfsRoot = await navigator.storage.getDirectory();
        this.rootDir = await opfsRoot.getDirectoryHandle(WORKSPACE_ROOT, { create: true });
        this.backend = "opfs";
        return "opfs";
      }
    } catch {
      // Fallback to in-memory store when OPFS is unavailable (e.g. unit tests or opaque origin).
    }
    this.backend = "memory";
    return "memory";
  }

  private async ensureParentDir(relPath: string, create: boolean): Promise<{ dir: FileSystemDirectoryHandle; name: string }> {
    if (!this.rootDir) throw new Error("OPFS not initialized");
    const norm = normalizeRelPath(relPath);
    const parts = norm.split("/");
    const name = parts.pop();
    if (!name) throw new Error(`Invalid path: ${relPath}`);
    let dir = this.rootDir;
    for (const seg of parts) {
      dir = await dir.getDirectoryHandle(seg, { create });
    }
    return { dir, name };
  }

  async writeFile(relPath: string, data: Uint8Array | string): Promise<void> {
    const norm = normalizeRelPath(relPath);
    if (!norm) throw new Error("Cannot write empty path");
    const bytes = typeof data === "string" ? new TextEncoder().encode(data) : data;
    if (this.backend === "opfs" && this.rootDir) {
      const { dir, name } = await this.ensureParentDir(norm, true);
      const fh = await dir.getFileHandle(name, { create: true });
      const writable = await fh.createWritable();
      const copy = new Uint8Array(bytes.byteLength);
      copy.set(bytes);
      await writable.write(copy.buffer);
      await writable.close();
    } else {
      this.mem.set(norm, { data: new Uint8Array(bytes), modifiedAt: Date.now() });
    }
    this.emit();
  }

  async readFile(relPath: string): Promise<Uint8Array> {
    const norm = normalizeRelPath(relPath);
    if (this.backend === "opfs" && this.rootDir) {
      const { dir, name } = await this.ensureParentDir(norm, false);
      const fh = await dir.getFileHandle(name, { create: false });
      const file = await fh.getFile();
      return new Uint8Array(await file.arrayBuffer());
    }
    const hit = this.mem.get(norm);
    if (!hit) throw new Error(`File not found in workspace: ${norm}`);
    return new Uint8Array(hit.data);
  }

  async readText(relPath: string): Promise<string> {
    const bytes = await this.readFile(relPath);
    return new TextDecoder().decode(bytes);
  }

  async exists(relPath: string): Promise<boolean> {
    try {
      await this.readFile(relPath);
      return true;
    } catch {
      return false;
    }
  }

  async deleteFile(relPath: string): Promise<void> {
    const norm = normalizeRelPath(relPath);
    if (!norm) return;
    if (this.backend === "opfs" && this.rootDir) {
      try {
        const { dir, name } = await this.ensureParentDir(norm, false);
        await dir.removeEntry(name, { recursive: true });
      } catch {
        // Ignore if already absent
      }
    } else {
      this.mem.delete(norm);
    }
    this.emit();
  }

  async clearAll(): Promise<void> {
    if (this.backend === "opfs" && this.rootDir) {
      const names: string[] = [];
      for await (const [name] of (this.rootDir as any).entries()) {
        names.push(name);
      }
      for (const name of names) {
        await this.rootDir.removeEntry(name, { recursive: true });
      }
    } else {
      this.mem.clear();
    }
    this.emit();
  }

  async listFiles(): Promise<WorkspaceFileEntry[]> {
    const out: WorkspaceFileEntry[] = [];
    if (this.backend === "opfs" && this.rootDir) {
      const walk = async (dir: FileSystemDirectoryHandle, prefix: string): Promise<void> => {
        for await (const [name, handle] of (dir as any).entries()) {
          const full = prefix ? `${prefix}/${name}` : name;
          if (handle.kind === "directory") {
            await walk(handle as FileSystemDirectoryHandle, full);
          } else {
            const file = await (handle as FileSystemFileHandle).getFile();
            out.push({
              path: full,
              name,
              size: file.size,
              kind: classifyFileKind(full),
              modifiedAt: file.lastModified || Date.now(),
            });
          }
        }
      };
      await walk(this.rootDir, "");
    } else {
      for (const [path, rec] of this.mem.entries()) {
        const parts = path.split("/");
        out.push({
          path,
          name: parts[parts.length - 1] || path,
          size: rec.data.byteLength,
          kind: classifyFileKind(path),
          modifiedAt: rec.modifiedAt,
        });
      }
    }
    out.sort((a, b) => a.path.localeCompare(b.path));
    return out;
  }

  async getDiagnostics(): Promise<StorageDiagnostics> {
    const files = await this.listFiles();
    let usageBytes = files.reduce((acc, f) => acc + f.size, 0);
    let quotaBytes = 0;
    try {
      if (typeof navigator !== "undefined" && navigator.storage && typeof navigator.storage.estimate === "function") {
        const est = await navigator.storage.estimate();
        if (typeof est.usage === "number") usageBytes = Math.max(usageBytes, est.usage);
        if (typeof est.quota === "number") quotaBytes = est.quota;
      }
    } catch {
      // ignore
    }
    return {
      backend: this.backend,
      supported: this.backend === "opfs",
      usageBytes,
      quotaBytes,
      fileCount: files.length,
    };
  }

  /** Import FileList from `<input type="file">` or `<input webkitdirectory>`. */
  async importFileList(files: FileList | File[]): Promise<string[]> {
    const imported: string[] = [];
    const list = Array.from(files);
    for (const f of list) {
      const rawRel = (f as any).webkitRelativePath || f.name;
      const norm = normalizeRelPath(rawRel);
      if (!norm) continue;
      const buf = new Uint8Array(await f.arrayBuffer());
      await this.writeFile(norm, buf);
      imported.push(norm);
    }
    return imported;
  }

  /** Import dragged files and/or nested directories via DataTransfer. */
  async importDataTransfer(dt: DataTransfer): Promise<string[]> {
    const imported: string[] = [];
    const items = dt.items ? Array.from(dt.items) : [];
    const entries: any[] = [];
    for (const item of items) {
      const fn = (item as any).webkitGetAsEntry;
      if (typeof fn === "function") {
        const entry = fn.call(item);
        if (entry) entries.push(entry);
      }
    }

    if (entries.length > 0) {
      const readEntry = async (entry: any, prefix: string): Promise<void> => {
        if (entry.isFile) {
          const file: File = await new Promise((res, rej) => entry.file(res, rej));
          const rel = normalizeRelPath(prefix ? `${prefix}/${entry.name}` : entry.name);
          if (rel) {
            await this.writeFile(rel, new Uint8Array(await file.arrayBuffer()));
            imported.push(rel);
          }
        } else if (entry.isDirectory) {
          const reader = entry.createReader();
          const readBatch = (): Promise<any[]> =>
            new Promise((res, rej) => reader.readEntries(res, rej));
          let batch = await readBatch();
          while (batch.length > 0) {
            const nextPrefix = prefix ? `${prefix}/${entry.name}` : entry.name;
            for (const child of batch) {
              await readEntry(child, nextPrefix);
            }
            batch = await readBatch();
          }
        }
      };
      for (const e of entries) {
        await readEntry(e, "");
      }
      return imported;
    }

    if (dt.files && dt.files.length > 0) {
      return this.importFileList(dt.files);
    }
    return imported;
  }

  /** Export the entire OPFS workspace as a valid standard ZIP archive (Store + CRC32). */
  async exportZip(): Promise<Uint8Array> {
    const list = await this.listFiles();
    const files: { name: string; data: Uint8Array }[] = [];
    for (const f of list) {
      files.push({ name: f.path, data: await this.readFile(f.path) });
    }
    return buildZipArchive(files);
  }
}

// --- Pure-TS CRC32 + ZIP Builder (zero dependencies, also used to synthesize .sc archives) ---

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    t[i] = c >>> 0;
  }
  return t;
})();

export function crc32(data: Uint8Array): number {
  let c = 0xffffffff;
  for (let i = 0; i < data.length; i++) {
    c = CRC_TABLE[(c ^ data[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

export function buildZipArchive(entries: { name: string; data: Uint8Array }[]): Uint8Array {
  const enc = new TextEncoder();
  const localParts: Uint8Array[] = [];
  const cdParts: Uint8Array[] = [];
  let offset = 0;

  for (const e of entries) {
    const nameBytes = enc.encode(e.name);
    const data = e.data;
    const crc = crc32(data);

    const lh = new Uint8Array(30 + nameBytes.length);
    const lv = new DataView(lh.buffer);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(4, 20, true);
    lv.setUint16(6, 0x0800, true); // UTF-8
    lv.setUint16(8, 0, true); // Store
    lv.setUint32(14, crc, true);
    lv.setUint32(18, data.length, true);
    lv.setUint32(22, data.length, true);
    lv.setUint16(26, nameBytes.length, true);
    lh.set(nameBytes, 30);

    localParts.push(lh, data);

    const cd = new Uint8Array(46 + nameBytes.length);
    const cv = new DataView(cd.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 20, true);
    cv.setUint16(6, 20, true);
    cv.setUint16(8, 0x0800, true);
    cv.setUint16(10, 0, true);
    cv.setUint32(16, crc, true);
    cv.setUint32(20, data.length, true);
    cv.setUint32(24, data.length, true);
    cv.setUint16(28, nameBytes.length, true);
    cv.setUint32(42, offset, true);
    cd.set(nameBytes, 46);
    cdParts.push(cd);

    offset += lh.length + data.length;
  }

  const cdOffset = offset;
  let cdSize = 0;
  for (const p of cdParts) cdSize += p.length;

  const eocd = new Uint8Array(22);
  const ev = new DataView(eocd.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(8, entries.length, true);
  ev.setUint16(10, entries.length, true);
  ev.setUint32(12, cdSize, true);
  ev.setUint32(16, cdOffset, true);

  const total = offset + cdSize + 22;
  const out = new Uint8Array(total);
  let cursor = 0;
  for (const p of localParts) {
    out.set(p, cursor);
    cursor += p.length;
  }
  for (const p of cdParts) {
    out.set(p, cursor);
    cursor += p.length;
  }
  out.set(eocd, cursor);
  return out;
}
