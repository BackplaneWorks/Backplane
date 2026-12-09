#!/usr/bin/env bun
// Standalone HTTP dev/preview server for Backplane Browser WASM mode.
// - Main origin (`http://127.0.0.1:PORT`): serves `web/dist/`, `/samples/*`, and optional
//   `/wasm/occt-import-js/*` with strict COOP (`same-origin`) + COEP (`require-corp`).
// - Separate GPL origin (`http://127.0.0.1:PORT+1`): serves isolated GPL-3.0 `/vendor-gpl/pcbjam/*`
//   with `Cross-Origin-Resource-Policy: cross-origin` and CORS so the sandboxed PCBJam iframe
//   runs on a strictly separate origin with zero DOM/OPFS/IndexedDB access to Backplane.

import { existsSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { extname, join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const DIST_DIR = join(ROOT, "web/dist");
const FIXTURES_DIR = join(ROOT, "test/files/fixtures");
const BP_TMP = process.env.BP_TMP || process.env.TMPDIR || join(homedir(), ".cache/bp-tmp");
const OCCT_DIR = process.env.BP_OCCT_DIR || join(BP_TMP, "wasm-runtimes/occt-import-js");
const SC_WEB_DIR = process.env.BP_SOLIDCRAFT_WEB_DIR || join(BP_TMP, "wasm-runtimes/solidcraft-web");
const PCBJAM_DIR = process.env.BP_PCBJAM_DIR || join(BP_TMP, "wasm-runtimes/vendor-gpl/pcbjam");
const NO_ISOLATION = process.argv.includes("--no-isolation") || process.env.BP_NO_ISOLATION === "1";
const PORT_ARG = process.argv.slice(2).find((a) => /^\d+$/.test(a));
const PORT = Number(process.env.PORT || PORT_ARG || 4173);
const GPL_PORT = PORT + 1;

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

const MAIN_HEADERS: Record<string, string> = NO_ISOLATION
  ? { "Cache-Control": "no-store" }
  : {
      "Cross-Origin-Opener-Policy": "same-origin",
      "Cross-Origin-Embedder-Policy": "require-corp",
      "Cross-Origin-Resource-Policy": "same-origin",
      "Cache-Control": "no-store",
    };

const GPL_HEADERS: Record<string, string> = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
  "Cross-Origin-Resource-Policy": "cross-origin",
  "Access-Control-Allow-Origin": `http://127.0.0.1:${PORT}`,
  "Access-Control-Allow-Methods": "GET, HEAD, OPTIONS",
  "Cache-Control": "no-store",
};

function serveFile(fullPath: string, method: string, baseHeaders: Record<string, string>): Response {
  if (method === "OPTIONS") {
    return new Response(null, { status: 204, headers: baseHeaders });
  }
  if (!existsSync(fullPath) || !statSync(fullPath).isFile()) {
    return new Response("Not Found", { status: 404, headers: baseHeaders });
  }
  const ct = MIME[extname(fullPath).toLowerCase()] || "application/octet-stream";
  const headers = { ...baseHeaders, "Content-Type": ct };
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

const mainServer = Bun.serve({
  hostname: "127.0.0.1",
  port: PORT,
  fetch(req) {
    const url = new URL(req.url);
    const p = url.pathname;

    if (p === "/" || p === "/wasm" || p === "/wasm.html") {
      return serveFile(join(DIST_DIR, "wasm.html"), req.method, MAIN_HEADERS);
    }

    if (p.startsWith("/samples/")) {
      const name = p.slice("/samples/".length);
      if (name === "ecc83-pp.kicad_pcb" || name === "ecc83-pp.kicad_sch") {
        return serveFile(join(FIXTURES_DIR, "plot", name), req.method, MAIN_HEADERS);
      }
      if (name === "bracket.step" || name === "cylinder_r3.step") {
        return serveFile(join(FIXTURES_DIR, "mesh", name), req.method, MAIN_HEADERS);
      }
      return new Response("Sample not found", { status: 404, headers: MAIN_HEADERS });
    }

    if (p.startsWith("/wasm/occt-import-js/")) {
      const target = safeSubpath(OCCT_DIR, p.slice("/wasm/occt-import-js/".length));
      if (!target) return new Response("Forbidden", { status: 403, headers: MAIN_HEADERS });
      return serveFile(target, req.method, MAIN_HEADERS);
    }

    if (p.startsWith("/wasm/solidcraft-web/")) {
      const rel = p.slice("/wasm/solidcraft-web/".length) || "index.html";
      const target = safeSubpath(SC_WEB_DIR, rel);
      if (!target) return new Response("Forbidden", { status: 403, headers: MAIN_HEADERS });
      return serveFile(target, req.method, MAIN_HEADERS);
    }

    const distTarget = safeSubpath(DIST_DIR, p);
    if (!distTarget) return new Response("Forbidden", { status: 403, headers: MAIN_HEADERS });
    return serveFile(distTarget, req.method, MAIN_HEADERS);
  },
});

const gplServer = Bun.serve({
  hostname: "127.0.0.1",
  port: GPL_PORT,
  fetch(req) {
    const url = new URL(req.url);
    const p = url.pathname;
    if (req.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: GPL_HEADERS });
    }
    if (p.startsWith("/vendor-gpl/pcbjam/")) {
      const target = safeSubpath(PCBJAM_DIR, p.slice("/vendor-gpl/pcbjam/".length));
      if (!target) return new Response("Forbidden", { status: 403, headers: GPL_HEADERS });
      return serveFile(target, req.method, GPL_HEADERS);
    }
    return new Response("Not Found", { status: 404, headers: GPL_HEADERS });
  },
});

console.log(`Backplane Browser WASM server listening at http://127.0.0.1:${mainServer.port}/wasm.html`);
console.log(`  COOP/COEP: enabled (same-origin + require-corp)`);
console.log(`  OCCT dir:  ${OCCT_DIR} (${existsSync(join(OCCT_DIR, "occt-import-js.wasm")) ? "ready" : "not fetched"})`);
console.log(`  GPL origin: http://127.0.0.1:${gplServer.port}/vendor-gpl/pcbjam/ (${existsSync(join(PCBJAM_DIR, "index.html")) ? "ready" : "not staged"})`);
