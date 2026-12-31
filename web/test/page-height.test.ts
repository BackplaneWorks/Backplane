import { expect, test } from "bun:test";

// 100vh is the page without the phone browser's address bar: under the bar the bottom of the app is cut off. 100dvh is what can be seen; a browser that does not know it keeps the line before.
test("the app and the pairing page are as high as what can be seen", async () => {
  const src = await Bun.file(new URL("../src/shell.css", import.meta.url)).text();
  const built = await Bun.file(new URL("../dist/assets/style.css", import.meta.url)).text();
  for (const css of [src, built]) {
    for (const [name, prop] of [[".bp-app", "height"], [".bp-pair-shell", "min-height"]] as const) {
      const said = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
        .filter(([, names]) => names.replace(/\/\*[\s\S]*?\*\//g, "").trim() === name)
        .flatMap(([, , body]) => [...body.matchAll(/(?:^|[;\s])((?:min-|max-)?height):\s*(\d+d?vh)/g)].filter((m) => m[1] === prop).map((m) => m[2]));
      expect([name, ...said]).toEqual([name, "100vh", "100dvh"]);
    }
  }
});
