import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import { gzipSync } from "node:zlib";

const WEB_DIR = import.meta.dir;
const ROOT = resolve(WEB_DIR, "..");
const SRC_DIR = join(WEB_DIR, "src");
// --dev-profile (developers only, docs/DEV-PROFILE.md): the client with its profiler (src/dev-profile.ts), written to web/dist-dev-profile/, never
// to web/dist (what the hub embeds and ships). Every other build defines __BP_DEV_PROFILE__ false, the minifier drops the profiler, and a bundle
// that still holds its marker is refused below.
const DEV_PROFILE = process.argv.includes("--dev-profile");
const DEV_MARK = "bp-dev-profile-web-enabled";
const DIST_DIR = join(WEB_DIR, DEV_PROFILE ? "dist-dev-profile" : "dist");
const STYLE_SRC = join(ROOT, "assets/web/style.css");
const PROVIDERS_DIR = join(ROOT, "assets/providers");
const I18N_DIR = join(ROOT, "i18n");
const CHECK_ONLY = process.argv.includes("--check");
const PROVIDER_MARK_NAMES = ["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp", "deepseek"];

function buildProviderMarksBundle(): string {
  const marks: Record<string, { viewBox: string; d: string }> = {};
  for (const name of PROVIDER_MARK_NAMES) {
    const p = join(PROVIDERS_DIR, `${name}.svg`);
    if (!existsSync(p)) continue;
    const svg = readFileSync(p, "utf8");
    const vb = /\bviewBox="([^"]+)"/.exec(svg)?.[1] ?? "0 0 24 24";
    const d = /<path\b[^>]*\bd="([^"]+)"/.exec(svg)?.[1] ?? "";
    if (d) marks[name] = { viewBox: vb, d };
  }
  return `export const PROVIDER_MARKS: Record<string, { viewBox: string; d: string }> = ${JSON.stringify(marks)};\n`;
}

// The design tools' own logos, whole pictures in their own colours: files of their own, asked for only by setup (src/provider-mark.ts makeToolLogo).
const TOOLS_DIR = join(ROOT, "assets/tools");
const TOOL_LOGO_NAMES = ["kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad"];

function walkFiles(dir: string): string[] {
  if (!existsSync(dir)) return [];
  const out: string[] = [];
  for (const name of readdirSync(dir).sort()) {
    if (name.startsWith(".")) continue;
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) out.push(...walkFiles(full));
    else if (st.isFile()) out.push(full);
  }
  return out;
}

function sha256(buf: Buffer | string): string {
  return createHash("sha256").update(buf).digest("hex");
}

function parseMsg(path: string): Record<string, string> {
  const map: Record<string, string> = {};
  if (!existsSync(path)) return map;
  for (const raw of readFileSync(path, "utf8").split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    const key = line.slice(0, eq).trim();
    const val = line.slice(eq + 1).trim();
    if (key) map[key] = val;
  }
  return map;
}

function literalI18nKeys(tsFiles: string[]): string[] {
  const keys = new Set<string>();
  const re = /\bt\(\s*["']([a-zA-Z0-9_.-]+)["']/g;
  for (const f of tsFiles) {
    const txt = readFileSync(f, "utf8");
    for (const m of txt.matchAll(re)) keys.add(m[1]);
  }
  return [...keys].sort();
}

function collectI18nKeys(tsFiles: string[]): string[] {
  const keys = new Set<string>([
    ...literalI18nKeys(tsFiles),
    "common.cancel",
    "web.pair.cancelled", // a cancelled sign-in, in the hub's words (trs)
    "common.close",
    "common.copy",
    "common.delete",
    "common.save",
    "common.remove",
    "thread.new",
    "project.create.detail", // The keybind registry sends its English detail at runtime.
    "composer.placeholder",
    "composer.send",
    "composer.stop",
    "menu.pin",
    "menu.unpin",
    "menu.settle",
    "phone.unsettle",
    "tools.retry",
    // the hub's own update (src/hub-update.ts): the hub names the line's key and the buttons' English
    "settings.update.check", "settings.update.packaged", "settings.update.current", "native.mailroom.later",
    "update.do.download", "update.do.cancel", "update.do.install",
    "update.line.available", "update.line.downloading", "update.line.downloading.speed", "update.line.verifying", "update.line.ready",
    "android.hub.update.off", "android.hub.update.checking", "android.hub.update.downloading", "android.hub.update.waiting", "android.hub.update.installing",
    "android.hub.update.failed", "android.hub.update.done",
    "tools.pinned",
    "notify.settled",
    "secret.you",
    "model.col.agent",
    "tour.title.bots",
    "bots.rooms",
    "gpui.acct.connected",
    "gpui.acct.not.connected",
    "gpui.acct.sign.in.expired",
    "gpui.unsent",
    "gpui.refused",
    "agy.signout",
    "gpui.filter.projects.and.threads",
    "reply.to",
    "palette.settings",
    "settings.lang",
    "palette.newthread",
    "palette.diff",
    "gpui.b.in.reply.to",
    "gpui.follow.paused",
    "gpui.follow.wait",
    // Rail labels and hub `why` strings (PR #1367 / #1376)
    "viewer.board",
    "viewer.schematic",
    "viewer.solid",
    "gpui.gerbers",
    "viewer.mech",
    "viewer.files",
    "viewer.diff",
    "viewer.review",
    "bots.tab.browser",
    "palette.terminal",
    "gpui.commands",
    "gpui.rail.no.board",
    "gpui.rail.no.schematic",
    "gpui.rail.no.mech",
    "gpui.rail.split.needs.both",
    "gpui.mgmt.plan.st.blocked",
    "gpui.mgmt.plan.st.routing",
    "gpui.mgmt.plan.st.awaiting",
    "gpui.mgmt.plan.st.verified",
    "gpui.mgmt.plan.st.routed",
    "gpui.mgmt.plan.st.approved",
    "gpui.mgmt.plan.st.partial",
    "gpui.mgmt.plan.st.rejected",
    "gpui.mgmt.plan.st.empty",
    "provider.notice.head",
    "provider.notice.text.none",
    "provider.notice.text.signedout",
    "provider.notice.button",
    "provider.notice.senderr",
    "provider.notice.senderr.remote",
    // Settings › Ring: texts the pure model names by key (ring-model.ts)
    "ring.no.recordings.yet",
    "web.ring.count",
    "web.ring.count.one",
    "web.ring.found",
    "web.ring.not.heard",
    "web.ring.app.words",
    "web.ring.heard.by",
    "web.ring.heard.by.sure",
    "web.ring.state.sent",
    "web.ring.state.new",
    "web.ring.state.heard",
    "web.ring.state.failed",
    "web.ring.state.busy",
    // a bot row's mood word (sidebar.ts MOOD_WORD_KEYS)
    "bots.mood.sleep",
    "bots.mood.idle",
    "bots.mood.work",
    "bots.mood.think",
    "bots.mood.wait",
    "bots.mood.talk",
    "bots.mood.error",
    "bots.mood.away",
    "bots.mood.asleep",
    "bots.mood.unreachable",
    // lines the hub names by key: a bot's presence (net/presence.rs), the fleet bar (present/fleet.rs), a remote job's state and reason (bots/action.rs)
    "presence.awake",
    "presence.awake.here",
    "presence.asleep",
    "presence.asleep.since",
    "presence.asleep.queued",
    "presence.asleep.since.queued",
    "presence.unreachable",
    "presence.unreachable.since",
    "presence.unreachable.queued",
    "presence.unreachable.since.queued",
    "presence.restarting",
    "presence.moving",
    "presence.moving.out",
    "presence.moving.checking",
    "presence.moving.copying",
    "presence.moving.switching",
    "presence.moving.back",
    "presence.moving.undoing",
    "presence.move.failed",
    "presence.move.failed.out",
    "presence.move.failed.target.away",
    "presence.move.failed.target.probation",
    "presence.move.failed.log.too.old",
    "presence.move.failed.proto.incompatible",
    "presence.move.failed.disk.full",
    "presence.move.failed.provider.missing",
    "presence.move.failed.already.moving",
    "presence.move.failed.unsafe.path",
    "presence.move.failed.restarted.during.move",
    "presence.move.failed.transfer.failed",
    "presence.move.failed.not.paired",
    "presence.move.failed.low.memory",
    "presence.stale",
    "presence.act.move.here",
    "presence.act.dismiss",
    "presence.kind.cloud",
    "presence.kind.org",
    "presence.kind.selfhosted",
    "presence.kind.desktop",
    "presence.home.here",
    "presence.home.kind",
    "action.state.reserved",
    "action.state.running",
    "action.state.succeeded",
    "action.state.failed",
    "action.state.cancelled",
    "action.state.outcome.unknown",
    "action.reason.timeout",
    "action.reason.provider.restart",
    "action.reason.lease.changed",
    "action.reason.pre.execution.denied",
    "action.reason.cancelled.by.user",
    "action.reason.cancelled.by.system",
    "action.reason.reconciled.succeeded",
    "action.reason.reconciled.not.applied",
    "fleet.current",
    "fleet.rolling",
    "fleet.draining",
    "fleet.away.behind",
    "fleet.probation",
    "fleet.soak",
    "fleet.standby.lagging",
    "fleet.refused.log.too.new",
    "fleet.refused.log.too.new.generic",
    "fleet.machine.current",
    "fleet.machine.older",
    "fleet.machine.draining",
    "fleet.machine.away",
    "fleet.local.behind",
    "fleet.machine.unknown",
    "delivery.queued.phone",
    "delivery.queued.computer",
    "delivery.queued.browser",
    "delivery.home.asleep",
    "delivery.target.asleep",
    "delivery.failed.send",
    "delivery.failed.too.large",
    "delivery.failed.not.allowed",
    "delivery.failed.bot.removed",
    "delivery.received",
    "delivery.seen",
    "delivery.action.edit",
    "delivery.action.remove",
    "delivery.action.wait",
    "delivery.action.cancel",
    "delivery.action.choose.machine",
    "prompt.second.machine",
    "prompt.second.machine.allow",
    "prompt.second.machine.skip",
    "prompt.second.machine.settings.hint",
    "bot.tools.not.allowed.on.machine",
    "thread.fetch.late",
    "thread.fetch.late.undated",
    "review.parts.silent",
    "review.parts.busy",
    "review.parts.refused",
    "review.parts.late",
    "onboard.cloud.cost.summary",
    "onboard.cloud.cost.confirm",
    "onboard.cloud.cost.cancel",
    "task.state.reserved",
    "task.state.running",
    "task.state.succeeded",
    "task.state.failed",
    "task.state.cancelled",
    "task.state.outcome.unknown",
    "task.action.cancel",
    "task.action.request.stop",
    "task.action.open.result",
    "task.action.check.result",
    "task.action.run.again",
    "task.title.thread.launch",
    "task.title.thread.launch.generic",
    "task.title.thread.send",
    "task.title.thread.interrupt",
    "task.title.thread.update",
    "task.title.thread.settle",
    "task.title.other",
    "task.predispatch",
    "task.predispatch.no.revision",
    "approval.bot.action",
    "approval.bot.action.unattended",
    "approval.thread.action",
    "approval.bot.migrate",
    "approval.bot.migrate.unattended",
    "approval.bot.secret",
    "approval.bot.secret.unattended",
    "approval.scope.once",
    "approval.scope.session",
    "approval.scope.until",
    "approval.scope.project",
    "approval.action.allow.once",
    "approval.action.allow.session",
    "approval.action.allow.until",
    "approval.action.allow.project",
    "approval.action.deny",
    "approval.request.expires",
    "approval.status.approved.once",
    "approval.status.approved.until",
    "approval.status.approved.project",
    "approval.status.denied",
    "approval.status.expired",
    "approval.stale",
    "memory.conflict.prompt",
    "memory.conflict.prompt.many",
    "memory.conflict.keep",
    // the hub's words for a link it cannot find (src/ref-links.ts `linkWords`)
    "ref.thread.unknown", "ref.thread.away", "ref.project.unknown", "ref.room.unknown", "ref.bot.unknown",
  ]);
  for (const k of Object.keys(parseMsg(join(I18N_DIR, "en.msg")))) {
    if (k.startsWith("push.ui.") || k.startsWith("machines.setup.ui.") || k.startsWith("order.note.")) keys.add(k);
  }
  return [...keys].sort();
}

function buildI18nBundle(keys: string[], bundleLangs: readonly string[] = ["en", "es", "ja"]) {
  const catalogs: Record<string, Record<string, string>> = {};
  for (const lang of ["en", "es", "ja"]) {
    const all = parseMsg(join(I18N_DIR, `${lang}.msg`));
    const filtered: Record<string, string> = {};
    for (const k of keys) {
      if (all[k] !== undefined) filtered[k] = all[k];
    }
    catalogs[lang] = filtered;
  }
  // The host checks the canonical, expanded catalogs in web_dist_fresh.rs.
  const fingerprint = sha256(`export const CATALOGS: Record<string, Record<string, string>> = ${JSON.stringify(catalogs)};\n`);
  // Ship the key list only once. JSON null preserves missing translations
  // separately from empty strings, so the normal locale fallback still works.
  const translations = Object.fromEntries(
    bundleLangs.filter((l) => catalogs[l]).map((lang) => [lang, keys.map((key) => catalogs[lang][key] ?? null)]),
  );
  const source = `
    const keys = ${JSON.stringify(keys)};
    export const CATALOGS: Record<string, Record<string, string>> = {};
    for (const [lang, values] of Object.entries(${JSON.stringify(translations)})) {
      const messages: Record<string, string> = {};
      values.forEach((value, i) => {
        if (value !== null) messages[keys[i]] = value;
      });
      CATALOGS[lang] = messages;
    }
  `;
  const sidecars: Record<string, string> = {};
  for (const lang of ["es", "ja"]) {
    const vals = keys.map((k) => catalogs[lang][k] ?? null);
    sidecars[lang] = `(()=>{const k=${JSON.stringify(keys)},v=${JSON.stringify(vals)},m={};for(let i=0;i<v.length;i++)if(v[i]!==null)m[k[i]]=v[i];(globalThis.__bpI18n=globalThis.__bpI18n||{})[${JSON.stringify(lang)}]=m;})();\n`;
  }
  return { source, fingerprint, sidecars };
}

function extractBaseTokens(cssText: string): string {
  // Take the canonical :root, html.light, status variables, and reset/button rules
  // from assets/web/style.css (all of it before the first button state) so the web UI shares the exact desktop palette.
  const lines = cssText.split(/\r?\n/);
  const end = lines.findIndex((l) => l.startsWith("button:hover"));
  if (end < 0) throw new Error("assets/web/style.css: no button:hover rule after the shared tokens");
  return lines.slice(0, end).join("\n");
}

function buildCss(): string {
  const parts: string[] = [
    "/* Generated by web/build.ts — tokens from assets/web/style.css */",
    extractBaseTokens(readFileSync(STYLE_SRC, "utf8")),
    readFileSync(join(SRC_DIR, "shell.css"), "utf8"),
  ];
  const proposalCss = join(SRC_DIR, "proposal-card.css");
  if (existsSync(proposalCss)) {
    parts.push(readFileSync(proposalCss, "utf8"));
  }
  const usageCss = join(SRC_DIR, "usage-popover.css");
  if (existsSync(usageCss)) {
    parts.push(readFileSync(usageCss, "utf8"));
  }
  const lifecycleCss = join(SRC_DIR, "sidebar-lifecycle.css");
  if (existsSync(lifecycleCss)) {
    parts.push(readFileSync(lifecycleCss, "utf8"));
  }
  const respCss = join(SRC_DIR, "viewers/responsive.css");
  if (existsSync(respCss)) {
    parts.push(readFileSync(respCss, "utf8"));
  }
  const mediaPlayerCss = join(SRC_DIR, "viewers/media-player.css");
  if (existsSync(mediaPlayerCss)) {
    parts.push(readFileSync(mediaPlayerCss, "utf8"));
  }
  const sandboxCss = join(SRC_DIR, "sandbox.css");
  if (existsSync(sandboxCss)) {
    parts.push(readFileSync(sandboxCss, "utf8"));
  }
  const botTasksCss = join(SRC_DIR, "bot-tasks.css");
  if (existsSync(botTasksCss)) {
    parts.push(readFileSync(botTasksCss, "utf8"));
  }
  return minifyCss(parts);
}

function buildViewerPaneCss(): string {
  const parts: string[] = [];
  for (const rel of ["viewers/files.css", "viewers/diff.css"]) {
    const p = join(SRC_DIR, rel);
    if (existsSync(p)) parts.push(readFileSync(p, "utf8"));
  }
  return minifyCss(parts);
}

function minifyCss(parts: string[]): string {
  return parts
    .join("\n")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/\s*\n\s*/g, "")
    .replace(/\s*([{};,])\s*/g, "$1")
    .replace(/:\s+/g, ":")
    .replace(/;}/g, "}")
    .replace(/ > /g, ">")
    .replace(/(?<![\w.#-])0\.(\d)/g, ".$1") + "\n";
}

async function buildInto(outDir: string): Promise<void> {
  const assetsDir = join(outDir, "assets");
  mkdirSync(assetsDir, { recursive: true });

  const tsFiles = walkFiles(SRC_DIR).filter((f) => f.endsWith(".ts"));
  // the pairing page is built apart with its own texts (below): the app does not carry them too
  // and so is the render studio, which only the KiCad editor's chunk holds
  const apart = new Set(["pair.ts", "cat-lounge.ts", "viewers/board3d.ts", "viewers/sexcrandr.ts", "viewers/studio-live.ts"].map((n) => join(SRC_DIR, n)));
  const i18nKeys = collectI18nKeys(tsFiles.filter((f) => !apart.has(f)));
  const { fingerprint: i18nSubsetSha256 } = buildI18nBundle(i18nKeys);
  // The viewer pane brings the words only it says (its browser, SolidCraft and mechanical views). Every other source must leave them alone.
  const viewerWord = (k: string) => /^(web\.browser|solidcraft\.web|gpui\.mech)\./.test(k);
  const early = literalI18nKeys(tsFiles.filter((f) => !f.startsWith(join(SRC_DIR, "viewers") + sep))).filter(viewerWord);
  if (early.length) throw new Error(`the viewer pane's words are used before it is loaded: ${early.join(", ")}`);
  const { source: i18nSource, sidecars: i18nSidecars } = buildI18nBundle(i18nKeys.filter((k) => !viewerWord(k)), ["en"]);

  const i18nPlugin = (source: string): Bun.BunPlugin => ({
    name: "backplane-i18n",
    setup(build) {
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({
        path: "virtual:i18n",
        namespace: "bp-i18n",
      }));
      build.onLoad({ filter: /.*/, namespace: "bp-i18n" }, () => ({
        contents: source,
        loader: "ts",
      }));
    },
  });

  const providerMarksSource = buildProviderMarksBundle();
  const providerMarksPlugin: Bun.BunPlugin = {
    name: "backplane-provider-marks",
    setup(build) {
      build.onResolve({ filter: /^virtual:provider-marks$/ }, () => ({
        path: "virtual:provider-marks",
        namespace: "bp-provider-marks",
      }));
      build.onLoad({ filter: /.*/, namespace: "bp-provider-marks" }, () => ({
        contents: providerMarksSource,
        loader: "ts",
      }));
    },
  };

  // The viewer pane (viewers/viewer-lazy.ts) is a chunk of its own. These it takes from app.js, which is always loaded before it and exports what the pane
  // uses: no second copy is sent, and the language is one for both. (An ES module is run once: importing app.js again does nothing.)
  const VIEWER_SHARED = new Set(["asset-url", "copy-text", "dom", "i18n", "md", "rail", "editor", "media-copy", "sidebar", "viewer-popout-model", "viewers/media-player", "viewers/kicad-icons", "viewers/viewer-lazy"].map((n) => join(SRC_DIR, n)));
  const SETTINGS_SHARED = new Set([
    "i18n", "editor", "keybinds", "machines-tools", "streamer", "sidebar",
    "notify-sound", "bot-tasks", "dom", "prefs-model", "provider-mark", "sandbox",
  ].map((n) => join(SRC_DIR, n)));
  const MGMT_SHARED = new Set(["i18n", "viewers/kicad-icons"].map((n) => join(SRC_DIR, n)));
  const SWARM_SHARED = new Set([
    "chat-feed", "dom", "image-upload", "picture-again", "small-picture", "snapshot-cache",
    "i18n", "picture-state", "message-delete", "md", "sidebar", "model-picker-model",
  ].map((n) => join(SRC_DIR, n)));
  const ADDPROJECT_SHARED = new Set(["dom", "i18n"].map((n) => join(SRC_DIR, n)));
  const ONBOARD_SHARED = new Set(["dom", "i18n", "cat-picker", "provider-mark", "prefs-model"].map((n) => join(SRC_DIR, n)));
  const USAGE_SHARED = new Set(["i18n"].map((n) => join(SRC_DIR, n)));
  const sharedPlugin = (name: string, set: Set<string>): Bun.BunPlugin => ({
    name,
    setup(build) {
      build.onResolve({ filter: /^\.\.?\// }, ({ path, importer }) =>
        set.has(resolve(dirname(importer), path)) ? { path: "./app.js", external: true } : undefined);
    },
  });
  const viewerSharedPlugin = sharedPlugin("backplane-viewer-shared", VIEWER_SHARED);
  const settingsSharedPlugin = sharedPlugin("backplane-settings-shared", SETTINGS_SHARED);
  const mgmtSharedPlugin = sharedPlugin("backplane-mgmt-shared", MGMT_SHARED);
  const swarmSharedPlugin = sharedPlugin("backplane-swarm-shared", SWARM_SHARED);
  const addProjectSharedPlugin = sharedPlugin("backplane-addproject-shared", ADDPROJECT_SHARED);

  // Keep vendored @xterm/xterm@5.5.0 verbatim on disk while replacing its 3 inline-style
  // DOM calls with CSP-safe Constructable Stylesheets (`adoptedStyleSheets`) + CSSOM `setProperty`.
  const xtermCspPlugin: Bun.BunPlugin = {
    name: "backplane-xterm-csp",
    setup(build) {
      build.onLoad({ filter: /vendor\/xterm\/xterm\.js$/ }, ({ path }) => {
        let src = readFileSync(path, "utf8");
        const sheetShim =
          `(()=>{const __s=new CSSStyleSheet(),__d=this._document;__d.adoptedStyleSheets=[...__d.adoptedStyleSheets,__s];return{set textContent(v){__s.replaceSync(v)},remove(){__d.adoptedStyleSheets=__d.adoptedStyleSheets.filter(x=>x!==__s)}}})()`;
        const replacements: [string, string][] = [
          [
            `this._dimensionsStyleElement||(this._dimensionsStyleElement=this._document.createElement("style"),this._screenElement.appendChild(this._dimensionsStyleElement))`,
            `this._dimensionsStyleElement||(this._dimensionsStyleElement=${sheetShim})`,
          ],
          [
            `this._themeStyleElement||(this._themeStyleElement=this._document.createElement("style"),this._screenElement.appendChild(this._themeStyleElement))`,
            `this._themeStyleElement||(this._themeStyleElement=${sheetShim})`,
          ],
          [
            `_addStyle(e,t){e.setAttribute("style",\`\${e.getAttribute("style")||""}\${t};\`)`,
            `_addStyle(e,t){const i=t.indexOf(":");if(i>0)e.style.setProperty(t.slice(0,i).trim(),t.slice(i+1).trim())`,
          ],
          [
            `this._screenDprMonitor=new a(this._window)`,
            `this._screenDprMonitor=this.register(new a(this._window))`,
          ],
        ];
        for (const [from, to] of replacements) {
          if (!src.includes(from)) {
            throw new Error(`xterm CSP rewrite target not found in ${path}: ${from.slice(0, 48)}`);
          }
          src = src.replace(from, to);
        }
        return { contents: src, loader: "js" };
      });
    },
  };

  const entrypoints = [join(SRC_DIR, "app.ts")];
  const wasmEntry = join(SRC_DIR, "wasm.ts");
  if (existsSync(wasmEntry)) entrypoints.push(wasmEntry);
  const workerEntry = join(SRC_DIR, "workers/mesh-worker.ts");
  if (existsSync(workerEntry)) entrypoints.push(workerEntry);
  // the side explorer's editor (CodeMirror 6, vendored): its own lazy chunk, loaded when a text file first opens
  const editorEntry = join(SRC_DIR, "viewers/editor.ts");
  if (existsSync(editorEntry)) entrypoints.push(editorEntry);
  // the usage charts of Settings, Accounts: loaded when that page first opens
  entrypoints.push(join(SRC_DIR, "usage-chart.ts"));
  // the favorites a long press on the composer's model shows: fetched once the page is idle
  entrypoints.push(join(SRC_DIR, "favorite-models-menu.ts"));
  // the phone's full model picker: loaded when it first opens
  entrypoints.push(join(SRC_DIR, "model-deck-sheet.ts"));

  // Pairing runs before the app loads and uses only literal t() calls in pair.ts.
  // KiCad Web Editor, Solid3D, and Terminal load lazily; build them with only their own i18n subset.
  const pair = join(SRC_DIR, "pair.ts");
  const lounge = join(SRC_DIR, "cat-lounge.ts");
  const termEntry = join(SRC_DIR, "viewers/terminal.ts");
  const kicadEditorEntry = join(SRC_DIR, "viewers/kicad-editor.ts");
  const solid3dEntry = join(SRC_DIR, "viewers/solid3d.ts");
  const builds: Array<[readonly string[], string, Bun.BunPlugin[]?]> = [
    [entrypoints, i18nSource],
    [[join(SRC_DIR, "viewers/viewer-pane.ts")], buildI18nBundle(i18nKeys.filter(viewerWord)).source, [viewerSharedPlugin]],
    // a phone's modes and marks over the design viewers: loaded with the first of them that opens there
    [[join(SRC_DIR, "viewers/mark-hand.ts")], i18nSource, [sharedPlugin("backplane-hand-shared", ADDPROJECT_SHARED)]],
    [[join(SRC_DIR, "settings.ts")], i18nSource, [settingsSharedPlugin]],
    [[join(SRC_DIR, "mgmt.ts")], i18nSource, [mgmtSharedPlugin]],
    [[join(SRC_DIR, "swarm.ts")], i18nSource, [swarmSharedPlugin]],
    [[join(SRC_DIR, "addproject.ts")], i18nSource, [addProjectSharedPlugin]],
    [[join(SRC_DIR, "onboard.ts")], i18nSource, [sharedPlugin("backplane-onboard-shared", ONBOARD_SHARED)]],
    [[join(SRC_DIR, "usage-popover.ts")], i18nSource, [sharedPlugin("backplane-usage-shared", USAGE_SHARED)]],
    [[pair], buildI18nBundle(literalI18nKeys([pair])).source],
    // the cat lounge at the end of Settings, Agents: loaded by the first press on its paw, its words with it
    [[lounge], buildI18nBundle(literalI18nKeys([lounge])).source],
  ];
  if (existsSync(termEntry)) {
    builds.push([[termEntry], buildI18nBundle(literalI18nKeys([termEntry])).source]);
  }
  if (existsSync(kicadEditorEntry)) {
    const kicadEditorSources = [
      kicadEditorEntry,
      join(SRC_DIR, "viewers/board3d.ts"),
      join(SRC_DIR, "viewers/sexcrandr.ts"),
      join(SRC_DIR, "viewers/studio-live.ts"),
    ].filter(existsSync);
    // the studio asks for a phase's words, a camera's and a toggle's by their names
    const studioKeys = Object.keys(parseMsg(join(I18N_DIR, "en.msg"))).filter((k) => /^(sexcrandr\.|viewer\.c\.view\.|gpui\.order\.spec\.mask$)/.test(k));
    builds.push([[kicadEditorEntry], buildI18nBundle([...new Set([...literalI18nKeys(kicadEditorSources), ...studioKeys])].sort()).source,
      // (the language is the app's, which the person may have set apart from the browser's)
      [sharedPlugin("backplane-kicad-editor-shared", USAGE_SHARED)]]);
  }
  if (existsSync(solid3dEntry)) {
    builds.push([[solid3dEntry], buildI18nBundle(literalI18nKeys([solid3dEntry])).source]);
  }
  for (const [entries, catalog, plugins = []] of builds) {
    const res = await Bun.build({
      entrypoints: [...entries],
      outdir: assetsDir,
      target: "browser",
      format: "esm",
      minify: true,
      sourcemap: "none",
      splitting: false,
      naming: "[name].[ext]",
      plugins: [...plugins, i18nPlugin(catalog), providerMarksPlugin, xtermCspPlugin],
      define: { __BP_DEV_PROFILE__: DEV_PROFILE ? "true" : "false" },
    });
    if (!res.success) {
      for (const log of res.logs) console.error(log);
      process.exit(1);
    }
  }
  // a name a lazy chunk imports and app.js does not export would stop it from loading in the browser
  const given = new Set([...readFileSync(join(assetsDir, "app.js"), "utf8").matchAll(/export\s*\{([^}]*)\}/g)].flatMap((m) => m[1].split(",").map((x) => x.trim().split(/\s+as\s+/).pop())));
  for (const chunk of ["viewer-pane.js", "kicad-editor.js", "mark-hand.js", "settings.js", "mgmt.js", "swarm.js", "addproject.js", "onboard.js", "usage-popover.js"]) {
    for (const m of readFileSync(join(assetsDir, chunk), "utf8").matchAll(/import\s*\{([^}]*)\}\s*from\s*"\.\/app\.js"/g)) {
      const missing = m[1].split(",").map((x) => x.trim().split(/\s+as\s+/)[0]).filter((n) => !given.has(n));
      if (missing.length) { console.error(`${chunk} imports from app.js what it does not export: ${missing.join(", ")}`); process.exit(1); }
    }
  }
  for (const f of walkFiles(assetsDir)) {
    if (!f.endsWith(".js")) continue;
    const has = readFileSync(f, "utf8").includes(DEV_MARK);
    if (!DEV_PROFILE && has) { console.error(`the developer profiler leaked into a production bundle: ${f}`); process.exit(1); }
    if (DEV_PROFILE && f.endsWith("app.js") && !has) { console.error(`the dev-profile build lost its profiler: ${f}`); process.exit(1); }
  }

  // Copy HTML shells, favicons, and lazy vendor assets (xterm.css loaded only when Terminal opens)
  writeFileSync(join(outDir, "index.html"), readFileSync(join(SRC_DIR, "index.html")));
  writeFileSync(join(outDir, "pair.html"), readFileSync(join(SRC_DIR, "pair.html")));
  const wasmHtml = join(SRC_DIR, "wasm.html");
  if (existsSync(wasmHtml)) writeFileSync(join(outDir, "wasm.html"), readFileSync(wasmHtml));
  const wasmCss = join(SRC_DIR, "browser-mode/wasm.css");
  if (existsSync(wasmCss)) writeFileSync(join(assetsDir, "wasm.css"), readFileSync(wasmCss));
  const wasmCoreBin = join(WEB_DIR, "vendor/bp-wasm-core/bp-wasm-core.wasm");
  if (existsSync(wasmCoreBin)) writeFileSync(join(assetsDir, "bp-wasm-core.wasm"), readFileSync(wasmCoreBin));
  writeFileSync(join(assetsDir, "style.css"), buildCss(), "utf8");
  writeFileSync(join(assetsDir, "viewer-pane.css"), buildViewerPaneCss(), "utf8");
  for (const [lang, code] of Object.entries(i18nSidecars)) {
    writeFileSync(join(assetsDir, `i18n-${lang}.js`), code, "utf8");
  }
  const xtermCss = join(WEB_DIR, "vendor/xterm/xterm.css");
  if (existsSync(xtermCss)) writeFileSync(join(assetsDir, "xterm.css"), readFileSync(xtermCss));
  for (const icon of ["favicon.svg", "favicon-light.svg"]) {
    const src = join(ROOT, "assets/web", icon);
    if (existsSync(src)) writeFileSync(join(assetsDir, icon), readFileSync(src));
  }
  for (const name of TOOL_LOGO_NAMES) writeFileSync(join(assetsDir, `tool-${name}.svg`), readFileSync(join(TOOLS_DIR, `${name}.svg`)));
  const notifyMp3 = join(ROOT, "assets/sounds/notify.mp3");
  if (existsSync(notifyMp3)) writeFileSync(join(assetsDir, "notify.mp3"), readFileSync(notifyMp3));

  // Compute deterministic manifest of outputs and inputs
  const inputs: Record<string, string> = {};
  for (const f of [
    ...walkFiles(SRC_DIR),
    ...walkFiles(join(WEB_DIR, "vendor")),
    join(WEB_DIR, "build.ts"),
    ...PROVIDER_MARK_NAMES.map((n) => join(PROVIDERS_DIR, `${n}.svg`)),
    ...TOOL_LOGO_NAMES.map((n) => join(TOOLS_DIR, `${n}.svg`)),
    join(ROOT, "assets/web/favicon.svg"),
    join(ROOT, "assets/web/favicon-light.svg"),
    join(ROOT, "assets/sounds/notify.mp3"),
  ]) {
    if (existsSync(f)) inputs[relative(ROOT, f).replace(/\\/g, "/")] = sha256(readFileSync(f));
  }
  const styleTokensSha256 = sha256(extractBaseTokens(readFileSync(STYLE_SRC, "utf8")));

  const outputs: Record<string, { bytes: number; gzipBytes: number; sha256: string }> = {};
  let totalAssetGz = 0;
  for (const f of walkFiles(outDir)) {
    const rel = relative(outDir, f).replace(/\\/g, "/");
    const buf = readFileSync(f);
    const gz = gzipSync(buf, { level: 9 }).length;
    outputs[rel] = { bytes: buf.length, gzipBytes: gz, sha256: sha256(buf) };
    if (rel.endsWith(".js") || rel.endsWith(".css")) totalAssetGz += gz;
  }

  const manifest = {
    version: 1,
    totalAssetGzipBytes: totalAssetGz,
    styleTokensSha256,
    i18nKeys,
    i18nSubsetSha256,
    inputs,
    outputs,
  };
  writeFileSync(join(outDir, "manifest.json"), JSON.stringify(manifest, null, 2) + "\n", "utf8");
}

function compareDirs(expected: string, actual: string): string[] {
  const diffs: string[] = [];
  const expFiles = walkFiles(expected).map((f) => relative(expected, f));
  const actFiles = walkFiles(actual).map((f) => relative(actual, f));
  const all = new Set([...expFiles, ...actFiles]);
  for (const rel of [...all].sort()) {
    const a = join(expected, rel);
    const b = join(actual, rel);
    if (!existsSync(b)) diffs.push(`missing in web/dist: ${rel}`);
    else if (!existsSync(a)) diffs.push(`extra in web/dist: ${rel}`);
    else if (!readFileSync(a).equals(readFileSync(b))) diffs.push(`stale in web/dist: ${rel}`);
  }
  return diffs;
}

if (CHECK_ONLY) {
  const stage = mkdtempSync(join(tmpdir(), "bp-web-check-"));
  try {
    await buildInto(stage);
    const diffs = compareDirs(stage, DIST_DIR);
    if (diffs.length > 0) {
      console.error("web/dist is out of date with web/src (run scripts/build-web.sh):");
      for (const d of diffs) console.error("  " + d);
      process.exit(1);
    }
    const m = JSON.parse(readFileSync(join(DIST_DIR, "manifest.json"), "utf8"));
    console.log(`web/dist is up to date (JS+CSS ${(m.totalAssetGzipBytes / 1024).toFixed(1)} KB gz)`);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
} else {
  const stage = mkdtempSync(join(tmpdir(), "bp-web-build-"));
  try {
    await buildInto(stage);
    rmSync(DIST_DIR, { recursive: true, force: true });
    mkdirSync(DIST_DIR, { recursive: true });
    for (const f of walkFiles(stage)) {
      const rel = relative(stage, f);
      const dst = join(DIST_DIR, rel);
      mkdirSync(dirname(dst), { recursive: true });
      writeFileSync(dst, readFileSync(f));
    }
    const m = JSON.parse(readFileSync(join(DIST_DIR, "manifest.json"), "utf8"));
    console.log(`built web/dist (JS+CSS ${(m.totalAssetGzipBytes / 1024).toFixed(1)} KB gz)`);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}
