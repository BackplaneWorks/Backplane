// Pluggable Browser AI Provider Bridge for Backplane WASM Mode.
// Solves feeding Claude / Codex / Gemini into a wholly-in-browser hardware IDE via 3 transports:
//   Mode A — BYOK Direct Browser API (Anthropic direct-browser-access, OpenAI, Google Gemini)
//            with non-extractable Web Crypto AES-GCM CryptoKey stored in IndexedDB.
//   Mode B — Backplane Hub / Cloud OAuth Relay over WebSocket (`data/1` protocol: hello ->
//            turn.start -> streaming turn.delta / turn.done) to reuse existing Claude/Codex/Gemini
//            OAuth sessions with zero API keys in the browser.
//   Mode C — Local Ollama / OpenAI-compatible endpoint (http://127.0.0.1:11434/v1).
// All modes share a unified 6-tool runtime wired directly to the browser's OPFS workspace
// and `bp-wasm-core.wasm` KiCad + SolidCraft state.

import type { OpfsWorkspace } from "./opfs";
import type { BpWasmCore } from "./wasm-core";

export type AiTransportMode = "byok-claude" | "byok-openai" | "byok-gemini" | "hub-relay" | "ollama" | "local-inspector";

export interface AiProviderConfig {
  mode: AiTransportMode;
  model: string;
  /** Encrypted at rest using non-extractable AES-GCM CryptoKey in IndexedDB. */
  apiKey?: string;
  /** Mode B: Backplane Hub WebSocket/HTTPS URL (e.g. https://box.tailnet.ts.net:3799 or ws://127.0.0.1:3799/ws). */
  hubUrl?: string;
  /** Mode B: Paired session token for Hub Relay. */
  hubToken?: string;
  /** Mode B: Optional target thread ID on the Hub. */
  hubThreadId?: string;
  /** Mode C: Ollama / OpenAI-compatible base URL. */
  ollamaUrl?: string;
  /** Optional API endpoint overrides (for testing or corporate proxies). */
  anthropicUrl?: string;
  openaiUrl?: string;
  geminiBaseUrl?: string;
}

export interface ToolCallRecord {
  id: string;
  name: string;
  args: Record<string, unknown>;
  result: string;
  ok: boolean;
  durationMs: number;
}

export interface ChatTurnMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  toolCalls?: ToolCallRecord[];
  providerLabel?: string;
  error?: string;
  timestamp: number;
}

export interface ToolRuntimeContext {
  workspace: OpfsWorkspace;
  wasmCore: BpWasmCore;
  activeFile: () => string | null;
  openFileInViewer: (path: string, tab?: string) => Promise<void>;
  refreshWorkspace: () => Promise<void>;
}

export const DEFAULT_MODELS: Record<AiTransportMode, string> = {
  "byok-claude": "claude-sonnet-4-6",
  "byok-openai": "gpt-4.1",
  "byok-gemini": "gemini-2.5-pro",
  "hub-relay": "hub-default (Claude / Codex / Gemini OAuth)",
  "ollama": "qwen2.5-coder:14b",
  "local-inspector": "bp-wasm-core (Offline Tool Runner)",
};

export const MODE_LABELS: Record<AiTransportMode, string> = {
  "byok-claude": "BYOK · Claude (Anthropic Direct)",
  "byok-openai": "BYOK · Codex / OpenAI Direct",
  "byok-gemini": "BYOK · Gemini Direct",
  "hub-relay": "Hub / Cloud OAuth Relay (WS)",
  "ollama": "Local Ollama / OpenAI-Compat",
  "local-inspector": "Local WASM Inspector (No Key)",
};

// --- Non-Extractable Web Crypto AES-GCM Key Vault in IndexedDB ---

const IDB_NAME = "bp-wasm-key-vault-v2";
const IDB_KEY_STORE = "keys";
const IDB_SECRET_STORE = "secrets";
const MASTER_KEY_ID = "master-aes-gcm-non-extractable";

function openVaultDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(IDB_NAME, 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(IDB_KEY_STORE)) db.createObjectStore(IDB_KEY_STORE);
      if (!db.objectStoreNames.contains(IDB_SECRET_STORE)) db.createObjectStore(IDB_SECRET_STORE);
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error || new Error("IndexedDB open failed"));
  });
}

function idbGet<T>(db: IDBDatabase, store: string, key: string): Promise<T | undefined> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(store, "readonly");
    const req = tx.objectStore(store).get(key);
    req.onsuccess = () => resolve(req.result as T | undefined);
    req.onerror = () => reject(req.error);
  });
}

function idbPut(db: IDBDatabase, store: string, key: string, val: unknown): Promise<void> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(store, "readwrite");
    tx.objectStore(store).put(val, key);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

function idbDelete(db: IDBDatabase, store: string, key: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(store, "readwrite");
    tx.objectStore(store).delete(key);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

function idbClear(db: IDBDatabase, store: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(store, "readwrite");
    tx.objectStore(store).clear();
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
  });
}

export class BrowserKeyVault {
  private memFallback = new Map<string, string>();
  private cachedKey: CryptoKey | null = null;

  private hasIndexedDbVault(): boolean {
    return typeof indexedDB !== "undefined" && typeof crypto !== "undefined" && Boolean(crypto.subtle);
  }

  /** Returns a non-extractable AES-256-GCM CryptoKey persisted only as an opaque handle in IndexedDB. */
  private async getOrCreateMasterKey(db: IDBDatabase): Promise<CryptoKey> {
    if (this.cachedKey) return this.cachedKey;
    const existing = await idbGet<CryptoKey>(db, IDB_KEY_STORE, MASTER_KEY_ID);
    if (existing) {
      this.cachedKey = existing;
      return existing;
    }
    const fresh = await crypto.subtle.generateKey(
      { name: "AES-GCM", length: 256 },
      false, // non-extractable: raw key bytes can never be read by JS
      ["encrypt", "decrypt"]
    );
    await idbPut(db, IDB_KEY_STORE, MASTER_KEY_ID, fresh);
    this.cachedKey = fresh;
    return fresh;
  }

  async saveSecret(slot: string, value: string): Promise<void> {
    if (!value) {
      await this.clearSecret(slot);
      return;
    }
    if (!this.hasIndexedDbVault()) {
      this.memFallback.set(slot, value);
      return;
    }
    const db = await openVaultDb();
    try {
      const key = await this.getOrCreateMasterKey(db);
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const ct = await crypto.subtle.encrypt(
        { name: "AES-GCM", iv },
        key,
        new TextEncoder().encode(value)
      );
      await idbPut(db, IDB_SECRET_STORE, slot, { iv, ct: new Uint8Array(ct) });
    } finally {
      db.close();
    }
  }

  async loadSecret(slot: string): Promise<string> {
    if (!this.hasIndexedDbVault()) {
      return this.memFallback.get(slot) || "";
    }
    const db = await openVaultDb();
    try {
      const rec = await idbGet<{ iv: Uint8Array; ct: Uint8Array }>(db, IDB_SECRET_STORE, slot);
      if (!rec) return "";
      const key = await this.getOrCreateMasterKey(db);
      const pt = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: rec.iv.slice().buffer },
        key,
        rec.ct.slice().buffer
      );
      return new TextDecoder().decode(pt);
    } catch {
      return "";
    } finally {
      db.close();
    }
  }

  async clearSecret(slot: string): Promise<void> {
    this.memFallback.delete(slot);
    if (!this.hasIndexedDbVault()) return;
    const db = await openVaultDb();
    try {
      await idbDelete(db, IDB_SECRET_STORE, slot);
    } finally {
      db.close();
    }
  }

  async clearAll(): Promise<void> {
    this.memFallback.clear();
    if (!this.hasIndexedDbVault()) return;
    const db = await openVaultDb();
    try {
      await idbClear(db, IDB_SECRET_STORE);
    } finally {
      db.close();
    }
  }
}

// --- Unified Tool Definitions & Executor wired to OPFS + WASM ---

export const BROWSER_AI_TOOLS = [
  {
    name: "list_files",
    description: "List all files currently in the browser OPFS hardware project workspace.",
    parameters: { type: "object", properties: {}, required: [] },
  },
  {
    name: "read_file",
    description: "Read a text file from the OPFS workspace (e.g. .kicad_pro, .md, firmware, JSON).",
    parameters: {
      type: "object",
      properties: { path: { type: "string", description: "Relative path in OPFS workspace" } },
      required: ["path"],
    },
  },
  {
    name: "write_file",
    description: "Create or update a text file in the OPFS workspace and refresh Backplane viewers.",
    parameters: {
      type: "object",
      properties: {
        path: { type: "string", description: "Relative path in OPFS workspace" },
        content: { type: "string", description: "Full UTF-8 text content to write" },
      },
      required: ["path", "content"],
    },
  },
  {
    name: "inspect_pcb",
    description: "Run bp-wasm-core.wasm on a .kicad_pcb file in OPFS to inspect board size, layers, BOM, nets, and drills.",
    parameters: {
      type: "object",
      properties: { path: { type: "string", description: "Path to .kicad_pcb in OPFS" } },
      required: ["path"],
    },
  },
  {
    name: "inspect_cad",
    description: "Run bp-wasm-core.wasm on a SolidCraft .sc container in OPFS to inspect role, links, features, and embedded assets.",
    parameters: {
      type: "object",
      properties: { path: { type: "string", description: "Path to .sc file in OPFS" } },
      required: ["path"],
    },
  },
  {
    name: "open_viewer",
    description: "Open a file in the Backplane browser viewer (board, schematic, solid, pcbjam, or code).",
    parameters: {
      type: "object",
      properties: {
        path: { type: "string", description: "Path in OPFS" },
        tab: { type: "string", description: "Optional viewer tab: board | schematic | solid | pcbjam | code" },
      },
      required: ["path"],
    },
  },
] as const;

export async function executeBrowserTool(
  ctx: ToolRuntimeContext,
  name: string,
  args: Record<string, unknown>
): Promise<ToolCallRecord> {
  const t0 = performance.now();
  const id = `tc_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;
  try {
    let resultObj: unknown;
    switch (name) {
      case "list_files": {
        const files = await ctx.workspace.listFiles();
        resultObj = {
          project: ctx.workspace.getProjectName(),
          backend: ctx.workspace.getBackend(),
          files: files.map((f) => ({ path: f.path, kind: f.kind, bytes: f.size })),
        };
        break;
      }
      case "read_file": {
        const path = String(args.path || "");
        const text = await ctx.workspace.readText(path);
        const clipped = text.length > 16_000 ? text.slice(0, 16_000) + "\n… [truncated]" : text;
        resultObj = { path, bytes: text.length, content: clipped };
        break;
      }
      case "write_file": {
        const path = String(args.path || "");
        const content = String(args.content ?? "");
        await ctx.workspace.writeFile(path, content);
        await ctx.refreshWorkspace();
        resultObj = { ok: true, path, bytes: content.length };
        break;
      }
      case "inspect_pcb": {
        const path = String(args.path || "");
        const bytes = await ctx.workspace.readFile(path);
        const summary = ctx.wasmCore.boardSummary(bytes);
        resultObj = {
          path,
          widthMm: summary.widthMm,
          heightMm: summary.heightMm,
          thicknessMm: summary.thicknessMm,
          copperLayers: summary.copperLayers,
          footprintCount: summary.footprintCount,
          netCount: summary.netCount,
          segmentCount: summary.segmentCount,
          viaCount: summary.viaCount,
          holeCount: summary.holeCount,
          bomTop: summary.bom.slice(0, 20),
          netsSample: summary.nets.slice(0, 25),
        };
        break;
      }
      case "inspect_cad": {
        const path = String(args.path || "");
        const bytes = await ctx.workspace.readFile(path);
        if (path.toLowerCase().endsWith(".sc")) {
          const doc = ctx.wasmCore.parseSolidCraft(bytes);
          resultObj = {
            path,
            ok: doc.ok,
            role: doc.role,
            title: doc.title,
            units: doc.units,
            links: doc.links,
            occurrences: doc.occurrences,
            features: doc.features,
            files: doc.files,
          };
        } else {
          resultObj = { path, bytes: bytes.byteLength, note: "Binary/STEP CAD model present in OPFS" };
        }
        break;
      }
      case "open_viewer": {
        const path = String(args.path || "");
        const tab = typeof args.tab === "string" ? args.tab : undefined;
        await ctx.openFileInViewer(path, tab);
        resultObj = { ok: true, opened: path, tab: tab || "auto" };
        break;
      }
      default:
        throw new Error(`Unknown tool: ${name}`);
    }
    return {
      id,
      name,
      args,
      result: JSON.stringify(resultObj, null, 2),
      ok: true,
      durationMs: Math.round(performance.now() - t0),
    };
  } catch (err) {
    return {
      id,
      name,
      args,
      result: JSON.stringify({ error: err instanceof Error ? err.message : String(err) }),
      ok: false,
      durationMs: Math.round(performance.now() - t0),
    };
  }
}

const SYSTEM_PROMPT =
  "You are Backplane Browser AI running directly inside a wholly-in-browser WASM hardware IDE (KiCad + SolidCraft + OPFS). " +
  "Use the provided tools (`list_files`, `read_file`, `write_file`, `inspect_pcb`, `inspect_cad`, `open_viewer`) to inspect real boards, schematics, and SolidCraft assemblies in OPFS before answering. Be concise and engineering-focused.";

export function resolveHubWsUrl(rawUrl: string, token?: string): string {
  const trimmed = rawUrl.trim().replace(/\/+$/, "");
  let wsUrl = trimmed;
  if (wsUrl.startsWith("https://")) wsUrl = "wss://" + wsUrl.slice("https://".length);
  else if (wsUrl.startsWith("http://")) wsUrl = "ws://" + wsUrl.slice("http://".length);
  else if (!wsUrl.startsWith("ws://") && !wsUrl.startsWith("wss://")) wsUrl = "wss://" + wsUrl;
  const u = new URL(wsUrl);
  if (!u.pathname || u.pathname === "/") u.pathname = "/ws";
  if (token) u.searchParams.set("token", token);
  return u.toString();
}

// --- Main Bridge Runner ---

export class BrowserAiBridge {
  readonly vault = new BrowserKeyVault();

  /** Fetch available models from a local Ollama / OpenAI-compatible server. */
  async listOllamaModels(baseUrl: string): Promise<string[]> {
    const clean = baseUrl.replace(/\/+$/, "");
    const resp = await fetch(`${clean}/models`);
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    const data = (await resp.json()) as { data?: { id: string }[] };
    return (data.data || []).map((m) => m.id).filter(Boolean);
  }

  async sendPrompt(
    cfg: AiProviderConfig,
    userPrompt: string,
    history: ChatTurnMessage[],
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void,
    onStreamDelta?: (textSoFar: string) => void
  ): Promise<ChatTurnMessage> {
    const id = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;
    const providerLabel = `${MODE_LABELS[cfg.mode]} · ${cfg.model}`;

    if (cfg.mode === "local-inspector") {
      return this.runLocalInspector(id, providerLabel, userPrompt, ctx, onToolUpdate);
    }
    if (cfg.mode === "hub-relay") {
      return this.runHubRelay(id, providerLabel, cfg, userPrompt, ctx, onToolUpdate, onStreamDelta);
    }
    if (cfg.mode === "byok-claude") {
      return this.runAnthropicDirect(id, providerLabel, cfg, userPrompt, history, ctx, onToolUpdate);
    }
    if (cfg.mode === "byok-openai" || cfg.mode === "ollama") {
      return this.runOpenAiCompatible(id, providerLabel, cfg, userPrompt, history, ctx, onToolUpdate);
    }
    if (cfg.mode === "byok-gemini") {
      return this.runGeminiDirect(id, providerLabel, cfg, userPrompt, history, ctx, onToolUpdate);
    }
    throw new Error(`Unsupported transport mode: ${cfg.mode}`);
  }

  /** Mode 0: Deterministic Local WASM Tool Runner (works offline with zero API keys). */
  private async runLocalInspector(
    id: string,
    providerLabel: string,
    userPrompt: string,
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void
  ): Promise<ChatTurnMessage> {
    const toolCalls: ToolCallRecord[] = [];
    const listTc = await executeBrowserTool(ctx, "list_files", {});
    toolCalls.push(listTc);
    onToolUpdate?.(listTc);

    const files = await ctx.workspace.listFiles();
    const lines: string[] = [];
    const lowerPrompt = userPrompt.toLowerCase();

    const pcb = files.find((f) => f.kind === "pcb");
    const sc = files.find((f) => f.kind === "sc");

    if (pcb && (lowerPrompt.includes("pcb") || lowerPrompt.includes("board") || lowerPrompt.includes("bom") || !lowerPrompt.includes("only cad"))) {
      const pcbTc = await executeBrowserTool(ctx, "inspect_pcb", { path: pcb.path });
      toolCalls.push(pcbTc);
      onToolUpdate?.(pcbTc);
      const parsed = JSON.parse(pcbTc.result);
      if (parsed.widthMm !== undefined) {
        lines.push(
          `**PCB Analysis (${pcb.path}):** ${parsed.widthMm} × ${parsed.heightMm} mm · ${parsed.copperLayers} copper layers · ${parsed.thicknessMm} mm thick · **${parsed.footprintCount} footprints**, **${parsed.netCount} nets**, ${parsed.segmentCount} segments, ${parsed.viaCount} vias, ${parsed.holeCount} drill holes.`
        );
      }
    }

    if (sc) {
      const cadTc = await executeBrowserTool(ctx, "inspect_cad", { path: sc.path });
      toolCalls.push(cadTc);
      onToolUpdate?.(cadTc);
      const parsed = JSON.parse(cadTc.result);
      if (parsed.ok) {
        lines.push(
          `**SolidCraft CAD (${sc.path}):** ${parsed.title} (${parsed.role}, ${parsed.units}) · ${(parsed.links || []).length} linked parts · ${(parsed.features || []).length} features · ${(parsed.files || []).length} container entries.`
        );
      }
    }

    if (lines.length === 0) {
      lines.push(`Workspace has ${files.length} files in ${ctx.workspace.getBackend().toUpperCase()}.`);
    }
    lines.push(
      "\n_Switch the provider selector above to **BYOK Claude / OpenAI / Gemini**, **Hub OAuth Relay**, or **Local Ollama** to run live LLM reasoning with these exact OPFS + WASM tools._"
    );

    return {
      id,
      role: "assistant",
      text: lines.join("\n\n"),
      toolCalls,
      providerLabel,
      timestamp: Date.now(),
    };
  }

  /** Mode A1: Anthropic Claude Direct Browser API (`anthropic-dangerous-direct-browser-access: true`). */
  private async runAnthropicDirect(
    id: string,
    providerLabel: string,
    cfg: AiProviderConfig,
    userPrompt: string,
    history: ChatTurnMessage[],
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void
  ): Promise<ChatTurnMessage> {
    if (!cfg.apiKey) throw new Error("Enter your Anthropic API key (stored encrypted in your IndexedDB vault).");
    const endpoint = cfg.anthropicUrl || "https://api.anthropic.com/v1/messages";
    const tools = BROWSER_AI_TOOLS.map((t) => ({
      name: t.name,
      description: t.description,
      input_schema: t.parameters,
    }));
    const messages: any[] = history.slice(-8).map((m) => ({ role: m.role, content: m.text }));
    messages.push({ role: "user", content: userPrompt });

    const toolCalls: ToolCallRecord[] = [];
    for (let step = 0; step < 5; step++) {
      const resp = await fetch(endpoint, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-api-key": cfg.apiKey,
          "anthropic-version": "2023-06-01",
          "anthropic-dangerous-direct-browser-access": "true",
        },
        body: JSON.stringify({
          model: cfg.model || DEFAULT_MODELS["byok-claude"],
          max_tokens: 2048,
          system: SYSTEM_PROMPT,
          tools,
          messages,
        }),
      });
      if (!resp.ok) {
        const body = await resp.text();
        throw new Error(`Anthropic API ${resp.status}: ${body.slice(0, 240)}`);
      }
      const data = (await resp.json()) as { content: any[]; stop_reason?: string };
      const blocks = data.content || [];
      const uses = blocks.filter((b) => b.type === "tool_use");
      if (uses.length === 0) {
        const text = blocks.filter((b) => b.type === "text").map((b) => b.text).join("\n");
        return { id, role: "assistant", text: text || "(empty response)", toolCalls, providerLabel, timestamp: Date.now() };
      }
      messages.push({ role: "assistant", content: blocks });
      const results: any[] = [];
      for (const u of uses) {
        const rec = await executeBrowserTool(ctx, u.name, u.input || {});
        toolCalls.push(rec);
        onToolUpdate?.(rec);
        results.push({ type: "tool_result", tool_use_id: u.id, content: rec.result, is_error: !rec.ok });
      }
      messages.push({ role: "user", content: results });
    }
    return { id, role: "assistant", text: "Reached tool-call turn limit.", toolCalls, providerLabel, timestamp: Date.now() };
  }

  /** Mode A2 & Mode C: OpenAI Direct API or Local Ollama / OpenAI-compatible endpoint. */
  private async runOpenAiCompatible(
    id: string,
    providerLabel: string,
    cfg: AiProviderConfig,
    userPrompt: string,
    history: ChatTurnMessage[],
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void
  ): Promise<ChatTurnMessage> {
    const isOllama = cfg.mode === "ollama";
    if (!isOllama && !cfg.apiKey) {
      throw new Error("Enter your OpenAI API key (stored encrypted in your IndexedDB vault).");
    }
    const base = isOllama
      ? (cfg.ollamaUrl || "http://127.0.0.1:11434/v1").replace(/\/+$/, "")
      : (cfg.openaiUrl || "https://api.openai.com/v1").replace(/\/+$/, "");

    const tools = BROWSER_AI_TOOLS.map((t) => ({
      type: "function",
      function: { name: t.name, description: t.description, parameters: t.parameters },
    }));

    const messages: any[] = [
      { role: "system", content: SYSTEM_PROMPT },
      ...history.slice(-8).map((m) => ({ role: m.role, content: m.text })),
      { role: "user", content: userPrompt },
    ];

    const headers: Record<string, string> = { "content-type": "application/json" };
    if (cfg.apiKey) headers.authorization = `Bearer ${cfg.apiKey}`;

    const toolCalls: ToolCallRecord[] = [];
    for (let step = 0; step < 5; step++) {
      const resp = await fetch(`${base}/chat/completions`, {
        method: "POST",
        headers,
        body: JSON.stringify({
          model: cfg.model || DEFAULT_MODELS[cfg.mode],
          messages,
          tools,
        }),
      });
      if (!resp.ok) {
        const body = await resp.text();
        throw new Error(`${isOllama ? "Ollama" : "OpenAI"} API ${resp.status}: ${body.slice(0, 240)}`);
      }
      const data = (await resp.json()) as { choices?: { message?: any }[] };
      const msg = data.choices?.[0]?.message;
      if (!msg) throw new Error("Empty response from chat completions endpoint");
      const calls = msg.tool_calls || [];
      if (calls.length === 0) {
        return { id, role: "assistant", text: msg.content || "(empty response)", toolCalls, providerLabel, timestamp: Date.now() };
      }
      messages.push(msg);
      for (const c of calls) {
        let parsedArgs: Record<string, unknown> = {};
        try {
          parsedArgs = typeof c.function?.arguments === "string" ? JSON.parse(c.function.arguments) : (c.function?.arguments || {});
        } catch {
          parsedArgs = {};
        }
        const rec = await executeBrowserTool(ctx, c.function?.name || "", parsedArgs);
        toolCalls.push(rec);
        onToolUpdate?.(rec);
        messages.push({ role: "tool", tool_call_id: c.id, content: rec.result });
      }
    }
    return { id, role: "assistant", text: "Reached tool-call turn limit.", toolCalls, providerLabel, timestamp: Date.now() };
  }

  /** Mode A3: Google Gemini Direct Browser API (`generativelanguage.googleapis.com`). */
  private async runGeminiDirect(
    id: string,
    providerLabel: string,
    cfg: AiProviderConfig,
    userPrompt: string,
    history: ChatTurnMessage[],
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void
  ): Promise<ChatTurnMessage> {
    if (!cfg.apiKey) throw new Error("Enter your Gemini API key (stored encrypted in your IndexedDB vault).");
    const model = cfg.model || DEFAULT_MODELS["byok-gemini"];
    const base = (cfg.geminiBaseUrl || "https://generativelanguage.googleapis.com/v1beta").replace(/\/+$/, "");
    const url = `${base}/models/${encodeURIComponent(model)}:generateContent?key=${encodeURIComponent(cfg.apiKey)}`;

    const contents: any[] = history.slice(-8).map((m) => ({
      role: m.role === "assistant" ? "model" : "user",
      parts: [{ text: m.text }],
    }));
    contents.push({ role: "user", parts: [{ text: userPrompt }] });

    const tools = [{ functionDeclarations: BROWSER_AI_TOOLS.map((t) => ({ name: t.name, description: t.description, parameters: t.parameters })) }];

    const toolCalls: ToolCallRecord[] = [];
    for (let step = 0; step < 5; step++) {
      const resp = await fetch(url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          systemInstruction: { parts: [{ text: SYSTEM_PROMPT }] },
          contents,
          tools,
        }),
      });
      if (!resp.ok) {
        const body = await resp.text();
        throw new Error(`Gemini API ${resp.status}: ${body.slice(0, 240)}`);
      }
      const data = (await resp.json()) as { candidates?: { content?: { parts?: any[] } }[] };
      const parts = data.candidates?.[0]?.content?.parts || [];
      const calls = parts.filter((p) => p.functionCall);
      if (calls.length === 0) {
        const text = parts.filter((p) => typeof p.text === "string").map((p) => p.text).join("\n");
        return { id, role: "assistant", text: text || "(empty response)", toolCalls, providerLabel, timestamp: Date.now() };
      }
      contents.push({ role: "model", parts });
      const responseParts: any[] = [];
      for (const c of calls) {
        const fc = c.functionCall;
        const rec = await executeBrowserTool(ctx, fc.name, fc.args || {});
        toolCalls.push(rec);
        onToolUpdate?.(rec);
        responseParts.push({
          functionResponse: { name: fc.name, response: { output: rec.result } },
        });
      }
      contents.push({ role: "user", parts: responseParts });
    }
    return { id, role: "assistant", text: "Reached tool-call turn limit.", toolCalls, providerLabel, timestamp: Date.now() };
  }

  /**
   * Mode B: Real Backplane Hub / Cloud OAuth Relay over WebSocket (`data/1` JSON RPC).
   * Connects to `<hubUrl>/ws`, authenticates via hello/token, attaches live OPFS + WASM
   * workspace summary, dispatches `turn.start`, streams `turn.delta` / `entry` chunks,
   * and resolves cleanly on `turn.done` / `turn.end` (or Hub tool callback requests).
   */
  private async runHubRelay(
    id: string,
    providerLabel: string,
    cfg: AiProviderConfig,
    userPrompt: string,
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void,
    onStreamDelta?: (textSoFar: string) => void
  ): Promise<ChatTurnMessage> {
    const rawUrl = (cfg.hubUrl || "").trim();
    if (!rawUrl) {
      throw new Error("Enter your Backplane Hub URL (e.g. https://box.tailnet.ts.net:3799 or ws://127.0.0.1:3799/ws) to relay through your existing Claude/Codex/Gemini OAuth sessions.");
    }

    const toolCalls: ToolCallRecord[] = [];
    const listTc = await executeBrowserTool(ctx, "list_files", {});
    toolCalls.push(listTc);
    onToolUpdate?.(listTc);

    // Attach active PCB/CAD summary from WASM so the remote Hub agent has full context
    const active = ctx.activeFile();
    let contextBlock = `OPFS Workspace (${ctx.workspace.getProjectName()}):\n${listTc.result}`;
    if (active?.endsWith(".kicad_pcb")) {
      const pcbTc = await executeBrowserTool(ctx, "inspect_pcb", { path: active });
      toolCalls.push(pcbTc);
      onToolUpdate?.(pcbTc);
      contextBlock += `\n\nActive PCB Summary:\n${pcbTc.result}`;
    } else if (active?.endsWith(".sc")) {
      const cadTc = await executeBrowserTool(ctx, "inspect_cad", { path: active });
      toolCalls.push(cadTc);
      onToolUpdate?.(cadTc);
      contextBlock += `\n\nActive SolidCraft CAD Summary:\n${cadTc.result}`;
    }

    const wsUrl = resolveHubWsUrl(rawUrl, cfg.hubToken);
    const fullPrompt = `${userPrompt}\n\n<browser_opfs_context>\n${contextBlock}\n</browser_opfs_context>`;

    const transcript = await new Promise<string>((resolve, reject) => {
      const ws = new WebSocket(wsUrl);
      let acc = "";
      let reqId = 1;
      let settled = false;
      const timer = setTimeout(() => {
        if (!settled) {
          settled = true;
          try { ws.close(); } catch { /* ignore */ }
          reject(new Error(`Hub WebSocket relay timed out after 30s (${wsUrl})`));
        }
      }, 30_000);

      const finish = (err?: Error) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        try { ws.close(); } catch { /* ignore */ }
        if (err) reject(err);
        else resolve(acc || "(Hub turn completed with empty transcript)");
      };

      const sendRpc = (m: string, p: Record<string, unknown>) => {
        // Native Backplane Hub `data/1` wire format (`{ id, m, p }` matching `web/src/ws.ts`)
        ws.send(JSON.stringify({ id: reqId++, m, p }));
      };

      const targetThread = cfg.hubThreadId || "browser-wasm-relay";

      ws.addEventListener("open", () => {
        sendRpc("subscribe", {
          topic: "thread",
          thread: targetThread,
          token: cfg.hubToken || undefined,
        });
      });

      ws.addEventListener("message", async (ev) => {
        let frame: any;
        try {
          frame = JSON.parse(typeof ev.data === "string" ? ev.data : new TextDecoder().decode(ev.data as ArrayBuffer));
        } catch {
          return;
        }

        // Subscribe ack -> send `message.send` on the thread
        if (frame.id === 1) {
          if (frame.error || frame.ok === false) {
            finish(new Error(`Hub subscribe failed: ${frame.error?.message || frame.err || JSON.stringify(frame)}`));
            return;
          }
          sendRpc("message.send", {
            thread: frame.result?.thread || frame.d?.thread || targetThread,
            text: fullPrompt,
            model: cfg.model || undefined,
          });
          return;
        }

        // message.send RPC error
        if (frame.id === 2 && (frame.error || frame.ok === false)) {
          finish(new Error(`Hub message.send failed: ${frame.error?.message || frame.err || JSON.stringify(frame)}`));
          return;
        }

        // Native Backplane Hub `data/1` push frames (`{ t: "d", k: "text"|"entry"|"done", d }`) + tool callbacks
        if (frame.t === "d") {
          const k = String(frame.k || "");
          const d = frame.d || {};
          if (k === "text" || k === "delta") {
            const chunk = String(d.text ?? d.delta ?? "");
            if (chunk) {
              acc += chunk;
              onStreamDelta?.(acc);
            }
          } else if (k === "entry" && d.role === "assistant") {
            const finalTxt = String(d.text ?? "");
            if (finalTxt) acc = finalTxt;
            if (d.done !== false) finish();
          } else if (k === "tool.call" && d.name) {
            const rec = await executeBrowserTool(ctx, String(d.name), (d.args as Record<string, unknown>) || {});
            toolCalls.push(rec);
            onToolUpdate?.(rec);
            sendRpc("tool.result", { callId: d.callId, ok: rec.ok, result: rec.result });
          } else if (k === "done" || k === "turn.done" || k === "settled") {
            finish();
          } else if (k === "error") {
            finish(new Error(String(d.message || d.error || "Hub turn failed")));
          }
          return;
        }

        // Compatibility push events
        const evType = frame.t || frame.event || frame.type || "";
        if (evType === "turn.delta" || evType === "delta" || evType === "text") {
          const chunk = String(frame.text ?? frame.delta ?? frame.data?.text ?? "");
          if (chunk) {
            acc += chunk;
            onStreamDelta?.(acc);
          }
        } else if (evType === "turn.done" || evType === "turn.end" || evType === "done") {
          const finalTxt = String(frame.text ?? frame.data?.text ?? "");
          if (finalTxt && !acc) acc = finalTxt;
          finish();
        } else if (evType === "turn.error" || evType === "error") {
          finish(new Error(String(frame.message || frame.error || "Hub turn failed")));
        }
      });

      ws.addEventListener("error", () => {
        finish(new Error(`Could not connect to Backplane Hub WebSocket at ${wsUrl}`));
      });

      ws.addEventListener("close", (ev) => {
        if (!settled) {
          if (acc) finish();
          else finish(new Error(`Hub WebSocket closed before turn completed (code ${ev.code})`));
        }
      });
    });

    return {
      id,
      role: "assistant",
      text: transcript,
      toolCalls,
      providerLabel,
      timestamp: Date.now(),
    };
  }
}
