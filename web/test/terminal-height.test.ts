import { expect, test } from "bun:test";

// The terminal's pane fills the room it has (`.bp-pane`: absolute, inset 0). Any other position lets it grow to its rows, and in a low window the prompt is out of sight.
test("nothing takes the terminal's pane out of its frame", async () => {
  const css = await Bun.file(new URL("../src/viewers/responsive.css", import.meta.url)).text();
  const places = [...css.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g)]
    .filter(([, names]) => names.split(",").some((n) => /^\.bp-(term-)?pane$/.test(n.trim())))
    .flatMap(([, , body]) => body.match(/position:\s*[a-z]+/g) ?? []);
  expect(places).toEqual(["position: absolute"]);
});
