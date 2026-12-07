#!/usr/bin/env bun
/**
 * Live-scale (76 projects, 7,500 threads, 140,000 settings, 450 tasks, 40 open asks, 25 bots, 15 rooms)
 * real Chromium Web + GPUI visual & keystroke-latency capture for p3-neon.
 *
 * Usage:
 *   BP_TMP=/home/h/.cache/bp-tmp bun test/perf/p3_visual_bench.mjs <hub_test_bin> <out_dir>
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import { spawn } from "node:child_process";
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

function pct(arr, p) {
  if (!arr.length) return 0;
  const s = [...arr].sort((a, b) => a - b);
  const idx = Math.min(s.length - 1, Math.round((s.length - 1) * p));
  return Number(s[idx].toFixed(2));
}

function stats(arr) {
  const mean = arr.reduce((a, b) => a + b, 0) / Math.max(1, arr.length);
  return {
    n: arr.length,
    p50_ms: pct(arr, 0.50),
    p95_ms: pct(arr, 0.95),
    p99_ms: pct(arr, 0.99),
    mean_ms: Number(mean.toFixed(2)),
    samples_ms: arr.map((x) => Number(x.toFixed(2))),
  };
}

async function seedLiveScaleEvents(eventsPath) {
  const baseTs = Math.floor(Date.now() / 1000) - 86400 * 10;
  const domains = [
    "pcb-router", "kicad-viewer", "usb-pd-board", "motor-driver",
    "lidar-sensor", "power-supply", "enclosure-cad", "firmware-stm32",
    "ble-beacon", "thermal-sim", "audio-dsp", "can-bus-node",
    "battery-bms", "oled-display", "fpga-bridge", "antenna-rf",
    "stepper-ctrl", "solar-mppt", "gps-tracker",
  ];
  const actions = [
    "Fix", "Optimize", "Review", "Design", "Debug", "Refactor", "Verify",
    "Benchmark", "Layout", "Route", "Simulate", "Test", "Measure", "Calibrate", "Audit",
  ];

  const lines = [];
  lines.push(JSON.stringify({ $: "SettingSet", key: "onboard.done", value: "1", at: baseTs }));
  lines.push(JSON.stringify({ $: "SettingSet", key: "web.enabled", value: "1", at: baseTs }));

  // 76 projects
  for (let p = 0; p < 76; p++) {
    const pid = `p${String(p).padStart(3, "0")}`;
    const dom = domains[p % domains.length];
    const title = `${dom}-rev${Math.floor(p / domains.length) + 1}`;
    lines.push(JSON.stringify({
      $: "ProjectCreated", id: pid, title, root: `/home/user/hw/${title}`, at: baseTs + p * 100,
    }));
  }

  // 25 bots (placeholder names only: Bub, Alex, Sam, Agent-*)
  for (let b = 0; b < 25; b++) {
    const bid = `bot-${String(b).padStart(2, "0")}`;
    const bth = `t-bot-${String(b).padStart(2, "0")}`;
    const name = b === 0 ? "Bub" : b === 1 ? "Alex Reviewer" : b === 2 ? "Sam Thermal" : `Agent ${domains[b % domains.length]} ${b}`;
    lines.push(JSON.stringify({
      $: "ThreadCreated", id: bth, project: "scratch", title: name, provider: "claude", model: "sonnet", at: baseTs + b,
    }));
    lines.push(JSON.stringify({
      $: "BotSet", id: bid, name, thread: bth, persona: "Hardware review assistant", at: baseTs + b,
    }));
  }
  lines.push(JSON.stringify({ $: "UberSet", bot: "bot-00", uid: "u1", at: baseTs + 30 }));

  // 15 rooms
  for (let r = 0; r < 15; r++) {
    lines.push(JSON.stringify({
      $: "RoomSet",
      id: `room-${String(r).padStart(2, "0")}`,
      name: `hw-team-${domains[r % domains.length]}`,
      members: "bot-00\nbot-01\nbot-02",
      ephemeral: false,
      closed: false,
      at: baseTs + r * 50,
    }));
  }

  // 7,500 threads across 76 projects (including long title & staleness test target)
  for (let i = 0; i < 7500; i++) {
    const tid = `t-${String(i).padStart(5, "0")}`;
    const pid = `p${String(i % 76).padStart(3, "0")}`;
    const dom = domains[i % domains.length];
    const act = actions[Math.floor(i / 7) % actions.length];
    let title;
    if (i === 7499) {
      title = "Zebra thermal calibration target for live staleness check";
    } else if (i === 7498) {
      title = "Lidar sensor very long thread title checking clean truncation and zero overflow in popup row";
    } else if (i % 50 === 0) {
      title = `${act} ${dom} schematic review`;
    } else {
      title = `${act} ${dom} issue #${i} impedance check`;
    }
    const at = baseTs + 10000 + i * 10;
    lines.push(JSON.stringify({
      $: "ThreadCreated", id: tid, project: pid, title, provider: "claude", model: "sonnet", at,
    }));
    if (i % 3 === 0 && i < 7490) {
      lines.push(JSON.stringify({ $: "ThreadSettled", id: tid, manual: false, at: at + 5 }));
    }
    if (i % 4 === 0 || i >= 7495) {
      lines.push(JSON.stringify({
        $: "SettingSet",
        key: `summary.${tid}`,
        value: `Checked ${dom} layout impedance and decoupling caps for #${i}`,
        at: at + 6,
      }));
    }
  }

  // 2,000 messages so full-text search has real hits
  for (let m = 0; m < 2000; m++) {
    const tid = `t-${String(7499 - (m % 500)).padStart(5, "0")}`;
    const dom = domains[m % domains.length];
    lines.push(JSON.stringify({
      $: "MessagePosted",
      thread: tid,
      msg: `m-${String(m).padStart(5, "0")}`,
      role: m % 2 === 0 ? "user" : "assistant",
      text: `Measured ${dom} impedance and thermal margin on rev2 bus ${m % 16} with lidar calibration probe`,
      at: baseTs + 100000 + m * 5,
    }));
  }

  // 450 delegated tasks
  for (let k = 0; k < 450; k++) {
    const task = `task-${String(k).padStart(4, "0")}`;
    const parent = `t-${String((k * 13) % 7500).padStart(5, "0")}`;
    const child = `t-${String((k * 13 + 1) % 7500).padStart(5, "0")}`;
    lines.push(JSON.stringify({ $: "TaskDelegated", task, parent, child, depth: 1, at: baseTs + 200000 + k }));
    if (k % 2 === 0) {
      lines.push(JSON.stringify({ $: "TaskStateSet", task, state: "done", summary: "ok", at: baseTs + 201000 + k }));
    }
  }

  // 40 open asks + 500 closed asks
  for (let a = 0; a < 540; a++) {
    const id = `ask-${String(a).padStart(4, "0")}`;
    const th = `t-${String((a * 11) % 7500).padStart(5, "0")}`;
    lines.push(JSON.stringify({
      $: "AskOpened", id, thread: th, kind: a % 2 === 0 ? "approval" : "question",
      tool: "Bash", detail: "Run DRC check?", options: "yes\nno", at: baseTs + 250000 + a,
    }));
    if (a >= 40) {
      lines.push(JSON.stringify({ $: "AskClosed", id, answer: "yes", at: baseTs + 251000 + a }));
    }
  }

  // 140,000 settings
  const prefixes = [
    "tok.day.2026-12-01.", "seen.t-", "told.t-", "usage.t-",
    "sidebar.looked.t-", "sidebar.visit.p", "session.t-",
  ];
  const need = 140000 - 1900;
  for (let s = 0; s < need; s++) {
    const pre = prefixes[s % prefixes.length];
    lines.push(JSON.stringify({
      $: "SettingSet", key: `${pre}${String(s).padStart(6, "0")}`, value: String(baseTs + s), at: baseTs + 300000 + s,
    }));
  }

  await fs.writeFile(eventsPath, lines.join("\n") + "\n");
  return { eventsCount: lines.length };
}

async function main() {
  const [binary, outDir] = process.argv.slice(2);
  assert.ok(binary && outDir && process.env.BP_TMP, "usage: BP_TMP=... bun test/perf/p3_visual_bench.mjs <hub_test_bin> <out_dir>");
  const webOut = path.join(outDir, "web");
  const gpuiOut = path.join(outDir, "gpui");
  await fs.mkdir(webOut, { recursive: true });
  await fs.mkdir(gpuiOut, { recursive: true });

  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "p3-live-scale-"));
  const home = path.join(temp, "hub");
  const agents = path.join(temp, "agents");
  const project = path.join(temp, "project");
  const seedPath = path.join(temp, "seed-events.jsonl");
  await fs.mkdir(agents, { recursive: true });
  await fs.mkdir(project, { recursive: true });
  await fs.writeFile(path.join(temp, "registry-clock"), String(Date.now()));
  await fs.writeFile(path.join(project, "ecc83-pp.kicad_pro"), "{}");

  const tSeed = performance.now();
  const seeded = await seedLiveScaleEvents(seedPath);
  console.log(`Seeded ${seeded.eventsCount} events in ${(performance.now() - tSeed).toFixed(0)} ms`);

  const standin = new URL("../tools/claude_standin.ts", import.meta.url).pathname;
  await fs.writeFile(
    path.join(agents, "claude"),
    `#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=2 BP_STREAM_MS=10\nexec "${process.execPath}" "${standin}" "$@"\n`,
    { mode: 0o755 },
  );

  const nativePort = await freePort();
  const root = path.resolve(new URL("../..", import.meta.url).pathname);

  await withTestTls(path.join(home, "browser.sock"), async (tls) => {
    const env = {
      BACKPLANE_VOICE_BIN: await installVoiceStandin(temp),
      PATH: process.env.PATH,
      HOME: temp,
      TMPDIR: temp,
      BP_TMP: temp,
      BACKPLANE_VAULT_KEYRING: "file",
      BP_WEB_MASK_FIXTURE: "fixture-mask-p3",
      BP_WEB_FIXTURE: temp,
      BP_WEB_SEED_EVENTS: seedPath,
      BACKPLANE_COPY: "1",
      RUST_BACKTRACE: "1",
      BACKPLANE_AGENTS: agents,
      BP_WEB_NATIVE_PORT: String(nativePort),
      BP_WEB_TLS_PORT: String(tls.port),
      BACKPLANE_NO_UPDATE: "1",
      BACKPLANE_NAME: "Desktop",
      BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
    };

    const child = spawn(
      binary,
      ["--ignored", "--exact", "--nocapture", "net::listener::webingress::isolated_browser_hub"],
      { env, stdio: ["ignore", "pipe", "pipe"], detached: true },
    );
    const logs = [];
    for (const s of [child.stdout, child.stderr]) s.on("data", (c) => logs.push(c));

    try {
      for (let i = 0; ; i++) {
        const ok = await fs.stat(path.join(home, "browser.sock")).then((s) => s.isSocket(), () => false);
        if (ok) break;
        if (child.exitCode !== null || i >= 1200) {
          throw new Error("Hub failed to start:\n" + Buffer.concat(logs).toString().slice(-3000));
        }
        await Bun.sleep(50);
      }
      // Give policy boot a moment to finish folding 140k settings + 7.5k threads
      await Bun.sleep(1500);

      const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
      const sock = new WebSocket(`ws://127.0.0.1:${nativePort}/ws?data=1&enc=json`, {
        headers: { Authorization: `Bearer ${token}` },
      });
      const replies = new Map();
      let nextId = 0;
      sock.onmessage = (e) => {
        if (typeof e.data !== "string") return;
        const f = JSON.parse(e.data);
        if (f.t === "reply") replies.get(f.id)?.(f);
      };
      sock.onclose = (e) => console.error("native ws closed:", e.code, e.reason);
      await new Promise((resolve, reject) => {
        sock.onopen = resolve;
        sock.onerror = () => reject(new Error("native ws failed"));
      });
      const rpc = (m, p = {}) =>
        new Promise((resolve, reject) => {
          const id = ++nextId;
          const timer = setTimeout(() => {
            replies.delete(id);
            reject(new Error(`${m} timed out; hub log:\n${Buffer.concat(logs).toString().slice(-6000)}`));
          }, 15000);
          replies.set(id, (f) => {
            clearTimeout(timer); replies.delete(id);
            f.ok ? resolve(f.result) : reject(new Error(`${m}: ${JSON.stringify(f.error)}`));
          });
          sock.send(JSON.stringify({ id, m, p }));
        });

      // ---- 1. Real Chromium Web Capture + 30-keystroke latency measurements ----
      const timings = {};
      await withBrowser(tls, async (context, origin) => {
        await rpc("devices.page.act", { action: "device-web-access", value: "1" });
        const page = await context.newPage();
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.goto(origin);
        await page.getByTestId("pair-card").waitFor({ timeout: 15000 });
        await page.getByTestId("pair-name").fill("P3 Bench Browser");
        await page.getByTestId("pair-request-btn").click();
        await page.getByTestId("pair-code").waitFor({ timeout: 10000 });
        const devPage = await rpc("devices.page", {});
        const row = devPage.rows.find((r) => r.buttons?.some((b) => b.action === "device-web-approve"));
        await rpc("devices.page.act", row.buttons.find((b) => b.action === "device-web-approve"));
        await page.getByTestId("sidebar-list").waitFor({ timeout: 20000 });
        // Click a thread in the sidebar (or Bub) so the composer is visible
        const firstThread = page.locator('[data-testid="sidebar-list"] [data-thread], [data-testid="sidebar-list"] .bp-sb-row, [data-testid="sidebar-list"] button').first();
        await firstThread.click({ timeout: 10000 }).catch(() => {});
        const composer = page.locator('[data-testid="composer-input"], .bp-composer textarea, textarea.bp-composer-ta').first();
        await composer.waitFor({ state: "visible", timeout: 15000 });
        await Bun.sleep(400);

        const popup = page.locator('[data-testid="slash-menu"]');

        async function captureSigil(name, text, expectVisible = true) {
          await composer.click();
          await composer.fill("");
          await Bun.sleep(60);
          await composer.fill(text);
          await composer.evaluate((el) => el.dispatchEvent(new Event("input", { bubbles: true })));
          if (expectVisible) {
            await popup.locator(".bp-popup-row").first().waitFor({ state: "visible", timeout: 8000 });
          } else {
            await Bun.sleep(250);
          }
          await page.screenshot({ path: path.join(webOut, `${name}.png`) });
        }

        async function measureSigil(label, queries, iters = 30) {
          const samples = [];
          await composer.click();
          for (let i = 0; i < iters; i++) {
            const q = queries[i % queries.length];
            await composer.fill("");
            await composer.evaluate((el) => el.dispatchEvent(new Event("input", { bubbles: true })));
            await popup.waitFor({ state: "hidden", timeout: 3000 }).catch(() => {});
            const t0 = performance.now();
            await composer.fill(q);
            await composer.evaluate((el) => el.dispatchEvent(new Event("input", { bubbles: true })));
            await popup.locator(".bp-popup-row").first().waitFor({ state: "visible", timeout: 5000 });
            samples.push(performance.now() - t0);
          }
          timings[label] = stats(samples);
          console.log(`Web ${label}:`, timings[label]);
        }

        // Capture all 4 sigils
        await captureSigil("web-sigil-thread", ">lidar", true);
        await captureSigil("web-sigil-project", "%motor", true);
        await captureSigil("web-sigil-bot", "@bub", true);
        await captureSigil("web-sigil-room", "#hw", true);

        // Staleness check: verify >zebra appears before delete, then delete t-07499 live and verify >zebra vanishes!
        await captureSigil("web-stale-before-delete", ">zebra", true);
        const beforeText = await popup.innerText();
        assert.ok(beforeText.toLowerCase().includes("zebra"), "expected >zebra before delete");
        await rpc("thread.act", { thread: "t-07499", action: "delete" });
        await Bun.sleep(150);
        await captureSigil("web-stale-after-delete", ">zebra", false);
        const afterText = (await popup.innerText().catch(() => "")).toLowerCase();
        assert.ok(!afterText.includes("zebra"), `deleted thread 'zebra' must disappear immediately, got: ${afterText}`);
        console.log("Staleness check PASSED: >zebra vanished immediately after thread.act delete");

        // Measure 30-keystroke distributions per sigil
        await measureSigil("sigil_thread", [">lidar", ">usb-pd", ">motor", ">pcb", ">thermal"], 30);
        await measureSigil("sigil_project", ["%motor", "%lidar", "%power", "%solar", "%pcb"], 30);
        await measureSigil("sigil_bot", ["@bub", "@alex", "@sam", "@agent"], 30);
        await measureSigil("sigil_room", ["#hw", "#hw-team-pcb", "#hw-team-lidar"], 30);
        await composer.fill("");

        // Sidebar search screenshot
        const sideFilter = page.locator('input[type="search"]').first();
        if (await sideFilter.isVisible().catch(() => false)) {
          await sideFilter.fill("lidar");
          await Bun.sleep(250);
          await page.screenshot({ path: path.join(webOut, "web-sidebar-search.png") });
          await sideFilter.fill("");
        }

        // Command palette search + empty state + 30-sample latency
        await page.keyboard.press("Control+k");
        const palInput = page.locator(".bp-palette-input, .bp-palette input").first();
        await palInput.waitFor({ state: "visible", timeout: 5000 });
        await palInput.fill("lidar");
        await page.locator(".bp-palette-row, .bp-palette-item").first().waitFor({ state: "visible", timeout: 5000 });
        await Bun.sleep(150);
        await page.screenshot({ path: path.join(webOut, "web-palette-search.png") });

        // Empty state in palette
        await palInput.fill("zzzz_nonexistent_query_999");
        await page.locator(".bp-palette-empty").waitFor({ state: "visible", timeout: 5000 });
        await page.screenshot({ path: path.join(webOut, "web-empty-state.png") });

        // 30 palette search timings
        const palSamples = [];
        const pqs = ["lidar", "motor", "thermal", "impedance", "solar"];
        for (let i = 0; i < 30; i++) {
          const q = pqs[i % pqs.length];
          await palInput.fill("");
          await Bun.sleep(20);
          const t0 = performance.now();
          await palInput.fill(q);
          await page.locator(".bp-palette-row, .bp-palette-item").first().waitFor({ state: "visible", timeout: 5000 });
          palSamples.push(performance.now() - t0);
        }
        timings.palette_search = stats(palSamples);
        console.log("Web palette_search:", timings.palette_search);
      });

      await fs.writeFile(path.join(outDir, "browser-timings.json"), JSON.stringify(timings, null, 2));

      // ---- 2. Real GPUI Desktop Capture against the SAME live-scale hub ----
      const gpuiBin = "/home/h/.backplane-gpui-dev/builds/20261207-141709-9c6fc298c3/backplane-gpui";
      const gpuiExists = await fs.stat(gpuiBin).then(() => true, () => false);
      if (gpuiExists) {
        const gwork = await fs.mkdtemp(path.join(temp, "gpui-"));
        await fs.mkdir(path.join(gwork, "home"), { recursive: true });
        await fs.mkdir(path.join(gwork, "run"), { recursive: true });
        // Full GPUI visual gate: sigil popups (@ > % #), command palette, empty state, and sidebar search!
        const safeSteps = [
          { select: 0 },
          { wait: 1000 },
          { popup: ">lidar" },
          { wait: 500 },
          { shot: "gpui-sigil-thread" },
          { popup: "%motor" },
          { wait: 500 },
          { shot: "gpui-sigil-project" },
          { popup: "@bub" },
          { wait: 500 },
          { shot: "gpui-sigil-bot" },
          { popup: "#hw" },
          { wait: 500 },
          { shot: "gpui-sigil-room" },
          { popup: "" },
          { wait: 200 },
          { keys: "ctrl-k" },
          { wait: 400 },
          { keys: "l i d a r" },
          { wait: 500 },
          { shot: "gpui-palette" },
          { keys: "z z z z" },
          { wait: 500 },
          { shot: "gpui-empty" },
          { escape: true },
          { wait: 200 },
          { click: "ui:Search" },
          { wait: 200 },
          { keys: "l i d a r" },
          { wait: 700 },
          { shot: "gpui-sidebar-search" },
        ];
        await fs.writeFile(path.join(gwork, "script.json"), JSON.stringify(safeSteps));
        const dispNum = 550 + (process.pid % 400);
        const display = `:${dispNum}`;
        const xvfbBin = process.env.XVFB || "/home/h/.local/xvfb-root/usr/bin/Xvfb";
        const xvfbLib = process.env.XVFB_LIB || "/home/h/.local/xvfb-root/usr/lib/x86_64-linux-gnu";
        const xvfb = spawn(xvfbBin, [display, "-screen", "0", "1440x900x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], {
          env: { ...process.env, LD_LIBRARY_PATH: xvfbLib },
          stdio: "ignore",
        });
        await Bun.sleep(500);
        await fs.writeFile(path.join(gwork, "i3.conf"), `font pango:monospace 8\nnew_window none\ndefault_border none\nhide_edge_borders both\nipc-socket ${gwork}/i3.sock\n`);
        const i3 = spawn("i3", ["-c", path.join(gwork, "i3.conf")], { env: { PATH: process.env.PATH, HOME: path.join(gwork, "home"), DISPLAY: display, XDG_RUNTIME_DIR: path.join(gwork, "run") }, stdio: "ignore" });
        await Bun.sleep(500);
        const logPath = path.join(gwork, "client.log");
        await fs.writeFile(logPath, "");
        const watcher = spawn("python3", [path.join(root, "test/viewers/rail_shots_driver.py"), "watch", display, logPath, gwork, gpuiOut, path.join(gwork, "stop")], { stdio: "ignore" });
        const logFd = await fs.open(logPath, "w");
        const gpui = spawn(gpuiBin, ["--url", `http://127.0.0.1:${nativePort}`, "--token-file", path.join(home, "token"), "--script", path.join(gwork, "script.json"), "--exit-after", "60"], {
          env: {
            PATH: process.env.PATH, HOME: path.join(gwork, "home"),
            XDG_CONFIG_HOME: path.join(gwork, "home/config"), XDG_DATA_HOME: path.join(gwork, "home/data"),
            XDG_CACHE_HOME: path.join(gwork, "home/cache"), XDG_RUNTIME_DIR: path.join(gwork, "run"),
            DISPLAY: display, LC_ALL: "C", LIBGL_ALWAYS_SOFTWARE: "1", GALLIUM_DRIVER: "llvmpipe", LP_NUM_THREADS: "2",
            BACKPLANE_GPUI_RECTS: "1", VK_ICD_FILENAMES: "/usr/share/vulkan/icd.d/lvp_icd.json",
            BACKPLANE_GPUI_ASSETS: path.join(root, "assets"), BACKPLANE_GPUI_SHOT_DIR: gwork,
          },
          stdio: ["ignore", logFd.fd, logFd.fd],
        });
        await once(gpui, "exit");
        await logFd.close();
        await Bun.sleep(300);
        watcher.kill(); i3.kill(); xvfb.kill();
        console.log("GPUI shots captured in", gpuiOut);
      }
    } finally {
      try { process.kill(-child.pid, "SIGTERM"); } catch {}
    }
  });
}

main().catch((e) => { console.error(e); process.exit(1); });
