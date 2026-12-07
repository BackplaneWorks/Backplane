#!/usr/bin/env bun
/**
 * Fixed-rate paired WebSocket benchmark (800 reads + 200 scheduled writes / 10s)
 * on both shared socket (GPUI/Web user socket) and separate writer socket,
 * at live scale (76 projects, 7,500 threads, 140,000 settings, 450 tasks, 2,000 messages).
 *
 * Usage:
 *   BP_TMP=/home/h/.cache/bp-tmp bun test/perf/p3_fixed_load.mjs <hub_test_bin> <out_json>
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { withTestTls } from "../web/rig.mjs";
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
  return Number(s[Math.min(s.length - 1, Math.round((s.length - 1) * p))].toFixed(3));
}
function summarize(arr) {
  const mean = arr.reduce((a, b) => a + b, 0) / Math.max(1, arr.length);
  return { n: arr.length, p50_ms: pct(arr, 0.5), p95_ms: pct(arr, 0.95), p99_ms: pct(arr, 0.99), max_ms: pct(arr, 1.0), mean_ms: Number(mean.toFixed(3)) };
}

async function seedEvents(eventsPath) {
  const baseTs = Math.floor(Date.now() / 1000) - 86400 * 10;
  const domains = ["pcb-router", "kicad-viewer", "usb-pd-board", "motor-driver", "lidar-sensor", "power-supply", "enclosure-cad", "firmware-stm32", "ble-beacon", "thermal-sim", "audio-dsp", "can-bus-node", "battery-bms", "oled-display", "fpga-bridge", "antenna-rf", "stepper-ctrl", "solar-mppt", "gps-tracker"];
  const actions = ["Fix", "Optimize", "Review", "Design", "Debug", "Refactor", "Verify", "Benchmark", "Layout", "Route", "Simulate", "Test", "Measure", "Calibrate", "Audit"];
  const lines = [
    JSON.stringify({ $: "SettingSet", key: "onboard.done", value: "1", at: baseTs }),
    JSON.stringify({ $: "SettingSet", key: "web.enabled", value: "1", at: baseTs }),
  ];
  for (let p = 0; p < 76; p++) {
    const title = `${domains[p % domains.length]}-rev${Math.floor(p / domains.length) + 1}`;
    lines.push(JSON.stringify({ $: "ProjectCreated", id: `p${String(p).padStart(3, "0")}`, title, root: `/home/user/hw/${title}`, at: baseTs + p * 100 }));
  }
  for (let b = 0; b < 25; b++) {
    const name = b === 0 ? "Bub" : `Agent ${domains[b % domains.length]} ${b}`;
    const bth = `t-bot-${String(b).padStart(2, "0")}`;
    lines.push(JSON.stringify({ $: "ThreadCreated", id: bth, project: "scratch", title: name, provider: "claude", model: "sonnet", at: baseTs + b }));
    lines.push(JSON.stringify({ $: "BotSet", id: `bot-${String(b).padStart(2, "0")}`, name, thread: bth, persona: "Hardware review assistant", at: baseTs + b }));
  }
  lines.push(JSON.stringify({ $: "UberSet", bot: "bot-00", uid: "u1", at: baseTs + 30 }));
  for (let r = 0; r < 15; r++) {
    lines.push(JSON.stringify({ $: "RoomSet", id: `room-${String(r).padStart(2, "0")}`, name: `hw-team-${domains[r % domains.length]}`, members: "bot-00\nbot-01\nbot-02", ephemeral: false, closed: false, at: baseTs + r * 50 }));
  }
  for (let i = 0; i < 7500; i++) {
    const tid = `t-${String(i).padStart(5, "0")}`;
    const pid = `p${String(i % 76).padStart(3, "0")}`;
    const dom = domains[i % domains.length];
    const act = actions[Math.floor(i / 7) % actions.length];
    lines.push(JSON.stringify({ $: "ThreadCreated", id: tid, project: pid, title: `${act} ${dom} issue #${i} impedance check`, provider: "claude", model: "sonnet", at: baseTs + 10000 + i * 10 }));
    if (i % 3 === 0) lines.push(JSON.stringify({ $: "ThreadSettled", id: tid, manual: false, at: baseTs + 10005 + i * 10 }));
  }
  for (let m = 0; m < 2000; m++) {
    lines.push(JSON.stringify({ $: "MessagePosted", thread: `t-${String(7499 - (m % 500)).padStart(5, "0")}`, msg: `m-${String(m).padStart(5, "0")}`, role: m % 2 === 0 ? "user" : "assistant", text: `Measured ${domains[m % domains.length]} impedance and thermal margin on rev2 bus ${m % 16} with lidar calibration probe`, at: baseTs + 100000 + m * 5 }));
  }
  for (let k = 0; k < 450; k++) {
    lines.push(JSON.stringify({ $: "TaskDelegated", task: `task-${String(k).padStart(4, "0")}`, parent: `t-${String((k * 13) % 7500).padStart(5, "0")}`, child: `t-${String((k * 13 + 1) % 7500).padStart(5, "0")}`, depth: 1, at: baseTs + 200000 + k }));
  }
  for (let s = 0; s < 140000; s++) {
    const pre = ["tok.day.2026-12-01.", "seen.t-", "told.t-", "usage.t-", "sidebar.looked.t-", "sidebar.visit.p", "session.t-"][s % 7];
    lines.push(JSON.stringify({ $: "SettingSet", key: `${pre}${String(s).padStart(6, "0")}`, value: String(baseTs + s), at: baseTs + 300000 + s }));
  }
  await fs.writeFile(eventsPath, lines.join("\n") + "\n");
}

function makeClient(port, token) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json`, { headers: { Authorization: `Bearer ${token}` } });
    const pending = new Map();
    let seq = 0;
    ws.onmessage = (e) => {
      if (typeof e.data !== "string") return;
      const f = JSON.parse(e.data);
      if (f.t === "reply" && pending.has(f.id)) {
        const { res, rej, t0 } = pending.get(f.id);
        pending.delete(f.id);
        const dt = performance.now() - t0;
        f.ok ? res({ dt, result: f.result }) : rej(new Error(JSON.stringify(f.error)));
      }
    };
    ws.onopen = () => resolve({
      rpc: (m, p = {}) => new Promise((res, rej) => {
        const id = ++seq;
        pending.set(id, { res, rej, t0: performance.now() });
        ws.send(JSON.stringify({ id, m, p }));
      }),
      close: () => ws.close(),
    });
    ws.onerror = () => reject(new Error("ws error"));
  });
}

async function runFixedWorkload(reader, writer, label) {
  // 800 reads (400 '>' sigils + 400 global searches) + 200 scheduled writes over 10s (1 write every 50 ms)
  const sigilMs = [];
  const searchMs = [];
  const writeMs = [];
  const loadBefore = os.loadavg();
  let writesDone = 0;
  let stopWrites = false;
  const writeLoop = (async () => {
    for (let w = 0; w < 200 && !stopWrites; w++) {
      const target = performance.now() + 50;
      const tid = `t-${String((w * 37) % 7500).padStart(5, "0")}`;
      const r = await writer.rpc("thread.act", { thread: tid, action: "rename", title: `Bench lidar thermal rename ${w}` });
      writeMs.push(r.dt);
      writesDone++;
      const rem = target - performance.now();
      if (rem > 1) await Bun.sleep(rem);
    }
  })();

  const queries = ["lidar", "motor", "thermal", "usb-pd", "solar", "pcb", "impedance", "audio"];
  const readLoop = (async () => {
    for (let i = 0; i < 400; i++) {
      const q = queries[i % queries.length];
      const r1 = await reader.rpc("mentions.list", { kind: ">", q, limit: 10, thread: "t-00001" });
      sigilMs.push(r1.dt);
      const r2 = await reader.rpc("search", { q, limit: 20 });
      searchMs.push(r2.dt);
    }
  })();

  await Promise.all([readLoop, writeLoop]);
  const loadAfter = os.loadavg();
  const out = {
    label,
    loadavg_before: loadBefore,
    loadavg_after: loadAfter,
    writes_completed: writesDone,
    sigil_thread: summarize(sigilMs),
    global_search: summarize(searchMs),
    write_rename: summarize(writeMs),
  };
  console.log(label, JSON.stringify(out, null, 2));
  return out;
}

async function main() {
  const [binary, outPath] = process.argv.slice(2);
  assert.ok(binary && outPath && process.env.BP_TMP, "usage: BP_TMP=... bun test/perf/p3_fixed_load.mjs <hub_test_bin> <out_json>");
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "p3-fixed-load-"));
  const home = path.join(temp, "hub");
  const agents = path.join(temp, "agents");
  const project = path.join(temp, "project");
  const seedPath = path.join(temp, "seed-events.jsonl");
  await fs.mkdir(agents, { recursive: true });
  await fs.mkdir(project, { recursive: true });
  await fs.writeFile(path.join(temp, "registry-clock"), String(Date.now()));
  await fs.writeFile(path.join(project, "ecc83-pp.kicad_pro"), "{}");
  await seedEvents(seedPath);
  const standin = new URL("../tools/claude_standin.ts", import.meta.url).pathname;
  await fs.writeFile(path.join(agents, "claude"), `#!/bin/sh\nexec "${process.execPath}" "${standin}" "$@"\n`, { mode: 0o755 });
  const nativePort = await freePort();

  const isRealHub = path.basename(binary) === "backplane-hub";
  if (isRealHub) {
    await fs.mkdir(home, { recursive: true });
    await fs.copyFile(seedPath, path.join(home, "events.jsonl"));
    const env = {
      BACKPLANE_VOICE_BIN: await installVoiceStandin(temp),
      PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp,
      BACKPLANE_VAULT_KEYRING: "file", BACKPLANE_COPY: "1",
      BACKPLANE_AGENTS: agents, BACKPLANE_NO_UPDATE: "1",
      BACKPLANE_NAME: "Desktop", BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
    };
    const child = spawn(binary, ["--home", home, "--port", String(nativePort), "--no-tailscale", "--foreground"], { env, stdio: ["ignore", "pipe", "pipe"], detached: true });
    try {
      for (let i = 0; ; i++) {
        const ok = await fetch(`http://127.0.0.1:${nativePort}/hello`).then((r) => r.ok, () => false);
        if (ok) break;
        if (child.exitCode !== null || i >= 600) throw new Error("real hub failed to start");
        await Bun.sleep(100);
      }
      await Bun.sleep(1000);
      const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
      const c1 = await makeClient(nativePort, token);
      const c2 = await makeClient(nativePort, token);
      await c1.rpc("mentions.list", { kind: ">", q: "lidar", limit: 10 });
      await c1.rpc("search", { q: "lidar", limit: 20 });

      const shared = await runFixedWorkload(c1, c1, "shared_socket_800r_200w");
      const separate = await runFixedWorkload(c1, c2, "separate_socket_800r_200w");
      c1.close(); c2.close();
      await fs.writeFile(outPath, JSON.stringify({ binary, shared, separate }, null, 2));
    } finally {
      try { process.kill(-child.pid, "SIGTERM"); } catch {}
    }
    return;
  }

  await withTestTls(path.join(home, "browser.sock"), async (tls) => {
    const env = {
      BACKPLANE_VOICE_BIN: await installVoiceStandin(temp),
      PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp,
      BACKPLANE_VAULT_KEYRING: "file", BP_WEB_MASK_FIXTURE: "fixture-mask-p3",
      BP_WEB_FIXTURE: temp, BP_WEB_SEED_EVENTS: seedPath, BACKPLANE_COPY: "1",
      BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort),
      BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: "1",
      BACKPLANE_NAME: "Desktop", BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
    };
    const child = spawn(binary, ["--ignored", "--exact", "--nocapture", "net::listener::webingress::isolated_browser_hub"], { env, stdio: ["ignore", "pipe", "pipe"], detached: true });
    try {
      for (let i = 0; ; i++) {
        const ok = await fs.stat(path.join(home, "browser.sock")).then((s) => s.isSocket(), () => false);
        if (ok) break;
        if (child.exitCode !== null || i >= 600) throw new Error("hub failed to start");
        await Bun.sleep(50);
      }
      await Bun.sleep(1000);
      const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
      const c1 = await makeClient(nativePort, token);
      const c2 = await makeClient(nativePort, token);
      // Warmup
      await c1.rpc("mentions.list", { kind: ">", q: "lidar", limit: 10 });
      await c1.rpc("search", { q: "lidar", limit: 20 });

      const shared = await runFixedWorkload(c1, c1, "shared_socket_800r_200w");
      const separate = await runFixedWorkload(c1, c2, "separate_socket_800r_200w");
      c1.close(); c2.close();
      await fs.writeFile(outPath, JSON.stringify({ shared, separate }, null, 2));
    } finally {
      try { process.kill(-child.pid, "SIGTERM"); } catch {}
    }
  });
}

main().catch((e) => { console.error(e); process.exit(1); });
