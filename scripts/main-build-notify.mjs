#!/usr/bin/env bun
// Launch a dedicated fix thread in the Backplane project on the local hub when
// scripts/main-build.sh fails to build, test, or promote a commit on main.
// Never posts via bot.say into the uberbot's chat (which renders as a user message
// sent by the person); instead the launched thread fixes the failure and reports
// through Backplane's native mailroom pipeline.
//
// Usage:
//   bun scripts/main-build-notify.mjs <sha> <rc> <summary> [log_file] [subject]
//
// Env:
//   FRESH_DIR (~/.backplane-gpui-fresh), FRESH_PORT (3797)
//   MAIN_NOTIFY_URL (ws://127.0.0.1:$FRESH_PORT), MAIN_NOTIFY_TOKEN ($FRESH_DIR/home/token)
//   MAIN_NOTIFY_PROJECT (optional project id override)
//   MAIN_NOTIFY_TIMEOUT_MS (default 15000)
import {existsSync, readFileSync} from 'node:fs';
import {homedir} from 'node:os';
import {join} from 'node:path';

const [sha = '', rc = '1', summary = 'build failed', logFile = '', subject = ''] = process.argv.slice(2);
if (!sha) {
  console.error('usage: main-build-notify.mjs <sha> <rc> <summary> [log_file] [subject]');
  process.exit(2);
}

const shortSha = sha.slice(0, 10);
const freshDir = process.env.FRESH_DIR || join(homedir(), '.backplane-gpui-fresh');
const port = process.env.FRESH_PORT || '3797';
const baseUrl = (process.env.MAIN_NOTIFY_URL || `ws://127.0.0.1:${port}`).replace(/\/$/, '');
const tokenPath = process.env.MAIN_NOTIFY_TOKEN || join(freshDir, 'home', 'token');
const timeoutMs = Number(process.env.MAIN_NOTIFY_TIMEOUT_MS || 15000);
const projectOverride = (process.env.MAIN_NOTIFY_PROJECT || '').trim();

if (!existsSync(tokenPath)) {
  console.error(`main-build-notify: token not found at ${tokenPath}`);
  process.exit(1);
}
const token = readFileSync(tokenPath, 'utf8').trim();
if (!token) {
  console.error(`main-build-notify: empty token at ${tokenPath}`);
  process.exit(1);
}

let tail = '';
if (logFile && existsSync(logFile)) {
  try {
    const raw = readFileSync(logFile, 'utf8');
    const lines = raw.split(/\r?\n/).filter((l) => l.length > 0);
    tail = lines.slice(-20).join('\n');
    if (tail.length > 2000) tail = tail.slice(-2000);
  } catch {
    // ignore unreadable log
  }
}

const header = `[main-build FAILED] origin/main ${shortSha}${subject ? ` ("${subject}")` : ''} failed to build/promote (exit ${rc}).`;
const parts = [
  header,
  `Failure: ${summary}`,
];
if (logFile) parts.push(`Log: ${logFile}`);
if (tail) parts.push(`Recent output:\n\`\`\`\n${tail}\n\`\`\``);
parts.push(
  'Action required: diagnose why scripts/main-build.sh failed, fix the root cause (or run `scripts/main-build.sh retry` if transient), land the fix on main if needed, and verify `scripts/main-build.sh status` promotes cleanly onto latest main.'
);
const text = parts.join('\n\n');

const wsUrl = `${baseUrl}/ws?data=1&enc=json&token=${encodeURIComponent(token)}`;
const ws = new WebSocket(wsUrl);

let nextId = 1;
const pending = new Map();

const timer = setTimeout(() => {
  console.error(`main-build-notify: timed out after ${timeoutMs}ms`);
  try { ws.close(); } catch {}
  process.exit(3);
}, timeoutMs);

function rpc(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, {resolve, reject});
    ws.send(JSON.stringify({id, m: method, p: params}));
  });
}

ws.onmessage = (ev) => {
  let frames;
  try {
    const parsed = JSON.parse(typeof ev.data === 'string' ? ev.data : new TextDecoder().decode(ev.data));
    frames = Array.isArray(parsed) ? parsed : [parsed];
  } catch {
    return;
  }
  for (const frame of frames) {
    if (frame && frame.t === 'reply' && pending.has(frame.id)) {
      const {resolve} = pending.get(frame.id);
      pending.delete(frame.id);
      resolve(frame);
    }
  }
};

ws.onerror = (err) => {
  clearTimeout(timer);
  console.error(`main-build-notify: cannot reach ${baseUrl}: ${err?.message || 'connection error'}`);
  process.exit(4);
};

ws.onopen = async () => {
  try {
    let project = projectOverride;
    if (!project) {
      const projReply = await rpc('projects.list', {});
      const projects = projReply?.result?.projects || projReply?.projects || [];
      const bp = projects.find((p) => typeof p.root === 'string' && p.root.endsWith('/Backplane'))
        || projects.find((p) => typeof p.title === 'string' && p.title.toLowerCase() === 'backplane');
      project = bp ? bp.id : 'chats';
    }

    const params = {
      project,
      title: `Fix main-build failure (${shortSha})`,
      runtime: 'full-access',
      text,
    };
    if (project !== 'chats') params.env = 'worktree';

    const createReply = await rpc('thread.create', params);
    if (createReply?.ok === false) {
      throw new Error(createReply.error || 'thread.create failed');
    }
    clearTimeout(timer);
    const tid = createReply?.result?.thread?.id || createReply?.result?.id || createReply?.id || 'thread';
    console.log(`launched fix thread ${tid} in project ${project} for ${shortSha}`);
    ws.close();
    process.exit(0);
  } catch (err) {
    clearTimeout(timer);
    console.error(`main-build-notify: ${err?.message || err}`);
    try { ws.close(); } catch {}
    process.exit(1);
  }
};
