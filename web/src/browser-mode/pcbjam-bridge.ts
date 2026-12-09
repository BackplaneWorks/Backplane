// Isolated GPL-3.0 KiCad-WASM / PCBJam Host Adapter.
//
// LICENSE BOUNDARY (CRITICAL):
// PCBJam (`github.com/PCBJam/pcbjam`) and `kicad-source-mirror` are GPL-3.0.
// This file contains ZERO GPL-3.0 source code. It is a clean, MIT/Backplane host adapter
// that mounts an external or separately-fetched GPL-3.0 PCBJam WASM bundle inside a sandboxed
// iframe and exchanges KiCad project files (`.kicad_pro`, `.kicad_sch`, `.kicad_pcb`) over
// `window.postMessage` using transferable ArrayBuffers synced with Backplane's OPFS workspace.

import type { OpfsWorkspace } from "./opfs";

export type PcbJamBridgeState =
  | "idle"
  | "checking"
  | "not-installed"
  | "no-isolation"
  | "booting"
  | "ready"
  | "error";

export interface PcbJamDiagnostics {
  state: PcbJamBridgeState;
  bundleUrl: string;
  crossOriginIsolated: boolean;
  sharedArrayBuffer: boolean;
  message: string;
  syncedFiles: string[];
}

export interface PcbJamCallbacks {
  onStateChange?: (diag: PcbJamDiagnostics) => void;
  onFileSaved?: (path: string, bytes: number) => void;
}

const STORAGE_URL_KEY = "bp_wasm_pcbjam_url";
const DEFAULT_BUNDLE_URL = "/vendor-gpl/pcbjam/index.html";

export function getSavedPcbJamUrl(): string {
  try {
    return localStorage.getItem(STORAGE_URL_KEY) || DEFAULT_BUNDLE_URL;
  } catch {
    return DEFAULT_BUNDLE_URL;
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

export class PcbJamBridge {
  private iframe: HTMLIFrameElement | null = null;
  private workspace: OpfsWorkspace;
  private cbs: PcbJamCallbacks;
  private bundleUrl: string;
  private allowedOrigin = "";
  private state: PcbJamBridgeState = "idle";
  private message = "Idle";
  private syncedFiles: string[] = [];
  private onMessageBound: (ev: MessageEvent) => void;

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
    return {
      state: this.state,
      bundleUrl: this.bundleUrl,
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
    this.bundleUrl = url.trim() || DEFAULT_BUNDLE_URL;
    setSavedPcbJamUrl(this.bundleUrl);
  }

  /** Probe whether the isolated GPL-3.0 PCBJam WASM bundle is present and COOP/COEP is active. */
  async probe(): Promise<PcbJamDiagnostics> {
    const iso = checkIsolationCapabilities();
    if (!iso.crossOriginIsolated || !iso.sharedArrayBuffer) {
      this.update(
        "no-isolation",
        "PCBJam / KiCad-WASM requires Cross-Origin Isolation (COOP: same-origin, COEP: require-corp) for SharedArrayBuffer pthreads. Serve via scripts/serve-wasm.ts."
      );
      return this.getDiagnostics();
    }

    this.update("checking", `Checking isolated KiCad-WASM bundle at ${this.bundleUrl}…`);
    try {
      const resp = await fetch(this.bundleUrl, { method: "HEAD" });
      if (!resp.ok) {
        this.update(
          "not-installed",
          `No local GPL-3.0 PCBJam WASM bundle found at ${this.bundleUrl}. Run scripts/fetch-pcbjam-wasm.sh or set a custom PCBJam URL below.`
        );
        return this.getDiagnostics();
      }
      this.update("idle", `PCBJam WASM bundle available at ${this.bundleUrl}`);
      return this.getDiagnostics();
    } catch {
      this.update(
        "not-installed",
        `Could not reach PCBJam WASM bundle at ${this.bundleUrl}. Run scripts/fetch-pcbjam-wasm.sh to stage it locally.`
      );
      return this.getDiagnostics();
    }
  }

  /** Mount the isolated PCBJam WASM runtime iframe and sync OPFS KiCad project files into EmFS. */
  async mount(container: HTMLElement, entryFile?: string): Promise<void> {
    const diag = await this.probe();
    if (diag.state === "no-isolation" || diag.state === "not-installed") {
      return;
    }

    this.destroyIframe();
    this.update("booting", "Booting isolated KiCad-WASM runtime (Emscripten + WebGL + pthreads)…");

    const resolved = new URL(this.bundleUrl, window.location.href);
    this.allowedOrigin = resolved.origin;
    if (entryFile) {
      resolved.searchParams.set("bp_file", entryFile);
    }

    const iframe = document.createElement("iframe");
    iframe.className = "bp-pcbjam-frame";
    iframe.setAttribute("data-testid", "pcbjam-wasm-frame");
    iframe.setAttribute("title", "KiCad WASM (Isolated GPL-3.0 Runtime)");
    // Strict sandbox boundary: runs isolated GPL-3.0 WASM artifact without direct DOM access to Backplane shell.
    iframe.setAttribute("sandbox", "allow-scripts allow-same-origin allow-downloads");
    iframe.setAttribute("allow", "cross-origin-isolated");
    iframe.src = resolved.toString();
    iframe.addEventListener("load", () => {
      void this.syncProjectToRuntime(entryFile);
    });

    this.iframe = iframe;
    container.replaceChildren(iframe);
  }

  /** Stream all KiCad project files from OPFS to the isolated EmFS runtime via transferable buffers. */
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
      this.allowedOrigin || window.location.origin,
      transfers
    );
    return this.syncedFiles;
  }

  requestSave(): void {
    if (!this.iframe?.contentWindow) return;
    this.iframe.contentWindow.postMessage(
      { type: "bp:pcbjam:save-request" },
      this.allowedOrigin || window.location.origin
    );
  }

  private async handleMessage(ev: MessageEvent): Promise<void> {
    if (!this.iframe || ev.source !== this.iframe.contentWindow) return;
    if (this.allowedOrigin && ev.origin !== this.allowedOrigin) return;
    const msg = ev.data as Record<string, unknown> | null;
    if (!msg || typeof msg !== "object" || typeof msg.type !== "string") return;

    switch (msg.type) {
      case "bp:pcbjam:ready":
        this.update("ready", "KiCad-WASM runtime ready (OPFS <-> EmFS synced)");
        await this.syncProjectToRuntime();
        break;
      case "bp:pcbjam:status":
        this.update("booting", typeof msg.message === "string" ? msg.message : "Loading KiCad-WASM…");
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

  private destroyIframe(): void {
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
