#!/usr/bin/env bun
// Standalone HTTP dev/preview server for Backplane Browser WASM mode.
// - Main origin (`http://127.0.0.1:PORT`): serves `web/dist/`, `/samples/*`, and optional
//   `/wasm/occt-import-js/*` with strict COOP (`same-origin`) + COEP (`require-corp`).
// - Separate GPL origin (`http://127.0.0.1:PORT+1`): serves isolated GPL-3.0 `/vendor-gpl/pcbjam/*`
//   with `Cross-Origin-Resource-Policy: cross-origin` and CORS so the sandboxed PCBJam iframe
//   runs on a strictly separate origin with zero DOM/OPFS/IndexedDB access to Backplane.
//   Auto-fetches and SHA-256-verifies the pinned PCBJam KiCad-WASM runtime into Backplane's
//   persistent managed runtime directory on startup or on demand (`POST /vendor-gpl/pcbjam/__install`).
// - OpenCASCADE (`/wasm/occt-import-js/*`, the 3D CAD tab's STEP tessellation) is fetched on startup the same way when missing.

import { spawn } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, extname, join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const DIST_DIR = join(ROOT, "web/dist");
const FIXTURES_DIR = join(ROOT, "test/files/fixtures");
const BP_TMP = process.env.BP_TMP || process.env.TMPDIR || join(homedir(), ".cache/bp-tmp");

function cleanWinDir(raw: string | undefined): string | null {
  const t = raw?.trim();
  if (!t) return null;
  if (/^[a-zA-Z]:[\\/]/.test(t)) {
    const trimmed = t.replace(/[\\/]+$/, "");
    return trimmed.length === 2 ? `${trimmed}\\` : trimmed;
  }
  if (t.startsWith("\\\\?\\")) {
    const rest = t.slice(4);
    if (rest.includes("/")) return null;
    if (/^unc\\/i.test(rest)) {
      const parts = rest.slice(4).split("\\");
      if (!parts[0] || !parts[1]) return null;
      return t.replace(/\\+$/, "");
    }
    if (/^[a-zA-Z]:\\/.test(rest)) {
      const rtrim = rest.replace(/\\+$/, "");
      return rtrim.length === 2 ? `\\\\?\\${rtrim}\\` : `\\\\?\\${rtrim}`;
    }
    return null;
  }
  if (t.startsWith("\\\\") || t.startsWith("//")) {
    const rest = t.slice(2);
    if (rest.startsWith(".") || rest.startsWith("?")) return null;
    const parts = rest.split(/[\\/]/);
    if (!parts[0] || !parts[1]) return null;
    return t.replace(/[\\/]+$/, "");
  }
  return null;
}

function defaultManagedRuntimeBase(): string {
  if (process.env.BP_WASM_RUNTIME_DIR) return process.env.BP_WASM_RUNTIME_DIR;
  if (process.platform === "win32") {
    for (const k of ["BACKPLANE_PREFIX", "BACKPLANE_BUILDS"]) {
      const root = cleanWinDir(process.env[k]);
      if (root) return join(root, "wasm-runtimes");
    }
    const lad = cleanWinDir(process.env.LOCALAPPDATA);
    if (lad) return join(lad, "Backplane", "wasm-runtimes");
  }
  const xdg = process.env.XDG_DATA_HOME || join(homedir(), ".local/share");
  return join(xdg, "backplane/wasm-runtimes");
}

function resolveRuntimeDir(envVar: string, relSubpath: string): string {
  const override = process.env[envVar];
  if (override) return override;
  const managed = join(defaultManagedRuntimeBase(), relSubpath);
  if (existsSync(managed)) return managed;
  const tmpFallback = join(BP_TMP, "wasm-runtimes", relSubpath);
  if (existsSync(tmpFallback)) return tmpFallback;
  return managed;
}

const OCCT_DIR = resolveRuntimeDir("BP_OCCT_DIR", "occt-import-js");
const SC_WEB_DIR = resolveRuntimeDir("BP_SOLIDCRAFT_WEB_DIR", "solidcraft-web");
const PCBJAM_DIR =
  process.env.BP_PCBJAM_DIR || join(defaultManagedRuntimeBase(), "vendor-gpl/pcbjam");
const PCBJAM_NO_AUTO_FETCH = process.env.BP_PCBJAM_NO_AUTO_FETCH === "1";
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
  ".gz": "application/octet-stream",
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

function gplHeaders(req?: Request): Record<string, string> {
  const defaultOrigin = `http://127.0.0.1:${PORT}`;
  let allowOrigin = defaultOrigin;
  const reqOrigin = req?.headers.get("origin");
  if (reqOrigin) {
    try {
      const parsed = new URL(reqOrigin);
      if (Number(parsed.port || (parsed.protocol === "https:" ? 443 : 80)) === PORT) {
        allowOrigin = parsed.origin;
      }
    } catch {
      // keep defaultOrigin
    }
  }
  return {
    "Cross-Origin-Opener-Policy": "same-origin",
    "Cross-Origin-Embedder-Policy": "require-corp",
    "Cross-Origin-Resource-Policy": "cross-origin",
    "Access-Control-Allow-Origin": allowOrigin,
    "Access-Control-Allow-Methods": "GET, HEAD, POST, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
    "Vary": "Origin",
    "Cache-Control": "no-store",
  };
}

function isPcbJamReady(): boolean {
  return existsSync(join(PCBJAM_DIR, "index.html"));
}

function readPcbJamVersion(): string {
  const stamp = join(PCBJAM_DIR, ".stamp");
  if (existsSync(stamp)) {
    try {
      return readFileSync(stamp, "utf8").trim() || "v0.4.4";
    } catch {
      return "v0.4.4";
    }
  }
  return existsSync(join(PCBJAM_DIR, "kicad_editor.wasm")) ? "v0.4.4" : "custom";
}

interface PcbJamInstallState {
  state: "ready" | "installing" | "missing" | "error";
  version: string;
  progress: string;
  error?: string;
}

const pcbJamInstall: PcbJamInstallState = isPcbJamReady()
  ? {
      state: "ready",
      version: readPcbJamVersion(),
      progress: "PCBJam KiCad-WASM runtime ready",
    }
  : {
      state: "missing",
      version: "v0.4.4",
      progress: "PCBJam KiCad-WASM runtime not yet staged",
    };

let activeInstallProc: ReturnType<typeof spawn> | null = null;

function startPcbJamInstall(): PcbJamInstallState {
  if (isPcbJamReady()) {
    pcbJamInstall.state = "ready";
    pcbJamInstall.version = readPcbJamVersion();
    pcbJamInstall.progress = "PCBJam KiCad-WASM runtime ready";
    pcbJamInstall.error = undefined;
    return pcbJamInstall;
  }
  if (activeInstallProc) {
    return pcbJamInstall;
  }

  const fetchScript = join(ROOT, "scripts/fetch-pcbjam-wasm.sh");
  if (!existsSync(fetchScript)) {
    pcbJamInstall.state = "error";
    pcbJamInstall.error = `Missing ${fetchScript}`;
    pcbJamInstall.progress = pcbJamInstall.error;
    return pcbJamInstall;
  }

  pcbJamInstall.state = "installing";
  pcbJamInstall.progress = "Downloading pinned KiCad-WASM runtime (v0.4.4, ~16 MB)…";
  pcbJamInstall.error = undefined;

  const child = spawn("bash", [fetchScript, PCBJAM_DIR], {
    cwd: ROOT,
    env: { ...process.env, BP_PCBJAM_DIR: PCBJAM_DIR },
    stdio: ["ignore", "pipe", "pipe"],
  });
  activeInstallProc = child;

  let errBuf = "";
  child.stdout?.on("data", (chunk: Buffer) => {
    const lines = chunk
      .toString("utf8")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    if (lines.length > 0) {
      pcbJamInstall.progress = lines[lines.length - 1].replace(/^\[pcbjam\]\s*/, "");
      console.log(`  [pcbjam] ${pcbJamInstall.progress}`);
    }
  });
  child.stderr?.on("data", (chunk: Buffer) => {
    errBuf += chunk.toString("utf8");
  });
  child.on("close", (code) => {
    activeInstallProc = null;
    if (code === 0 && isPcbJamReady()) {
      pcbJamInstall.state = "ready";
      pcbJamInstall.version = readPcbJamVersion();
      pcbJamInstall.progress = `PCBJam KiCad-WASM (${pcbJamInstall.version}) ready`;
      pcbJamInstall.error = undefined;
    } else {
      pcbJamInstall.state = "error";
      pcbJamInstall.error = (errBuf.trim().split(/\r?\n/).pop() || `Installer exited with code ${code}`);
      pcbJamInstall.progress = pcbJamInstall.error;
      console.error(`  [pcbjam] setup failed: ${pcbJamInstall.error}`);
    }
  });
  child.on("error", (err) => {
    activeInstallProc = null;
    pcbJamInstall.state = "error";
    pcbJamInstall.error = err.message;
    pcbJamInstall.progress = err.message;
  });

  return pcbJamInstall;
}

function getPcbJamStatus(): PcbJamInstallState {
  if (!activeInstallProc && isPcbJamReady() && pcbJamInstall.state !== "ready") {
    pcbJamInstall.state = "ready";
    pcbJamInstall.version = readPcbJamVersion();
    pcbJamInstall.progress = `PCBJam KiCad-WASM (${pcbJamInstall.version}) ready`;
    pcbJamInstall.error = undefined;
  }
  return { ...pcbJamInstall };
}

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
    const headers = gplHeaders(req);
    if (req.method === "OPTIONS") {
      return new Response(null, { status: 204, headers });
    }
    if (p === "/vendor-gpl/pcbjam/__status" && (req.method === "GET" || req.method === "HEAD")) {
      const body = JSON.stringify(getPcbJamStatus());
      return new Response(req.method === "HEAD" ? null : body, {
        status: 200,
        headers: { ...headers, "Content-Type": "application/json; charset=utf-8" },
      });
    }
    if (p === "/vendor-gpl/pcbjam/__install" && req.method === "POST") {
      const st = startPcbJamInstall();
      return new Response(JSON.stringify(st), {
        status: st.state === "error" ? 500 : 200,
        headers: { ...headers, "Content-Type": "application/json; charset=utf-8" },
      });
    }
    if (p.startsWith("/vendor-gpl/pcbjam/")) {
      const rel = p.slice("/vendor-gpl/pcbjam/".length) || "index.html";
      const target = safeSubpath(PCBJAM_DIR, rel);
      if (!target) return new Response("Forbidden", { status: 403, headers });
      return serveFile(target, req.method, headers);
    }
    return new Response("Not Found", { status: 404, headers });
  },
});

if (!isPcbJamReady() && !PCBJAM_NO_AUTO_FETCH && !NO_ISOLATION) {
  startPcbJamInstall();
}

// OpenCASCADE (occt-import-js, LGPL-2.1, 4 MB) for the 3D CAD tab's STEP files: fetched on start into the managed runtime folder when it is
// missing, pinned and checked (scripts/fetch-wasm-runtimes.sh occt), as PCBJam is; the tab's Retry Tessellation finds it once it is there.
// BP_OCCT_NO_AUTO_FETCH=1 leaves it to `scripts/fetch-wasm-runtimes.sh`.
const OCCT_NO_AUTO_FETCH = process.env.BP_OCCT_NO_AUTO_FETCH === "1";
function isOcctReady(): boolean {
  return existsSync(join(OCCT_DIR, "occt-import-js.js")) && existsSync(join(OCCT_DIR, "occt-import-js.wasm"));
}
function startOcctFetch(): void {
  const script = join(ROOT, "scripts/fetch-wasm-runtimes.sh");
  if (!existsSync(script)) return console.error(`  [occt] missing ${script}`);
  const child = spawn("bash", [script, dirname(OCCT_DIR), "occt"], {
    cwd: ROOT,
    env: { ...process.env, BP_OCCT_DIR: OCCT_DIR },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let errBuf = "";
  child.stdout?.on("data", (c: Buffer) => { for (const l of c.toString("utf8").split(/\r?\n/).filter(Boolean)) console.log(`  [occt] ${l.trim()}`); });
  child.stderr?.on("data", (c: Buffer) => { errBuf += c.toString("utf8"); });
  child.on("close", (code) => {
    if (code === 0 && isOcctReady()) console.log("  [occt] OpenCASCADE ready: the 3D CAD tab's Retry Tessellation loads it");
    else console.error(`  [occt] fetch failed: ${errBuf.trim().split(/\r?\n/).pop() || `exit ${code}`} (run scripts/fetch-wasm-runtimes.sh)`);
  });
  child.on("error", (e) => console.error(`  [occt] fetch failed: ${e.message}`));
}
if (!isOcctReady() && !OCCT_NO_AUTO_FETCH) startOcctFetch();

console.log(`Backplane Browser WASM server listening at http://127.0.0.1:${mainServer.port}/wasm.html`);
console.log(`  COOP/COEP: ${NO_ISOLATION ? "disabled (--no-isolation)" : "enabled (same-origin + require-corp)"}`);
console.log(`  OCCT dir:  ${OCCT_DIR} (${isOcctReady() ? "ready" : OCCT_NO_AUTO_FETCH ? "not fetched" : "fetching"})`);
console.log(`  GPL origin: http://127.0.0.1:${gplServer.port}/vendor-gpl/pcbjam/ (${getPcbJamStatus().state} · ${PCBJAM_DIR})`);
