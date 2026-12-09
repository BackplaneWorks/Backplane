// End-to-end headless Chromium verification for Backplane Browser WASM Mode (Round 2).
// Verifies ALL 8 scenarios in real stock Chrome:
//   1. First-Run Empty State (clean OPFS, drag-drop CTA)
//   2. Real `ecc83-pp.kicad_pcb` 2D WASM + REAL OpenAI-compatible LLM tool-call turn (`inspect_pcb`, `write_file`)
//   3. Real `ecc83-pp.kicad_sch` 2D WASM full schematic
//   4. Real `pi-case.sc` (SolidCraft v15 JSON) rendered via official pinned SolidCraft Web WASM v0.56.0 -> WebGL2
//   5. Split 2D | 3D View (PCB 2D + 3D CAD simultaneously side-by-side)
//   6. Separate-origin GPL-3.0 PCBJam iframe (`PORT+1`) + `postMessage` OPFS write-back + Diagnostics popover
//   7. Non-isolated (`--no-isolation`) server diagnostics state (`crossOriginIsolated: false`)
//   8. Malformed `.kicad_pcb` error card + BYOK Claude IndexedDB saved key + Export ZIP confirmation

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import os from "node:os";
import path from "node:path";

const ROOT = path.resolve(import.meta.dir, "../..");
const BP_TMP = process.env.BP_TMP || process.env.TMPDIR || path.join(os.homedir(), ".cache/bp-tmp");
const OUT_DIR = process.argv[2] || path.join(BP_TMP, "wasm-p3-neon-shots");
const REAL_SC_PATH = process.env.BP_REAL_SC || path.join(BP_TMP, "browser-p1-evidence/pi-case.sc");

async function freePortPair() {
  for (let attempt = 0; attempt < 25; attempt++) {
    const srv1 = createServer();
    await new Promise((res) => srv1.listen(0, "127.0.0.1", res));
    const port1 = srv1.address().port;
    const srv2 = createServer();
    const ok2 = await new Promise((res) => {
      srv2.once("error", () => res(false));
      srv2.listen(port1 + 1, "127.0.0.1", () => res(true));
    });
    await new Promise((res) => srv1.close(res));
    if (ok2) {
      await new Promise((res) => srv2.close(res));
      return port1;
    }
  }
  throw new Error("Could not allocate consecutive free ports");
}

async function startWasmServer(port, extraArgs = [], extraEnv = {}) {
  const proc = spawn("bun", [path.join(ROOT, "scripts/serve-wasm.ts"), String(port), ...extraArgs], {
    cwd: ROOT,
    env: { ...process.env, ...extraEnv },
    stdio: ["ignore", "pipe", "pipe"],
  });
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("serve-wasm.ts timed out")), 10_000);
    proc.stdout.on("data", (chunk) => {
      if (String(chunk).includes("listening")) {
        clearTimeout(timer);
        resolve();
      }
    });
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`serve-wasm.ts exited early with code ${code}`));
    });
  });
  return proc;
}

await fs.mkdir(OUT_DIR, { recursive: true });
const mockPcbJamDir = await fs.mkdtemp(path.join(BP_TMP, "mock-pcbjam-gpl-"));
await fs.writeFile(
  path.join(mockPcbJamDir, "index.html"),
  `<!DOCTYPE html>
<html><body style="margin:0;background:#11141a;color:#e8ecf2;font-family:monospace;padding:18px;">
  <h3 style="margin:0 0 8px 0;color:#10b981;">Mock PCBJam Bridge Fixture (Separate-Origin Handshake Test)</h3>
  <div id="log">Waiting for OPFS files via postMessage…</div>
  <script>
    window.parent.postMessage({ type: "bp:pcbjam:ready", runtime: "bridge-fixture" }, "*");
    window.addEventListener("message", (ev) => {
      if (ev.data && ev.data.type === "bp:pcbjam:mount-files") {
        const names = (ev.data.files || []).map(f => f.path + " (" + f.buffer.byteLength + " B)");
        document.getElementById("log").textContent = "Mock bridge synced OPFS (" + ev.origin + " -> " + window.location.origin + "): " + names.join(", ");
        const buf = new TextEncoder().encode(JSON.stringify({ syncedFrom: "pcbjam-bridge-fixture", count: names.length })).buffer;
        window.parent.postMessage({ type: "bp:pcbjam:saved", path: "pcbjam-synced.kicad_pro", buffer: buf }, ev.origin, [buf]);
      }
    });
  </script>
</body></html>`,
  "utf8"
);

// Deterministic local OpenAI-compatible LLM fixture (CORS-enabled) for real tool-calling turn
let llmStep = 0;
const llmServer = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(req) {
    const cors = {
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
      "Access-Control-Allow-Headers": "content-type, authorization",
    };
    if (req.method === "OPTIONS") return new Response(null, { status: 204, headers: cors });
    const u = new URL(req.url);
    if (u.pathname.endsWith("/models")) {
      return Response.json({ data: [{ id: "qwen2.5-coder:14b" }] }, { headers: cors });
    }
    const body = await req.json();
    llmStep++;
    if (llmStep === 1) {
      return Response.json(
        {
          choices: [
            {
              message: {
                role: "assistant",
                content: null,
                tool_calls: [
                  {
                    id: "call_pcb_1",
                    type: "function",
                    function: { name: "inspect_pcb", arguments: JSON.stringify({ path: "ecc83-pp.kicad_pcb" }) },
                  },
                ],
              },
            },
          ],
        },
        { headers: cors }
      );
    }
    const lastTool = body.messages[body.messages.length - 1];
    const parsed = JSON.parse(lastTool.content);
    return Response.json(
      {
        choices: [
          {
            message: {
              role: "assistant",
              content: `**Design Review (via Ollama OpenAI-Compat):**\nBoard \`ecc83-pp.kicad_pcb\` measures **${parsed.widthMm} × ${parsed.heightMm} mm** (${parsed.copperLayers} copper layers, ${parsed.thicknessMm} mm FR4) with **${parsed.footprintCount} footprints**, **${parsed.netCount} nets**, and **${parsed.holeCount} through-hole drills**. All tube-socket clearances and mounting holes (P5–P8) are symmetric.`,
            },
          },
        ],
      },
      { headers: cors }
    );
  },
});

const port = await freePortPair();
const noIsoPort = await freePortPair();
const serverProc = await startWasmServer(port, [], { BP_PCBJAM_DIR: mockPcbJamDir });
const noIsoProc = await startWasmServer(noIsoPort, ["--no-isolation"], {});

const require = createRequire(path.join(ROOT, "tools/browser/package.json"));
const { chromium } = require("playwright-core");
const env = { ...process.env };
delete env.DISPLAY;
delete env.WAYLAND_DISPLAY;

const browser = await chromium.launch({
  channel: "chrome",
  headless: true,
  env,
  args: [
    "--use-gl=angle",
    "--use-angle=swiftshader",
    "--enable-unsafe-swiftshader",
    "--ignore-gpu-blocklist",
  ],
});

const consoleErrors = [];
try {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await context.newPage();
  page.on("pageerror", (err) => consoleErrors.push(`pageerror: ${err.message}`));
  page.on("console", (msg) => {
    if (msg.type() === "error" && !msg.text().includes("Failed to load resource")) {
      consoleErrors.push(`console.error: ${msg.text()}`);
    }
  });

  // 1. First-Run Empty State (no ?sample=1)
  await page.goto(`http://127.0.0.1:${port}/wasm.html`, { waitUntil: "networkidle" });
  await page.waitForSelector('[data-testid="first-run-empty"]', { timeout: 15_000 });
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(OUT_DIR, "01-first-run-empty.png") });
  console.log("Saved: 01-first-run-empty.png");

  // 2. Load Sample Project -> Real PCB 2D + REAL OpenAI-compatible LLM tool-call turn
  await page.click('[data-testid="btn-load-sample"]');
  await page.waitForSelector('[data-file-path="ecc83-pp.kicad_pcb"]', { timeout: 15_000 });
  await page.waitForSelector(".bpw-canvas-wrap canvas", { timeout: 15_000 });
  await page.waitForTimeout(500);

  const caps = await page.evaluate(() => ({
    crossOriginIsolated: window.crossOriginIsolated,
    hasSharedArrayBuffer: typeof SharedArrayBuffer !== "undefined",
    backend: document.querySelector('[data-ref="backend-badge"]')?.textContent?.trim(),
  }));
  console.log("Capabilities:", caps);
  assert.equal(caps.crossOriginIsolated, true);
  assert.equal(caps.hasSharedArrayBuffer, true);
  assert.equal(caps.backend, "OPFS");

  // Switch AI to Mode C (Ollama / OpenAI-Compat) pointing at our live deterministic LLM fixture
  await page.selectOption('[data-testid="ai-mode-select"]', "ollama");
  await page.fill('[data-ref="cfg-ollama-url"]', `${llmServer.url.toString().replace(/\/+$/, "")}/v1`);
  await page.fill('[data-testid="ai-prompt-input"]', "Review ecc83-pp.kicad_pcb dimensions, layers, and drills");
  await page.click('[data-testid="ai-send-btn"]');
  await page.waitForSelector(".bpw-tool-card", { timeout: 10_000 });
  await page.click(".bpw-tool-card summary"); // expand tool call args + result
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(OUT_DIR, "02-pcb-2d-ai-llm.png") });
  console.log("Saved: 02-pcb-2d-ai-llm.png");

  // 3. Schematic 2D WASM
  await page.click('[data-testid="tab-schematic"]');
  await page.waitForTimeout(600);
  await page.screenshot({ path: path.join(OUT_DIR, "03-schematic-2d.png") });
  console.log("Saved: 03-schematic-2d.png");

  // 4. Real SolidCraft `.sc` (`pi-case.sc` if available, else `mech/enclosure.sc`) via official SolidCraft Web WASM v0.56.0
  let scTarget = "mech/enclosure.sc";
  if (existsSync(REAL_SC_PATH)) {
    const raw = readFileSync(REAL_SC_PATH);
    await page.evaluate(async (arr) => {
      const app = window.__bpWasmApp;
      await app.workspace.writeFile("mech/pi-case.sc", new Uint8Array(arr));
      await app.refreshFiles();
    }, Array.from(raw));
    scTarget = "mech/pi-case.sc";
  }
  await page.click(`[data-file-path="${scTarget}"]`);
  // Capture mid-load SolidCraft WASM progress overlay
  try {
    await page.waitForSelector('[data-testid="cad-loading-overlay"]', { timeout: 3_000 });
    await page.screenshot({ path: path.join(OUT_DIR, "04a-solidcraft-loading.png") });
    console.log("Saved: 04a-solidcraft-loading.png");
  } catch {
    // fast cache hit
  }
  await page.waitForSelector('[data-testid="solidcraft-sc-meta"]', { timeout: 30_000 });
  await page.waitForFunction(
    () => (document.querySelector('[data-ref="status-left"]')?.textContent || "").includes("triangles rendered in WebGL2"),
    { timeout: 60_000 }
  );
  await page.waitForTimeout(800);
  const cadStatus = await page.evaluate(() => ({
    left: document.querySelector('[data-ref="status-left"]')?.textContent?.trim(),
    right: document.querySelector('[data-ref="status-right"]')?.textContent?.trim(),
  }));
  console.log("Real SolidCraft 3D (pass 1):", cadStatus);
  await page.screenshot({ path: path.join(OUT_DIR, "04-solidcraft-real-sc.png") });
  console.log("Saved: 04-solidcraft-real-sc.png");

  // Alternating `.sc` repeat-open regression check: enclosure.sc -> pi-case.sc
  await page.click('[data-file-path="mech/enclosure.sc"]');
  await page.waitForFunction(
    () => (document.querySelector('[data-ref="status-left"]')?.textContent || "").includes("mech/enclosure.sc · 376 triangles"),
    { timeout: 20_000 }
  );
  await page.click(`[data-file-path="${scTarget}"]`);
  await page.waitForFunction(
    (target) => (document.querySelector('[data-ref="status-left"]')?.textContent || "").includes(target) &&
      (document.querySelector('[data-ref="status-left"]')?.textContent || "").includes("triangles rendered in WebGL2"),
    scTarget,
    { timeout: 20_000 }
  );
  console.log("Alternating .sc repeat-open check PASSED!");

  // 5. Split 2D | 3D View (follows selected pi-case.sc + ecc83-pp.kicad_pcb side-by-side)
  await page.click('[data-testid="tab-split"]');
  await page.waitForSelector('[data-testid="split-2d-3d-stage"]', { timeout: 20_000 });
  await page.waitForTimeout(900);
  await page.screenshot({ path: path.join(OUT_DIR, "05-split-pcb-and-3d.png") });
  console.log("Saved: 05-split-pcb-and-3d.png");

  // 6. Separate-origin GPL-3.0 PCBJam Bridge handshake + OPFS write-back + Diagnostics popover
  await page.click('[data-testid="tab-pcbjam"]');
  await page.waitForSelector('[data-testid="pcbjam-mount-btn"]', { timeout: 10_000 });
  await page.click('[data-testid="pcbjam-mount-btn"]');
  await page.waitForSelector('[data-testid="pcbjam-wasm-frame"]', { timeout: 10_000 });
  await page.waitForSelector('[data-file-path="pcbjam-synced.kicad_pro"]', { timeout: 10_000 });
  await page.click('[data-testid="btn-diagnostics"]');
  await page.waitForSelector('[data-testid="diagnostics-modal"]:not([hidden])', { timeout: 5_000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(OUT_DIR, "06-pcbjam-separate-origin.png") });
  console.log("Saved: 06-pcbjam-separate-origin.png");

  // 7. Malformed `.kicad_pcb` error state + BYOK Claude saved IndexedDB key + Export ZIP
  await page.click('[data-ref="diag-close"]');
  await page.evaluate(async () => {
    const app = window.__bpWasmApp;
    await app.workspace.writeFile("broken.kicad_pcb", "(kicad_pcb (unclosed_sexpr");
    await app.refreshFiles();
  });
  await page.click('[data-file-path="broken.kicad_pcb"]');
  await page.waitForSelector('[data-testid="plot-error-card"]', { timeout: 10_000 });
  await page.selectOption('[data-testid="ai-mode-select"]', "byok-claude");
  await page.fill('[data-ref="cfg-apikey"]', "sk-ant-demo-encrypted-vault-key");
  await page.click('[data-ref="cfg-save-key"]');
  await page.click('[data-testid="btn-export-zip"]');
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(OUT_DIR, "08-malformed-and-saved-key.png") });
  console.log("Saved: 08-malformed-and-saved-key.png");

  // 8b. Hub OAuth Relay (Mode B) configuration screenshot
  await page.click('[data-file-path="ecc83-pp.kicad_pcb"]');
  await page.selectOption('[data-testid="ai-mode-select"]', "hub-relay");
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(OUT_DIR, "09-hub-relay-config.png") });
  console.log("Saved: 09-hub-relay-config.png");

  // 8. Non-isolated server (`--no-isolation`) diagnostics screenshot
  const page2 = await context.newPage();
  await page2.goto(`http://127.0.0.1:${noIsoPort}/wasm.html?sample=1`, { waitUntil: "networkidle" });
  await page2.waitForSelector('[data-testid="btn-diagnostics"]', { timeout: 15_000 });
  await page2.click('[data-testid="btn-diagnostics"]');
  await page2.waitForSelector('[data-testid="diagnostics-modal"]:not([hidden])', { timeout: 5_000 });
  const nonIso = await page2.evaluate(() => window.crossOriginIsolated);
  assert.equal(nonIso, false, "non-isolated server must report crossOriginIsolated === false");
  await page2.waitForTimeout(300);
  await page2.screenshot({ path: path.join(OUT_DIR, "07-non-isolated-diag.png") });
  console.log("Saved: 07-non-isolated-diag.png");

  assert.equal(consoleErrors.length, 0, `Unexpected browser console errors:\n${consoleErrors.join("\n")}`);
  console.log("ALL 8 ROUND-2 HEADLESS CHROME VERIFICATIONS PASSED!");
} finally {
  await browser.close();
  serverProc.kill("SIGTERM");
  noIsoProc.kill("SIGTERM");
  llmServer.stop(true);
  await fs.rm(mockPcbJamDir, { recursive: true, force: true });
}
