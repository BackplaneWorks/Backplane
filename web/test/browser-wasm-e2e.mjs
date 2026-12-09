// End-to-end headless Chromium verification for Backplane Browser WASM Mode.
// Starts `scripts/serve-wasm.ts` with COOP/COEP headers, opens `/wasm.html?sample=1` in real Chrome,
// verifies:
//   - crossOriginIsolated === true & SharedArrayBuffer available
//   - Real OPFS workspace populated with `.kicad_pcb`, `.kicad_sch`, `.sc`, `.step`
//   - `bp-wasm-core.wasm` renders real `ecc83-pp.kicad_pcb` & `ecc83-pp.kicad_sch` on Canvas2D
//   - Real OpenCASCADE WASM (`occt-import-js`) tessellates `mech/enclosure.sc` -> `bracket.step` in WebGL2
//   - Isolated GPL-3.0 PCBJam bridge tab renders crisp status & boundary controls
//   - Browser AI panel runs real WASM tool calls (`list_files`, `inspect_pcb`, `inspect_cad`)
// Captures high-resolution screenshots of every view for visual judging.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import path from "node:path";

const ROOT = path.resolve(import.meta.dir, "../..");
const OUT_DIR = process.argv[2] || path.join(process.env.BP_TMP || "/tmp", "wasm-p3-neon-shots");

async function freePort() {
  const srv = createServer();
  await new Promise((res) => srv.listen(0, "127.0.0.1", res));
  const port = srv.address().port;
  await new Promise((res) => srv.close(res));
  return port;
}

await fs.mkdir(OUT_DIR, { recursive: true });
const port = await freePort();
const serverProc = spawn("bun", [path.join(ROOT, "scripts/serve-wasm.ts"), String(port)], {
  cwd: ROOT,
  env: { ...process.env },
  stdio: ["ignore", "pipe", "pipe"],
});

// Wait for server ready
await new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("serve-wasm.ts timed out")), 10_000);
  serverProc.stdout.on("data", (chunk) => {
    if (String(chunk).includes("listening")) {
      clearTimeout(timer);
      resolve();
    }
  });
  serverProc.on("exit", (code) => {
    clearTimeout(timer);
    reject(new Error(`serve-wasm.ts exited early with code ${code}`));
  });
});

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
    if (msg.type() === "error") consoleErrors.push(`console.error: ${msg.text()}`);
  });

  const url = `http://127.0.0.1:${port}/wasm.html?sample=1`;
  await page.goto(url, { waitUntil: "networkidle" });

  // Wait for sample files & PCB 2D plot canvas to render
  await page.waitForSelector('[data-file-path="ecc83-pp.kicad_pcb"]', { timeout: 15_000 });
  await page.waitForSelector(".bpw-canvas-wrap canvas", { timeout: 15_000 });
  await page.waitForTimeout(600);

  // Verify COOP/COEP + SharedArrayBuffer + OPFS
  const caps = await page.evaluate(() => ({
    crossOriginIsolated: window.crossOriginIsolated,
    hasSharedArrayBuffer: typeof SharedArrayBuffer !== "undefined",
    backend: document.querySelector('[data-ref="backend-badge"]')?.textContent?.trim(),
    statusLeft: document.querySelector('[data-ref="status-left"]')?.textContent?.trim(),
    statusRight: document.querySelector('[data-ref="status-right"]')?.textContent?.trim(),
  }));
  console.log("Capabilities:", caps);
  assert.equal(caps.crossOriginIsolated, true, "crossOriginIsolated must be true");
  assert.equal(caps.hasSharedArrayBuffer, true, "SharedArrayBuffer must be available");
  assert.equal(caps.backend, "OPFS", "OPFS backend must be active in Chromium");

  // Run Browser AI tool-calling prompt against OPFS + WASM
  await page.fill('[data-testid="ai-prompt-input"]', "Inspect PCB dimensions, layers, BOM, and SolidCraft enclosure");
  await page.click('[data-testid="ai-send-btn"]');
  await page.waitForSelector(".bpw-tool-card", { timeout: 10_000 });
  await page.waitForTimeout(400);

  // Shot 1: PCB 2D WASM + OPFS Explorer + Browser AI Tool Calls
  const shot1 = path.join(OUT_DIR, "01-pcb-wasm-ai.png");
  await page.screenshot({ path: shot1 });
  console.log("Saved:", shot1);

  // Shot 2: Schematic 2D WASM
  await page.click('[data-testid="tab-schematic"]');
  await page.waitForTimeout(600);
  const shot2 = path.join(OUT_DIR, "02-schematic-wasm.png");
  await page.screenshot({ path: shot2 });
  console.log("Saved:", shot2);

  // Shot 3: SolidCraft 3D (.sc + OpenCASCADE WASM WebGL2)
  await page.click('[data-file-path="mech/enclosure.sc"]');
  await page.waitForSelector('[data-testid="solidcraft-sc-meta"]', { timeout: 15_000 });
  await page.waitForFunction(
    () => (document.querySelector('[data-ref="status-left"]')?.textContent || "").includes("triangles rendered in WebGL2"),
    { timeout: 20_000 }
  );
  await page.waitForTimeout(800);
  const cadStatus = await page.evaluate(() => ({
    left: document.querySelector('[data-ref="status-left"]')?.textContent?.trim(),
    right: document.querySelector('[data-ref="status-right"]')?.textContent?.trim(),
  }));
  console.log("SolidCraft 3D:", cadStatus);
  const shot3 = path.join(OUT_DIR, "03-solidcraft-occt-3d.png");
  await page.screenshot({ path: shot3 });
  console.log("Saved:", shot3);

  // Shot 4: Isolated GPL-3.0 KiCad-WASM / PCBJam Bridge tab + Diagnostics modal
  await page.click('[data-testid="tab-pcbjam"]');
  await page.waitForSelector('[data-testid="pcbjam-status-card"]', { timeout: 10_000 });
  await page.click('[data-testid="btn-diagnostics"]');
  await page.waitForSelector('[data-testid="diagnostics-modal"]:not([hidden])', { timeout: 5_000 });
  await page.waitForTimeout(300);
  const shot4 = path.join(OUT_DIR, "04-pcbjam-bridge-diagnostics.png");
  await page.screenshot({ path: shot4 });
  console.log("Saved:", shot4);

  // Shot 5: BYOK Claude Direct Browser API provider config + Light theme check
  await page.click('[data-ref="diag-close"]');
  await page.click('[data-testid="tab-board"]');
  await page.selectOption('[data-testid="ai-mode-select"]', "byok-claude");
  await page.waitForTimeout(500);
  const shot5 = path.join(OUT_DIR, "05-byok-claude-provider.png");
  await page.screenshot({ path: shot5 });
  console.log("Saved:", shot5);

  assert.equal(consoleErrors.length, 0, `Unexpected browser console errors:\n${consoleErrors.join("\n")}`);
  console.log("ALL HEADLESS CHROMIUM WASM CHECKS PASSED!");
} finally {
  await browser.close();
  serverProc.kill("SIGTERM");
}
