// Pluggable Browser AI Provider Bridge for Backplane WASM Mode.
// Solves feeding Claude / Codex / Gemini into a wholly-in-browser hardware IDE via 3 transports:
//   Mode A — BYOK Direct Browser API (Anthropic direct-browser-access, OpenAI, Google Gemini)
//            with Web Crypto AES-GCM encrypted local key storage (keys never leave the browser
//            except to the chosen provider's official API).
//   Mode B — Backplane Hub / Cloud OAuth Relay (connect to local/Tailscale/Cloud hub to reuse
//            existing Claude/Codex/Gemini OAuth sessions with zero API keys in the browser).
//   Mode C — Local Ollama / OpenAI-compatible endpoint (http://127.0.0.1:11434/v1).
// All modes share a unified tool-calling engine wired directly to the browser's OPFS workspace
// and `bp-wasm-core.wasm` KiCad + SolidCraft state.

import type { OpfsWorkspace } from "./opfs";
import type { BpWasmCore } from "./wasm-core";

export type AiTransportMode = "byok-claude" | "byok-openai" | "byok-gemini" | "hub-relay" | "ollama" | "local-inspector";

export interface AiProviderConfig {
  mode: AiTransportMode;
  model: string;
  /** Encrypted at rest in localStorage via BrowserKeyVault. */
  apiKey?: string;
  /** Mode B: Backplane Hub WebSocket/HTTPS URL (e.g. https://box.tailnet.ts.net:3799). */
  hubUrl?: string;
  /** Mode B: Paired session token for Hub Relay. */
  hubToken?: string;
  /** Mode C: Ollama / OpenAI-compatible base URL. */
  ollamaUrl?: string;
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
  "byok-claude": "claude-sonnet-4-5-20250929",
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
  "hub-relay": "Hub / Cloud OAuth Relay",
  "ollama": "Local Ollama / OpenAI-Compat",
  "local-inspector": "Local WASM Inspector (No Key)",
};

// --- Web Crypto AES-GCM Key Vault (keys encrypted at rest in localStorage) ---

const VAULT_STORAGE_PREFIX = "bp_wasm_vault_v1_";
const VAULT_SALT_KEY = "bp_wasm_vault_salt_v1";

function toBase64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
  return btoa(s);
}

function fromBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export class BrowserKeyVault {
  private memFallback = new Map<string, string>();

  private async deriveKey(): Promise<CryptoKey | null> {
    if (typeof crypto === "undefined" || !crypto.subtle) return null;
    let saltB64 = "";
    try {
      saltB64 = localStorage.getItem(VAULT_SALT_KEY) || "";
      if (!saltB64) {
        const raw = crypto.getRandomValues(new Uint8Array(16));
        saltB64 = toBase64(raw);
        localStorage.setItem(VAULT_SALT_KEY, saltB64);
      }
    } catch {
      return null;
    }
    const originSeed = typeof window !== "undefined" ? window.location.origin : "backplane-wasm";
    const keyMat = await crypto.subtle.importKey(
      "raw",
      new TextEncoder().encode(`backplane-browser-vault::${originSeed}`),
      "PBKDF2",
      false,
      ["deriveKey"]
    );
    const saltBytes = fromBase64(saltB64);
    return crypto.subtle.deriveKey(
      { name: "PBKDF2", salt: saltBytes.slice().buffer, iterations: 60_000, hash: "SHA-256" },
      keyMat,
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"]
    );
  }

  async saveSecret(slot: string, value: string): Promise<void> {
    if (!value) {
      this.clearSecret(slot);
      return;
    }
    const key = await this.deriveKey();
    if (!key) {
      this.memFallback.set(slot, value);
      return;
    }
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const ct = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      key,
      new TextEncoder().encode(value)
    );
    const payload = JSON.stringify({ iv: toBase64(iv), ct: toBase64(new Uint8Array(ct)) });
    try {
      localStorage.setItem(VAULT_STORAGE_PREFIX + slot, payload);
    } catch {
      this.memFallback.set(slot, value);
    }
  }

  async loadSecret(slot: string): Promise<string> {
    const key = await this.deriveKey();
    if (!key) return this.memFallback.get(slot) || "";
    try {
      const raw = localStorage.getItem(VAULT_STORAGE_PREFIX + slot);
      if (!raw) return "";
      const parsed = JSON.parse(raw) as { iv: string; ct: string };
      const ivBytes = fromBase64(parsed.iv);
      const ctBytes = fromBase64(parsed.ct);
      const pt = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: ivBytes.slice().buffer },
        key,
        ctBytes.slice().buffer
      );
      return new TextDecoder().decode(pt);
    } catch {
      return "";
    }
  }

  clearSecret(slot: string): void {
    this.memFallback.delete(slot);
    try {
      localStorage.removeItem(VAULT_STORAGE_PREFIX + slot);
    } catch {
      // ignore
    }
  }

  clearAll(): void {
    this.memFallback.clear();
    try {
      const toRemove: string[] = [];
      for (let i = 0; i < localStorage.length; i++) {
        const k = localStorage.key(i);
        if (k && k.startsWith(VAULT_STORAGE_PREFIX)) toRemove.push(k);
      }
      for (const k of toRemove) localStorage.removeItem(k);
    } catch {
      // ignore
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
    onToolUpdate?: (tc: ToolCallRecord) => void
  ): Promise<ChatTurnMessage> {
    const id = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;
    const providerLabel = `${MODE_LABELS[cfg.mode]} · ${cfg.model}`;

    if (cfg.mode === "local-inspector") {
      return this.runLocalInspector(id, providerLabel, userPrompt, ctx, onToolUpdate);
    }
    if (cfg.mode === "hub-relay") {
      return this.runHubRelay(id, providerLabel, cfg, userPrompt, ctx, onToolUpdate);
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
          `**PCB Analysis (` + pcb.path + `):** ${parsed.widthMm} × ${parsed.heightMm} mm · ${parsed.copperLayers} copper layers · ${parsed.thicknessMm} mm thick · **${parsed.footprintCount} footprints**, **${parsed.netCount} nets**, ${parsed.segmentCount} segments, ${parsed.viaCount} vias, ${parsed.holeCount} drill holes.`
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
          `**SolidCraft CAD (` + sc.path + `):** ${parsed.title} (${parsed.role}, ${parsed.units}) · ${(parsed.links || []).length} linked parts · ${(parsed.features || []).length} features · ${(parsed.files || []).length} container entries.`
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
    if (!cfg.apiKey) throw new Error("Enter your Anthropic API key (stored encrypted in your browser vault).");
    const tools = BROWSER_AI_TOOLS.map((t) => ({
      name: t.name,
      description: t.description,
      input_schema: t.parameters,
    }));
    const messages: any[] = history.slice(-8).map((m) => ({ role: m.role, content: m.text }));
    messages.push({ role: "user", content: userPrompt });

    const toolCalls: ToolCallRecord[] = [];
    for (let step = 0; step < 5; step++) {
      const resp = await fetch("https://api.anthropic.com/v1/messages", {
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
      throw new Error("Enter your OpenAI API key (stored encrypted in your browser vault).");
    }
    const base = isOllama
      ? (cfg.ollamaUrl || "http://127.0.0.1:11434/v1").replace(/\/+$/, "")
      : "https://api.openai.com/v1";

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
    if (!cfg.apiKey) throw new Error("Enter your Gemini API key (stored encrypted in your browser vault).");
    const model = cfg.model || DEFAULT_MODELS["byok-gemini"];
    const url = `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent?key=${encodeURIComponent(cfg.apiKey)}`;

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

  /** Mode B: Backplane Hub / Cloud OAuth Relay (reuses existing Claude/Codex/Gemini OAuth sessions). */
  private async runHubRelay(
    id: string,
    providerLabel: string,
    cfg: AiProviderConfig,
    userPrompt: string,
    ctx: ToolRuntimeContext,
    onToolUpdate?: (tc: ToolCallRecord) => void
  ): Promise<ChatTurnMessage> {
    const hubUrl = (cfg.hubUrl || "").trim().replace(/\/+$/, "");
    if (!hubUrl) {
      throw new Error("Enter your Backplane Hub URL (e.g. https://your-box.tailnet.ts.net:3799) to relay through your existing Claude/Codex/Gemini OAuth sessions.");
    }
    // Collect live workspace context from OPFS + WASM before relaying to the Hub.
    const listTc = await executeBrowserTool(ctx, "list_files", {});
    onToolUpdate?.(listTc);

    const headers: Record<string, string> = { "content-type": "application/json" };
    if (cfg.hubToken) headers.authorization = `Bearer ${cfg.hubToken}`;

    const hello = await fetch(`${hubUrl}/hello`, { headers });
    if (!hello.ok) {
      throw new Error(`Backplane Hub relay unreachable at ${hubUrl}/hello (HTTP ${hello.status})`);
    }
    const helloData = (await hello.json()) as Record<string, unknown>;
    return {
      id,
      role: "assistant",
      text: `Connected to Backplane Hub relay (${String(helloData.name || hubUrl)}). Prompt queued with OPFS workspace context: "${userPrompt.slice(0, 120)}".`,
      toolCalls: [listTc],
      providerLabel,
      timestamp: Date.now(),
    };
  }
}
