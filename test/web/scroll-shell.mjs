// Run against bun test/phone/scroll-hub.ts 4892 --web
import { createRequire } from "node:module";
import assert from "node:assert/strict";
const { chromium } = process.env.PW ? await import(process.env.PW) : createRequire(new URL("../../tools/browser/package.json", import.meta.url))("playwright-core");
const browser = await chromium.launch({channel:"chrome",headless:true});
try {
  for (const width of [1100,390]) {
    const page = await browser.newPage({viewport:{width,height:850},hasTouch:width<500});
    page.on("pageerror",e=>console.log(e.message));
    await page.goto("http://127.0.0.1:4892/");
    await page.waitForTimeout(1200);
    const title = page.getByText("Power rail review",{exact:true}).first();
    if (await title.isVisible()) await title.click();
    await page.waitForTimeout(900);
    const shot = suffix => page.screenshot({path:process.argv[2]+width+suffix+".png"});
    await shot("-pinned");
    assert.equal(await page.getByTestId("to-latest-btn").isVisible(), false);
    if (width === 390) {
      for (const selector of [".bp-md-table-wrap", ".bp-code-block pre"]) {
        const target = page.locator(selector).last();
        await target.hover();
        await page.mouse.wheel(650,0);
        await page.waitForTimeout(250);
        const left = await target.evaluate(el=>el.scrollLeft);
        console.log(selector, left);
        assert.ok(left > 100);
      }
      await shot("-panned");
    }
    const timeline = page.locator(".bp-timeline-scroll");
    await timeline.evaluate(el => el.scrollTop -= 960, null, {timeout:2500});
    await page.waitForTimeout(350);
    await shot("-reading");
    const pill = await page.getByTestId("to-latest-btn").boundingBox();
    const composer = await page.locator(".bp-composer").boundingBox();
    assert.ok(pill && composer && pill.y+pill.height <= composer.y);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth),width);
    console.log(width,pill,composer);
    await page.close();
  }
} finally { await browser.close() }
