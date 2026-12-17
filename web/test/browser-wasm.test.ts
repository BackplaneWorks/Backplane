import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { buildZipArchive, classifyFileKind, crc32, normalizeRelPath, OpfsWorkspace } from "../src/browser-mode/opfs";
import { BpWasmCore, schematicProject } from "../src/browser-mode/wasm-core";
import { parseStlMesh } from "../src/browser-mode/solidcraft-wasm";
import { deriveControlUrl, validateSeparateOrigin } from "../src/browser-mode/pcbjam-bridge";
import { BrowserAiBridge, executeBrowserTool, resolveHubWsUrl, type ToolRuntimeContext } from "../src/browser-mode/ai-bridge";

const ROOT = resolve(import.meta.dir, "../..");
const WASM_BIN = resolve(ROOT, "web/vendor/bp-wasm-core/bp-wasm-core.wasm");
const PCB_FIXTURE = resolve(ROOT, "test/files/fixtures/plot/ecc83-pp.kicad_pcb");
const SCH_FIXTURE = resolve(ROOT, "test/files/fixtures/plot/ecc83-pp.kicad_sch");
const STEP_FIXTURE = resolve(ROOT, "test/files/fixtures/mesh/bracket.step");

describe("Browser WASM OPFS workspace & ZIP export", () => {
  test("classifies hardware file kinds and normalizes paths safely", () => {
    expect(classifyFileKind("board.kicad_pcb")).toBe("pcb");
    expect(classifyFileKind("sheet.kicad_sch")).toBe("sch");
    expect(classifyFileKind("mech/enclosure.sc")).toBe("sc");
    expect(classifyFileKind("mech/bracket.step")).toBe("step");
    expect(classifyFileKind("src/main.rs")).toBe("code");
    expect(normalizeRelPath("/mech/../mech/./bracket.step")).toBe("mech/bracket.step");
    expect(normalizeRelPath("..\\foo\\bar.kicad_pcb")).toBe("foo/bar.kicad_pcb");
  });

  test("reads, writes, lists, deletes, and exports valid ZIP archives", async () => {
    const ws = new OpfsWorkspace();
    await ws.init();
    await ws.writeFile("notes.md", "# Hardware Notes\n");
    await ws.writeFile("mech/spec.json", JSON.stringify({ units: "mm" }));

    expect(await ws.readText("notes.md")).toBe("# Hardware Notes\n");
    const list = await ws.listFiles();
    expect(list.map((f) => f.path)).toEqual(["mech/spec.json", "notes.md"]);

    const zip = await ws.exportZip();
    expect(zip[0]).toBe(0x50);
    expect(zip[1]).toBe(0x4b);
    expect(zip[2]).toBe(0x03);
    expect(zip[3]).toBe(0x04);
    expect(crc32(new TextEncoder().encode("123456789"))).toBe(0xcbf43926);

    await ws.deleteFile("notes.md");
    expect(await ws.exists("notes.md")).toBe(false);
  });
});

describe("CAD parsers & PCBJam separate-origin security boundary", () => {
  test("parses ASCII STL into valid WebGL triangle buffers", () => {
    const ascii = `solid tri
      facet normal 0 0 1
        outer loop
          vertex 0 0 0
          vertex 10 0 0
          vertex 0 10 0
        endloop
      endfacet
    endsolid tri`;
    const mesh = parseStlMesh(new TextEncoder().encode(ascii));
    expect(mesh.triCount).toBe(1);
    expect(mesh.positions.length).toBe(9);
    expect(mesh.radius).toBeGreaterThan(0);
  });

  test("PCBJam separate-origin guard blocks same-origin and non-http protocols", () => {
    const ok = validateSeparateOrigin("http://127.0.0.1:4174/vendor-gpl/pcbjam/index.html", "http://127.0.0.1:4173");
    expect(ok.ok).toBe(true);
    expect(ok.resolvedOrigin).toBe("http://127.0.0.1:4174");

    const samePort = validateSeparateOrigin("http://127.0.0.1:4173/vendor-gpl/pcbjam/index.html", "http://127.0.0.1:4173");
    expect(samePort.ok).toBe(false);
    expect(samePort.reason).toContain("Refused same-origin mount");

    const relPath = validateSeparateOrigin("/vendor-gpl/pcbjam/index.html", "http://127.0.0.1:4173");
    expect(relPath.ok).toBe(false);

    const jsProto = validateSeparateOrigin("javascript:alert(1)", "http://127.0.0.1:4173");
    expect(jsProto.ok).toBe(false);

    expect(deriveControlUrl("http://127.0.0.1:4174/vendor-gpl/pcbjam/index.html", "__status")).toBe(
      "http://127.0.0.1:4174/vendor-gpl/pcbjam/__status"
    );
    expect(deriveControlUrl("http://127.0.0.1:4174/vendor-gpl/pcbjam/index.html?bp_file=a.kicad_pcb", "__install")).toBe(
      "http://127.0.0.1:4174/vendor-gpl/pcbjam/__install"
    );
    expect(deriveControlUrl("https://example.com/other/index.html", "__status")).toBeNull();
  });
});

describe("bp-wasm-core.wasm + malformed file handling", () => {
  test("browser-only schematic plots honor the project and default to Small", async () => {
    const pro = "boards/root.kicad_pro";
    expect(schematicProject("boards/sub/child.kicad_sch", [pro])).toBe(pro);
    expect(schematicProject("boards/root.kicad_sch", [pro, "boards/b.kicad_pro"])).toBe(pro);
    expect(schematicProject("boards/child.kicad_sch", [pro, "boards/b.kicad_pro"])).toBeUndefined();
    const core = new BpWasmCore();
    await core.loadFromBytes(readFileSync(WASM_BIN));
    const encode = (s: string) => new TextEncoder().encode(s);
    const sheet = encode("(kicad_sch (bus (pts (xy 0 5)(xy 10 5))) (wire (pts (xy 5 0)(xy 5 10))))");
    const points = (n?: number) => {
      const project = n === undefined ? undefined : encode(JSON.stringify({schematic:{drawing:{hop_over_size_choice:n}}}));
      return core.parseSch(sheet, "root.kicad_sch", false, project).frame.chunks.find(c => c.layer === 12)!.pts;
    };
    expect(points(0).length).toBe(4);
    expect(points()).toEqual(points(2));
    expect(points()[27]).toBe(4162); // 5 mm minus 33 mil
    expect(points(3)[27]).toBeLessThan(points()[27]);
    expect(points(4)[27]).toBeLessThan(points(3)[27]);
  });

  test("loads real bp-wasm-core.wasm, parses KiCad/SolidCraft, and rejects malformed files cleanly", async () => {
    if (!existsSync(WASM_BIN)) {
      throw new Error(`Missing compiled ${WASM_BIN} — run scripts/build-wasm-core.sh`);
    }
    const core = new BpWasmCore();
    await core.loadFromBytes(readFileSync(WASM_BIN));
    expect(core.isLoaded()).toBe(true);
    expect(core.getVersion()).toBe("16.4.0");

    const pcbBytes = new Uint8Array(readFileSync(PCB_FIXTURE));
    const pcbPlot = core.parsePcb(pcbBytes, "ecc83-pp.kicad_pcb", false);
    expect(pcbPlot.frame.fam).toBe("pcb");
    expect(pcbPlot.frame.chunks.length).toBeGreaterThan(5);
    expect(pcbPlot.layers.some((l) => l.name === "Edge.Cuts")).toBe(true);

    const summary = core.boardSummary(pcbBytes);
    expect(summary.ok).toBe(true);
    expect(summary.widthMm).toBeGreaterThan(10);
    expect(summary.footprintCount).toBeGreaterThan(5);

    const schBytes = new Uint8Array(readFileSync(SCH_FIXTURE));
    const schPlot = core.parseSch(schBytes, "ecc83-pp.kicad_sch", false);
    expect(schPlot.frame.fam).toBe("sch");
    expect(schPlot.pieceCount).toBeGreaterThan(500);

    // Malformed PCB & malformed .sc error paths
    expect(() => core.parsePcb(new TextEncoder().encode("(kicad_pcb (unclosed"), "bad.kicad_pcb")).toThrow();
    const badSc = core.parseSolidCraft(new TextEncoder().encode("not a zip"));
    expect(badSc.ok).toBe(false);
    expect(badSc.role).toBe("broken");
  });
});

describe("Browser AI Provider Bridge (BYOK Claude/OpenAI/Gemini + Hub WS Relay + Ollama)", () => {
  async function makeCtx(): Promise<ToolRuntimeContext> {
    const core = new BpWasmCore();
    await core.loadFromBytes(readFileSync(WASM_BIN));
    const ws = new OpfsWorkspace();
    await ws.init();
    await ws.writeFile("ecc83-pp.kicad_pcb", new Uint8Array(readFileSync(PCB_FIXTURE)));
    const enc = new TextEncoder();
    const scZip = buildZipArchive([
      { name: "container.json", data: enc.encode('{"format":"solidcraft-container/1"}') },
      { name: "document.json", data: enc.encode(JSON.stringify({ name: "Bracket Assembly", units: "mm", links: {} })) },
      { name: "blobs/bracket.step", data: new Uint8Array(readFileSync(STEP_FIXTURE)) },
    ]);
    await ws.writeFile("mech/enclosure.sc", scZip);
    await ws.writeFile("README.md", "# Demo Project\n");
    return {
      workspace: ws,
      wasmCore: core,
      activeFile: () => "ecc83-pp.kicad_pcb",
      openFileInViewer: async () => {},
      refreshWorkspace: async () => {},
    };
  }

  test("Mode A1: Anthropic Direct Browser API sends direct-browser header & executes inspect_pcb tool loop", async () => {
    const ctx = await makeCtx();
    let seenBrowserHeader = "";
    let step = 0;
    const srv = Bun.serve({
      port: 0,
      async fetch(req) {
        seenBrowserHeader = req.headers.get("anthropic-dangerous-direct-browser-access") || "";
        const body = (await req.json()) as any;
        step++;
        if (step === 1) {
          return Response.json({
            content: [{ type: "tool_use", id: "tu_1", name: "inspect_pcb", input: { path: "ecc83-pp.kicad_pcb" } }],
          });
        }
        const toolMsg = body.messages[body.messages.length - 1];
        const parsed = JSON.parse(toolMsg.content[0].content);
        return Response.json({
          content: [{ type: "text", text: `Verified board ${parsed.widthMm}x${parsed.heightMm}mm (${parsed.footprintCount} footprints).` }],
        });
      },
    });
    try {
      const bridge = new BrowserAiBridge();
      const reply = await bridge.sendPrompt(
        { mode: "byok-claude", model: "claude-sonnet-4-5-20250929", apiKey: "sk-ant-test", anthropicUrl: srv.url.toString() },
        "Check PCB size",
        [],
        ctx
      );
      expect(seenBrowserHeader).toBe("true");
      expect(reply.toolCalls?.length).toBe(1);
      expect(reply.toolCalls?.[0].name).toBe("inspect_pcb");
      expect(reply.text).toContain("52.07x46.35mm");
    } finally {
      srv.stop(true);
    }
  });

  test("Mode A2 & C: OpenAI / Ollama executes write_file tool into OPFS and lists Ollama models", async () => {
    const ctx = await makeCtx();
    let step = 0;
    const srv = Bun.serve({
      port: 0,
      async fetch(req) {
        const u = new URL(req.url);
        if (u.pathname.endsWith("/models")) {
          return Response.json({ data: [{ id: "qwen2.5-coder:14b" }] });
        }
        step++;
        if (step === 1) {
          return Response.json({
            choices: [
              {
                message: {
                  role: "assistant",
                  content: null,
                  tool_calls: [
                    {
                      id: "call_1",
                      type: "function",
                      function: {
                        name: "write_file",
                        arguments: JSON.stringify({ path: "ai-notes.md", content: "Created by Browser AI" }),
                      },
                    },
                  ],
                },
              },
            ],
          });
        }
        return Response.json({
          choices: [{ message: { role: "assistant", content: "Wrote ai-notes.md to OPFS." } }],
        });
      },
    });
    try {
      const bridge = new BrowserAiBridge();
      const models = await bridge.listOllamaModels(srv.url.toString());
      expect(models).toEqual(["qwen2.5-coder:14b"]);

      const reply = await bridge.sendPrompt(
        { mode: "ollama", model: "qwen2.5-coder:14b", ollamaUrl: srv.url.toString() },
        "Write ai-notes.md",
        [],
        ctx
      );
      expect(reply.text).toContain("Wrote ai-notes.md");
      expect(await ctx.workspace.readText("ai-notes.md")).toBe("Created by Browser AI");
    } finally {
      srv.stop(true);
    }
  });

  test("Mode A3: Gemini Direct executes inspect_cad functionCall loop", async () => {
    const ctx = await makeCtx();
    let step = 0;
    const srv = Bun.serve({
      port: 0,
      async fetch() {
        step++;
        if (step === 1) {
          return Response.json({
            candidates: [
              { content: { parts: [{ functionCall: { name: "inspect_cad", args: { path: "mech/enclosure.sc" } } }] } },
            ],
          });
        }
        return Response.json({
          candidates: [{ content: { parts: [{ text: "Bracket Assembly inspected via Gemini." }] } }],
        });
      },
    });
    try {
      const bridge = new BrowserAiBridge();
      const reply = await bridge.sendPrompt(
        { mode: "byok-gemini", model: "gemini-2.5-pro", apiKey: "AIza-test", geminiBaseUrl: srv.url.toString() },
        "Inspect CAD",
        [],
        ctx
      );
      expect(reply.toolCalls?.length).toBe(1);
      expect(reply.toolCalls?.[0].name).toBe("inspect_cad");
      expect(reply.text).toContain("Bracket Assembly");
    } finally {
      srv.stop(true);
    }
  });

  test("a relay disconnect cannot turn buffered prose into a completed reply", async () => {
    const ctx = await makeCtx();
    const srv = Bun.serve({
      port: 0,
      fetch(req, server) {
        if (!server.upgrade(req)) return new Response("Upgrade required", { status: 426 });
      },
      websocket: {
        message(ws, raw) {
          const msg = JSON.parse(String(raw));
          if (msg.m === "subscribe") ws.send(JSON.stringify({ id: msg.id, ok: true }));
          if (msg.m === "message.send") {
            ws.send(JSON.stringify({ t: "turn.delta", text: "Unfinished" }));
            ws.close();
          }
        },
      },
    });
    try {
      const result = new BrowserAiBridge().sendPrompt(
        { mode: "hub-relay", model: "claude-opus", hubUrl: srv.url.toString() }, "Check", [], ctx
      );
      await expect(result).rejects.toThrow("closed before turn completed");
    } finally {
      srv.stop(true);
    }
  });

  test("Mode B: Backplane Hub WebSocket Relay speaks native data/1 (subscribe -> message.send -> d:text / d:tool.call / d:entry)", async () => {
    const ctx = await makeCtx();
    expect(resolveHubWsUrl("https://box.tailnet.ts.net:3799", "tok")).toBe("wss://box.tailnet.ts.net:3799/ws?token=tok");

    let seenPrompt = "";
    let seenToolResult = "";
    const srv = Bun.serve({
      port: 0,
      fetch(req, server) {
        if (server.upgrade(req)) return;
        return new Response("Upgrade required", { status: 426 });
      },
      websocket: {
        message(ws, raw) {
          const msg = JSON.parse(String(raw));
          if (msg.m === "subscribe") {
            ws.send(JSON.stringify({ id: msg.id, ok: true, d: { thread: "t-wasm-1" } }));
          } else if (msg.m === "message.send") {
            seenPrompt = msg.p.text;
            ws.send(JSON.stringify({ id: msg.id, ok: true }));
            ws.send(JSON.stringify({ t: "d", k: "text", d: { text: "Streaming from Hub OAuth " } }));
            ws.send(JSON.stringify({ t: "d", k: "tool.call", d: { callId: "hc1", name: "read_file", args: { path: "README.md" } } }));
          } else if (msg.m === "tool.result") {
            seenToolResult = msg.p.result;
            ws.send(JSON.stringify({ t: "d", k: "text", d: { text: "session (README verified)." } }));
            ws.send(JSON.stringify({ t: "d", k: "done", d: {} }));
          }
        },
      },
    });

    try {
      const bridge = new BrowserAiBridge();

      const reply = await bridge.sendPrompt(
        { mode: "hub-relay", model: "claude-opus", hubUrl: srv.url.toString(), hubToken: "pair-secret" },
        "Review my board",
        [],
        ctx
      );
      expect(seenPrompt).toContain("<browser_opfs_context>");
      expect(seenPrompt).toContain("ecc83-pp.kicad_pcb");
      expect(seenToolResult).toContain("# Demo Project");
      expect(reply.toolCalls?.some(t => t.name === "read_file")).toBe(true);
      expect(reply.text).toBe("Streaming from Hub OAuth session (README verified).");
    } finally {
      srv.stop(true);
    }
  });
});
