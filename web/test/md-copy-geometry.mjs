// bun web/test/md-copy-geometry.mjs (after installing tools/browser dependencies)
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/md.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "locale", namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const CATALOGS={en:{}}" }));
    },
  }],
});
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  await page.setContent('<div class="bp-entry-body"></div>');
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async (js) => {
    const { renderMarkdown } = await import(URL.createObjectURL(new Blob([js], { type: "text/javascript" })));
    document.querySelector(".bp-entry-body").append(renderMarkdown(
      "Above [a link](https://example.org) and some text.\n\nPress `Ctrl+R` after `git status` with `EPC2306` or `https://example.org` below.\n\n```sh\necho done\n```"
    ));
  }, await built.outputs[0].text());
  const buttons = page.locator(".bp-inline-copy, .bp-code-head button");
  assert.ok(await buttons.count() >= 6);
  for (const width of [160, 320, 760]) {
    await page.locator(".bp-entry-body").evaluate((el, w) => el.style.width = w + "px", width);
    for (const button of await buttons.all()) {
      const before = await button.boundingBox();
      await button.focus();
      await button.hover();
      assert.deepEqual(await button.boundingBox(), before);
      const covered = await button.evaluate(btn => {
        const b = btn.getBoundingClientRect();
        const walker = document.createTreeWalker(document.querySelector(".bp-entry-body"), NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        for (let node; (node = walker.nextNode());) {
          if (btn.contains(node)) continue;
          range.selectNodeContents(node);
          if ([...range.getClientRects()].some(r => b.left < r.right && r.left < b.right && b.top < r.bottom && r.top < b.bottom)) return node.data;
        }
        return null;
      });
      assert.equal(covered, null, `Button covers "${covered}" at ${width}px`);
    }
  }
} finally {
  await browser.close();
}
