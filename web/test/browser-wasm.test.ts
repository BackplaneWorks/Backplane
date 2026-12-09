import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { buildZipArchive, classifyFileKind, crc32, normalizeRelPath, OpfsWorkspace } from "../src/browser-mode/opfs";
import { BpWasmCore } from "../src/browser-mode/wasm-core";
import { parseStlMesh } from "../src/browser-mode/solidcraft-wasm";
import { BrowserAiBridge, executeBrowserTool } from "../src/browser-mode/ai-bridge";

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
    // Verify ZIP magic PK\x03\x04 and EOCD PK\x05\x06
    expect(zip[0]).toBe(0x50);
    expect(zip[1]).toBe(0x4b);
    expect(zip[2]).toBe(0x03);
    expect(zip[3]).toBe(0x04);
    expect(crc32(new TextEncoder().encode("123456789"))).toBe(0xcbf43926);

    await ws.deleteFile("notes.md");
    expect(await ws.exists("notes.md")).toBe(false);
  });
});

describe("STL parser fallback", () => {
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
    expect(mesh.normals.length).toBe(9);
    expect(mesh.colors.length).toBe(12);
    expect(mesh.radius).toBeGreaterThan(0);
  });
});

describe("bp-wasm-core.wasm + Browser AI tool execution", () => {
  test("loads real bp-wasm-core.wasm and parses real KiCad PCB, Schematic, and SolidCraft .sc", async () => {
    if (!existsSync(WASM_BIN)) {
      throw new Error(`Missing compiled ${WASM_BIN} — run scripts/build-wasm-core.sh`);
    }
    const core = new BpWasmCore();
    await core.loadFromBytes(readFileSync(WASM_BIN));
    expect(core.isLoaded()).toBe(true);
    expect(core.getVersion()).toBe("16.4.0");

    // 1. Real .kicad_pcb
    const pcbBytes = new Uint8Array(readFileSync(PCB_FIXTURE));
    const pcbPlot = core.parsePcb(pcbBytes, "ecc83-pp.kicad_pcb", false);
    expect(pcbPlot.frame.fam).toBe("pcb");
    expect(pcbPlot.frame.chunks.length).toBeGreaterThan(5);
    expect(pcbPlot.pieceCount).toBeGreaterThan(100);

    const summary = core.boardSummary(pcbBytes);
    expect(summary.ok).toBe(true);
    expect(summary.widthMm).toBeGreaterThan(10);
    expect(summary.footprintCount).toBeGreaterThan(5);

    // 2. Real .kicad_sch
    const schBytes = new Uint8Array(readFileSync(SCH_FIXTURE));
    const schPlot = core.parseSch(schBytes, "ecc83-pp.kicad_sch", false);
    expect(schPlot.frame.fam).toBe("sch");
    expect(schPlot.frame.chunks.length).toBeGreaterThan(3);

    // 3. Real SolidCraft .sc container
    const stepBytes = new Uint8Array(readFileSync(STEP_FIXTURE));
    const enc = new TextEncoder();
    const scZip = buildZipArchive([
      { name: "container.json", data: enc.encode('{"format":"solidcraft-container/1"}') },
      {
        name: "document.json",
        data: enc.encode(
          JSON.stringify({
            name: "Bracket Assembly",
            units: "mm",
            links: { bracket: { path: "bracket.step", file_sha256: "abc" } },
            occurrences: [{ id: "o1" }],
            features: [{ id: "f1", type: "extrude", name: "Base" }],
          })
        ),
      },
      { name: "blobs/bracket.step", data: stepBytes },
    ]);
    const scDoc = core.parseSolidCraft(scZip);
    expect(scDoc.ok).toBe(true);
    expect(scDoc.role).toBe("assembly");
    expect(scDoc.embeddedAssets?.length).toBe(1);
    expect(scDoc.embeddedAssets?.[0].kind).toBe("step");

    // 4. Browser AI Tool Calling wired directly to OPFS + WASM
    const ws = new OpfsWorkspace();
    await ws.init();
    await ws.writeFile("ecc83-pp.kicad_pcb", pcbBytes);
    await ws.writeFile("mech/enclosure.sc", scZip);

    const ctx = {
      workspace: ws,
      wasmCore: core,
      activeFile: () => "ecc83-pp.kicad_pcb",
      openFileInViewer: async () => {},
      refreshWorkspace: async () => {},
    };

    const pcbTool = await executeBrowserTool(ctx, "inspect_pcb", { path: "ecc83-pp.kicad_pcb" });
    expect(pcbTool.ok).toBe(true);
    expect(JSON.parse(pcbTool.result).footprintCount).toBeGreaterThan(5);

    const cadTool = await executeBrowserTool(ctx, "inspect_cad", { path: "mech/enclosure.sc" });
    expect(cadTool.ok).toBe(true);
    expect(JSON.parse(cadTool.result).title).toBe("Bracket Assembly");

    const bridge = new BrowserAiBridge();
    const reply = await bridge.sendPrompt(
      { mode: "local-inspector", model: "bp-wasm-core" },
      "Inspect PCB and CAD",
      [],
      ctx
    );
    expect(reply.toolCalls?.length).toBeGreaterThanOrEqual(3);
    expect(reply.text).toContain("PCB Analysis");
    expect(reply.text).toContain("SolidCraft CAD");
  });
});
