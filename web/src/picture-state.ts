// What stands in a picture's place while it is not there: a calm card for one that is still being made, a dim line for one that is not found.
import { t } from "./i18n";

export type PictureState = "waiting" | "gone" | "ready";

/** The hub's answer for a picture whose file is not finished (docs/message-images.md): asked for again while it shows. */
export class PicturePending extends Error {}

export function fileName(path: string): string {
  const p = path.replace(/\\/g, "/").replace(/\/+$/, "");
  return p.slice(p.lastIndexOf("/") + 1) || path;
}

/** Shows `state` in the place of `img`; "ready" takes the card away. */
export function pictureState(img: HTMLImageElement, state: PictureState): void {
  const box = img.parentElement;
  if (!box) return;
  const next = img.nextElementSibling;
  const old = next?.classList.contains("bp-image-wait") ? next as HTMLElement : null;
  img.classList.toggle("bp-hidden", state !== "ready");
  // a browser never loads a lazy picture that is not laid out, so the one behind the card would never come
  if (state !== "ready") img.loading = "eager";
  if (state === "ready") { old?.remove(); return; }
  const name = fileName(img.alt);
  const card = old ?? document.createElement("div");
  card.className = `bp-image-wait is-${state}`;
  card.setAttribute("role", "status");
  card.setAttribute("data-testid", `image-${state}`);
  card.title = img.alt;
  const word = document.createElement("span");
  word.textContent = state === "waiting" ? t("image.pending", "Rendering image…") : t("image.missing", "Image not found: {name}", { name });
  card.replaceChildren(word);
  if (state === "waiting") {
    const file = document.createElement("span");
    file.className = "bp-image-wait-name";
    file.textContent = name;
    card.appendChild(file);
  }
  if (!old) box.insertBefore(card, img.nextSibling);
}
