// Isolated GPL-3.0 KiCad-WASM / PCBJam Host Adapter.
//
// LICENSE & SECURITY BOUNDARY (CRITICAL):
// PCBJam (`github.com/PCBJam/pcbjam`) and `kicad-source-mirror` are GPL-3.0.
// This file contains ZERO GPL-3.0 source code. It mounts an external or separately-staged
// GPL-3.0 PCBJam WASM bundle strictly on a **SEPARATE ORIGIN** (e.g. dedicated GPL port
// `PORT+1` or external HTTPS host) inside a sandboxed iframe, and exchanges KiCad project
// files (`.kicad_pro`, `.kicad_sch`, `.kicad_pcb`) exclusively over `window.postMessage`
// using transferable ArrayBuffers synced with Backplane's OPFS workspace.
//
// Because the iframe origin is strictly verified to differ from `window.location.origin`,
// the GPL runtime can NEVER access Backplane's DOM, OPFS, or IndexedDB Key Vault directly.

import type { OpfsWorkspace } from "./opfs";

export type PcbJamBridgeState =
  | "idle"
  | "checking"
  | "installing"
  | "not-installed"
  | "no-isolation"
  | "origin-blocked"
  | "booting"
  | "ready"
  | "error";

export interface PcbJamDiagnostics {
  state: PcbJamBridgeState;
  runtimeKind: "none" | "bridge-fixture" | "kicad-wasm";
  bundleUrl: string;
  separateOrigin: boolean;
  crossOriginIsolated: boolean;
  sharedArrayBuffer: boolean;
  message: string;
  syncedFiles: string[];
}

export interface PcbJamCallbacks {
  onStateChange?: (diag: PcbJamDiagnostics) => void;
  onFileSaved?: (path: string, bytes: number) => void;
}

const STORAGE_URL_KEY = "bp_wasm_pcbjam_url_v2";

export function defaultPcbJamBundleUrl(): string {
  if (typeof window !== "undefined" && (window.location.hostname === "127.0.0.1" || window.location.hostname === "localhost")) {
    const port = Number(window.location.port || 4173);
    return `${window.location.protocol}//${window.location.hostname}:${port + 1}/vendor-gpl/pcbjam/index.html`;
  }
  return "http://127.0.0.1:4174/vendor-gpl/pcbjam/index.html";
}

export function deriveControlUrl(bundleUrl: string, endpoint: "__status" | "__install"): string | null {
  try {
    const u = new URL(bundleUrl);
    if (!u.pathname.includes("/vendor-gpl/pcbjam/")) return null;
    u.pathname = u.pathname.replace(/\/vendor-gpl\/pcbjam\/.*$/, `/vendor-gpl/pcbjam/${endpoint}`);
    u.search = "";
    u.hash = "";
    return u.toString();
  } catch {
    return null;
  }
}

export function getSavedPcbJamUrl(): string {
  try {
    return localStorage.getItem(STORAGE_URL_KEY) || defaultPcbJamBundleUrl();
  } catch {
    return defaultPcbJamBundleUrl();
  }
}

export function setSavedPcbJamUrl(url: string): void {
  try {
    const trimmed = url.trim();
    if (!trimmed) localStorage.removeItem(STORAGE_URL_KEY);
    else localStorage.setItem(STORAGE_URL_KEY, trimmed);
  } catch {
    // ignore
  }
}

export function checkIsolationCapabilities(): { crossOriginIsolated: boolean; sharedArrayBuffer: boolean } {
  const coi = typeof window !== "undefined" && Boolean((window as any).crossOriginIsolated);
  const sab = typeof SharedArrayBuffer !== "undefined";
  return { crossOriginIsolated: coi, sharedArrayBuffer: sab };
}

/** Pure security/license boundary check: ensures the GPL-3.0 runtime runs on a separate origin. */
export function validateSeparateOrigin(
  bundleUrl: string,
  hostOrigin: string
): { ok: boolean; resolvedOrigin: string; reason?: string } {
  try {
    const resolved = new URL(bundleUrl, hostOrigin);
    if (resolved.protocol !== "http:" && resolved.protocol !== "https:") {
      return { ok: false, resolvedOrigin: resolved.origin, reason: `Unsupported protocol: ${resolved.protocol}` };
    }
    if (resolved.origin === hostOrigin) {
      return {
        ok: false,
        resolvedOrigin: resolved.origin,
        reason: `Refused same-origin mount (${resolved.origin}): GPL-3.0 PCBJam runtime must run on a separate origin (e.g. dedicated port ${Number(new URL(hostOrigin).port || 4173) + 1}) so iframe sandbox isolation cannot be bypassed.`,
      };
    }
    return { ok: true, resolvedOrigin: resolved.origin };
  } catch {
    return { ok: false, resolvedOrigin: "", reason: `Invalid PCBJam bundle URL: ${bundleUrl}` };
  }
}

export class PcbJamBridge {
  private iframe: HTMLIFrameElement | null = null;
  private workspace: OpfsWorkspace;
  private cbs: PcbJamCallbacks;
  private bundleUrl: string;
  private allowedOrigin = "";
  private state: PcbJamBridgeState = "idle";
  private runtimeKind: "none" | "bridge-fixture" | "kicad-wasm" = "none";
  private message = "KiCad-WASM runtime managed automatically on separate GPL-3.0 origin";
  private syncedFiles: string[] = [];
  private onMessageBound: (ev: MessageEvent) => void;
  private installPollTimer: ReturnType<typeof setTimeout> | null = null;
  private pendingMountContainer: HTMLElement | null = null;
  private pendingEntryFile?: string;

  constructor(workspace: OpfsWorkspace, cbs: PcbJamCallbacks = {}, bundleUrl = getSavedPcbJamUrl()) {
    this.workspace = workspace;
    this.cbs = cbs;
    this.bundleUrl = bundleUrl;
    this.onMessageBound = (ev) => void this.handleMessage(ev);
    if (typeof window !== "undefined") {
      window.addEventListener("message", this.onMessageBound);
    }
  }

  getDiagnostics(): PcbJamDiagnostics {
    const iso = checkIsolationCapabilities();
    const hostOrigin = typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:4173";
    const sep = validateSeparateOrigin(this.bundleUrl, hostOrigin);
    return {
      state: this.state,
      runtimeKind: this.runtimeKind,
      bundleUrl: this.bundleUrl,
      separateOrigin: sep.ok,
      crossOriginIsolated: iso.crossOriginIsolated,
      sharedArrayBuffer: iso.sharedArrayBuffer,
      message: this.message,
      syncedFiles: [...this.syncedFiles],
    };
  }

  private update(state: PcbJamBridgeState, message: string): void {
    this.state = state;
    this.message = message;
    this.cbs.onStateChange?.(this.getDiagnostics());
  }

  setBundleUrl(url: string): void {
    this.bundleUrl = url.trim() || defaultPcbJamBundleUrl();
    setSavedPcbJamUrl(this.bundleUrl);
  }

  private clearInstallPoll(): void {
    if (this.installPollTimer !== null) {
      clearTimeout(this.installPollTimer);
      this.installPollTimer = null;
    }
  }

  private async fetchManagedStatus(): Promise<{ state: string; progress?: string; error?: string; version?: string } | null> {
    const statusUrl = deriveControlUrl(this.bundleUrl, "__status");
    if (!statusUrl) return null;
    try {
      const resp = await fetch(statusUrl, { method: "GET", mode: "cors" });
      if (!resp.ok) return null;
      return (await resp.json()) as { state: string; progress?: string; error?: string; version?: string };
    } catch {
      return null;
    }
  }

  private async triggerManagedInstall(): Promise<{ state: string; progress?: string; error?: string; version?: string } | null> {
    const installUrl = deriveControlUrl(this.bundleUrl, "__install");
    if (!installUrl) return null;
    try {
      const resp = await fetch(installUrl, { method: "POST", mode: "cors" });
      return (await resp.json()) as { state: string; progress?: string; error?: string; version?: string };
    } catch {
      return null;
    }
  }

  private scheduleInstallPoll(): void {
    this.clearInstallPoll();
    this.installPollTimer = setTimeout(async () => {
      this.installPollTimer = null;
      const st = await this.fetchManagedStatus();
      if (!st) {
        this.update("not-installed", `Lost connection to separate-origin PCBJam server at ${this.bundleUrl}.`);
        return;
      }
      if (st.state === "ready") {
        this.update("idle", `PCBJam KiCad-WASM (${st.version || "v0.4.4"}) ready`);
        if (this.pendingMountContainer && this.pendingMountContainer.isConnected) {
          const container = this.pendingMountContainer;
          const entry = this.pendingEntryFile;
          this.pendingMountContainer = null;
          await this.mount(container, entry);
        }
        return;
      }
      if (st.state === "installing") {
        this.update("installing", st.progress || "Installing KiCad-WASM runtime…");
        this.scheduleInstallPoll();
        return;
      }
      if (st.state === "error") {
        this.update("error", st.error || st.progress || "PCBJam KiCad-WASM auto-setup failed.");
        return;
      }
      this.update("not-installed", st.progress || "PCBJam KiCad-WASM runtime is not staged.");
    }, 1000);
  }

  /** Probe whether the isolated separate-origin GPL-3.0 PCBJam WASM bundle is present and COOP/COEP is active. */
  async probe(autoInstall = false): Promise<PcbJamDiagnostics> {
    const iso = checkIsolationCapabilities();
    if (!iso.crossOriginIsolated || !iso.sharedArrayBuffer) {
      this.update(
        "no-isolation",
        "PCBJam / KiCad-WASM requires Cross-Origin Isolation (COOP: same-origin, COEP: require-corp) for SharedArrayBuffer pthreads. Serve via scripts/serve-wasm.ts."
      );
      return this.getDiagnostics();
    }

    const hostOrigin = typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:4173";
    const originCheck = validateSeparateOrigin(this.bundleUrl, hostOrigin);
    if (!originCheck.ok) {
      this.update("origin-blocked", originCheck.reason || "Separate origin required");
      return this.getDiagnostics();
    }

    this.update("checking", `Checking isolated separate-origin KiCad-WASM bundle at ${this.bundleUrl}…`);

    const managed = await this.fetchManagedStatus();
    if (managed) {
      if (managed.state === "ready") {
        this.update("idle", `PCBJam KiCad-WASM (${managed.version || "v0.4.4"}) ready at ${this.bundleUrl}`);
        return this.getDiagnostics();
      }
      if (managed.state === "installing") {
        this.update("installing", managed.progress || "Installing pinned KiCad-WASM runtime…");
        this.scheduleInstallPoll();
        return this.getDiagnostics();
      }
      if (managed.state === "missing" && autoInstall) {
        const started = await this.triggerManagedInstall();
        if (started?.state === "ready") {
          this.update("idle", `PCBJam KiCad-WASM (${started.version || "v0.4.4"}) ready at ${this.bundleUrl}`);
          return this.getDiagnostics();
        }
        if (started?.state === "installing") {
          this.update("installing", started.progress || "Installing pinned KiCad-WASM runtime…");
          this.scheduleInstallPoll();
          return this.getDiagnostics();
        }
        if (started?.state === "error") {
          this.update("error", started.error || "PCBJam KiCad-WASM auto-setup failed.");
          return this.getDiagnostics();
        }
      }
      if (managed.state === "error") {
        this.update("error", managed.error || managed.progress || "PCBJam KiCad-WASM auto-setup failed.");
        return this.getDiagnostics();
      }
    }

    try {
      const resp = await fetch(this.bundleUrl, { method: "HEAD", mode: "cors" });
      if (!resp.ok) {
        this.update(
          "not-installed",
          `No GPL-3.0 PCBJam WASM bundle staged at ${this.bundleUrl}. Click Install / Mount or run scripts/fetch-pcbjam-wasm.sh.`
        );
        return this.getDiagnostics();
      }
      this.update("idle", `PCBJam WASM bundle available at ${this.bundleUrl} (separate origin verified)`);
      return this.getDiagnostics();
    } catch {
      this.update(
        "not-installed",
        `Could not reach separate-origin PCBJam WASM bundle at ${this.bundleUrl}. Ensure scripts/serve-wasm.ts is running.`
      );
      return this.getDiagnostics();
    }
  }

  /** Mount the separate-origin PCBJam WASM runtime iframe and sync OPFS KiCad project files into EmFS. */
  async mount(container: HTMLElement, entryFile?: string): Promise<boolean> {
    this.pendingMountContainer = container;
    this.pendingEntryFile = entryFile;
    const diag = await this.probe(true);
    if (diag.state === "installing") {
      return false;
    }
    if (diag.state === "no-isolation" || diag.state === "not-installed" || diag.state === "origin-blocked" || diag.state === "error") {
      this.pendingMountContainer = null;
      return false;
    }

    this.pendingMountContainer = null;
    this.clearInstallPoll();
    this.destroyIframe();
    this.update("booting", "Booting separate-origin KiCad-WASM runtime (Emscripten + WebGL + pthreads)…");

    const resolved = new URL(this.bundleUrl, window.location.href);
    this.allowedOrigin = resolved.origin;
    if (entryFile) {
      resolved.searchParams.set("bp_file", entryFile);
    }

    const iframe = document.createElement("iframe");
    iframe.className = "bp-pcbjam-frame";
    iframe.setAttribute("data-testid", "pcbjam-wasm-frame");
    iframe.setAttribute("title", "KiCad WASM (Separate-Origin Isolated GPL-3.0 Runtime)");
    // Separate-origin sandbox: `allow-same-origin` only grants the iframe its OWN separate origin (for EmFS/IndexedDB),
    // never Backplane's origin, DOM, OPFS, or Key Vault.
    iframe.setAttribute("sandbox", "allow-scripts allow-same-origin allow-downloads");
    iframe.setAttribute("allow", "cross-origin-isolated");
    iframe.src = resolved.toString();
    iframe.addEventListener("load", () => {
      void this.syncProjectToRuntime(entryFile);
    });

    this.iframe = iframe;
    container.replaceChildren(iframe);
    return true;
  }

  /** Stream all KiCad project files from OPFS to the separate-origin EmFS runtime via transferable buffers. */
  async syncProjectToRuntime(activeFile?: string): Promise<string[]> {
    if (!this.iframe?.contentWindow) return [];
    const all = await this.workspace.listFiles();
    const kicadFiles = all.filter((f) =>
      /\.(kicad_pcb|kicad_sch|kicad_pro|kicad_prl|kicad_sym|kicad_mod)$/i.test(f.path)
    );
    const payload: { path: string; buffer: ArrayBuffer }[] = [];
    const transfers: Transferable[] = [];
    for (const f of kicadFiles) {
      const bytes = await this.workspace.readFile(f.path);
      const copy = bytes.slice().buffer;
      payload.push({ path: f.path, buffer: copy });
      transfers.push(copy);
    }
    this.syncedFiles = kicadFiles.map((f) => f.path);
    this.iframe.contentWindow.postMessage(
      {
        type: "bp:pcbjam:mount-files",
        project: this.workspace.getProjectName(),
        activeFile: activeFile || this.syncedFiles[0] || "",
        files: payload,
      },
      this.allowedOrigin,
      transfers
    );
    return this.syncedFiles;
  }

  requestSave(): void {
    if (!this.iframe?.contentWindow) return;
    this.iframe.contentWindow.postMessage(
      { type: "bp:pcbjam:save-request" },
      this.allowedOrigin
    );
  }

  private async handleMessage(ev: MessageEvent): Promise<void> {
    if (!this.iframe || ev.source !== this.iframe.contentWindow) return;
    if (!this.allowedOrigin || ev.origin !== this.allowedOrigin) return;
    const msg = ev.data as Record<string, unknown> | null;
    if (!msg || typeof msg !== "object" || typeof msg.type !== "string") return;

    switch (msg.type) {
      case "bp:pcbjam:ready": {
        const isKicad = msg.runtime === "kicad-wasm";
        this.runtimeKind = isKicad ? "kicad-wasm" : "bridge-fixture";
        this.update(
          "ready",
          isKicad
            ? "KiCad-WASM runtime running (separate-origin OPFS <-> EmFS synced)"
            : "Bridge connected (separate-origin mock fixture · OPFS <-> postMessage synced)"
        );
        await this.syncProjectToRuntime();
        break;
      }
      case "bp:pcbjam:status":
        this.update(
          this.state === "ready" ? "ready" : "booting",
          typeof msg.message === "string" ? msg.message : "Loading KiCad-WASM…"
        );
        break;
      case "bp:pcbjam:file-changed":
      case "bp:pcbjam:saved": {
        const path = typeof msg.path === "string" ? msg.path : "";
        const buf = msg.buffer instanceof ArrayBuffer ? new Uint8Array(msg.buffer) : null;
        if (path && buf) {
          await this.workspace.writeFile(path, buf);
          this.cbs.onFileSaved?.(path, buf.byteLength);
        }
        break;
      }
      case "bp:pcbjam:error":
        this.update("error", typeof msg.message === "string" ? msg.message : "KiCad-WASM runtime error");
        break;
    }
  }

  destroyIframe(): void {
    this.clearInstallPoll();
    this.pendingMountContainer = null;
    if (this.iframe) {
      this.iframe.src = "about:blank";
      this.iframe.remove();
      this.iframe = null;
    }
  }

  destroy(): void {
    this.destroyIframe();
    if (typeof window !== "undefined") {
      window.removeEventListener("message", this.onMessageBound);
    }
  }
}
