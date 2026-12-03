#!/usr/bin/env bun
// Headless Chrome benchmark of Web UI ChatView (web/src/chat.ts + web/src/md.ts):
//   - Initial thread-open TTI (ms) + DOM node count
//   - 15 consecutive upward page prepends (32 entries/page -> 512 entries) + DOM node count
//   - 20 more prepends (-> 1,152 entries) + DOM node count
//   - Smooth scroll frame times (mean / p50 / p95 / p99 / max ms) via rAF
//   - Live streaming tick frame times (60 deltas appended to a growing markdown reply)
// Usage:
//   bun test/perf/web_bench.mjs [--web-dir web] [--label baseline] [--json out.json]
import { createRequire } from 'node:module';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import path from 'node:path';

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf('--' + k); return i >= 0 ? argv[i + 1] : d; };
const webDir = path.resolve(arg('web-dir', 'web'));
const label = arg('label', 'baseline');
const jsonOut = arg('json', '');

const BP_TMP = process.env.BP_TMP || (process.env.HOME + '/.cache/bp-tmp');
const tmpDir = path.join(BP_TMP, `web-bench-${Date.now()}-${process.pid}`);
mkdirSync(tmpDir, { recursive: true });

// Build a self-contained browser harness importing ChatView from webDir/src/chat.ts
const entryFile = path.join(tmpDir, 'harness.ts');
const chatPath = path.join(webDir, 'src', 'chat.ts');
const cssPath = path.join(webDir, 'src', 'shell.css');

writeFileSync(entryFile, `
import { ChatView } from ${JSON.stringify(chatPath)};
import type { EntryItem, ThreadItem } from ${JSON.stringify(chatPath)};

const WORDS = "schematic footprint regulator decoupling clearance impedance stackup routing placement thermal copper ground signal clock reset sensor antenna connector header gerber drill via trace pad net rail capacitor resistor".split(" ");
function sent(seed: number, n: number): string {
  let out = [];
  for (let i = 0; i < n; i++) out.push(WORDS[(seed * 7 + i * 13) % WORDS.length]);
  return out.join(" ") + ".";
}
function richMd(idx: number): string {
  const code = [
    "\`\`\`rust",
    ...Array.from({ length: 24 }, (_, k) => \`fn net_check_\${idx}_\${k}(v: f64) -> f64 { v * 0.\${10 + (k % 89)} }\`),
    "\`\`\`",
  ].join("\\n");
  const table = [
    "| Ref | Value | Pkg | Notes |",
    "| --- | --- | --- | --- |",
    ...Array.from({ length: 5 }, (_, k) => \`| R\${k+1} | \${(k+1)*10}k | 0402 | \${sent(idx + k, 5)} |\`),
  ].join("\\n");
  return \`### Step \${idx}\\n\\n\${sent(idx, 20)} \${sent(idx + 1, 18)}\\n\\n- **rail**: \${sent(idx + 2, 12)}\\n- **pad**: \${sent(idx + 3, 12)}\\n\\n\${code}\\n\\n\${table}\`;
}
function makeEntries(count: number, offset: number): EntryItem[] {
  const out: EntryItem[] = [];
  const t0 = 1785000000000;
  for (let i = 0; i < count; i++) {
    const idx = offset + i;
    const mod = idx % 10;
    const at = t0 + idx * 1000;
    if (mod === 0) {
      out.push({ id: \`m-\${idx}\`, kind: "user", text: \`Turn \${idx}: \${sent(idx, 18)}\`, at });
    } else if (mod <= 4) {
      out.push({ id: \`g-\${idx}\`, kind: "activity", tone: "tool", title: "Bash", text: \`$ cargo test step_\${idx}\\n\${sent(idx, 25)}\`, at });
    } else if (mod <= 6) {
      out.push({ id: \`g-\${idx}\`, kind: "activity", tone: "info", title: "note", text: sent(idx, 14), at });
    } else {
      out.push({ id: \`m-\${idx}\`, kind: "assistant", text: richMd(idx), at });
    }
  }
  return out;
}

const pct = (xs: number[], p: number) => {
  if (!xs.length) return 0;
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))];
};
const stats = (xs: number[]) => {
  if (!xs.length) return { n: 0, mean: 0, p50: 0, p95: 0, p99: 0, max: 0 };
  const sum = xs.reduce((a, b) => a + b, 0);
  return {
    n: xs.length,
    mean: +(sum / xs.length).toFixed(2),
    p50: +pct(xs, 50).toFixed(2),
    p95: +pct(xs, 95).toFixed(2),
    p99: +pct(xs, 99).toFixed(2),
    max: +Math.max(...xs).toFixed(2),
  };
};
const nextFrame = () => new Promise<number>((r) => requestAnimationFrame((t) => r(t)));
const flushPaint = async () => { await nextFrame(); await nextFrame(); };

(window as any).__runBench = async () => {
  const root = document.getElementById("root")!;
  root.innerHTML = "";
  const thread: ThreadItem = {
    id: "t-stress-3000", project: "p1", title: "Stress 3000",
    state: "idle", updatedAt: Date.now(), pinned: false, settled: false,
    settledAt: 0, archived: false, provider: "claude", model: "", effort: "",
    runtime: "", chip: "", preview: "", waiting: 0, status: "", parent: "", history: false, mark: "",
  };
  let loadOlderCalls = 0;
  const view = new ChatView(root, {
    onLoadOlder: () => { loadOlderCalls++; },
    onAnswerAsk: () => {},
    onToggleReview: () => {},
    onReplyEntry: () => {},
    onOpenLink: () => {},
    onLoadImage: async () => null,
  });
  const scrollEl = root.querySelector(".bp-timeline-scroll") as HTMLElement;
  const listEl = root.querySelector(".bp-timeline-list") as HTMLElement;
  const domNodes = () => listEl.querySelectorAll("*").length;

  // 1. Initial open (tail 32 entries)
  const initial = makeEntries(32, 3000 - 32);
  const tOpen0 = performance.now();
  view.setThread(thread, initial, true, null, null);
  await flushPaint();
  const openTtiMs = +(performance.now() - tOpen0).toFixed(2);
  const openDomNodes = domNodes();

  // 2. 15 upward page prepends (32 entries each -> 512 entries total)
  const prepend15Ms: number[] = [];
  let cursor = 3000 - 32;
  for (let p = 0; p < 15; p++) {
    cursor -= 32;
    const page = makeEntries(32, cursor);
    const t0 = performance.now();
    view.prependEntries(page, cursor > 0);
    await nextFrame();
    prepend15Ms.push(performance.now() - t0);
  }
  const domNodes512 = domNodes();

  // 3. 20 more upward page prepends (-> 1,152 entries total)
  const prepend35Ms: number[] = [];
  for (let p = 0; p < 20; p++) {
    cursor -= 32;
    const page = makeEntries(32, cursor);
    const t0 = performance.now();
    view.prependEntries(page, cursor > 0);
    await nextFrame();
    prepend35Ms.push(performance.now() - t0);
  }
  const domNodes1152 = domNodes();

  // 4. Scroll frame times across the 1,152-entry timeline (60 scroll steps)
  const scrollFrameMs: number[] = [];
  const maxScroll = Math.max(1, scrollEl.scrollHeight - scrollEl.clientHeight);
  let lastT = await nextFrame();
  for (let i = 0; i < 60; i++) {
    scrollEl.scrollTop = Math.floor((maxScroll * i) / 60);
    const nowT = await nextFrame();
    scrollFrameMs.push(nowT - lastT);
    lastT = nowT;
  }

  // 5. Streaming ticks: 60 deltas appended to a live assistant entry while 1,152 entries are loaded
  scrollEl.scrollTop = scrollEl.scrollHeight;
  await flushPaint();
  const streamMs: number[] = [];
  const liveId = "live:t-stress-3000";
  for (let i = 0; i < 60; i++) {
    const chunk = (i % 10 === 0)
      ? ("\\n\\n#### Chunk " + i + "\\n\\n" + "\`\`\`rust\\nfn step_" + i + "(x: i32) -> i32 { x + " + i + " }\\n\`\`\`\\n")
      : (" " + sent(i, 12));
    const t0 = performance.now();
    view.appendLiveText(liveId, chunk, Date.now());
    await nextFrame();
    streamMs.push(performance.now() - t0);
  }

  // 6. Single upsertEntry (e.g., tool call arriving) while 1,152 entries are loaded
  const upsertMs: number[] = [];
  for (let i = 0; i < 10; i++) {
    const t0 = performance.now();
    view.upsertEntry({ id: \`new-\${i}\`, kind: "activity", tone: "tool", title: "Read", text: sent(i, 15), at: Date.now() });
    await nextFrame();
    upsertMs.push(performance.now() - t0);
  }

  return {
    openTtiMs,
    openDomNodes,
    prependTo512Ms: stats(prepend15Ms),
    domNodes512,
    prepend512To1152Ms: stats(prepend35Ms),
    domNodes1152,
    scrollFrameMs: stats(scrollFrameMs),
    streamTickMs: stats(streamMs),
    upsertWith1152Ms: stats(upsertMs),
  };
};
`);

const built = await Bun.build({
  entrypoints: [entryFile],
  outdir: tmpDir,
  target: 'browser',
  format: 'esm',
  minify: false,
  plugins: [{
    name: 'virtual-i18n',
    setup(build) {
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: 'virtual:i18n', namespace: 'vi18n' }));
      build.onLoad({ filter: /.*/, namespace: 'vi18n' }, () => ({
        contents: 'export const CATALOGS = { en: {} }; export const LANGS = ["en"];',
        loader: 'js',
      }));
    },
  }],
});
if (!built.success) {
  console.error('Bun.build failed:', built.logs);
  process.exit(1);
}
const jsBundle = await Bun.file(path.join(tmpDir, 'harness.js')).text();
const cssText = await Bun.file(cssPath).text();
const html = `<!doctype html><html><head><meta charset="utf-8"><style>${cssText}
html, body, #root { margin: 0; padding: 0; height: 900px; width: 1200px; display: flex; flex-direction: column; overflow: hidden; }
.bp-timeline-scroll { flex: 1; overflow-y: auto; }
</style></head><body><div id="root"></div><script type="module" src="/harness.js"></script></body></html>`;

const server = createServer((req, res) => {
  if (req.url === '/harness.js') {
    res.writeHead(200, { 'content-type': 'application/javascript' });
    res.end(jsBundle);
  } else {
    res.writeHead(200, { 'content-type': 'text/html' });
    res.end(html);
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const port = server.address().port;

const require = createRequire(new URL('../../tools/browser/package.json', import.meta.url));
const { chromium } = require('playwright-core');
const env = { ...process.env };
delete env.DISPLAY;
delete env.WAYLAND_DISPLAY;

const browser = await chromium.launch({
  channel: 'chrome',
  headless: true,
  env,
  args: ['--no-proxy-server', '--disable-background-networking'],
});

try {
  const page = await browser.newPage({ viewport: { width: 1200, height: 900 } });
  await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: 'networkidle' });
  const metrics = await page.evaluate(() => window.__runBench());
  const report = { label, webDir: path.relative(process.cwd(), webDir) || 'web', ...metrics };
  console.log(JSON.stringify(report, null, 2));
  if (jsonOut) writeFileSync(jsonOut, JSON.stringify(report, null, 2));
} finally {
  await browser.close();
  server.close();
  rmSync(tmpDir, { recursive: true, force: true });
}
