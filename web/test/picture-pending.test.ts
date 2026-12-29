import { expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { Pictures, againIn } = await import("../src/picture-again");
const { PicturePending, pictureState } = await import("../src/picture-state");
const { ImageUrlCache } = await import("../src/snapshot-cache");

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
function picture(): any {
  const on: Record<string, () => void> = {};
  return { src: "", on, addEventListener: (k: string, f: () => void) => { on[k] = f; } };
}

test("the waits grow to half a minute", () => {
  expect([0, 1, 2, 5, 50].map(againIn)).toEqual([1000, 2000, 4000, 30_000, 30_000]);
});

test("a picture still being made is waited for and then shown; one that is gone says so", async () => {
  const said: string[] = [];
  let ready = false, asks = 0;
  const pics = new Pictures(new ImageUrlCache(), undefined, (_i, s) => said.push(s), () => true);
  const img = picture();
  pics.show(img, "e|/a.png", async () => { asks++; if (!ready) throw new PicturePending(); return "/blob/a.png"; });
  await wait(10);
  expect(said).toEqual(["waiting"]);
  ready = true;
  await wait(1100);
  expect([asks, img.src]).toEqual([2, "/blob/a.png"]);
  img.on.load();
  expect(said).toEqual(["waiting", "ready"]);

  const gone = picture();
  pics.show(gone, "e|/b.png", async () => "");
  await wait(10);
  expect(said.at(-1)).toBe("gone");
});

test("a picture out of view asks for nothing", async () => {
  let asks = 0;
  const pics = new Pictures(new ImageUrlCache(), undefined, undefined, () => false);
  pics.show(picture(), "e|/a.png", async () => { asks++; throw new PicturePending(); });
  await wait(1200);
  expect(asks).toBe(1);
  pics.clear();
});

test("a picture behind the card is not lazy: a browser would never load it", () => {
  const cls = { contains: () => false, toggle: () => {}, add: () => {} };
  (globalThis as any).document ??= {};
  const make = document.createElement;
  (document as any).createElement = () => ({ classList: cls, setAttribute() {}, replaceChildren() {}, appendChild() {} });
  const img: any = { alt: "/a.png", loading: "lazy", classList: cls, nextElementSibling: null, parentElement: { insertBefore() {} } };
  try { pictureState(img, "waiting"); } finally { (document as any).createElement = make; }
  expect(img.loading).toBe("eager");
});
