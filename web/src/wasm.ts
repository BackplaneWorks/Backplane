import { isImeEvent } from "./dom";

// Unified Backplane Browser WASM Shell — runs wholly in the browser with zero native hub required.
// Integrates:
//   1. OPFS Virtual Project Workspace (drag-drop import, edit/save, ZIP export)
//   2. `bp-wasm-core.wasm` (Rust `wasm32-unknown-unknown` KiCad PCB/Schematic + SolidCraft `.sc` + GLB)
//   3. SolidCraft 3D Viewer (`occt-import-js` OpenCASCADE WASM + Backplane WebGL2 PBR `Solid3DViewer`)
//   4. Isolated GPL-3.0 KiCad-WASM / PCBJam Host Adapter (`PcbJamBridge` over sandboxed iframe + postMessage)
//   5. Browser AI Provider Bridge (BYOK Claude/OpenAI/Gemini + Hub OAuth Relay + Local Ollama + WASM tools)

import { Plot2DViewer, type LayerMasks } from "./viewers/plot2d";
import { Solid3DViewer } from "./viewers/solid3d";
import type { SolidViewName } from "./viewers/viewer-tools";
import { buildZipArchive, OpfsWorkspace, type WorkspaceFileEntry } from "./browser-mode/opfs";
import { BpWasmCore, schematicProject, type WasmBoardSummary, type WasmSolidCraftDoc } from "./browser-mode/wasm-core";
import { getOcctStatus, getSolidCraftWebStatus, loadCadFromOpfs } from "./browser-mode/solidcraft-wasm";
import { checkIsolationCapabilities, PcbJamBridge } from "./browser-mode/pcbjam-bridge";
import {
  BrowserAiBridge,
  DEFAULT_MODELS,
  MODE_LABELS,
  type AiProviderConfig,
  type AiTransportMode,
  type ChatTurnMessage,
} from "./browser-mode/ai-bridge";

type ViewerTab = "board" | "schematic" | "solid" | "split" | "pcbjam" | "code";

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function renderSimpleMarkdown(raw: string): string {
  const escaped = escapeHtml(raw);
  return escaped
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/(^|\s)_([^_]+)_/g, "$1<em>$2</em>");
}

class BackplaneWasmApp {
  private root: HTMLElement;
  private workspace = new OpfsWorkspace();
  private wasmCore = new BpWasmCore();
  private pcbJam: PcbJamBridge;
  private aiBridge = new BrowserAiBridge();

  private lightTheme = false;
  private activeTab: ViewerTab = "board";
  private activeFile: string | null = null;
  private lastCadPath: string | null = null;
  private files: WorkspaceFileEntry[] = [];

  private plotViewer: Plot2DViewer | null = null;
  private solidViewer: Solid3DViewer | null = null;
  private lastBoardSummary: WasmBoardSummary | null = null;
  private layerMasks: LayerMasks = { off: 0, dim: 0, lift: 255 };

  private aiMode: AiTransportMode = "local-inspector";
  private aiModel = DEFAULT_MODELS["local-inspector"];
  private aiConfigOpen = false;
  private aiBusy = false;
  private chatHistory: ChatTurnMessage[] = [];

  // DOM refs
  private crumbEl!: HTMLElement;
  private diagBtnEl!: HTMLButtonElement;
  private diagModalEl!: HTMLElement;
  private filesListEl!: HTMLElement;
  private backendBadgeEl!: HTMLElement;
  private toolbarEl!: HTMLElement;
  private stageEl!: HTMLElement;
  private statusLeftEl!: HTMLElement;
  private statusRightEl!: HTMLElement;
  private tabButtons = new Map<ViewerTab, HTMLButtonElement>();
  private chatFeedEl!: HTMLElement;
  private aiConfigEl!: HTMLElement;
  private aiModeSelectEl!: HTMLSelectElement;
  private promptInputEl!: HTMLTextAreaElement;
  private dropOverlayEl!: HTMLElement;

  constructor(root: HTMLElement) {
    this.root = root;
    this.pcbJam = new PcbJamBridge(this.workspace, {
      onStateChange: (diag) => {
        const badge = this.toolbarEl?.querySelector('[data-ref="pcbjam-badge"]');
        if (badge) {
          badge.textContent = `GPL-3.0 Separate Origin · ${diag.state}`;
        }
        const statusMsg = this.stageEl?.querySelector('[data-ref="pcbjam-status-msg"]');
        if (statusMsg) {
          statusMsg.textContent = diag.message;
        }
        this.updateDiagnosticsBadge();
      },
      onFileSaved: async (path) => {
        await this.refreshFiles();
        this.setStatus(`Synced saved file from KiCad-WASM -> OPFS: ${path}`);
      },
    });
  }

  async boot(): Promise<void> {
    this.renderShell();
    this.bindGlobalDrop();
    await this.workspace.init();
    this.backendBadgeEl.textContent = this.workspace.getBackend().toUpperCase();

    try {
      await this.wasmCore.load("/assets/bp-wasm-core.wasm");
      this.setStatus(`bp-wasm-core v${this.wasmCore.getVersion()} ready (${this.wasmCore.getLoadMs()} ms)`);
    } catch (err) {
      this.setStatus(`WASM core load error: ${err instanceof Error ? err.message : String(err)}`);
    }

    this.workspace.onChange(() => {
      void this.refreshFiles();
    });

    await this.refreshFiles();
    this.updateDiagnosticsBadge();

    // Only auto-load sample project when `?sample=1` is requested; otherwise show clean First-Run Empty State
    const params = new URLSearchParams(window.location.search);
    if (params.get("sample") === "1") {
      await this.loadSampleProject();
    } else if (this.files.length > 0) {
      await this.autoOpenFirstFile();
    } else {
      this.renderFirstRunEmptyState();
    }
  }

  private renderShell(): void {
    this.root.innerHTML = `
      <header class="bpw-topbar">
        <div class="bpw-brand">
          <img src="/assets/favicon.svg" alt="Backplane">
          <span>BACKPLANE</span>
          <span class="bpw-badge bpw-badge-accent">WASM BROWSER</span>
          <span class="bpw-crumb" data-ref="crumb">Standalone · No Hub Required</span>
        </div>
        <div class="bpw-top-actions">
          <button class="bpw-btn" data-ref="btn-sample" data-testid="btn-load-sample">Load Sample</button>
          <button class="bpw-btn" data-ref="btn-import-files">Import Files</button>
          <button class="bpw-btn" data-ref="btn-import-folder">Import Folder</button>
          <button class="bpw-btn" data-ref="btn-export-zip" data-testid="btn-export-zip">Export ZIP</button>
          <button class="bpw-btn" data-ref="btn-diag" data-testid="btn-diagnostics">
            <span class="bpw-dot" data-ref="diag-dot"></span>
            <span data-ref="diag-label">Diagnostics</span>
          </button>
          <button class="bpw-btn" data-ref="btn-theme">Light</button>
        </div>
      </header>

      <div class="bpw-main">
        <aside class="bpw-pane bpw-pane-left" data-testid="opfs-explorer">
          <div class="bpw-pane-head">
            <span class="bpw-pane-title">Workspace</span>
            <div style="display:flex;gap:4px;align-items:center;">
              <span class="bpw-badge" data-ref="backend-badge">OPFS</span>
              <button class="bpw-btn" data-ref="btn-new-file" aria-label="New file" style="padding:2px 6px;">+</button>
            </div>
          </div>
          <div class="bpw-files-list" data-ref="files-list"></div>
          <div class="bpw-drop-hint">Drop .kicad_pcb, .kicad_sch, .sc, .step or folder here</div>
        </aside>

        <section class="bpw-pane bpw-pane-center" data-testid="wasm-viewer-pane">
          <div class="bpw-tabs" role="tablist">
            <button class="bpw-tab active" data-tab="board" data-testid="tab-board">Board 2D</button>
            <button class="bpw-tab" data-tab="schematic" data-testid="tab-schematic">Schematic 2D</button>
            <button class="bpw-tab" data-tab="solid" data-testid="tab-solid">3D CAD</button>
            <button class="bpw-tab" data-tab="split" data-testid="tab-split">Split 2D | 3D</button>
            <button class="bpw-tab" data-tab="pcbjam" data-testid="tab-pcbjam">KiCad Full (PCBJam)</button>
            <button class="bpw-tab" data-tab="code" data-testid="tab-code">Source / OPFS</button>
          </div>
          <div class="bpw-viewer-toolbar" data-ref="viewer-toolbar"></div>
          <div class="bpw-stage" data-ref="viewer-stage"></div>
          <div class="bpw-statusbar">
            <span data-ref="status-left">Initializing…</span>
            <span data-ref="status-right">bp-wasm-core</span>
          </div>
        </section>

        <aside class="bpw-pane bpw-pane-right" data-testid="browser-ai-pane">
          <div class="bpw-pane-head">
            <span class="bpw-pane-title">Browser AI Bridge</span>
            <button class="bpw-btn" data-ref="btn-ai-cfg" style="padding:2px 6px;">Config</button>
          </div>
          <div class="bpw-ai-config">
            <select class="bpw-select" data-ref="ai-mode" data-testid="ai-mode-select">
              ${(Object.keys(MODE_LABELS) as AiTransportMode[])
                .map((m) => `<option value="${m}">${escapeHtml(MODE_LABELS[m])}</option>`)
                .join("")}
            </select>
            <div data-ref="ai-config-body"></div>
          </div>
          <div class="bpw-chat-feed" data-ref="chat-feed" data-testid="ai-chat-feed"></div>
          <div class="bpw-quick-prompts">
            <button class="bpw-btn" data-quick="Inspect PCB dimensions, layers, and BOM">Inspect PCB</button>
            <button class="bpw-btn" data-quick="Inspect SolidCraft CAD container and parts">Inspect CAD</button>
            <button class="bpw-btn" data-quick="List all files in OPFS workspace">List OPFS</button>
          </div>
          <div class="bpw-composer">
            <textarea data-ref="prompt-input" data-testid="ai-prompt-input" placeholder="Ask Claude / Codex / Gemini about your PCB or SolidCraft model…"></textarea>
            <button class="bpw-btn bpw-btn-primary" data-ref="btn-send" data-testid="ai-send-btn">Send</button>
          </div>
        </aside>
      </div>

      <div class="bpw-diag-modal" data-ref="diag-modal" data-testid="diagnostics-modal" hidden></div>
      <div class="bpw-drop-overlay" data-ref="drop-overlay" hidden>Drop hardware files or project folder to import into OPFS</div>
      <input type="file" data-ref="input-files" multiple hidden>
      <input type="file" data-ref="input-folder" webkitdirectory multiple hidden>
    `;

    const q = <T extends HTMLElement>(ref: string) => this.root.querySelector(`[data-ref="${ref}"]`) as T;
    this.crumbEl = q("crumb");
    this.diagBtnEl = q("btn-diag");
    this.diagModalEl = q("diag-modal");
    this.filesListEl = q("files-list");
    this.backendBadgeEl = q("backend-badge");
    this.toolbarEl = q("viewer-toolbar");
    this.stageEl = q("viewer-stage");
    this.statusLeftEl = q("status-left");
    this.statusRightEl = q("status-right");
    this.chatFeedEl = q("chat-feed");
    this.aiConfigEl = q("ai-config-body");
    this.aiModeSelectEl = q("ai-mode");
    this.promptInputEl = q("prompt-input");
    this.dropOverlayEl = q("drop-overlay");

    for (const tab of ["board", "schematic", "solid", "split", "pcbjam", "code"] as ViewerTab[]) {
      const btn = this.root.querySelector(`[data-tab="${tab}"]`) as HTMLButtonElement;
      this.tabButtons.set(tab, btn);
      btn.addEventListener("click", () => void this.switchTab(tab));
    }

    q("btn-sample").addEventListener("click", () => void this.loadSampleProject());
    q("btn-export-zip").addEventListener("click", () => void this.exportWorkspaceZip());
    q("btn-diag").addEventListener("click", () => void this.toggleDiagnosticsModal());
    q("btn-theme").addEventListener("click", (e) => {
      this.lightTheme = !this.lightTheme;
      document.documentElement.setAttribute("data-theme", this.lightTheme ? "light" : "dark");
      (e.currentTarget as HTMLButtonElement).textContent = this.lightTheme ? "Dark" : "Light";
      this.plotViewer?.setTheme(this.lightTheme);
      this.solidViewer?.setTheme(this.lightTheme);
      if (this.activeFile && (this.activeTab === "board" || this.activeTab === "schematic")) {
        void this.openFile(this.activeFile, this.activeTab);
      }
    });

    const inputFiles = q<HTMLInputElement>("input-files");
    const inputFolder = q<HTMLInputElement>("input-folder");
    q("btn-import-files").addEventListener("click", () => inputFiles.click());
    q("btn-import-folder").addEventListener("click", () => inputFolder.click());
    inputFiles.addEventListener("change", async () => {
      if (inputFiles.files?.length) {
        const added = await this.workspace.importFileList(inputFiles.files);
        this.setStatus(`Imported ${added.length} file(s) into OPFS`);
        inputFiles.value = "";
        await this.refreshFiles();
        if (added[0]) await this.openFile(added[0]);
      }
    });
    inputFolder.addEventListener("change", async () => {
      if (inputFolder.files?.length) {
        const added = await this.workspace.importFileList(inputFolder.files);
        this.setStatus(`Imported folder (${added.length} files) into OPFS`);
        inputFolder.value = "";
        await this.refreshFiles();
        await this.autoOpenFirstFile();
      }
    });

    q("btn-new-file").addEventListener("click", async () => {
      const name = window.prompt("New file path in OPFS:", "notes.md");
      if (!name) return;
      await this.workspace.writeFile(name, `# ${name}\n`);
      await this.refreshFiles();
      await this.openFile(name, "code");
    });

    q("btn-ai-cfg").addEventListener("click", () => {
      this.aiConfigOpen = !this.aiConfigOpen;
      void this.renderAiConfig();
    });

    this.aiModeSelectEl.value = this.aiMode;
    this.aiModeSelectEl.addEventListener("change", () => {
      const next = this.aiModeSelectEl.value as AiTransportMode;
      if (next !== this.aiMode && this.chatHistory.length > 0) {
        this.chatHistory.push({
          id: `div_${Date.now()}`,
          role: "assistant",
          text: `__DIVIDER__Switched transport → ${MODE_LABELS[next]}`,
          timestamp: Date.now(),
        });
        this.renderChatFeed();
      }
      this.aiMode = next;
      this.aiModel = DEFAULT_MODELS[this.aiMode];
      this.aiConfigOpen = this.aiMode !== "local-inspector";
      void this.renderAiConfig();
    });

    this.root.querySelectorAll("[data-quick]").forEach((el) => {
      el.addEventListener("click", () => {
        const qText = (el as HTMLElement).getAttribute("data-quick") || "";
        this.promptInputEl.value = qText;
        void this.sendAiPrompt();
      });
    });

    q("btn-send").addEventListener("click", () => void this.sendAiPrompt());
    this.promptInputEl.addEventListener("keydown", (e) => {
      if (isImeEvent(e)) return;
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        void this.sendAiPrompt();
      }
    });

    void this.renderAiConfig();
    this.renderChatFeed();
  }

  private bindGlobalDrop(): void {
    let depth = 0;
    window.addEventListener("dragenter", (e) => {
      e.preventDefault();
      depth++;
      this.dropOverlayEl.hidden = false;
    });
    window.addEventListener("dragover", (e) => {
      e.preventDefault();
    });
    window.addEventListener("dragleave", () => {
      depth = Math.max(0, depth - 1);
      if (depth === 0) this.dropOverlayEl.hidden = true;
    });
    window.addEventListener("drop", async (e) => {
      e.preventDefault();
      depth = 0;
      this.dropOverlayEl.hidden = true;
      if (e.dataTransfer) {
        const added = await this.workspace.importDataTransfer(e.dataTransfer);
        this.setStatus(`Dropped ${added.length} file(s) into OPFS`);
        await this.refreshFiles();
        if (added[0]) await this.openFile(added[0]);
      }
    });
  }

  private setStatus(left: string, right?: string): void {
    this.statusLeftEl.textContent = left;
    if (right !== undefined) this.statusRightEl.textContent = right;
  }

  private async refreshFiles(): Promise<void> {
    this.files = await this.workspace.listFiles();
    this.filesListEl.innerHTML = "";
    if (this.files.length === 0) {
      this.filesListEl.innerHTML = `<div class="bpw-drop-hint">Workspace empty. Click <strong>Load Sample</strong> or drop files.</div>`;
      return;
    }
    for (const f of this.files) {
      const row = document.createElement("div");
      row.className = "bpw-file-row" + (this.activeFile === f.path ? " active" : "");
      row.setAttribute("data-file-path", f.path);
      const tag = f.kind.toUpperCase();
      row.innerHTML = `
        <div class="bpw-file-left">
          <span class="bpw-file-tag ${f.kind}">${tag}</span>
          <span class="bpw-file-name" title="${escapeHtml(f.path)}">${escapeHtml(f.path)}</span>
        </div>
        <span class="bpw-file-size">${formatBytes(f.size)}</span>
      `;
      row.addEventListener("click", () => void this.openFile(f.path));
      this.filesListEl.appendChild(row);
    }
  }

  /** Load real hardware sample files (`.kicad_pcb`, `.kicad_sch`, `.step`, `.sc`) into OPFS. */
  async loadSampleProject(): Promise<void> {
    this.setStatus("Loading sample hardware project into OPFS…");
    this.workspace.setProjectName("ecc83-amp-demo");
    const samples: { url: string; dest: string }[] = [
      { url: "/samples/ecc83-pp.kicad_pcb", dest: "ecc83-pp.kicad_pcb" },
      { url: "/samples/ecc83-pp.kicad_sch", dest: "ecc83-pp.kicad_sch" },
      { url: "/samples/bracket.step", dest: "mech/bracket.step" },
    ];

    let stepBytes: Uint8Array | null = null;
    for (const s of samples) {
      try {
        const resp = await fetch(s.url);
        if (resp.ok) {
          const buf = new Uint8Array(await resp.arrayBuffer());
          await this.workspace.writeFile(s.dest, buf);
          if (s.dest.endsWith(".step")) stepBytes = buf;
        }
      } catch {
        // ignore missing optional sample
      }
    }

    // Build a real SolidCraft `.sc` container archive right in the browser (linking + embedding bracket.step)
    const enc = new TextEncoder();
    const scEntries: { name: string; data: Uint8Array }[] = [
      { name: "container.json", data: enc.encode(JSON.stringify({ format: "solidcraft-container/1" }, null, 2)) },
      {
        name: "document.json",
        data: enc.encode(
          JSON.stringify(
            {
              name: "ECC83 Amp Mounting Bracket Assembly",
              units: "mm",
              parameters: { wall_thickness_mm: 2.5, hole_diameter_mm: 3.2, material: "6061-T6 Aluminum" },
              links: {
                bracket: { path: "bracket.step", file_sha256: "sample-bracket-step" },
              },
              occurrences: [{ id: "occ_bracket_1", component: "bracket" }],
              features: [
                { id: "f_base", type: "extrude", name: "Base Flange (2.5mm)" },
                { id: "f_bend", type: "bend", name: "90° Mounting Ear" },
                { id: "f_holes", type: "hole", name: "M3 PCB Standoff Holes" },
              ],
            },
            null,
            2
          )
        ),
      },
    ];
    if (stepBytes) {
      scEntries.push({ name: "blobs/bracket.step", data: stepBytes });
    }
    const scZip = buildZipArchive(scEntries);
    await this.workspace.writeFile("mech/enclosure.sc", scZip);
    await this.workspace.writeFile(
      "README.md",
      "# ECC83 Tube Amp · Backplane Browser WASM Demo\n\n- `ecc83-pp.kicad_pcb` — Real KiCad PCB parsed by `bp-wasm-core.wasm`\n- `ecc83-pp.kicad_sch` — Real KiCad Schematic parsed by `bp-wasm-core.wasm`\n- `mech/enclosure.sc` — SolidCraft container linking `mech/bracket.step`, tessellated in-browser via OpenCASCADE WASM\n"
    );

    await this.refreshFiles();
    await this.autoOpenFirstFile();
  }

  private async autoOpenFirstFile(): Promise<void> {
    const pcb = this.files.find((f) => f.kind === "pcb");
    if (pcb) {
      await this.openFile(pcb.path, "board");
      return;
    }
    const sc = this.files.find((f) => f.kind === "sc" || f.kind === "step");
    if (sc) {
      await this.openFile(sc.path, "solid");
      return;
    }
    if (this.files[0]) await this.openFile(this.files[0].path);
  }

  async switchTab(tab: ViewerTab): Promise<void> {
    this.activeTab = tab;
    for (const [k, btn] of this.tabButtons.entries()) {
      btn.classList.toggle("active", k === tab);
    }

    if (tab === "board") {
      const target = this.activeFile?.endsWith(".kicad_pcb")
        ? this.activeFile
        : this.files.find((f) => f.kind === "pcb")?.path;
      if (target) await this.openFile(target, "board");
      else this.renderEmptyStage("No .kicad_pcb file in OPFS workspace.");
    } else if (tab === "schematic") {
      const target = this.activeFile?.endsWith(".kicad_sch")
        ? this.activeFile
        : this.files.find((f) => f.kind === "sch")?.path;
      if (target) await this.openFile(target, "schematic");
      else this.renderEmptyStage("No .kicad_sch file in OPFS workspace.");
    } else if (tab === "solid") {
      const target =
        this.activeFile && /\.(sc|solidcraft|stpx|ste?p(?:z|\.gz)?|osd|stl|glb)$/i.test(this.activeFile)
          ? this.activeFile
          : this.files.find((f) => f.kind === "sc" || f.kind === "step" || f.kind === "osd" || f.kind === "glb" || f.kind === "stl")?.path;
      if (target) await this.openFile(target, "solid");
      else this.renderEmptyStage("No .sc, .step, .stl, or .glb file in OPFS workspace.");
    } else if (tab === "split") {
      await this.renderSplitView();
    } else if (tab === "pcbjam") {
      this.renderPcbJamStage();
    } else if (tab === "code") {
      const target = this.activeFile || this.files[0]?.path;
      if (target) await this.openFile(target, "code");
      else this.renderEmptyStage("No file selected.");
    }
  }

  async openFile(path: string, explicitTab?: ViewerTab): Promise<void> {
    this.activeFile = path;
    this.crumbEl.textContent = `${this.workspace.getProjectName()} / ${path}`;
    await this.refreshFiles();

    const lower = path.toLowerCase();
    const tab: ViewerTab =
      explicitTab ||
      (lower.endsWith(".kicad_pcb")
        ? "board"
        : lower.endsWith(".kicad_sch")
          ? "schematic"
          : /\.(sc|solidcraft|stpx|ste?p(?:z|\.gz)?|osd|stl|glb)$/i.test(lower)
            ? "solid"
            : "code");

    this.activeTab = tab;
    for (const [k, btn] of this.tabButtons.entries()) {
      btn.classList.toggle("active", k === tab);
    }

    if (tab === "board" || tab === "schematic") {
      await this.render2DPlot(path, tab === "schematic");
    } else if (tab === "solid") {
      await this.renderSolidCad(path);
    } else if (tab === "split") {
      await this.renderSplitView();
    } else if (tab === "pcbjam") {
      this.renderPcbJamStage();
    } else {
      await this.renderCodeEditor(path);
    }
  }

  private destroyViewers(): void {
    this.plotViewer?.destroy();
    this.plotViewer = null;
    this.solidViewer?.destroy();
    this.solidViewer = null;
    this.pcbJam.destroyIframe();
  }

  private renderEmptyStage(msg: string): void {
    this.destroyViewers();
    this.toolbarEl.innerHTML = "";
    this.stageEl.innerHTML = `<div class="bpw-pcbjam-card" data-testid="plot-error-card"><p>${escapeHtml(msg)}</p></div>`;
  }

  private renderFirstRunEmptyState(): void {
    this.destroyViewers();
    this.toolbarEl.innerHTML = "";
    this.stageEl.innerHTML = `
      <div class="bpw-empty-hero" data-testid="first-run-empty">
        <h2>Backplane Browser WASM Workspace</h2>
        <p>Drop a KiCad project (<code>.kicad_pcb</code>, <code>.kicad_sch</code>) or SolidCraft / STEP CAD file (<code>.sc</code>, <code>.step</code>, <code>.glb</code>, <code>.stl</code>) anywhere to persist it in your browser's OPFS — zero native hub required.</p>
        <div class="bpw-empty-actions">
          <button class="bpw-btn bpw-btn-primary" data-ref="empty-sample">Load Sample Hardware Project</button>
          <button class="bpw-btn" data-ref="empty-files">Import Files</button>
          <button class="bpw-btn" data-ref="empty-folder">Import Folder</button>
        </div>
      </div>
    `;
    this.stageEl.querySelector('[data-ref="empty-sample"]')?.addEventListener("click", () => void this.loadSampleProject());
    this.stageEl.querySelector('[data-ref="empty-files"]')?.addEventListener("click", () =>
      (this.root.querySelector('[data-ref="input-files"]') as HTMLInputElement)?.click()
    );
    this.stageEl.querySelector('[data-ref="empty-folder"]')?.addEventListener("click", () =>
      (this.root.querySelector('[data-ref="input-folder"]') as HTMLInputElement)?.click()
    );
    this.setStatus("Workspace empty — drop files or load sample project", `bp-wasm-core v${this.wasmCore.getVersion()}`);
  }

  private async renderSplitView(): Promise<void> {
    this.destroyViewers();
    this.toolbarEl.innerHTML = "";
    this.stageEl.innerHTML = "";

    const pcbFile = this.files.find((f) => f.kind === "pcb")?.path;
    const isCad = (p: string | null | undefined) => !!p && /\.(sc|solidcraft|stpx|ste?p(?:z|\.gz)?|osd|stl|glb)$/i.test(p);
    const cadFile = isCad(this.activeFile)
      ? this.activeFile!
      : isCad(this.lastCadPath)
        ? this.lastCadPath!
        : this.files.find((f) => f.kind === "sc" || f.kind === "step" || f.kind === "osd" || f.kind === "glb" || f.kind === "stl")?.path;
    if (!pcbFile || !cadFile) {
      this.renderEmptyStage("Split 2D | 3D requires at least one .kicad_pcb and one .sc/.step/.stl/.glb file in OPFS.");
      return;
    }

    const fitBtn = document.createElement("button");
    fitBtn.className = "bpw-btn";
    fitBtn.textContent = "Fit Both";
    fitBtn.addEventListener("click", () => {
      this.plotViewer?.fit();
      this.solidViewer?.fit();
    });
    const badge = document.createElement("span");
    badge.className = "bpw-badge bpw-badge-accent";
    badge.textContent = `Split · ${pcbFile} | ${cadFile}`;
    this.toolbarEl.append(fitBtn, badge);

    const grid = document.createElement("div");
    grid.className = "bpw-split-stage";
    grid.setAttribute("data-testid", "split-2d-3d-stage");
    grid.innerHTML = `
      <div class="bpw-split-half">
        <div class="bpw-split-label"><span>2D PCB · ${escapeHtml(pcbFile)}</span><span data-ref="split-pcb-ms">parsing…</span></div>
        <div class="bpw-canvas-wrap" data-ref="split-pcb-wrap"></div>
      </div>
      <div class="bpw-split-half">
        <div class="bpw-split-label"><span>3D CAD · ${escapeHtml(cadFile)}</span><span data-ref="split-cad-ms">tessellating…</span></div>
        <div class="bpw-canvas-wrap" data-ref="split-cad-wrap"></div>
      </div>
    `;
    this.stageEl.appendChild(grid);

    const pcbWrap = grid.querySelector('[data-ref="split-pcb-wrap"]') as HTMLElement;
    const cadWrap = grid.querySelector('[data-ref="split-cad-wrap"]') as HTMLElement;
    const pcbMsEl = grid.querySelector('[data-ref="split-pcb-ms"]') as HTMLElement;
    const cadMsEl = grid.querySelector('[data-ref="split-cad-ms"]') as HTMLElement;

    const pcbBytes = await this.workspace.readFile(pcbFile);
    const plot = this.wasmCore.parsePcb(pcbBytes, pcbFile, this.lightTheme);
    this.plotViewer = new Plot2DViewer(pcbWrap, {});
    this.plotViewer.setTheme(this.lightTheme);
    this.plotViewer.setFrame(plot.frame);
    this.plotViewer.fit();
    pcbMsEl.textContent = `bp-wasm-core · ${plot.parseMs} ms`;

    const loaded = await loadCadFromOpfs(this.workspace, this.wasmCore, cadFile, (msg) => {
      cadMsEl.textContent = msg;
    });
    if (loaded.mesh) {
      this.solidViewer = new Solid3DViewer(cadWrap, {});
      this.solidViewer.setTheme(this.lightTheme);
      this.solidViewer.loadRawMesh(
        cadFile,
        loaded.mesh.positions,
        loaded.mesh.normals,
        loaded.mesh.colors,
        loaded.mesh.center,
        loaded.mesh.radius
      );
      this.solidViewer.setView("iso");
      requestAnimationFrame(() => {
        this.plotViewer?.fit();
        this.solidViewer?.fit();
      });
      cadMsEl.textContent = `${loaded.engine}${loaded.cached ? " (cached)" : ""} · ${loaded.mesh.triCount.toLocaleString()} tris · ${loaded.tessellateMs} ms`;
    } else {
      cadMsEl.textContent = loaded.engine;
    }
    this.setStatus(loaded.note || `Split View active: ${pcbFile} + ${cadFile}`, `${plot.pieceCount} 2D prims · ${loaded.mesh?.triCount ?? 0} 3D tris`);
  }

  private async render2DPlot(path: string, isSch: boolean): Promise<void> {
    this.destroyViewers();
    this.stageEl.innerHTML = "";
    this.layerMasks = { off: 0, dim: 0, lift: 255 };

    const bytes = await this.workspace.readFile(path);
    let plot;
    try {
      const pro = isSch ? schematicProject(path, this.files.map((f) => f.path)) : undefined;
      const project = pro ? await this.workspace.readFile(pro).catch(() => undefined) : undefined;
      plot = isSch
        ? this.wasmCore.parseSch(bytes, path, this.lightTheme, project)
        : this.wasmCore.parsePcb(bytes, path, this.lightTheme);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.renderEmptyStage(`Failed to parse ${path}: ${msg}`);
      this.setStatus(`Parse error in ${path}`, "bp-wasm-core");
      return;
    }
    this.lastBoardSummary = isSch ? null : this.wasmCore.boardSummary(bytes);

    // Toolbar: Fit + Layer toggles
    this.toolbarEl.innerHTML = "";
    const leftGroup = document.createElement("div");
    leftGroup.className = "bpw-toolbar-group";
    const fitBtn = document.createElement("button");
    fitBtn.className = "bpw-btn";
    fitBtn.textContent = "Fit";
    fitBtn.addEventListener("click", () => this.plotViewer?.fit());
    leftGroup.appendChild(fitBtn);

    if (this.lastBoardSummary?.ok) {
      const s = this.lastBoardSummary;
      const badge = document.createElement("span");
      badge.className = "bpw-badge";
      badge.textContent = `${s.widthMm} × ${s.heightMm} mm · ${s.copperLayers}L · ${s.footprintCount} parts · ${s.netCount} nets`;
      leftGroup.appendChild(badge);
    }

    const layerGroup = document.createElement("div");
    layerGroup.className = "bpw-toolbar-group";
    for (const l of plot.layers.slice(0, 10)) {
      const chip = document.createElement("button");
      chip.className = "bpw-layer-chip";
      chip.innerHTML = `<span class="bpw-layer-swatch" style="background:${l.color}"></span>${escapeHtml(l.name)}`;
      chip.addEventListener("click", () => {
        const bit = 1 << l.id;
        this.layerMasks.off ^= bit;
        chip.classList.toggle("off", (this.layerMasks.off & bit) !== 0);
        this.plotViewer?.setLayers({ ...this.layerMasks });
      });
      layerGroup.appendChild(chip);
    }
    this.toolbarEl.append(leftGroup, layerGroup);

    const wrap = document.createElement("div");
    wrap.className = "bpw-canvas-wrap";
    this.stageEl.appendChild(wrap);

    this.plotViewer = new Plot2DViewer(wrap, {
      onPick: (hit) => {
        const infoIdx = hit?.idx ?? 0;
        const text = infoIdx > 0 ? plot.infos[infoIdx] || "" : "";
        this.setStatus(
          text ? `Inspect: ${text}` : `${path} · ${plot.pieceCount} primitives`,
          `bp-wasm-core · ${plot.parseMs} ms`
        );
      },
    });
    this.plotViewer.setTheme(this.lightTheme);
    this.plotViewer.setFrame(plot.frame);
    this.plotViewer.fit();

    this.setStatus(
      `${path} · ${plot.pieceCount} primitives · ${plot.layers.length} layers`,
      `bp-wasm-core · ${plot.parseMs} ms`
    );
  }

  private async renderSolidCad(path: string): Promise<void> {
    this.destroyViewers();
    this.lastCadPath = path;
    this.stageEl.innerHTML = "";
    this.toolbarEl.innerHTML = "";

    // In-stage loading overlay with animated progress bar during SolidCraft / OCCT WASM tessellation
    const overlay = document.createElement("div");
    overlay.className = "bpw-loading-overlay";
    overlay.setAttribute("data-testid", "cad-loading-overlay");
    overlay.innerHTML = `
      <div data-ref="cad-loading-msg">Loading ${escapeHtml(path)} in browser WASM…</div>
      <div class="bpw-progress-track"><div class="bpw-progress-bar"></div></div>
    `;
    this.stageEl.appendChild(overlay);
    const loadingMsgEl = overlay.querySelector('[data-ref="cad-loading-msg"]') as HTMLElement;
    this.setStatus(`Tessellating ${path} in browser WASM…`);

    const loaded = await loadCadFromOpfs(this.workspace, this.wasmCore, path, (msg) => {
      loadingMsgEl.textContent = msg;
      this.setStatus(msg);
    });
    overlay.remove();
    this.updateDiagnosticsBadge();

    const leftGroup = document.createElement("div");
    leftGroup.className = "bpw-toolbar-group";
    for (const view of ["iso", "top", "front", "back"] as SolidViewName[]) {
      const btn = document.createElement("button");
      btn.className = "bpw-btn";
      btn.textContent = view.toUpperCase();
      btn.addEventListener("click", () => this.solidViewer?.setView(view));
      leftGroup.appendChild(btn);
    }
    const fitBtn = document.createElement("button");
    fitBtn.className = "bpw-btn";
    fitBtn.textContent = "FIT";
    fitBtn.addEventListener("click", () => this.solidViewer?.fit());
    leftGroup.appendChild(fitBtn);

    const rightGroup = document.createElement("div");
    rightGroup.className = "bpw-toolbar-group";
    const engineBadge = document.createElement("span");
    engineBadge.className = "bpw-badge bpw-badge-accent";
    engineBadge.textContent =
      loaded.mesh
        ? `${loaded.engine} · ${loaded.mesh.triCount.toLocaleString()} tris · ${loaded.tessellateMs} ms`
        : `${loaded.engine}`;
    rightGroup.appendChild(engineBadge);
    this.toolbarEl.append(leftGroup, rightGroup);

    // If `.sc` SolidCraft container/JSON, render a compact 1-line header strip with truncated feature list
    if (loaded.scDoc) {
      const sc: WasmSolidCraftDoc = loaded.scDoc;
      const meta = document.createElement("div");
      meta.className = "bpw-sc-meta";
      meta.setAttribute("data-testid", "solidcraft-sc-meta");
      const linkSummary = (sc.links || []).map((l) => l.path).slice(0, 2).join(", ") || "self-contained";
      const allFeats = (sc.features || []).map((f) => f.name || f.type).filter(Boolean);
      const featPreview =
        allFeats.length > 3
          ? `${allFeats.slice(0, 3).join(" → ")} (+${allFeats.length - 3} more)`
          : allFeats.join(" → ") || "solid";
      meta.innerHTML = `
        <span><strong>${escapeHtml(sc.title || path)}</strong> · ${escapeHtml(sc.role)} (${escapeHtml(sc.units || "mm")})</span>
        <span>Links: ${escapeHtml(linkSummary)} · Features: ${escapeHtml(featPreview)}</span>
      `;
      this.stageEl.appendChild(meta);
    }

    if (!loaded.mesh) {
      const occtSt = getOcctStatus();
      const scSt = getSolidCraftWebStatus();
      const card = document.createElement("div");
      card.className = "bpw-pcbjam-card";
      card.setAttribute("data-testid", "cad-error-card");
      card.innerHTML = `
        <h3>3D CAD Geometry Unavailable</h3>
        <p>${escapeHtml(loaded.note || "No 3D mesh could be decoded for this file.")}</p>
        <p>Engine status: OpenCASCADE WASM = <code>${escapeHtml(occtSt.state)}</code> · SolidCraft Web WASM = <code>${escapeHtml(scSt.state)}</code></p>
        <button class="bpw-btn bpw-btn-primary" data-ref="cad-retry">Retry Tessellation</button>
      `;
      card.querySelector('[data-ref="cad-retry"]')?.addEventListener("click", () => void this.renderSolidCad(path));
      this.stageEl.appendChild(card);
      this.setStatus(loaded.note || "Could not decode 3D model", `${loaded.engine}`);
      return;
    }

    const wrap = document.createElement("div");
    wrap.className = "bpw-canvas-wrap";
    this.stageEl.appendChild(wrap);

    this.solidViewer = new Solid3DViewer(wrap, {
      onStatus: (msg) => {
        if (msg) this.setStatus(msg);
      },
    });
    this.solidViewer.setTheme(this.lightTheme);
    this.solidViewer.loadRawMesh(
      path,
      loaded.mesh.positions,
      loaded.mesh.normals,
      loaded.mesh.colors,
      loaded.mesh.center,
      loaded.mesh.radius
    );
    this.solidViewer.setView("iso");
    requestAnimationFrame(() => this.solidViewer?.fit());
    this.setStatus(
      loaded.note || `${path} · ${loaded.mesh.triCount.toLocaleString()} triangles rendered in WebGL2`,
      `${loaded.engine} · ${loaded.tessellateMs} ms`
    );
  }

  private renderPcbJamStage(): void {
    this.destroyViewers();
    this.toolbarEl.innerHTML = "";
    this.stageEl.innerHTML = "";

    const diag = this.pcbJam.getDiagnostics();

    const leftGroup = document.createElement("div");
    leftGroup.className = "bpw-toolbar-group";
    const syncBtn = document.createElement("button");
    syncBtn.className = "bpw-btn";
    syncBtn.textContent = "Sync OPFS → EmFS";
    syncBtn.addEventListener("click", () => void this.pcbJam.syncProjectToRuntime(this.activeFile || undefined));
    const saveBtn = document.createElement("button");
    saveBtn.className = "bpw-btn";
    saveBtn.textContent = "Save to OPFS";
    saveBtn.addEventListener("click", () => this.pcbJam.requestSave());
    leftGroup.append(syncBtn, saveBtn);

    const badge = document.createElement("span");
    badge.className = "bpw-badge";
    badge.setAttribute("data-ref", "pcbjam-badge");
    badge.textContent = `GPL-3.0 Separate Origin · ${diag.state}`;
    this.toolbarEl.append(leftGroup, badge);

    const panel = document.createElement("div");
    panel.className = "bpw-pcbjam-panel";
    this.stageEl.appendChild(panel);

    const card = document.createElement("div");
    card.className = "bpw-pcbjam-card";
    card.setAttribute("data-testid", "pcbjam-status-card");
    card.innerHTML = `
      <h3>KiCad Full Editor · Separate-Origin PCBJam WASM Bridge (GPL-3.0 Boundary)</h3>
      <p><strong>License &amp; sandbox hygiene:</strong> Backplane keeps PCBJam / KiCad-WASM strictly isolated on a <strong>separate origin</strong> (<code>PORT+1</code> or external host) outside Backplane's source tree. The sandboxed iframe has zero DOM/OPFS/IndexedDB access and syncs <code>.kicad_pcb</code>/<code>.kicad_sch</code> files exclusively over <code>postMessage</code>.</p>
      <p><strong>Status:</strong> <span data-ref="pcbjam-status-msg">${escapeHtml(diag.message)}</span></p>
      <div style="display:flex;gap:6px;margin-top:10px;">
        <input class="bpw-input" data-ref="pcbjam-url" data-testid="pcbjam-url-input" value="${escapeHtml(diag.bundleUrl)}" placeholder="http://127.0.0.1:4174/vendor-gpl/pcbjam/index.html">
        <button class="bpw-btn bpw-btn-primary" data-ref="pcbjam-mount" data-testid="pcbjam-mount-btn">Mount Runtime</button>
      </div>
      <p style="margin-top:10px;">Meanwhile, the <strong>Board 2D (WASM)</strong> and <strong>Schematic 2D</strong> tabs render your files instantaneously using Backplane's own Rust <code>bp-wasm-core.wasm</code>.</p>
    `;
    panel.appendChild(card);

    const urlInput = card.querySelector('[data-ref="pcbjam-url"]') as HTMLInputElement;
    const mountBtn = card.querySelector('[data-ref="pcbjam-mount"]') as HTMLButtonElement;
    mountBtn.addEventListener("click", async () => {
      this.pcbJam.setBundleUrl(urlInput.value);
      await this.pcbJam.mount(panel, this.activeFile || undefined);
    });

    // Turnkey auto-setup & auto-mount on tab open (matches native Backplane_KiCad UX).
    void this.pcbJam.mount(panel, this.activeFile || undefined);
  }

  private async renderCodeEditor(path: string): Promise<void> {
    this.destroyViewers();
    this.toolbarEl.innerHTML = "";
    this.stageEl.innerHTML = "";

    const saveBtn = document.createElement("button");
    saveBtn.className = "bpw-btn bpw-btn-primary";
    saveBtn.textContent = "Save to OPFS";
    this.toolbarEl.appendChild(saveBtn);

    const textarea = document.createElement("textarea");
    textarea.className = "bpw-editor-area";
    textarea.spellcheck = false;
    try {
      const text = await this.workspace.readText(path);
      textarea.value = text;
    } catch {
      textarea.value = "(Binary file)";
    }
    this.stageEl.appendChild(textarea);

    saveBtn.addEventListener("click", async () => {
      await this.workspace.writeFile(path, textarea.value);
      this.setStatus(`Saved ${path} (${textarea.value.length} bytes) to OPFS`);
    });
  }

  private async exportWorkspaceZip(): Promise<void> {
    const zip = await this.workspace.exportZip();
    const blob = new Blob([zip.slice().buffer], { type: "application/zip" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${this.workspace.getProjectName()}.zip`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    this.setStatus(`Exported ${this.workspace.getProjectName()}.zip (${formatBytes(zip.byteLength)})`);
  }

  private updateDiagnosticsBadge(): void {
    const iso = checkIsolationCapabilities();
    const dot = this.diagBtnEl.querySelector('[data-ref="diag-dot"]') as HTMLElement;
    const label = this.diagBtnEl.querySelector('[data-ref="diag-label"]') as HTMLElement;
    const allGood = iso.crossOriginIsolated && iso.sharedArrayBuffer && this.wasmCore.isLoaded();
    dot.className = "bpw-dot " + (allGood ? "ok" : this.wasmCore.isLoaded() ? "warn" : "err");
    label.textContent = iso.crossOriginIsolated ? "COOP/COEP · WASM" : "No COOP/COEP";
  }

  private async toggleDiagnosticsModal(): Promise<void> {
    if (!this.diagModalEl.hidden) {
      this.diagModalEl.hidden = true;
      return;
    }
    const iso = checkIsolationCapabilities();
    const storage = await this.workspace.getDiagnostics();
    const occt = getOcctStatus();
    const scWeb = getSolidCraftWebStatus();
    const pcbjam = this.pcbJam.getDiagnostics();

    const row = (k: string, v: string, cls: "ok" | "warn" | "err", hint = "") =>
      `<div class="bpw-diag-row"><div class="bpw-diag-main"><span>${escapeHtml(k)}</span><span><span class="bpw-dot ${cls}" style="margin-right:5px;"></span>${escapeHtml(v)}</span></div>${hint ? `<div class="bpw-diag-hint">${escapeHtml(hint)}</div>` : ""}</div>`;

    this.diagModalEl.innerHTML = `
      <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;">
        <strong style="font-family:var(--bpw-mono);font-size:11px;">Browser WASM Diagnostics</strong>
        <button class="bpw-btn" data-ref="diag-close" aria-label="Close" style="padding:1px 6px;">✕</button>
      </div>
      ${row(
        "crossOriginIsolated",
        iso.crossOriginIsolated ? "true (COOP+COEP)" : "false",
        iso.crossOriginIsolated ? "ok" : "warn",
        iso.crossOriginIsolated ? "" : "Serve via scripts/serve-wasm.ts (COOP: same-origin, COEP: require-corp) to enable WASM pthreads."
      )}
      ${row(
        "SharedArrayBuffer",
        iso.sharedArrayBuffer ? "available" : "unavailable",
        iso.sharedArrayBuffer ? "ok" : "warn",
        iso.sharedArrayBuffer ? "" : "KiCad-WASM pthreads disabled until cross-origin isolated."
      )}
      ${row("OPFS Workspace", `${storage.backend.toUpperCase()} · ${storage.fileCount} files (${formatBytes(storage.usageBytes)})`, storage.supported ? "ok" : "warn")}
      ${row("bp-wasm-core.wasm", this.wasmCore.isLoaded() ? `v${this.wasmCore.getVersion()} (${this.wasmCore.getLoadMs()} ms)` : "not loaded", this.wasmCore.isLoaded() ? "ok" : "err")}
      ${row("SolidCraft Web WASM", scWeb.state + (scWeb.loadMs ? ` (${scWeb.loadMs} ms)` : ""), scWeb.state === "ready" ? "ok" : scWeb.state === "unavailable" ? "warn" : "ok")}
      ${row("OpenCASCADE WASM", occt.state + (occt.loadMs ? ` (${occt.loadMs} ms)` : ""), occt.state === "ready" ? "ok" : occt.state === "unavailable" ? "warn" : "ok")}
      ${row(
        "PCBJam GPL Bridge",
        pcbjam.state === "ready"
          ? pcbjam.runtimeKind === "kicad-wasm"
            ? "KiCad runtime running"
            : "bridge connected (mock)"
          : pcbjam.state,
        pcbjam.state === "ready" ? "ok" : "warn",
        `Separate origin: ${pcbjam.separateOrigin ? "verified" : "blocked"} (${pcbjam.bundleUrl})`
      )}
    `;
    this.diagModalEl.hidden = false;
    this.diagModalEl.querySelector('[data-ref="diag-close"]')?.addEventListener("click", () => {
      this.diagModalEl.hidden = true;
    });
  }

  private async renderAiConfig(): Promise<void> {
    if (!this.aiConfigOpen) {
      this.aiConfigEl.innerHTML = `<div class="bpw-ai-note">Model: <code>${escapeHtml(this.aiModel)}</code> · Tools wired to OPFS + WASM</div>`;
      return;
    }

    const savedKey = await this.aiBridge.vault.loadSecret(this.aiMode);
    if (this.aiMode === "local-inspector") {
      this.aiConfigEl.innerHTML = `<div class="bpw-ai-note">Runs real <code>bp-wasm-core.wasm</code> & OPFS tools locally with zero API key.</div>`;
      return;
    }

    if (this.aiMode === "hub-relay") {
      this.aiConfigEl.innerHTML = `
        <input class="bpw-input" data-ref="cfg-hub-url" placeholder="https://box.tailnet.ts.net:3799" value="${escapeHtml(localStorage.getItem("bp_wasm_hub_url") || "")}">
        <input class="bpw-input" data-ref="cfg-hub-token" type="password" placeholder="Paired Hub Session Token (optional)" value="${escapeHtml(savedKey)}">
        <div class="bpw-ai-note">Reuses your existing Claude / Codex / Gemini OAuth sessions on your Hub.</div>
      `;
      return;
    }

    if (this.aiMode === "ollama") {
      this.aiConfigEl.innerHTML = `
        <input class="bpw-input" data-ref="cfg-ollama-url" value="${escapeHtml(localStorage.getItem("bp_wasm_ollama_url") || "http://127.0.0.1:11434/v1")}">
        <input class="bpw-input" data-ref="cfg-model" value="${escapeHtml(this.aiModel)}" placeholder="qwen2.5-coder:14b">
        <div class="bpw-ai-note">Connects directly to local Ollama / LM Studio / OpenAI-compatible server.</div>
      `;
      return;
    }

    // BYOK Direct (Claude / OpenAI / Gemini)
    this.aiConfigEl.innerHTML = `
      <input class="bpw-input" data-ref="cfg-model" value="${escapeHtml(this.aiModel)}" placeholder="Model ID">
      <input class="bpw-input" data-ref="cfg-apikey" type="password" value="${escapeHtml(savedKey)}" placeholder="API Key (non-extractable AES-GCM CryptoKey in IndexedDB)">
      <div style="display:flex;gap:6px;align-items:center;">
        <button class="bpw-btn" data-ref="cfg-save-key">Save to Vault</button>
        <button class="bpw-btn" data-ref="cfg-wipe-key">Wipe</button>
      </div>
      <div class="bpw-ai-note">Encrypted with a non-extractable Web Crypto AES-256-GCM key in IndexedDB; sent only to the provider API.</div>
    `;

    this.aiConfigEl.querySelector('[data-ref="cfg-save-key"]')?.addEventListener("click", async () => {
      const k = (this.aiConfigEl.querySelector('[data-ref="cfg-apikey"]') as HTMLInputElement)?.value || "";
      const m = (this.aiConfigEl.querySelector('[data-ref="cfg-model"]') as HTMLInputElement)?.value || "";
      if (m) this.aiModel = m;
      await this.aiBridge.vault.saveSecret(this.aiMode, k);
      this.setStatus(`Saved encrypted key for ${this.aiMode} in browser vault`);
    });
    this.aiConfigEl.querySelector('[data-ref="cfg-wipe-key"]')?.addEventListener("click", () => {
      this.aiBridge.vault.clearSecret(this.aiMode);
      const inp = this.aiConfigEl.querySelector('[data-ref="cfg-apikey"]') as HTMLInputElement | null;
      if (inp) inp.value = "";
      this.setStatus(`Cleared key for ${this.aiMode}`);
    });
  }

  private renderChatFeed(): void {
    this.chatFeedEl.innerHTML = "";
    if (this.chatHistory.length === 0) {
      this.chatFeedEl.innerHTML = `
        <div class="bpw-msg">
          <div class="bpw-msg-meta"><span>Backplane Browser AI</span><span>Ready</span></div>
          Ask about your PCB, schematic, or SolidCraft CAD model. Tools (<code>inspect_pcb</code>, <code>inspect_cad</code>, <code>read_file</code>, <code>write_file</code>) run directly against your OPFS workspace &amp; <code>bp-wasm-core.wasm</code>.
        </div>
      `;
      return;
    }

    for (const m of this.chatHistory) {
      if (m.text.startsWith("__DIVIDER__")) {
        const div = document.createElement("div");
        div.className = "bpw-provider-divider";
        div.innerHTML = `<span>${escapeHtml(m.text.slice("__DIVIDER__".length))}</span>`;
        this.chatFeedEl.appendChild(div);
        continue;
      }
      const box = document.createElement("div");
      box.className = `bpw-msg ${m.role}`;
      const meta = `<div class="bpw-msg-meta"><span>${m.role === "user" ? "You" : escapeHtml(m.providerLabel || "Assistant")}</span></div>`;
      const body = `<div class="bpw-msg-body">${renderSimpleMarkdown(m.text)}</div>`;
      let toolsHtml = "";
      if (m.toolCalls?.length) {
        toolsHtml = m.toolCalls
          .map(
            (tc) =>
              `<details class="bpw-tool-card"><summary><span><span class="bpw-dot ${tc.ok ? "ok" : "err"}" style="margin-right:5px;"></span>${escapeHtml(tc.name)}(${escapeHtml(JSON.stringify(tc.args))})</span><span>${tc.durationMs} ms</span></summary><pre>${escapeHtml(tc.result)}</pre></details>`
          )
          .join("");
      }
      box.innerHTML = meta + body + toolsHtml;
      this.chatFeedEl.appendChild(box);
    }
    this.chatFeedEl.scrollTop = this.chatFeedEl.scrollHeight;
  }

  private async sendAiPrompt(): Promise<void> {
    if (this.aiBusy) return;
    const prompt = this.promptInputEl.value.trim();
    if (!prompt) return;
    this.promptInputEl.value = "";
    this.aiBusy = true;

    this.chatHistory.push({
      id: `u_${Date.now()}`,
      role: "user",
      text: prompt,
      timestamp: Date.now(),
    });
    this.renderChatFeed();

    const modelInput = this.aiConfigEl.querySelector('[data-ref="cfg-model"]') as HTMLInputElement | null;
    if (modelInput?.value.trim()) this.aiModel = modelInput.value.trim();

    const apiKeyInput = this.aiConfigEl.querySelector('[data-ref="cfg-apikey"]') as HTMLInputElement | null;
    const hubUrlInput = this.aiConfigEl.querySelector('[data-ref="cfg-hub-url"]') as HTMLInputElement | null;
    const hubTokInput = this.aiConfigEl.querySelector('[data-ref="cfg-hub-token"]') as HTMLInputElement | null;
    const ollamaUrlInput = this.aiConfigEl.querySelector('[data-ref="cfg-ollama-url"]') as HTMLInputElement | null;

    const apiKey = apiKeyInput ? apiKeyInput.value.trim() : await this.aiBridge.vault.loadSecret(this.aiMode);
    if (hubUrlInput?.value) localStorage.setItem("bp_wasm_hub_url", hubUrlInput.value.trim());
    if (ollamaUrlInput?.value) localStorage.setItem("bp_wasm_ollama_url", ollamaUrlInput.value.trim());

    const cfg: AiProviderConfig = {
      mode: this.aiMode,
      model: this.aiModel,
      apiKey,
      hubUrl: hubUrlInput?.value.trim() || localStorage.getItem("bp_wasm_hub_url") || "",
      hubToken: hubTokInput?.value.trim() || "",
      ollamaUrl: ollamaUrlInput?.value.trim() || localStorage.getItem("bp_wasm_ollama_url") || "http://127.0.0.1:11434/v1",
    };

    try {
      const reply = await this.aiBridge.sendPrompt(cfg, prompt, this.chatHistory.slice(0, -1), {
        workspace: this.workspace,
        wasmCore: this.wasmCore,
        activeFile: () => this.activeFile,
        openFileInViewer: async (p, tab) => {
          await this.openFile(p, tab as ViewerTab | undefined);
        },
        refreshWorkspace: async () => {
          await this.refreshFiles();
        },
      });
      this.chatHistory.push(reply);
    } catch (err) {
      this.chatHistory.push({
        id: `err_${Date.now()}`,
        role: "assistant",
        text: `Error: ${err instanceof Error ? err.message : String(err)}`,
        providerLabel: MODE_LABELS[this.aiMode],
        timestamp: Date.now(),
      });
    } finally {
      this.aiBusy = false;
      this.renderChatFeed();
    }
  }
}

const rootEl = document.getElementById("wasm-root");
if (rootEl) {
  const app = new BackplaneWasmApp(rootEl);
  (window as any).__bpWasmApp = app;
  void app.boot();
}
