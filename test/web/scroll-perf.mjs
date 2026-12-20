// Run with bun test/web/scroll-perf.mjs after installing tools/browser's pinned playwright-core.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
// SCROLL_BASELINE=<commit> loads the earlier ChatView and compiled CSS without changing the checkout.
const baseline = process.env.SCROLL_BASELINE;
const prior = path => execFileSync("git", ["show", baseline + ":" + path], { encoding: "utf8", maxBuffer: 8 << 20 });
const { chromium } = process.env.PW ? await import(process.env.PW) : createRequire(new URL("../../tools/browser/package.json", import.meta.url))("playwright-core");
const bundle = await Bun.build({
  entrypoints: [new URL("../../web/src/chat.ts", import.meta.url).pathname],
  target: "browser",
  plugins: [{ name: "catalog", setup(build) {
    if (baseline) build.onLoad({filter: /\/src\/chat\.ts$/}, () => ({contents: prior("web/src/chat.ts"), loader: "ts"}));
    build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "catalog", namespace: "mock" }));
    build.onLoad({ filter: /.*/, namespace: "mock" }, () => ({ contents: "export const CATALOGS = {}", loader: "js" }));
  } }],
});
assert.ok(bundle.success, bundle.logs.join("\n"));
const env = { ...process.env };
delete env.DISPLAY;
delete env.WAYLAND_DISPLAY;
const browser = await chromium.launch({ channel: "chrome", headless: true, env });
try {
  for (const width of [1100, 390]) {
    const page = await browser.newPage({ viewport: {width, height: 810}, hasTouch: width < 500 });
    await page.setContent('<main style="display:flex;flex-direction:column;height:100vh"></main>');
    await page.addStyleTag(baseline ? {content: prior("web/dist/assets/style.css")} : {path: "web/dist/assets/style.css"});
    await page.exposeFunction("shot", async name => {
      if (process.argv[2]) await page.screenshot({path:process.argv[2]+width+"-"+name+".png"});
    });
    await page.mouse.move(width/2, 420);
    await page.exposeFunction("wheelTrace", async () => {
      for (let i=0; i<40; i++) await page.mouse.wheel(0,-32);
    });
    const result = await page.evaluate(async source => {
      const {ChatView} = await import(URL.createObjectURL(new Blob([source], {type:"text/javascript"})));
      let requests = 0;
      const chart = "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="540" height="160">
        <rect width="540" height="160" fill="#142a34"/><g fill="#a7d7d7" font-family="monospace" font-size="16">
        <text x="22" y="31">Channel waveform · 5 ms/div</text><text x="22" y="66">3V</text><text x="22" y="136">0V</text></g>
        <path stroke="#496271" stroke-dasharray="5 5" d="M55 60H520 M55 130H520"/>
        <path stroke="#55cba0" stroke-width="3" fill="none" d="M55 130H115V60H200V130H285V60H370V130H455V60H520"/></svg>`);
      const chat = new ChatView(document.querySelector("main"), {
        onLoadOlder(){requests++}, onLoadImage:async () => ({url:chart}),
      });
      const rows = (start, count) => Array.from({length:count}, (_, j) => {
        const i = start + j;
        return {id:"e"+i, at:1700000000000+i*1000, kind:["user","tool","tool","assistant"][i%4],
          images: i%12 === 7 ? ["/scope.png"] : [],
          label:"Read schematic", text:i%4===0 ? "Review the current limit on channel "+i :
          "### Channel "+i+"\n\n**Current limit** changed after [review](https://example.com).\n\n```diff\n- max = 120\n+ max = 160\n```\n\n| Pin | Net |\n|---|---|\n| 1 | REF |\n| 2 | GND |\n\n```rust\nfn route(n: u32) -> u32 {\n    n.saturating_sub(1)\n}\n```"};
      });
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      chat.setThread({id:"test"},rows(500,20000),true,null,null);
      const s = document.querySelector(".bp-timeline-scroll");
      const mounted = () => [...s.querySelectorAll(".bp-timeline-list > [data-entry-id]")];
      const visible = () => mounted().find(el => el.getBoundingClientRect().bottom > 0 && el.getBoundingClientRect().top < s.clientHeight);
      await frame(); await frame();
      let probes = 0;
      const height = chat.heightOf.bind(chat);
      chat.heightOf = row => {probes++; return height(row)};
      let ticks = [], frames = [], blank = 0;
      const reconcile = chat.reconcileWindow.bind(chat);
      chat.reconcileWindow = (...args) => {
        const t = performance.now();
        reconcile(...args);
        ticks.push(performance.now()-t);
      };
      for(let i=0;i<100;i++){
        s.scrollTop -= 16;
        frames.push(await frame());
        if(!visible()) blank++;
      }
      await frame();
      const work = {probes, calls:ticks.length, ms:ticks.reduce((a,b)=>a+b,0), blank,
        p95Frame:frames.slice(1).map((t,i)=>t-frames[i]).sort((a,b)=>a-b)[94]};
      // Spacer corrections change scrollTop while the visible row stays
      // still. Track screen motion using a common row between frames.
      let wheelPx = 0, wheelFrame = 0, wheelBlank = 0;
      let tracked = visible(), lastY = tracked.getBoundingClientRect().top;
      const track = () => {
        if (tracked?.isConnected) wheelPx += tracked.getBoundingClientRect().top - lastY;
        tracked = visible();
        if (!tracked) wheelBlank++;
        lastY = tracked?.getBoundingClientRect().top ?? 0;
        wheelFrame = requestAnimationFrame(track);
      };
      track();
      ticks = [];
      let longTasks = 0;
      const observer = new PerformanceObserver(list => { longTasks += list.getEntries().length; });
      observer.observe({type:"longtask"});
      await window.wheelTrace();
      await frame(); await frame();
      observer.disconnect();
      cancelAnimationFrame(wheelFrame);
      const wheel = {wheelPx, wheelBlank, wheelCalls:ticks.length,
        wheelMs:ticks.reduce((a,b)=>a+b,0), longTasks};
      s.scrollTop = 680;
      await frame(); await frame();
      const anchor = visible();
      const y = () => anchor.getBoundingClientRect().top;
      await window.shot("before");
      const before = y(), t = performance.now();
      chat.prependEntries(rows(400,100),false);
      const prependMs = performance.now()-t;
      await frame(); await frame();
      const jump = y()-before;
      await window.shot("after");
      const img = new Image();
      img.style.cssText = "display:block;width:110px;height:97px;flex:none";
      img.src = "data:image/svg+xml,"+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="110" height="97"><rect width="110" height="97" fill="teal"/></svg>');
      const upper = mounted().find(el=>el.getBoundingClientRect().bottom<0);
      if(!upper) throw Error("no overscan above anchor");
      upper.append(img);
      await img.decode(); await frame(); await frame();
      const mediaJump = y()-before-jump;
      await window.shot("decoded");
      const draft = {id:"live", kind:"assistant", at:1700100000000, text:"Draft"};
      const position = y();
      chat.upsertEntry(draft);
      for(let i=0;i<20;i++) chat.upsertEntry({...draft,text:"Draft "+i});
      await frame(); await frame();
      const streamJump = y()-position;
      await window.shot("reading");
      const stats = chat.getVirtualStats();
      const start400 = performance.now();
      chat.prependEntries(rows(0,400),false);
      const prepend400 = performance.now()-start400;
      await frame(); await frame();
      const jump400 = y()-position-streamJump;
      s.scrollTop += 460;
      await frame(); await frame();
      await window.shot("media");
      chat.setThread({id:"tail"},rows(100,120).concat(draft),false,null,null);
      await frame(); await frame();
      chat.upsertEntry({...draft,text:"Draft\n\n".repeat(8)});
      await frame(); await frame();
      await window.shot("pinned");
      const followGap = s.scrollHeight-s.scrollTop-s.clientHeight;
      if (!s.querySelector('[data-entry-id="live"]')?.textContent.includes("Draft")) throw Error("missing updated tail");
      s.scrollTop -= 20;
      await frame(); await frame();
      const held = s.scrollTop;
      chat.upsertEntry({...draft,text:"Draft\n\n".repeat(10)});
      await frame(); await frame();
      const tug = s.scrollTop-held;
      await window.shot("detached");
      return {...work, ...wheel, requests, prependMs, prepend400, jump400, jump, mediaJump, streamJump, followGap, tug, ...stats};
    }, await bundle.outputs[0].text());
    console.log(width, JSON.stringify(result));
    await page.mouse.move(width/2, 420);
    const initial = await page.locator(".bp-timeline-scroll").evaluate(el => el.scrollTop);
    await page.mouse.wheel(0,-360);
    await page.waitForFunction(top => document.querySelector(".bp-timeline-scroll").scrollTop < top-100, initial, {timeout:3000});
    if (!process.env.SCROLL_BASELINE) {
      assert.equal(result.blank, 0);
      assert.equal(result.wheelBlank, 0);
      assert.ok(Math.abs(result.wheelPx-1280) < 2);
      assert.ok(Math.abs(result.jump400)<1);
      assert.equal(result.requests, 1);
      assert.ok(Math.abs(result.tug) < 1 && Math.abs(result.followGap) < 1 && Math.abs(result.streamJump) < 1);
      assert.ok(Math.abs(result.jump) < 1 && Math.abs(result.mediaJump) < 1);
      assert.ok(result.probes <= result.totalRows * 10);
    }
    await page.close();
  }
} finally { await browser.close(); }
