#!/usr/bin/env bun
/**
 * Real running Web client screenshot rig for Milestone 6 (zero fixture gallery, zero DOM replacement).
 * Uses the sanctioned `isolated_browser_hub` + `withTestTls` + `withBrowser` harness to drive the real
 * compiled Web app against a real temp `backplane-hub` + `claude_standin.ts`:
 *   1. Live approval card (calm row, Allow longer menu, after-press 7-day grant) — en/ja, 1440/411
 *   2. Live Settings > Permissions grants list + two-press Revoke — en/ja, 1440/411
 *   3. Live remote bot task rows on Bub + live Request stop -> outcome_unknown — en/ja, 1440/411
 *
 * Usage:
 *   BP_TMP=<scratch> bun test/e2e/bot_tasks/web-shots.mjs <hub test executable> <OUT_DIR>
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { withBrowser, withTestTls } from "../../web/rig.mjs";
import { installVoiceStandin } from "../../web/voice.mjs";

const freePort = async () => {
  const s = createServer();
  s.listen(0, "127.0.0.1");
  await once(s, "listening");
  const p = s.address().port;
  await new Promise((r) => s.close(r));
  return p;
};

async function main(binary, output) {
  assert.ok(
    binary && output && process.env.BP_TMP && process.versions.bun,
    "usage: BP_TMP=... bun test/e2e/bot_tasks/web-shots.mjs <hub test executable> <output directory>",
  );
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "web-m6-live-"));
  const agents = path.join(temp, "agents");
  const home = path.join(temp, "hub");
  const project = path.join(temp, "project");
  await fs.mkdir(agents, { recursive: true });
  await fs.mkdir(project, { recursive: true });
  await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, "registry-clock"), String(Date.now()));
  await fs.writeFile(path.join(project, "ecc83-pp.kicad_pro"), "{}");
  const standin = new URL("../../tools/claude_standin.ts", import.meta.url).pathname;
  await fs.writeFile(
    path.join(agents, "claude"),
    `#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=3 BP_STREAM_MS=25\nexec "${process.execPath}" "${standin}" "$@"\n`,
    { mode: 0o755 },
  );
  const nativePort = await freePort();
  const pageErrors = [];
  const results = [];

  try {
    await withTestTls(path.join(home, "browser.sock"), async (tls) => {
      const env = {
        BACKPLANE_VOICE_BIN: await installVoiceStandin(temp),
        PATH: process.env.PATH,
        HOME: temp,
        TMPDIR: temp,
        BP_TMP: temp,
        BACKPLANE_VAULT_KEYRING: "file",
        BP_WEB_MASK_FIXTURE: "fixture-mask-m6",
        BP_WEB_FIXTURE: temp,
        BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort),
        BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: "1",
        BACKPLANE_NAME: "Desktop",
        BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
      };
      const child = spawn(
        binary,
        ["--ignored", "--exact", "net::listener::webingress::isolated_browser_hub"],
        { env, stdio: ["ignore", "pipe", "pipe"], detached: true },
      );
      const logs = [];
      for (const s of [child.stdout, child.stderr]) s.on("data", (c) => logs.push(c));
      const exited = once(child, "exit");
      let ws = null;
      try {
        for (let i = 0; ; ++i) {
          const ok = await fs
            .stat(path.join(home, "browser.sock"))
            .then((s) => s.isSocket(), () => false);
          if (ok) break;
          if (child.exitCode !== null || i >= 400) {
            throw Error("fixture hub failed to start:\n" + Buffer.concat(logs).toString().slice(-2000));
          }
          await Bun.sleep(50);
        }

        const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
        const helper = new URL("../presence/rpc.py", import.meta.url).pathname;
        const va = async (m, p = {}) => {
          const r = Bun.spawnSync([
            "python3",
            "-I",
            helper,
            "http://127.0.0.1:" + nativePort,
            token,
            m,
            JSON.stringify(p),
          ]);
          const out = r.stdout.toString().trim();
          if (r.exitCode !== 0 || !out) throw Error(m + " failed: " + r.stderr.toString().slice(-300));
          return JSON.parse(out);
        };
        await va("setting.set", { key: "onboard.done", value: "1" });

        // Create real bot "Bub" via hub RPC
        const bubRes = await va("bots.create", { name: "Bub", provider: "claude" });
        const botId = bubRes?.bot?.id || bubRes?.id || "uber";

        // Seed live remote bot tasks in bots/actions.jsonl for Bub
        const botsDir = path.join(home, "bots");
        await fs.mkdir(botsDir, { recursive: true });
        const nowMs = Date.now();
        const actionRecords = [
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-reserved" },
            term: 1,
            title_key: "task.title.thread.send",
            title_args: [],
            visible: true,
            input_digest: "d0",
            state: "reserved",
            side_effecting: true,
            machine: { mid: "m-lab", name: "Lab Mac" },
            result_ref: null,
            result_summary: null,
            reason: null,
            created_at_ms: nowMs - 5_000,
            updated_at_ms: nowMs - 500,
          },
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-reserved" },
            term: 1,
            title_key: "task.title.thread.launch",
            title_args: [["project", "acme/psu"]],
            visible: true,
            input_digest: "d0",
            state: "reserved",
            side_effecting: true,
            machine: { mid: "m-lab", name: "Lab Mac" },
            result_ref: null,
            result_summary: null,
            reason: null,
            created_at_ms: nowMs - 5_000,
            updated_at_ms: nowMs - 500,
          },
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-running" },
            term: 1,
            title_key: "task.title.thread.launch",
            title_args: [["project", "acme/psu"]],
            visible: true,
            input_digest: "d1",
            state: "running",
            side_effecting: true,
            machine: { mid: "m-lab", name: "Lab Mac" },
            result_ref: null,
            result_summary: null,
            reason: null,
            created_at_ms: nowMs - 10_000,
            updated_at_ms: nowMs - 1_000,
          },
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-failed" },
            term: 1,
            title_key: "task.title.other",
            title_args: [["tool", "kicad_erc"]],
            visible: true,
            input_digest: "d4",
            state: "failed",
            side_effecting: true,
            machine: { mid: "m-lab", name: "Lab Mac" },
            result_ref: null,
            result_summary: null,
            reason: "provider_restart",
            created_at_ms: nowMs - 25_000,
            updated_at_ms: nowMs - 2_000,
          },
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-succeeded" },
            term: 1,
            title_key: "task.title.other",
            title_args: [["tool", "kicad_drc"]],
            visible: true,
            input_digest: "d2",
            state: "succeeded",
            side_effecting: true,
            machine: { mid: "m-lab", name: "Lab Mac" },
            result_ref: "m-lab~t-drc-1",
            result_summary: "0 errors",
            reason: null,
            created_at_ms: nowMs - 30_000,
            updated_at_ms: nowMs - 3_000,
          },
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-cancelled" },
            term: 1,
            title_key: "task.title.other",
            title_args: [["tool", "kicad_export"]],
            visible: true,
            input_digest: "d5",
            state: "cancelled",
            side_effecting: true,
            machine: { mid: "m-lab", name: "Lab Mac" },
            result_ref: null,
            result_summary: null,
            reason: "cancelled_by_user",
            created_at_ms: nowMs - 35_000,
            updated_at_ms: nowMs - 4_000,
          },
          {
            key: { realm: "personal", bot_id: botId, action_id: "act-unknown" },
            term: 1,
            title_key: "task.title.thread.send",
            title_args: [],
            visible: true,
            input_digest: "d3",
            state: "outcome_unknown",
            side_effecting: true,
            machine: { mid: "m-cloud", name: "Cloud Hub West" },
            result_ref: null,
            result_summary: null,
            reason: "timeout",
            created_at_ms: nowMs - 45_000,
            updated_at_ms: nowMs - 5_000,
          },
        ];
        await fs.writeFile(
          path.join(botsDir, "actions.jsonl"),
          actionRecords.map((r) => JSON.stringify(r)).join("\n") + "\n",
        );

        const sock = new WebSocket("ws://127.0.0.1:" + nativePort + "/ws?data=1&enc=json", {
          headers: { Authorization: "Bearer " + token },
        });
        ws = sock;
        const replies = new Map();
        let next = 0;
        sock.onmessage = (e) => {
          if (typeof e.data !== "string") return;
          const f = JSON.parse(e.data);
          if (f.t === "reply") replies.get(f.id)?.(f);
        };
        await new Promise((resolve, reject) => {
          sock.onopen = resolve;
          sock.onerror = () => reject(Error("native connection failed"));
        });
        const rpc = (m, p = {}) =>
          new Promise((resolve, reject) => {
            const id = ++next;
            const timer = setTimeout(() => {
              replies.delete(id);
              reject(Error(m + " timed out"));
            }, 20000);
            replies.set(id, (f) => {
              clearTimeout(timer);
              replies.delete(id);
              f.ok ? resolve(f.result) : reject(Error(m + ": " + JSON.stringify(f.error)));
            });
            sock.send(JSON.stringify({ id, m, p }));
          });

        await withBrowser(tls, async (context, origin) => {
          await rpc("devices.page.act", { action: "device-web-access", value: "1" });
          const page = await context.newPage();
          page.on("pageerror", (e) => pageErrors.push(String(e).split("\n")[0]));
          const id = (t) => page.getByTestId(t);
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.goto(origin);
          await id("pair-card").waitFor();
          await id("pair-name").fill("M6 live client");
          await id("pair-request-btn").click();
          await id("pair-code").waitFor();
          const row = (await rpc("devices.page", {})).rows.find((r) =>
            r.buttons?.some((b) => b.action === "device-web-approve"),
          );
          await rpc("devices.page.act", row.buttons.find((b) => b.action === "device-web-approve"));
          await id("sidebar-list").waitFor();

          const shoot = async (name, width, height) => {
            await page.setViewportSize({ width, height });
            await page.waitForTimeout(300);
            const check = await page.evaluate(() => {
              const text = document.body.innerText || "";
              const overflow = document.documentElement.scrollWidth > document.documentElement.clientWidth + 2;
              const rawKey = /\b(task\.(state|action|title|predispatch)|approval\.(bot|thread|scope|action|request|status|stale)|action\.reason|permissions\.grants)\.[a-z.]+/i.test(text);
              const hole = /\{[a-zA-Z0-9_.-]+\}/.test(text);
              const boat = /\bBoat\b/.test(text);
              return { overflow, rawKey, hole, boat };
            });
            const outPath = path.join(output, name);
            await page.screenshot({ path: outPath });
            console.log("shot", outPath, JSON.stringify(check));
            assert.equal(check.rawKey, false, `rawKey in ${name}`);
            assert.equal(check.hole, false, `brace hole in ${name}`);
            assert.equal(check.boat, false, `Boat copy in ${name}`);
            results.push({ name, width, height, ...check });
          };

          const setLang = async (lang) => {
            await va("setting.set", { key: "ui.lang", value: lang });
            await page.reload();
            await id("sidebar-list").waitFor({ timeout: 15000 }).catch(async () => {
              await page.locator(".bp-side-toggle").click({ timeout: 3000 }).catch(() => {});
              await id("sidebar-list").waitFor({ timeout: 10000 });
            });
            await page.waitForTimeout(400);
          };

          // Use isolated_browser_hub's built-in thread 't1', switch to approval-required, and start a live approval turn!
          const threadId = "t1";
          await va("thread.modes", { thread: threadId, runtime: "approval-required" });
          await va("turn.start", { thread: threadId, text: "approve: kicad-cli pcb drc acme/psu.kicad_pcb" });
          await page.waitForTimeout(800);

          const openApprovalThread = async () => {
            await page.locator("text=Approve").first().click().catch(async () => {
              await id("thread-row-t1").first().click();
            });
            await page.waitForTimeout(600);
          };

          const openBub = async () => {
            const pill = id("crew-pill-uber");
            if (await pill.isVisible().catch(() => false)) {
              await pill.click();
            } else {
              await id("sidebar-tab-crew").click().catch(() => {});
              await page.waitForTimeout(300);
              await page.getByText("Bub", { exact: true }).first().click();
            }
          };

          // 1. Open Fix DRC errors from FOCUS -> NEEDS YOU (approval card already live!)
          await openApprovalThread();
          await page.locator(".bp-ask-card").first().waitFor({ timeout: 15000 });
          await page.waitForTimeout(400);
          await page.waitForTimeout(400);

          await shoot("web-approval-en-1440.png", 1440, 900);
          await shoot("web-approval-en-411.png", 411, 914);

          // Open Allow longer menu
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.locator(".bp-ask-card button", { hasText: /Allow longer/i }).first().click();
          await page.waitForTimeout(300);
          await shoot("web-approval-menu-en-1440.png", 1440, 900);

          // Japanese approval card
          await setLang("ja");
          await openApprovalThread();
          await page.locator(".bp-ask-card").first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(300);
          await shoot("web-approval-ja-1440.png", 1440, 900);
          await shoot("web-approval-ja-411.png", 411, 914);

          // Back to EN, click Allow longer -> 7 days -> verify resolved strip
          await setLang("en");
          await openApprovalThread();
          await page.locator(".bp-ask-card").first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(300);
          await page.locator(".bp-ask-card button", { hasText: /Allow longer/i }).first().click();
          await page.waitForTimeout(200);
          await page.locator(".bp-ask-longer-menu button", { hasText: /7 days/i }).first().click();
          await page.waitForTimeout(700);
          await shoot("web-approval-after-en-1440.png", 1440, 900);

          // 2. Click Change -> dedicated Settings > Permissions page -> live grant + ja + 411 + two-press Revoke
          await page.locator('[data-testid="grant-notice-banner"] button', { hasText: /Change/i }).first().click();
          await page.locator('[data-testid="settings-permissions-grants"] .bp-grant-row').first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(400);
          await shoot("web-permissions-en-1440.png", 1440, 900);
          await shoot("web-permissions-en-411.png", 411, 914);

          // Japanese Settings > Permissions (1440 + 411)
          await setLang("ja");
          await page.locator('[data-testid="topbar-settings"], button[aria-label="Settings"], button[title="Settings"], button[aria-label="設定"]').first().click().catch(async () => {
            await page.locator(".bp-topbar button").last().click();
          });
          await page.waitForTimeout(300);
          await page.locator("button", { hasText: /権限|Permissions/i }).first().click();
          await page.locator('[data-testid="settings-permissions-grants"] .bp-grant-row').first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(300);
          await shoot("web-permissions-ja-1440.png", 1440, 900);
          await shoot("web-permissions-ja-411.png", 411, 914);

          // Back to EN, open Settings > Permissions, two-press Revoke
          await setLang("en");
          await page.locator(".bp-topbar button").last().click();
          await page.waitForTimeout(300);
          await page.locator("button", { hasText: /^Permissions$/i }).first().click();
          await page.locator('[data-testid="settings-permissions-grants"] .bp-grant-row').first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(300);
          await page.setViewportSize({ width: 1440, height: 900 });
          const revBtn = page.locator('[data-testid="settings-permissions-grants"] button').first();
          await revBtn.click();
          await page.waitForTimeout(250);
          await revBtn.click();
          await page.waitForTimeout(700);
          await shoot("web-permissions-after-revoke-en-1440.png", 1440, 900);

          // Close Settings modal cleanly by reloading at 1440x900
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.reload();
          await id("sidebar-list").waitFor({ timeout: 10000 });
          await page.waitForTimeout(400);

          // 2b. Live stale approval press: answer on hub while card is open in browser -> calm approval.stale banner
          await va("turn.start", { thread: threadId, text: "approve: kicad-cli pcb erc acme/psu.kicad_pcb" });
          await page.waitForTimeout(800);
          await openApprovalThread();
          await page.locator(".bp-ask-card").first().waitFor({ timeout: 15000 });
          await page.waitForTimeout(300);
          await page.locator(".bp-ask-card button", { hasText: /Allow longer/i }).first().click();
          await page.waitForTimeout(200);
          const openCards = await rpc("approval.cards.get", {});
          const staleAskId = (openCards?.cards || [])[0]?.approval_id;
          assert.ok(staleAskId, "expected open approval card for stale test");
          await page.evaluate(() => {
            window.__staleBtn = document.querySelector(".bp-ask-longer-menu button");
          });
          await rpc("approval.cards.act", { id: staleAskId, scope: "once", deny: false });
          await page.waitForTimeout(250);
          await page.evaluate(() => {
            if (window.__staleBtn) {
              window.__staleBtn.dispatchEvent(new MouseEvent("click", { bubbles: true }));
            }
            delete window.__staleBtn;
          });
          await page.locator('[data-testid="grant-notice-banner"][data-stale="true"]').waitFor({ timeout: 8000 });
          await page.waitForTimeout(300);
          await shoot("web-approval-stale-en-1440.png", 1440, 900);

          // 3. Open Bub -> live remote bot task rows + live Request stop -> outcome_unknown
          const bubBtn = page.locator('[data-testid^="crew-bot-"]').first();
          const bubTestId = await bubBtn.getAttribute("data-testid");
          const liveBotId = (bubTestId || "").replace(/^crew-bot-/, "");
          if (liveBotId && liveBotId !== botId) {
            await fs.writeFile(
              path.join(botsDir, "actions.jsonl"),
              actionRecords.map((r) => JSON.stringify({ ...r, key: { ...r.key, bot_id: liveBotId } })).join("\n") + "\n",
            );
          }
          await page.evaluate(() => {
            const el = document.querySelector('[data-testid^="crew-bot-"]');
            if (el) el.click();
          });
          await page.locator(".bp-task-row").first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(400);
          await shoot("web-tasks-en-1440.png", 1440, 900);
          await shoot("web-tasks-en-411.png", 411, 914);

          await page.setViewportSize({ width: 1440, height: 900 });
          await page.locator('[data-testid="task-recent-toggle"]').first().click();
          await page.waitForTimeout(300);
          await shoot("web-tasks-expanded-en-1440.png", 1440, 900);

          await page.locator(".bp-task-row button", { hasText: /Request stop/i }).first().click();
          await page.waitForTimeout(700);
          await shoot("web-tasks-after-stop-en-1440.png", 1440, 900);

          // Japanese remote bot tasks
          await setLang("ja");
          await page.evaluate(() => {
            const el = document.querySelector('[data-testid^="crew-bot-"]');
            if (el) el.click();
          });
          await page.locator(".bp-task-row").first().waitFor({ timeout: 10000 });
          await page.waitForTimeout(400);
          await shoot("web-tasks-ja-1440.png", 1440, 900);
          await shoot("web-tasks-ja-411.png", 411, 914);
        });

        assert.deepEqual(pageErrors, [], `unexpected page errors: ${pageErrors.join("; ")}`);
        await fs.writeFile(path.join(output, "web-shots.json"), JSON.stringify(results, null, 2));
        console.log(`captured ${results.length} real-app web screenshots`);
      } finally {
        ws?.close();
        try {
          process.kill(-child.pid, "SIGTERM");
        } catch {}
        await Promise.race([exited, Bun.sleep(5000)]);
      }
    });
  } finally {
    await fs.rm(temp, { recursive: true, force: true });
  }
}

main(process.argv[2], process.argv[3]).catch((e) => {
  console.error(e);
  process.exit(1);
});
