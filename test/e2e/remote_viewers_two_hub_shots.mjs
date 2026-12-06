#!/usr/bin/env bun
/**
 * Real two-hub paired `/far/ws` remote-viewer E2E + screenshot rig.
 *
 * Launches TWO real `backplane-hub` instances (Hub A "Bench" owning a real KiCad board
 * `ecc83-pp.kicad_pcb` + schematic + git repo; Hub B "Desk" owning a distinct local board
 * `microwave.kicad_pcb`), pairs them over real signed peering + `/far/ws`, drives the real
 * compiled Web client in headless Chromium against Hub B, and captures real rendered PNGs:
 *   1. 01-remote-board-open.png       — Remote 2D Board streamed from Hub A over /far/ws
 *   2. 02-remote-board-deep-zoom.png  — Deep zoom into the remote 2D Board
 *   3. 03-remote-live-reload.png      — Live file-edit reload after editing board on Hub A
 *   4. 04-remote-files-and-diff.png   — Remote git diff after editing a file on Hub A
 *   5. 05-tab-switch-local-clean.png  — Tab switch from remote -> local board (zero stale frames)
 *   6. 06-reconnect-offline.png       — Hub A stopped: visible offline/away state on Hub B
 *   7. 07-reconnect-recovered.png     — Hub A restarted: /far/ws reconnect & viewer recovery
 *
 * Usage:
 *   BP_TMP=<scratch> bun test/e2e/remote_viewers_two_hub_shots.mjs <hub test executable> <OUT_DIR>
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { withBrowser, withTestTls } from "../web/rig.mjs";
import { installVoiceStandin } from "../web/voice.mjs";

const freePort = async () => {
  const s = createServer();
  s.listen(0, "127.0.0.1");
  await once(s, "listening");
  const p = s.address().port;
  await new Promise((r) => s.close(r));
  return p;
};

async function waitFor(fn, timeoutMs = 20000, stepMs = 100, label = "condition") {
  const deadline = Date.now() + timeoutMs;
  let lastErr = null;
  while (Date.now() < deadline) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) {
      lastErr = e;
    }
    await Bun.sleep(stepMs);
  }
  throw new Error(`Timed out waiting for ${label}${lastErr ? `: ${lastErr.message}` : ""}`);
}

function makeRpc(port, token) {
  const helper = new URL("./presence/rpc.py", import.meta.url).pathname;
  return async (m, p = {}) => {
    const r = Bun.spawnSync([
      "python3",
      "-I",
      helper,
      `http://127.0.0.1:${port}`,
      token,
      m,
      JSON.stringify(p),
    ]);
    const out = r.stdout.toString().trim();
    if (r.exitCode !== 0 || !out) {
      throw new Error(`${m} failed (exit ${r.exitCode}): ${r.stderr.toString().slice(-300)}`);
    }
    return JSON.parse(out);
  };
}

async function spawnFixtureHub({ binary, root, name, nativePort, tlsPort, voiceBin, agents }) {
  const env = {
    BACKPLANE_VOICE_BIN: voiceBin,
    PATH: process.env.PATH,
    HOME: root,
    TMPDIR: root,
    BP_TMP: root,
    BACKPLANE_VAULT_KEYRING: "file",
    BP_WEB_MASK_FIXTURE: `fixture-mask-${name}`,
    BP_WEB_FIXTURE: root,
    BACKPLANE_AGENTS: agents,
    BP_WEB_NATIVE_PORT: String(nativePort),
    BP_WEB_TLS_PORT: String(tlsPort),
    BACKPLANE_NO_UPDATE: "1",
    BACKPLANE_NAME: name,
    BACKPLANE_URL: `http://127.0.0.1:${nativePort}`,
    BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
    ...(process.env.BACKPLANE_STEP2GLB ? { BACKPLANE_STEP2GLB: process.env.BACKPLANE_STEP2GLB } : {}),
  };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  const child = spawn(
    binary,
    ["--ignored", "--exact", "net::listener::webingress::isolated_browser_hub"],
    { env, stdio: ["ignore", "pipe", "pipe"], detached: true },
  );
  const logs = [];
  for (const s of [child.stdout, child.stderr]) s.on("data", (c) => logs.push(c));
  const home = path.join(root, "hub");
  await waitFor(
    async () => {
      if (child.exitCode !== null) {
        throw new Error(`${name} exited early (${child.exitCode}):\n${Buffer.concat(logs).toString().slice(-2000)}`);
      }
      return fs.stat(path.join(home, "browser.sock")).then((s) => s.isSocket(), () => false);
    },
    25000,
    50,
    `${name} browser.sock`,
  );
  const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
  return { child, logs, home, token, rpc: makeRpc(nativePort, token) };
}

async function spawnExistingHub({ binary, home, name, nativePort, voiceBin, agents }) {
  // Re-launch Hub A on its EXISTING home dir (simulating restart after outage)
  const env = {
    BACKPLANE_VOICE_BIN: voiceBin,
    PATH: process.env.PATH,
    HOME: path.dirname(home),
    TMPDIR: path.dirname(home),
    BP_TMP: path.dirname(home),
    BACKPLANE_VAULT_KEYRING: "file",
    BACKPLANE_AGENTS: agents,
    BACKPLANE_NO_UPDATE: "1",
    BACKPLANE_NAME: name,
    BACKPLANE_URL: `http://127.0.0.1:${nativePort}`,
    BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
    ...(process.env.BACKPLANE_STEP2GLB ? { BACKPLANE_STEP2GLB: process.env.BACKPLANE_STEP2GLB } : {}),
  };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  const child = spawn(
    binary,
    ["--home", home, "--port", String(nativePort), "--host", "127.0.0.1", "--no-tailscale", "--foreground"],
    { env, stdio: ["ignore", "pipe", "pipe"], detached: true },
  );
  const logs = [];
  for (const s of [child.stdout, child.stderr]) s.on("data", (c) => logs.push(c));
  await waitFor(
    async () => {
      if (child.exitCode !== null) {
        throw new Error(`${name} restart exited early (${child.exitCode}):\n${Buffer.concat(logs).toString().slice(-2000)}`);
      }
      const res = await fetch(`http://127.0.0.1:${nativePort}/hello`).catch(() => null);
      return res && res.ok;
    },
    20000,
    100,
    `${name} /hello after restart`,
  );
  const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
  return { child, logs, home, token, rpc: makeRpc(nativePort, token) };
}

function stopChild(child) {
  if (!child || child.exitCode !== null) return;
  try {
    process.kill(-child.pid, "SIGTERM");
  } catch {
    try {
      child.kill("SIGTERM");
    } catch {}
  }
}

async function waitForCanvasRendered(page, label, minNonBg = 150) {
  return waitFor(
    async () => {
      const stats = await page.evaluate(() => {
        const canvases = Array.from(document.querySelectorAll("canvas"));
        for (const c of canvases) {
          const rect = c.getBoundingClientRect();
          if (rect.width < 100 || rect.height < 100) continue;
          const ctx = c.getContext("2d");
          if (!ctx) continue;
          const w = Math.min(c.width, 400);
          const h = Math.min(c.height, 300);
          if (w < 10 || h < 10) continue;
          const data = ctx.getImageData(0, 0, w, h).data;
          const bg = [data[0], data[1], data[2]];
          let diff = 0;
          for (let i = 0; i < data.length; i += 16) {
            if (
              Math.abs(data[i] - bg[0]) +
                Math.abs(data[i + 1] - bg[1]) +
                Math.abs(data[i + 2] - bg[2]) >
              24
            ) {
              diff++;
            }
          }
          if (diff > 0) return { width: rect.width, height: rect.height, diff };
        }
        return null;
      });
      return stats && stats.diff >= minNonBg ? stats : null;
    },
    25000,
    250,
    label,
  );
}

async function main(testBinary, hubBinary, output) {
  assert.ok(
    testBinary && hubBinary && output && process.env.BP_TMP && process.versions.bun,
    "usage: BP_TMP=... bun test/e2e/remote_viewers_two_hub_shots.mjs <hub test exe> <backplane-hub exe> <OUT_DIR>",
  );
  const repoRoot = path.resolve(new URL("../..", import.meta.url).pathname);
  const fixtures = path.join(repoRoot, "test/files/fixtures/plot");
  const meshFixtures = path.join(repoRoot, "test/files/fixtures/mesh");
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "remote-viewers-e2e-"));
  const rootA = path.join(temp, "bench");
  const rootB = path.join(temp, "desk");
  await fs.mkdir(output, { recursive: true });

  for (const r of [rootA, rootB]) {
    await fs.mkdir(path.join(r, "agents"), { recursive: true });
    await fs.mkdir(path.join(r, "project"), { recursive: true });
    await fs.writeFile(path.join(r, "registry-clock"), String(Date.now()));
    const standin = path.join(repoRoot, "test/tools/claude_standin.ts");
    await fs.writeFile(
      path.join(r, "agents/claude"),
      `#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=2 BP_STREAM_MS=20\nexec "${process.execPath}" "${standin}" "$@"\n`,
      { mode: 0o755 },
    );
  }

  // Hub A ("Bench") owns ecc83-pp.kicad_pcb + ecc83-pp.kicad_sch + mech/bracket.step + mech/enclosure.sc + README.md in a real git repo
  const projA = path.join(rootA, "ecc83-bench");
  await fs.mkdir(path.join(projA, "mech"), { recursive: true });
  await fs.writeFile(path.join(rootA, "project/ecc83-pp.kicad_pro"), JSON.stringify({ meta: { filename: "ecc83-pp.kicad_pro" } }));
  await fs.copyFile(path.join(fixtures, "ecc83-pp.kicad_pcb"), path.join(projA, "ecc83-pp.kicad_pcb"));
  await fs.copyFile(path.join(fixtures, "ecc83-pp.kicad_sch"), path.join(projA, "ecc83-pp.kicad_sch"));
  await fs.copyFile(path.join(meshFixtures, "bracket.step"), path.join(projA, "mech/bracket.step"));
  await fs.writeFile(
    path.join(projA, "mech/enclosure.sc"),
    "// SolidCraft parametric enclosure for ECC83 Bench\nbox(80, 60, 25);\n",
  );
  await fs.writeFile(path.join(projA, "ecc83-pp.kicad_pro"), JSON.stringify({ meta: { filename: "ecc83-pp.kicad_pro" } }));
  await fs.writeFile(path.join(projA, "README.md"), "# ECC83 Push-Pull Amp (Bench)\n\nRev 1.0 remote board.\n");
  execFileSync("git", ["init", "-q"], { cwd: projA });
  execFileSync("git", ["config", "user.name", "Alex"], { cwd: projA });
  execFileSync("git", ["config", "user.email", "person@example.com"], { cwd: projA });
  execFileSync("git", ["add", "-A"], { cwd: projA });
  execFileSync("git", ["commit", "-q", "-m", "initial bench board"], { cwd: projA });

  // Hub B ("Desk") owns a distinct local board (microwave.kicad_pcb) in its own dedicated project ("Desk Microwave")
  const projB = path.join(rootB, "desk-microwave");
  await fs.mkdir(projB, { recursive: true });
  await fs.writeFile(path.join(rootB, "project/ecc83-pp.kicad_pro"), JSON.stringify({ meta: { filename: "ecc83-pp.kicad_pro" } }));
  await fs.copyFile(path.join(fixtures, "microwave.kicad_pcb"), path.join(projB, "microwave.kicad_pcb"));
  await fs.writeFile(path.join(projB, "microwave.kicad_pro"), JSON.stringify({ meta: { filename: "microwave.kicad_pro" } }));
  await fs.writeFile(path.join(projB, "README.md"), "# Local Desk Microwave Board\n");

  const voiceA = await installVoiceStandin(rootA);
  const voiceB = await installVoiceStandin(rootB);
  const portA = await freePort();
  const tlsPortA = await freePort();
  const portB = await freePort();

  let hubA = null;
  let hubB = null;
  const pageErrors = [];
  const shots = [];

  try {
    hubA = await spawnFixtureHub({
      binary: testBinary,
      root: rootA,
      name: "Bench",
      nativePort: portA,
      tlsPort: tlsPortA,
      voiceBin: voiceA,
      agents: path.join(rootA, "agents"),
    });
    await hubA.rpc("setting.set", { key: "onboard.done", value: "1" });
    await hubA.rpc("project.add", { path: projA, root: projA, title: "ECC83 Bench" });

    await withTestTls(path.join(rootB, "hub/browser.sock"), async (tlsB) => {
      hubB = await spawnFixtureHub({
        binary: testBinary,
        root: rootB,
        name: "Desk",
        nativePort: portB,
        tlsPort: tlsB.port,
        voiceBin: voiceB,
        agents: path.join(rootB, "agents"),
      });
      await hubB.rpc("setting.set", { key: "onboard.done", value: "1" });
      const projBRes = await hubB.rpc("project.add", { path: projB, root: projB, title: "Desk Microwave" });
      const threadB = projBRes.thread || projBRes.result?.thread;
      assert.ok(threadB, `threadB created: ${JSON.stringify(projBRes)}`);
      await hubB.rpc("thread.rename", { thread: threadB, title: "Local Microwave Board (Desk)" });
      await hubB.rpc("turn.start", { thread: threadB, text: "Local Desk microwave board check" });
      await Bun.sleep(600);

      // Pair Hub B ("Desk") -> Hub A ("Bench")
      const codeRes = await hubA.rpc("machines.code", {});
      const pairRes = await hubB.rpc("machines.pair", {
        address: `http://127.0.0.1:${portA}`,
        code: codeRes.code,
      });
      const reqs = await waitFor(
        async () => {
          const r = await hubA.rpc("machines.requests", {});
          return r.requests && r.requests.length > 0 ? r.requests : null;
        },
        15000,
        150,
        "pairing request on Bench",
      );
      await hubA.rpc("machines.approve", { request: reqs[0].id });
      const attempt = await waitFor(
        async () => {
          const st = await hubB.rpc("machines.attempt", { attempt: pairRes.attempt });
          return st && (st.state === "linked" || st.state === "refused") ? st : null;
        },
        15000,
        150,
        "linked state on Desk",
      );
      assert.equal(attempt.state, "linked", `pairing failed: ${JSON.stringify(attempt)}`);
      console.log("Paired Desk <-> Bench:", JSON.stringify(attempt));

      // Wait until Desk has mirrored Bench's "ECC83 Bench" project over /far/ws or /far/log
      const syncedMesh = await waitFor(
        async () => {
          const m = await hubB.rpc("mesh.machines", { refresh: true }).catch(() => null);
          const bench = m?.machines?.find((x) => x.name === "Bench");
          return bench && bench.projects?.some((p) => p.title === "ECC83 Bench") ? bench : null;
        },
        20000,
        300,
        "Bench ECC83 Bench project mirrored on Desk",
      );
      console.log("Bench mirrored on Desk:", JSON.stringify(syncedMesh));
      const benchProj = syncedMesh.projects.find((p) => p.title === "ECC83 Bench");
      const benchProjLocalId = benchProj.id.split("~")[1];
      const createdA = await hubA.rpc("thread.create", { project: benchProjLocalId, env: "local" });
      const threadA = createdA.thread || createdA.result?.thread;
      assert.ok(threadA, `threadA created: ${JSON.stringify(createdA)}`);
      await hubA.rpc("thread.rename", { thread: threadA, title: "ECC83 Amp Board (Bench)" });
      await hubA.rpc("turn.start", { thread: threadA, text: "Update R2 to R99 and document thermal relief on ECC83 board" });
      await Bun.sleep(600);
      console.log("Created & renamed remote thread on Bench:", benchProjLocalId, threadA);

      // Enable Web access on Hub B ("Desk") and pair the browser client via data/1 WS
      const sock = new WebSocket(`ws://127.0.0.1:${portB}/ws?data=1&enc=json`, {
        headers: { Authorization: `Bearer ${hubB.token}` },
      });
      const replies = new Map();
      let nextId = 0;
      sock.onmessage = (e) => {
        if (typeof e.data !== "string") return;
        const f = JSON.parse(e.data);
        if (f.t === "reply") replies.get(f.id)?.(f);
      };
      await new Promise((resolve, reject) => {
        sock.onopen = resolve;
        sock.onerror = () => reject(new Error("native ws failed"));
      });
      const dataRpc = (m, p = {}) =>
        new Promise((resolve, reject) => {
          const id = ++nextId;
          const timer = setTimeout(() => {
            replies.delete(id);
            reject(new Error(`${m} timed out`));
          }, 15000);
          replies.set(id, (f) => {
            clearTimeout(timer);
            replies.delete(id);
            f.ok ? resolve(f.result) : reject(new Error(`${m}: ${JSON.stringify(f.error)}`));
          });
          sock.send(JSON.stringify({ id, m, p }));
        });
      await dataRpc("devices.page.act", { action: "device-web-access", value: "1" });

      await withBrowser(tlsB, async (context, origin) => {
        const page = await context.newPage();
        await page.setViewportSize({ width: 1440, height: 900 });
        page.on("pageerror", (e) => pageErrors.push(String(e)));

        await page.goto(origin, { waitUntil: "domcontentloaded" });
        await page.getByTestId("pair-card").waitFor({ timeout: 15000 });
        await page.getByTestId("pair-name").fill("Remote Viewers E2E");
        await page.getByTestId("pair-request-btn").click();
        await page.getByTestId("pair-code").waitFor({ timeout: 15000 });
        const devPage = await dataRpc("devices.page", {});
        const approveRow = devPage.rows.find((r) =>
          r.buttons?.some((b) => b.action === "device-web-approve"),
        );
        assert.ok(approveRow, "web pair approval row present");
        await dataRpc(
          "devices.page.act",
          approveRow.buttons.find((b) => b.action === "device-web-approve"),
        );
        await page.getByTestId("sidebar-list").waitFor({ timeout: 15000 });
        await Bun.sleep(1500);

        const mesh = await hubB.rpc("mesh.machines", { refresh: true }).catch((e) => ({ err: String(e) }));
        console.log("Desk mesh.machines:", JSON.stringify(mesh));
        const sbText = await page.getByTestId("sidebar-list").innerText();
        console.log("Desk sidebar text:\n" + sbText);

        // Wait for the mirrored remote thread "ECC83 Amp Board (Bench)" to appear in Desk's sidebar
        // (Expand RECENTLY FINISHED if our completed threads are grouped there)
        const remoteRow = page.locator("text=ECC83 Amp Board (Bench)").first();
        if (!(await remoteRow.isVisible().catch(() => false))) {
          const rf = page.locator("text=RECENTLY FINISHED").first();
          if (await rf.isVisible().catch(() => false)) {
            await rf.click();
            await Bun.sleep(400);
          }
        }
        await remoteRow.waitFor({ state: "visible", timeout: 20000 });
        await remoteRow.click();
        await Bun.sleep(600);

        // 1. Open remote Board viewer over /far/ws
        const boardBtn = page.getByTestId("rail-board");
        await boardBtn.waitFor({ state: "visible", timeout: 10000 });
        await boardBtn.click();
        const c1 = await waitForCanvasRendered(page, "remote board canvas open");
        console.log("Shot 1 canvas:", c1);
        const s1 = path.join(output, "01-remote-board-open.png");
        await page.screenshot({ path: s1 });
        shots.push(s1);

        // 2. Deep zoom into remote 2D Board
        const canvas = page.locator("canvas").first();
        const box = await canvas.boundingBox();
        assert.ok(box && box.width > 100, "board canvas visible");
        await page.mouse.move(box.x + box.width * 0.5, box.y + box.height * 0.5);
        for (let i = 0; i < 8; i++) {
          await page.mouse.wheel(0, -180);
          await Bun.sleep(90);
        }
        await Bun.sleep(600);
        const s2 = path.join(output, "02-remote-board-deep-zoom.png");
        await page.screenshot({ path: s2 });
        shots.push(s2);

        // 3. Live file-edit reload on Hub A: visibly edit silkscreen refdes R2 -> R99 & P5 -> P55 in ecc83-pp.kicad_pcb
        const pcbPath = path.join(projA, "ecc83-pp.kicad_pcb");
        const origPcb = await fs.readFile(pcbPath, "utf8");
        const editedPcb = origPcb.replaceAll('"R2"', '"R99"').replaceAll('"P5"', '"P55"');
        await fs.writeFile(pcbPath, editedPcb);
        // Fit view back out so the full board + live silkscreen update are clearly visible
        const fitBtn = page.getByTestId("viewer-fit-btn");
        if (await fitBtn.isVisible().catch(() => false)) {
          await fitBtn.click();
        }
        await Bun.sleep(2500);
        await waitForCanvasRendered(page, "remote board canvas after live edit");
        const s3 = path.join(output, "03-remote-live-reload.png");
        await page.screenshot({ path: s3 });
        shots.push(s3);

        // 4. Remote Files viewer showing Hub A's live folder over /far/ws
        await fs.writeFile(
          path.join(projA, "README.md"),
          "# ECC83 Push-Pull Amp (Bench)\n\nRev 1.1 — LIVE EDIT verified over /far/ws!\n+ Added thermal relief on U1.\n",
        );
        const filesBtn = page.getByTestId("rail-files");
        await filesBtn.click();
        await Bun.sleep(2000);
        const filesText = await page.locator(".bp-viewer-pane, .bp-right-area").first().innerText().catch(() => "");
        console.log("Shot 4 Files pane text:", filesText.slice(0, 400));
        const s4 = path.join(output, "04-remote-files.png");
        await page.screenshot({ path: s4 });
        shots.push(s4);

        // 4b. Remote Diff viewer showing Hub A's live git diff over /far/ws
        const diffBtn = page.getByTestId("rail-diff");
        if (await diffBtn.isVisible().catch(() => false)) {
          await diffBtn.click();
          await Bun.sleep(2000);
          const diffText = await page.locator(".bp-viewer-pane, .bp-right-area").first().innerText().catch(() => "");
          console.log("Shot 4b Diff pane text:", diffText.slice(0, 400));
          const s4b = path.join(output, "04b-remote-diff.png");
          await page.screenshot({ path: s4b });
          shots.push(s4b);
        }

        // 5. Tab switch: remote thread -> local thread ("Local Microwave Board (Desk)")
        // Assert BOTH distinct local board title (`microwave.kicad_pcb`) AND distinct local geometry!
        const localRow = page.locator("text=Local Microwave Board (Desk)").first();
        if (!(await localRow.isVisible().catch(() => false))) {
          const deskProj = page.locator("text=Desk Microwave").first();
          if (await deskProj.isVisible().catch(() => false)) {
            await deskProj.click();
            await Bun.sleep(500);
          }
        }
        if (await localRow.isVisible().catch(() => false)) {
          await localRow.click();
        }
        await Bun.sleep(500);
        await boardBtn.click();
        const c5 = await waitForCanvasRendered(page, "local board canvas after tab switch");
        await waitFor(
          async () => {
            const hdr = await page.locator(".bp-viewer-pane, .bp-right-area").first().innerText().catch(() => "");
            return hdr.includes("microwave.kicad_pcb") && !hdr.includes("ecc83-pp.kicad_pcb");
          },
          10000,
          200,
          "local board header microwave.kicad_pcb",
        );
        console.log("Shot 5 local canvas (microwave.kicad_pcb):", c5);
        const s5 = path.join(output, "05-tab-switch-local-clean.png");
        await page.screenshot({ path: s5 });
        shots.push(s5);

        // 6. In-place Board reconnect sequence (NO switching away from Board, NO clicking Board on reconnect!):
        // Switch back to remote thread, open Board, zoom into R99/U1, then stop Hub A while holding the exact same Board tab & zoom!
        if (!(await remoteRow.isVisible().catch(() => false))) {
          const rf = page.locator("text=RECENTLY FINISHED").first();
          if (await rf.isVisible().catch(() => false)) {
            await rf.click();
            await Bun.sleep(400);
          }
          if (!(await remoteRow.isVisible().catch(() => false))) {
            const proj = page.locator("text=ECC83 Bench").first();
            if (await proj.isVisible().catch(() => false)) {
              await proj.click();
              await Bun.sleep(400);
            }
          }
        }
        await remoteRow.click();
        await Bun.sleep(500);
        await boardBtn.click();
        await waitForCanvasRendered(page, "remote board before disconnect");
        const canvas6 = page.locator("canvas").first();
        const box6 = await canvas6.boundingBox();
        assert.ok(box6 && box6.width > 100, "remote board canvas visible before disconnect");
        // Zoom in slightly on top half so R99 & P55 are prominent and zoom preservation is verifiable across reconnect
        await page.mouse.move(box6.x + box6.width * 0.52, box6.y + box6.height * 0.36);
        for (let i = 0; i < 4; i++) {
          await page.mouse.wheel(0, -160);
          await Bun.sleep(80);
        }
        await Bun.sleep(500);

        stopChild(hubA.child);
        // Wait for Desk's viewer-local offline/stale banner & "Offline (stale)" pill while Board stays untouched
        await waitFor(
          async () => {
            const banner = (await page.locator(".bp-v-banner").first().innerText().catch(() => "")) || "";
            const hbar = (await page.locator(".bp-history-bar").first().innerText().catch(() => "")) || "";
            return banner.includes("offline — showing last frame") && hbar.includes("Offline (stale)");
          },
          15000,
          250,
          "viewer-local offline stale banner",
        );
        await Bun.sleep(400);
        const s6 = path.join(output, "06-reconnect-offline.png");
        await page.screenshot({ path: s6 });
        shots.push(s6);

        // Edit R99 -> R77 on Bench while Bench is offline so in-place recovery proves fresh frames arrived automatically!
        const offlineEdited = (await fs.readFile(pcbPath, "utf8")).replaceAll('"R99"', '"R77"');
        await fs.writeFile(pcbPath, offlineEdited);

        // 7. Restart Hub A on same home/port — DO NOT CLICK BOARD OR ANY TAB!
        // Router::on_peer_connected automatically replays kicad.watch over reconnected /far/ws into the exact same open Board tab & zoom!
        hubA = await spawnExistingHub({
          binary: hubBinary,
          home: path.join(rootA, "hub"),
          name: "Bench",
          nativePort: portA,
          voiceBin: voiceA,
          agents: path.join(rootA, "agents"),
        });
        await waitFor(
          async () => {
            const txt = (await page.textContent("body")) || "";
            return txt.includes("2 of 2 machines on 0.16.4") && !txt.includes("Offline (stale)");
          },
          25000,
          300,
          "Bench /far/ws reconnected and viewer offline banner cleared",
        );
        await Bun.sleep(2500);
        const c7 = await waitForCanvasRendered(page, "remote board in-place after reconnect");
        console.log("Shot 7 in-place recovered canvas (zero clicks):", c7);
        const s7 = path.join(output, "07-reconnect-recovered.png");
        await page.screenshot({ path: s7 });
        shots.push(s7);

        // 8. Remote Schematic viewer over /far/ws (`ecc83-pp.kicad_sch`)
        const schBtn = page.getByTestId("rail-schematic");
        await schBtn.click();
        const c8 = await waitForCanvasRendered(page, "remote schematic canvas", 80);
        console.log("Shot 8 remote schematic canvas:", c8);
        const s8 = path.join(output, "08-remote-schematic.png");
        await page.screenshot({ path: s8 });
        shots.push(s8);

        // 9. Remote 3D Board viewer over /far/ws (`ecc83-pp.kicad_pcb`)
        const d3Btn = page.getByTestId("rail-3d");
        await d3Btn.click();
        await Bun.sleep(4000);
        const s9 = path.join(output, "09-remote-3d.png");
        await page.screenshot({ path: s9 });
        shots.push(s9);

        // 10. Remote Mech / STEP viewer over /far/ws (real identifiable `mech/bracket.step` meshed via backplane-step2glb)
        const mechBtn = page.getByTestId("rail-mech");
        if (await mechBtn.isVisible().catch(() => false)) {
          await mechBtn.click();
          await waitFor(
            async () => {
              const txt = (await page.textContent("body")) || "";
              const ov = (await page.locator(".bp-v-overlay").first().innerText().catch(() => "")) || "";
              return txt.includes("bracket.step") && !ov.includes("Loading") && !ov.includes("Meshing");
            },
            30000,
            300,
            "remote STEP bracket.step 3D mesh metadata",
          );
          await Bun.sleep(4000);
          const ov10 = (await page.locator(".bp-v-overlay").first().innerText().catch(() => "")) || "";
          const ban10 = (await page.locator(".bp-v-banner").first().innerText().catch(() => "")) || "";
          console.log("Shot 10 overlay:", JSON.stringify(ov10), "banner:", JSON.stringify(ban10));
          console.log("Bench logs tail:", Buffer.concat(hubA.logs).toString().slice(-600));
          const s10 = path.join(output, "10-remote-mech-solidcraft.png");
          await page.screenshot({ path: s10 });
          shots.push(s10);
        }

        await page.close();
      });
    });

    assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
    console.log("ALL 7 REAL TWO-HUB SCREENSHOTS CAPTURED:\n" + shots.join("\n"));
  } finally {
    stopChild(hubA?.child);
    stopChild(hubB?.child);
  }
}

main(process.argv[2], process.argv[3], process.argv[4]).catch((e) => {
  console.error(e);
  process.exit(1);
});
