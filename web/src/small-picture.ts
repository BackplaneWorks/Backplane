import { quickestAnswer } from "./ws";

/** The longest a thread's picture is drawn, in CSS pixels (shell.css `.bp-reply-img`). */
const BOX = 420;
/** The longest sides the hub makes a copy for (files/blobsmall.rs). It may answer with the original, as an older hub always does. */
const SIDES = [640, 960, 1440];

/** iPhone and iPad (Safari there says it is a Mac): a long press opens the browser's own menu without telling the page, so what it
 *  saves is what is drawn, and that has to be the original. */
const appleTouch = (): boolean => /iPhone|iPad|iPod/.test(navigator.userAgent) || (/Mac/.test(navigator.platform) && navigator.maxTouchPoints > 1);

/** A hub that answers within this (ms) is on this machine or on a quick network beside it: the original is there before a copy is made. */
const NEAR = 10;

/** The address of a copy large enough for the box on this screen; anything but a plain blob address stays as it is. */
export function smallPictureUrl(url: string, ratio = window.devicePixelRatio || 1, answer = quickestAnswer): string {
  const side = SIDES.find((s) => s >= BOX * ratio);
  return side && !appleTouch() && answer >= NEAR && /^\/blob\/[0-9a-f]{64}$/.test(url) ? `${url}?side=${side}` : url;
}

const originals = new WeakMap<HTMLImageElement, string>();

/** What is copied, saved or dragged out of a thread: the original, not the copy that is drawn. */
export const originalPictureUrl = (img: HTMLImageElement): string => originals.get(img) ?? img.src;

/** Draws `url` in a thread at the size of its box. */
export function showSmallPicture(img: HTMLImageElement, url: string): void {
  const small = smallPictureUrl(url);
  img.src = small;
  if (small === url) return;
  originals.set(img, url);
  // the browser's own menu (save, copy, open) and the file in a drag are the picture as it stands then; the drawn copy stays until the original is there
  const whole = () => { img.src = url; };
  for (const kind of ["mousedown", "contextmenu"]) img.addEventListener(kind, whole, { once: true });
  img.addEventListener("dragstart", (e) => {
    const data = e.dataTransfer;
    if (!data) return;
    const name = (img.alt.split(/[\\/]/).pop() || "image").replace(/:/g, "-");
    const type = /\.jpe?g$/i.test(name) ? "image/jpeg" : /\.webp$/i.test(name) ? "image/webp" : "image/png";
    // each browser has filled in forms of its own (address, text, HTML), with the drawn copy's address while the original is still on its way
    try {
      for (const kind of [...data.types]) {
        const text = data.getData(kind);
        if (text.includes(small)) data.setData(kind, text.replaceAll(small, url));
      }
    } catch {
      // Firefox promises a file and lets no page change it: no drag this time, rather than the copy
      e.preventDefault();
      return;
    }
    data.setData("DownloadURL", `${type}:${name}:${new URL(url, window.location.href).href}`);
  });
}
