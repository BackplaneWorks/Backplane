import { expect, test } from "bun:test";
import { originalPictureUrl, showSmallPicture, smallPictureUrl } from "../src/small-picture";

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

test("the menu, a drag and the copy button get the original", () => {
  (globalThis as any).window ??= {};
  const saved = { ...(({ devicePixelRatio, location }) => ({ devicePixelRatio, location }))(window as any) };
  Object.assign(window, { devicePixelRatio: 1, location: { href: "https://hub.test/" } });
  const img = Object.assign(new EventTarget(), { src: "", alt: "/work/photo.JPG" }) as unknown as HTMLImageElement;
  showSmallPicture(img, blob);
  expect(img.src).toBe(blob + "?side=640");
  expect(originalPictureUrl(img)).toBe(blob);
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
