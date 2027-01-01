// Pictures of the three setup pages from the fixtures, in a headless Chrome: bun web/test/onboard-shots.mjs [out dir].
// Build web first (bun web/build.ts) and install tools/browser's dependencies.
import { createRequire } from "node:module";
import { mkdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import * as pages from "./onboard-fixtures.ts";

const root = resolve(import.meta.dir, "../..");
const out = resolve(process.argv[2] || "/tmp/onboard-shots");
mkdirSync(out, { recursive: true });
const { chromium } = createRequire(resolve(process.env.BP_BROWSER_TOOLS || resolve(root, "tools/browser"), "package.json"))("playwright-core");
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  for (const theme of ["dark", "light"]) for (const [w, h] of [[1280, 800], [390, 844]]) {
    const page = await browser.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: 2 });
    page.on("pageerror", (e) => console.error("page error:", e.message));
    await page.route("**/*", (r) => {
      const p = new URL(r.request().url()).pathname;
      if (p === "/") return r.fulfill({ contentType: "text/html", body: '<!DOCTYPE html><link rel="stylesheet" href="/assets/style.css"><div id="root" class="bp-app"></div><script type="module" src="/assets/app.js"></script>' });
      try {
        const type = p.endsWith(".js") ? "text/javascript" : p.endsWith(".css") ? "text/css" : p.endsWith(".svg") ? "image/svg+xml" : "application/octet-stream";
        return r.fulfill({ contentType: type, body: readFileSync(resolve(root, "web/dist", `.${p}`)) });
      } catch { return r.fulfill({ status: 404, body: "" }); }
    });
    await page.goto("http://127.0.0.1:39929/");
    await page.evaluate(async () => { window.drawSetup = (await import("/assets/onboard.js")).renderOnboardTour; });
    for (const [name, tour] of Object.entries(pages)) {
      const wide = await page.evaluate(([tour, light]) => {
        document.documentElement.classList.toggle("light", light);
        document.querySelector("#shot")?.remove();
        const host = document.createElement("div");
        host.id = "shot"; host.className = "bp-ob-backdrop"; host.style.zIndex = "99999";
        document.body.append(host);
        window.drawSetup(host, tour, { onAction() {}, onFieldChange() {} });
        const s = host.querySelector(".bp-ob-scroll");
        return { over: s.scrollWidth - s.clientWidth, tall: s.scrollHeight - s.clientHeight };
      }, [tour, theme === "light"]);
      const at = `${out}/web-${name}-${theme}-${w}`;
      await page.screenshot({ path: `${at}.png` });
      if (wide.over > 0) console.error(`${name} ${theme} ${w}: ${wide.over}px wider than the window`);
      if (wide.tall > 0) {
        await page.setViewportSize({ width: w, height: h + wide.tall });
        await page.screenshot({ path: `${at}-full.png` });
        await page.setViewportSize({ width: w, height: h });
      }
      console.log(at, wide.tall);
    }
    await page.close();
  }
} finally { await browser.close(); }
