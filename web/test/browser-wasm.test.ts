import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { buildZipArchive, classifyFileKind, crc32, normalizeRelPath, OpfsWorkspace } from "../src/browser-mode/opfs";
import { BpWasmCore } from "../src/browser-mode/wasm-core";

import { deriveControlUrl, validateSeparateOrigin } from "../src/browser-mode/pcbjam-bridge";
import { BrowserAiBridge, resolveHubWsUrl, type ToolRuntimeContext } from "../src/browser-mode/ai-bridge";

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

    // Regression (#3312): AO3401A at rot=270 + (mirror x) must place pins at KiCad's
    // rotate-then-mirror coordinates so wires at those pins share each pin's net group.
    const ao3401aSch = `(kicad_sch (version 20250114) (generator "eeschema") (uuid "s") (paper "A4")
      (lib_symbols
        (symbol "Transistor_FET:AO3401A" (pin_names (hide yes))
          (symbol "AO3401A_1_1"
            (pin input line (at -5.08 0 0) (length 2.54) (name "G") (number "1"))
            (pin passive line (at 2.54 -5.08 90) (length 2.54) (name "S") (number "2"))
            (pin passive line (at 2.54 5.08 270) (length 2.54) (name "D") (number "3"))
          )
        )
      )
      (symbol (lib_id "Transistor_FET:AO3401A") (at 345.44 284.48 270) (mirror x) (unit 1) (uuid "q1")
        (property "Reference" "Q1" (at 345.44 275 0) (effects (font (size 1.27 1.27))))
      )
      (label "GATE_PROT" (at 345.44 289.56 0) (effects (font (size 1.27 1.27))) (uuid "l1"))
      (label "VBUS_IN" (at 340.36 281.94 0) (effects (font (size 1.27 1.27))) (uuid "l2"))
      (label "PLUS_5V" (at 350.52 281.94 0) (effects (font (size 1.27 1.27))) (uuid "l3"))
    )`;
    const aoPlot = core.parseSch(new TextEncoder().encode(ao3401aSch), "ao3401a.kicad_sch", false);
    const groupOf = (needle: string): string => {
      const hit = aoPlot.infos.find((s) => s.includes(needle));
      expect(hit).toBeTruthy();
      const m = hit?.match(/;g=([^;]+)/);
      expect(m?.[1]).toBeTruthy();
      return m![1];
    };
    const gGate = groupOf("pin 1;name=G;");
    const gSrc = groupOf("pin 2;name=S;");
    const gDrn = groupOf("pin 3;name=D;");
    expect(gGate).toBe(groupOf("label;text=GATE_PROT;"));
    expect(gSrc).toBe(groupOf("label;text=VBUS_IN;"));
    expect(gDrn).toBe(groupOf("label;text=PLUS_5V;"));
    expect(gGate).not.toBe(gSrc);
    expect(gSrc).not.toBe(gDrn);
    expect(gGate).not.toBe(gDrn);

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
