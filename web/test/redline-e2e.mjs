// Run with bun web/test/redline-e2e.mjs OUTPUT after installing tools/browser.
import { chromium } from "../../tools/browser/node_modules/playwright-core/index.mjs";
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
const out = process.argv[2];
await mkdir(out, { recursive: true });
const build = await Bun.build({
  entrypoints: ["web/src/viewers/plot2d.ts", "web/src/viewers/cbor.ts"],
  target: "browser",
});
const scripts = await Promise.all(build.outputs.map((x) => x.text()));
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  for (const kind of ["board", "sch"]) {
    const page = await browser.newPage({
      viewport: { width: 1152, height: 800 },
      deviceScaleFactor: 1.5,
    });
    await page.setContent('<main class="bp-v-stage"></main>');
    await page.addStyleTag({ path: "web/dist/assets/style.css" });
    await page.addStyleTag({
      content:
        "body{--panel:#191f28;--text:#e5e7eb;--bg:#10151c;--line:#374151}",
    });
    const bytes = Array.from(
      await Bun.file(
        "test/files/fixtures/plot/ecc83-" + kind + ".frame.cbor",
      ).bytes(),
    );
    await page.evaluate(
      async ({ bytes, scripts, kind }) => {
        const [plot, cbor] = await Promise.all(
          scripts.map(
            (src) =>
              import(
                URL.createObjectURL(
                  new Blob([src], { type: "text/javascript" }),
                )
              ),
          ),
        );
        const frame = cbor.decodePlot2DFrame(
          cbor.decodeCbor(new Uint8Array(bytes)),
          [],
        );
        const v = new plot.Plot2DViewer(document.querySelector("main"), {
          onMarkup: async (p) => {
            window.sent = p;
          },
        });
        v.setFrame(frame);
        v.setTheme(kind === "sch");
      },
      { bytes, scripts, kind },
    );
    const click = (name) =>
      page.getByRole("button", { name, exact: true }).click({ timeout: 2500 });
    await click("✎ Mark up");
    const canvas = page.locator("canvas");
    const at = async (x, y) => {
      if (kind === "sch") {
        x -= x < 0.44 ? 0.19 : 0.1;
        y -= 0.04;
      }
      const b = await canvas.boundingBox();
      await page.mouse.move(b.x + x * b.width, b.y + y * b.height, {
        steps: 8,
      });
    };
    const draw = async (tool, ...pts) => {
      await click(tool);
      for (const [i, p] of pts.entries()) {
        await at(...p);
        if (!i) await page.mouse.down();
      }
      await page.mouse.up();
    };
    if (kind === "sch") {
      await at(0.49, 0.42);
      await page.mouse.wheel(0, -265);
      await page.waitForTimeout(150);
    }
    await click("Medium");
    await draw("Arrow", [0.19, 0.18], [0.37, 0.36]);
    await click("Bold");
    await draw("Ellipse", [0.32, 0.3], [0.43, 0.44]);
    await draw("Pin", [0.32, 0.33]);
    await click("Mint");
    await page.getByLabel("Intent").selectOption("Placement");
    await click("Polygon");
    for (const p of [
      [0.53, 0.5],
      [0.68, 0.46],
      [0.72, 0.58],
      [0.66, 0.72],
      [0.54, 0.68],
    ]) {
      await at(...p);
      await page.mouse.down();
      await page.mouse.up();
    }
    await click("Finish polygon");
    await draw("Pin", [0.68, 0.5]);
    await click("Gold");
    await page.getByLabel("Intent").selectOption("Corridor");
    await draw(
      "Pen",
      [0.33, 0.74],
      [0.39, 0.68],
      [0.41, 0.6],
      [0.47, 0.55],
      [0.51, 0.55],
    );
    await click("Undo");
    await click("Redo");
    await page
      .getByLabel("Markup note")
      .fill(
        kind === "board"
          ? "1  Check GND clearance.   2  Keep the capacitors inside the mint boundary."
          : "1  Check the input stage.   2  Group the power components here.",
      );
    await page.screenshot({ path: out + "/" + kind + ".png" });
    if (kind === "board") {
      await click("6 marks · mm + PNG");
      await page.screenshot({ path: out + "/review.png" });
      const before = await page.evaluate(() => window.sent.marks[0].points[0]);
      await page
        .getByRole("button", { name: "Move", exact: true })
        .first()
        .click();
      await at(0.2, 0.2);
      await page.mouse.down();
      await at(0.25, 0.24);
      await page.mouse.up();
      await click("6 marks · mm + PNG");
      const moved = await page.evaluate(() => window.sent.marks[0].points[0]);
      assert.ok(moved[0] > before[0] && moved[1] > before[1]);
      await click("6 marks · mm + PNG");
      await click("Undo");
      await click("6 marks · mm + PNG");
      assert.deepEqual(
        await page.evaluate(() => window.sent.marks[0].points[0]),
        before,
      );
      await click("6 marks · mm + PNG");
      await page.setViewportSize({ width: 392, height: 812 });
      await page.waitForTimeout(200);
      await page.screenshot({ path: out + "/narrow.png" });
      await page.setViewportSize({ width: 1152, height: 800 });
      await page.waitForTimeout(200);
    }
    await click("Send to thread");
    const body = await page.evaluate(() => window.sent);
    assert.equal(body.marks.length, 6);
    assert.equal(body.marks[0].stroke_px, 4.5);
    assert.equal(body.marks[3].points.length, 5);
    await Bun.write(out + "/" + kind + ".json", JSON.stringify(body, null, 2));
    await page.close();
    console.log(kind, "pass");
  }
} finally {
  await browser.close();
}
