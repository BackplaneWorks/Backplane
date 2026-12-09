#!/usr/bin/env bun
// Standalone HTTP dev/preview server for Backplane Browser WASM mode.
// Serves `web/dist/` with strict Cross-Origin Isolation headers (COOP + COEP + CORP)
// required for `SharedArrayBuffer` / Emscripten WASM pthreads, plus local hardware sample fixtures
// and optional staged WASM runtimes (`occt-import-js`, isolated GPL-3.0 `pcbjam`).

import { existsSync, readFileSync, statSync } from "node:fs";
import { extname, join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const DIST_DIR = join(ROOT, "web/dist");
const FIXTURES_DIR = join(ROOT, "test/files/fixtures");
const BP_TMP = process.env.BP_TMP || join(process.env.HOME || "/tmp", ".cache/bp-tmp");
const OCCT_DIR = process.env.BP_OCCT_DIR || join(BP_TMP, "wasm-runtimes/occt-import-js");
const PCBJAM_DIR = process.env.BP_PCBJAM_DIR || join(BP_TMP, "wasm-runtimes/vendor-gpl/pcbjam");
const PORT = Number(process.env.PORT || process.argv[2] || 4173);

const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".kicad_pcb": "text/plain; charset=utf-8",
  ".kicad_sch": "text/plain; charset=utf-8",
  ".step": "text/plain; charset=utf-8",
  ".stp": "text/plain; charset=utf-8",
  ".png": "image/png",
  ".mp3": "audio/mpeg",
};

const COOP_COEP_HEADERS: Record<string, string> = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
  "Cross-Origin-Resource-Policy": "same-origin",
  "Cache-Control": "no-store",
};

function serveFile(fullPath: string, method: string): Response {
  if (!existsSync(fullPath) || !statSync(fullPath).isFile()) {
    return new Response("Not Found", { status: 404, headers: COOP_COEP_HEADERS });
  }
  const ct = MIME[extname(fullPath).toLowerCase()] || "application/octet-stream";
  const headers = { ...COOP_COEP_HEADERS, "Content-Type": ct };
  if (method === "HEAD") {
    return new Response(null, { status: 200, headers });
  }
  return new Response(readFileSync(fullPath), { status: 200, headers });
}

function safeSubpath(base: string, rel: string): string | null {
  const clean = rel.replace(/^\/+/, "");
  if (clean.includes("..")) return null;
  const full = resolve(base, clean);
  if (!full.startsWith(resolve(base))) return null;
  return full;
}

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: PORT,
  fetch(req) {
    const url = new URL(req.url);
    const p = url.pathname;

    if (p === "/" || p === "/wasm" || p === "/wasm.html") {
      return serveFile(join(DIST_DIR, "wasm.html"), req.method);
    }

    if (p.startsWith("/samples/")) {
      const name = p.slice("/samples/".length);
      if (name === "ecc83-pp.kicad_pcb" || name === "ecc83-pp.kicad_sch") {
        return serveFile(join(FIXTURES_DIR, "plot", name), req.method);
      }
      if (name === "bracket.step" || name === "cylinder_r3.step") {
        return serveFile(join(FIXTURES_DIR, "mesh", name), req.method);
      }
      return new Response("Sample not found", { status: 404, headers: COOP_COEP_HEADERS });
    }

    if (p.startsWith("/wasm/occt-import-js/")) {
      const target = safeSubpath(OCCT_DIR, p.slice("/wasm/occt-import-js/".length));
      if (!target) return new Response("Forbidden", { status: 403, headers: COOP_COEP_HEADERS });
      return serveFile(target, req.method);
    }

    if (p.startsWith("/vendor-gpl/pcbjam/")) {
      const target = safeSubpath(PCBJAM_DIR, p.slice("/vendor-gpl/pcbjam/".length));
      if (!target) return new Response("Forbidden", { status: 403, headers: COOP_COEP_HEADERS });
      return serveFile(target, req.method);
    }

    const distTarget = safeSubpath(DIST_DIR, p);
    if (!distTarget) return new Response("Forbidden", { status: 403, headers: COOP_COEP_HEADERS });
    return serveFile(distTarget, req.method);
  },
});

console.log(`Backplane Browser WASM server listening at http://127.0.0.1:${server.port}/wasm.html`);
console.log(`  COOP/COEP: enabled (same-origin + require-corp)`);
console.log(`  OCCT dir:  ${OCCT_DIR} (${existsSync(join(OCCT_DIR, "occt-import-js.wasm")) ? "ready" : "not fetched"})`);
console.log(`  PCBJam:    ${PCBJAM_DIR} (${existsSync(join(PCBJAM_DIR, "index.html")) ? "ready" : "not staged"})`);
