// bun web/test/media-copy.mjs after installing tools/browser dependencies and building web
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["media-copy", "viewers/media-player", "viewers/sexcrandr"].map(name => resolve(root, "web/src/" + name + ".ts")),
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
  const page = await browser.newPage({ permissions: ["clipboard-read", "clipboard-write"], viewport: { width: 520, height: 640 } });
  const errors = [];
  page.on("pageerror", err => errors.push(err.message));
  await page.route("https://example.test/**", route => route.fulfill({ contentType: "text/html", body: "<main></main>" }));
  await page.goto("https://example.test/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async ([helper, player]) => {
    const load = js => import(URL.createObjectURL(new Blob([js], { type: "text/javascript" })));
    const { mediaCopyButton } = await load(helper);
    const { mountMediaPlayer } = await load(player);
    const main = document.querySelector("main");
    for (const kind of ["video", "audio"]) {
      const title = kind === "video" ? "clip.mp4" : "track.mp3";
      main.append(mountMediaPlayer({ kind, src: "data:,", title, compact: true, downloadUrl: "/file", onExpand() {} }).el);
    }
    const tools = document.createElement("div");
    tools.className = "bp-image-toolbar";
    const save = document.createElement("button");
    save.textContent = "Save";
    const canvas = document.createElement("canvas");
    canvas.width = 20; canvas.height = 12;
    tools.append(save, mediaCopyButton("image-copy", () => canvas.toDataURL(), "picture.png", true));
    main.append(tools);
  }, await Promise.all(built.outputs.map(f => f.text())));
  assert.equal(await page.locator(".bp-mp-dl + .bp-mp-copy").count(), 2);
  await page.click(".image-copy");
  await page.getByText("Copied", { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(async () => (await navigator.clipboard.read())[0].types), ["image/png"]);
  await page.locator(".bp-mp-copy").first().click();
  await page.getByText("This browser cannot copy this file type.").waitFor();
  for (const width of [480, 320, 240]) {
    for (const size of [100, 160]) {
      await page.evaluate(([width, size]) => {
        document.querySelector("main").style.width = width + "px";
        for (const el of document.querySelectorAll("button,.bp-mp-time,.bp-media-copy-status")) el.style.fontSize = 12 * size / 100 + "px";
      }, [width, size]);
      for (const bar of await page.locator(".bp-mp-bar,.bp-image-toolbar").all()) {
        assert.ok(await bar.evaluate(el => el.scrollWidth <= el.clientWidth + 1 && [...el.querySelectorAll("button,a")].every(b => {
          const r = b.getBoundingClientRect(), outer = el.getBoundingClientRect();
          return r.left >= outer.left - 1 && r.right <= outer.right + 1 && r.bottom <= outer.bottom + 1 && b.scrollHeight <= b.clientHeight + 1;
        })), "toolbar overflow at " + width + "px and " + size + "%");
      }
      if (process.env.SHOTS && width === 320) await page.locator("main").screenshot({ path: process.env.SHOTS + "/" + size + ".png" });
    }
  }
  // A Studio refresh replaces the blob URL. Removing a board retires both actions.
  await page.evaluate(async js => {
    const { studio } = await import(URL.createObjectURL(new Blob([js], { type: "text/javascript" })));
    const canvas = document.createElement("canvas");
    canvas.width = 240; canvas.height = 100;
    const ctx = canvas.getContext("2d");
    ctx.fillStyle = "#087952";
    ctx.fillRect(10, 10, 200, 80);
    const png = await new Promise(resolve => canvas.toBlob(resolve));
    window.fetch = async () => new Response(png.slice(0, undefined, "application/octet-stream"));
    // Copy should use Save's blob even without a canvas encoder.
    HTMLCanvasElement.prototype.toBlob = () => { throw Error("unexpected re-encode"); };
    window.boardPresent = true;
    const hub = { rpc: async (_, { action }) => {
      // A renderer without the live camera: the pane shows stills.
      if (action === "live") return { phase: "unavailable" };
      if (action === "status") return { phase: "ready" };
      if (action === "revision") return { phase: window.boardPresent ? "same" : "board" };
      return { phase: "done", job: "preview", revision: "one", blob: "/blob/render" };
    } };
    const main = document.querySelector("main");
    main.replaceChildren();
    main.style.cssText = "position:relative;width:240px;height:480px";
    studio(main, hub, "thread", "demo.kicad_pcb").start(() => {});
  }, await built.outputs[2].text());
  const studioCopy = page.locator(".bp-studio a + button");
  await studioCopy.waitFor();
  await page.evaluate(() => {
    for (const el of document.querySelectorAll(".bp-studio .bp-v-btn")) el.style.fontSize = "19px";
  });
  if (process.env.SHOTS) await page.locator("main").screenshot({ path: process.env.SHOTS + "/studio.png" });
  await studioCopy.click();
  await page.getByText("Copied", { exact: true }).waitFor();
  assert.ok(await page.locator(".bp-solid-bar").evaluate(bar => bar.scrollWidth <= bar.clientWidth + 1));
  assert.deepEqual(await page.evaluate(async () => {
    const [clip] = await navigator.clipboard.read();
    const bitmap = await createImageBitmap(await clip.getType("image/png"));
    const ctx = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
    ctx.drawImage(bitmap, 0, 0);
    return [clip.types, bitmap.width, bitmap.height, ...ctx.getImageData(11, 11, 1, 1).data, ctx.getImageData(0, 0, 1, 1).data[3]];
  }), [["image/png"], 240, 100, 8, 121, 82, 255, 0]);
  for (const width of [160, 240, 320, 480]) {
    await page.evaluate(w => { document.querySelector("main").style.width = w + "px"; }, width);
    assert.ok(await page.locator(".bp-solid-bar").evaluate(bar => bar.scrollWidth <= bar.clientWidth + 1));
  }
  await page.evaluate(() => { navigator.clipboard.write = async () => { throw Error("denied"); }; });
  await studioCopy.click();
  await page.getByText("Not copied", { exact: true }).waitFor();
  await page.evaluate(() => { window.boardPresent = false; });
  await studioCopy.waitFor({ state: "hidden", timeout: 4000 });
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
