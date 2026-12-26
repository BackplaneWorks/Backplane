import { expect, test } from "bun:test";
import { Pictures } from "../src/picture-again";
import { ImageUrlCache } from "../src/snapshot-cache";
import { originalPicture, showSmallPicture, smallPictureUrl } from "../src/small-picture";

const blob = "/blob/" + "a1".repeat(32);

test("the copy is large enough for the box on this screen", () => {
  expect([1, 1.5, 2, 2.25, 3].map((r) => smallPictureUrl(blob, r))).toEqual([640, 640, 960, 960, 1440].map((s) => `${blob}?side=${s}`));
  expect(smallPictureUrl(blob, 4)).toBe(blob);
});

test("a hub that answers at once sends the original", () => {
  expect([0.5, 9.9, 10, 50, Infinity].map((ms) => smallPictureUrl(blob, 1, ms))).toEqual([blob, blob, ...Array(3).fill(blob + "?side=640")]);
});

test("only a plain blob address is asked for small", () => {
  for (const url of ["data:image/png;base64,AAAA", "blob:https://x/1", "/s/abc", blob + "?x=1", blob + "0", "https://x" + blob]) expect(smallPictureUrl(url, 1)).toBe(url);
});

test("an iPhone and an iPad draw the original, since their menu saves what is drawn", () => {
  const mine = Object.getOwnPropertyDescriptor(globalThis, "navigator")!;
  const as = (userAgent: string, platform: string, maxTouchPoints: number) => {
    Object.defineProperty(globalThis, "navigator", { value: { userAgent, platform, maxTouchPoints }, configurable: true });
    return smallPictureUrl(blob, 2);
  };
  try {
    expect(as("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)", "iPhone", 5)).toBe(blob);
    expect(as("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", "MacIntel", 5)).toBe(blob);
    expect(as("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", "MacIntel", 0)).toBe(blob + "?side=960");
    expect(as("Mozilla/5.0 (Linux; Android 15)", "Linux armv81", 5)).toBe(blob + "?side=960");
  } finally { Object.defineProperty(globalThis, "navigator", mine); }
});

test("the menu, a drag and the copy button get the original", async () => {
  (globalThis as any).window ??= {};
  const saved = { ...(({ devicePixelRatio, location }) => ({ devicePixelRatio, location }))(window as any) };
  Object.assign(window, { devicePixelRatio: 1, location: { href: "https://hub.test/" } });
  const img = Object.assign(new EventTarget(), { src: "", alt: "/work/photo.JPG" }) as unknown as HTMLImageElement;
  showSmallPicture(img, blob, async () => blob);
  expect(img.src).toBe(blob + "?side=640");
  expect(await originalPicture(img)).toBe(blob);
  const drawn = `https://hub.test${blob}?side=640`, whole = `https://hub.test${blob}`;
  const got: Record<string, string> = {
    "text/uri-list": drawn, "text/html": `<img src="${drawn}" alt="x">`, "text/x-moz-url": `${drawn}\nphoto.JPG`, "text/plain": "x", Files: "",
  };
  const dataTransfer = { types: Object.keys(got), getData: (k: string) => got[k], setData: (k: string, v: string) => { got[k] = v; } };
  img.dispatchEvent(Object.assign(new Event("dragstart"), { dataTransfer }));
  expect(got).toEqual({
    "text/uri-list": whole, "text/html": `<img src="${whole}" alt="x">`, "text/x-moz-url": `${whole}\nphoto.JPG`, "text/plain": "x", Files: "",
    DownloadURL: `image/jpeg:photo.JPG:${whole}`,
  });
  // Firefox's promised file cannot be changed: no drag while it is the copy, a drag once it is the original
  const promise = "application/x-moz-file-promise-url";
  for (const [address, begins] of [[drawn, false], [whole, true]] as const) {
    const firefox = { types: [promise], getData: () => address, setData: (k: string) => { if (k === promise) throw new Error("not allowed"); } };
    expect(img.dispatchEvent(Object.assign(new Event("dragstart", { cancelable: true }), { dataTransfer: firefox }))).toBe(begins);
  }
  img.dispatchEvent(new Event("contextmenu"));
  expect(img.src).toBe(blob);
  Object.assign(window, saved);
});

test("an original that does not come is tried once more with a new address, then the copy stays in the box until the next press", async () => {
  (globalThis as any).window ??= {};
  const saved = (window as any).devicePixelRatio;
  (window as any).devicePixelRatio = 1;
  const set: string[] = [];
  const img = Object.assign(new EventTarget(), { alt: "a.png" }) as unknown as HTMLImageElement;
  Object.defineProperty(img, "src", { get: () => set.at(-1) ?? "", set: (v: string) => { set.push(v); } });
  const small = blob + "?side=640";
  const happens = async (...kinds: string[]) => { for (const k of kinds) { img.dispatchEvent(new Event(k)); await new Promise((r) => setTimeout(r, 0)); } };
  let asks = 0;
  showSmallPicture(img, blob, async () => { asks++; return blob; });
  await happens("load", "mousedown", "contextmenu", "error", "error", "error");
  expect([asks, set]).toEqual([1, [small, blob, small, blob, small]]);
  await happens("mousedown", "load", "mousedown");
  expect([asks, set.slice(5)]).toEqual([1, [blob]]);
  (window as any).devicePixelRatio = saved;
});

test("the copy button asks for the address again once after a new connection", async () => {
  (globalThis as any).window ??= {};
  const saved = (window as any).devicePixelRatio;
  (window as any).devicePixelRatio = 1;
  const img = Object.assign(new EventTarget(), { alt: "a.png", src: "" }) as unknown as HTMLImageElement;
  const pictures = new Pictures(new ImageUrlCache(), showSmallPicture);
  let asks = 0;
  pictures.connected();
  pictures.show(img, "k", async () => { if (++asks === 3) throw new Error("Not connected to hub"); return blob; });
  await new Promise((r) => setTimeout(r, 0));
  img.dispatchEvent(new Event("load"));
  expect([await originalPicture(img), asks]).toEqual([blob, 1]);
  pictures.connected();
  expect([asks, await originalPicture(img), await originalPicture(img), asks]).toEqual([1, blob, blob, 2]);
  pictures.connected();
  expect(await originalPicture(img)).toBe(blob);
  (window as any).devicePixelRatio = saved;
});

test("a copy whose download failed is asked for again on the next connection, small, and the element keeps one set of listeners", async () => {
  (globalThis as any).window ??= {};
  const saved = (window as any).devicePixelRatio;
  (window as any).devicePixelRatio = 1;
  const set: string[] = [];
  let listeners = 0, asks = 0;
  const img = Object.assign(new EventTarget(), { alt: "a.png" }) as unknown as HTMLImageElement;
  const listen = img.addEventListener.bind(img);
  img.addEventListener = ((...a: Parameters<typeof listen>) => { listeners++; listen(...a); }) as typeof listen;
  Object.defineProperty(img, "src", { get: () => set.at(-1) ?? "", set: (v: string) => { set.push(v); } });
  const pictures = new Pictures(new ImageUrlCache(), showSmallPicture);
  const settle = () => new Promise((r) => setTimeout(r, 0));
  pictures.connected();
  pictures.show(img, "k", async () => { asks++; return blob; });
  await settle();
  const before = listeners, small = blob + "?side=640";
  img.dispatchEvent(new Event("error")); await settle();
  expect([asks, set]).toEqual([1, [small]]);
  pictures.connected(); await settle();
  img.dispatchEvent(new Event("load"));
  pictures.connected(); await settle();
  expect([asks, set, listeners]).toEqual([2, [small, small], before]);
  (window as any).devicePixelRatio = saved;
});
