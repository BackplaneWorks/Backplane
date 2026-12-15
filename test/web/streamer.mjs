// Run with bun test/web/streamer.mjs after installing tools/browser's pinned playwright-core.
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const { chromium } = createRequire(new URL("../../tools/browser/package.json", import.meta.url))("playwright-core");
const bundle = await Bun.build({
  entrypoints: [new URL("../../web/src/streamer.ts", import.meta.url).pathname],
  target: "browser",
  plugins: [{ name: "catalog", setup(build) {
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
  const page = await browser.newPage();
  await page.setContent('<title>sam@example.org</title><p>alex<strong>@example</strong>.org</p><pre>Bearer <span>fixtureOnly</span></pre><textarea placeholder="sam@example.org">sam@example.org</textarea><a href="/files/get?path=%2Fhome%2Fsam" title="sam@example.org">sam@example.org</a><div class="bp-device-code"><code>ABCD-0123</code></div><div class="bp-term-host"><div>terminal</div></div>');
  await page.addStyleTag({ path: new URL("../../web/src/shell.css", import.meta.url).pathname });
  const result = await page.evaluate(async source => {
    const { Masker, StreamerDom, emptyIds } = await import(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
    const dom = new StreamerDom(document.body, () => dom.setMasker(null));
    const field = document.querySelector("textarea");
    field.focus();
    field.setSelectionRange(2, 6);
    const link = document.querySelector("a");
    const before = link.outerHTML;
    dom.setMasker(new Masker(emptyIds()));
    // The rendered xterm rows can split a secret across ANSI colour spans
    // and soft wraps, then replace a single span on the next frame.
    const terminal = document.createElement("div");
    terminal.className = "bp-term-host";
    terminal.bpWrappedRow = i => i === 1;
    terminal.innerHTML = '<div class="xterm"><div class="xterm-rows"><div><span>echo&nbsp;Bearer&nbsp;</span><span style="color:red">fixture</span></div><div><span>Only</span></div><div><span>KiCad 10.99.0.1</span></div></div></div>';
    document.body.appendChild(terminal);
    await new Promise(requestAnimationFrame);
    const grid = terminal.querySelector(".xterm-rows");
    const first = grid.textContent;
    const ansi = grid.querySelector("span[style]");
    ansi.firstChild.data = "updated";
    await new Promise(requestAnimationFrame);
    const live = first === "echo\u00a0Bearer\u00a0" + "•".repeat(11) + "KiCad 10.99.0.1"
      && grid.textContent === first && ansi.style.color === "red"
      && getComputedStyle(grid).visibility === "visible";
    const late = document.createElement("img");
    late.alt = "sam@example.org";
    document.body.append(late);
    await new Promise(requestAnimationFrame);
    const masked = live && ![late.alt, document.title, link.outerHTML, field.placeholder].join().includes("sam")
      && !/alex|fixtureOnly/.test(document.body.innerText)
      && link.getAttribute("href") === "#" && !document.body.innerText.includes("ABCD")
      && getComputedStyle(document.querySelector(".bp-term-host div")).visibility === "hidden"
      && getComputedStyle(field).webkitTextSecurity === "disc";
    const selection = [field.value, field.selectionStart, field.selectionEnd];
    document.querySelector(".bp-streamer-pill").click();
    return { masked, selection, restored: grid.textContent.includes("updatedOnly") && before === link.outerHTML && late.alt === document.title && field.placeholder === field.value };
  }, await bundle.outputs[0].text());
  assert.deepEqual(result, { masked: true, selection: ["sam@example.org", 2, 6], restored: true });
  console.log("Streamer DOM: passed masking, selection, dynamic insert and restoration");
} finally {
  await browser.close();
}
