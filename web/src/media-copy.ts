import { t } from "./i18n";

const formats: Record<string, string> = {
  mp4: "video/mp4", webm: "video/webm", mov: "video/quicktime", mp3: "audio/mpeg",
  wav: "audio/wav", ogg: "audio/ogg", m4a: "audio/mp4", pdf: "application/pdf",
};

export function clipboardType(name: string, image: boolean): string {
  const ext = name.split(".").pop()?.toLowerCase() || "";
  if (image || /^(png|jpe?g|webp|gif|bmp|svg|avif)$/.test(ext)) return "image/png";
  return Object.hasOwn(formats, ext) ? formats[ext]! : "";
}

async function payload(from: string | Blob | Promise<string>, mime: string): Promise<Blob> {
  const src = await from;
  if (!src) throw new Error("Missing media");
  // Studio already has the full PNG. Keep its color profile and alpha intact.
  if (src instanceof Blob) return src.type === mime ? src : src.slice(0, undefined, mime);
  if (mime !== "image/png") {
    const response = await fetch(src);
    if (!response.ok) throw new Error("Download failed");
    return (await response.blob()).slice(0, undefined, mime);
  }
  const img = new Image();
  img.src = src;
  await img.decode();
  const canvas = document.createElement("canvas");
  canvas.width = img.naturalWidth;
  canvas.height = img.naturalHeight;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Image unavailable");
  ctx.drawImage(img, 0, 0);
  return new Promise((resolve, reject) => canvas.toBlob(b => b ? resolve(b) : reject(), mime));
}

// Start write in the click itself. Safari checks user activation before the image has decoded.
export async function copyMedia(src: string | Blob | Promise<string>, mime: string): Promise<"copied" | "unsupported" | "failed"> {
  try {
    if (!mime || !navigator.clipboard?.write || typeof ClipboardItem === "undefined" ||
        !(ClipboardItem.supports?.(mime) ?? (mime === "image/png"))) return "unsupported";
    const data = payload(src, mime);
    void data.catch(() => {}); // A denied write can reject before it consumes the payload.
    await navigator.clipboard.write([new ClipboardItem({ [mime]: data })]);
    return "copied";
  } catch { return "failed"; }
}

export function mediaCopyButton(cls: string, src: () => string | Blob | Promise<string>, name: string, image = false, icon?: SVGSVGElement): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = cls;
  const reset = () => {
    const label = image ? t("image.copy", "Copy image") : t("common.copy", "Copy");
    button.disabled = false;
    button.title = label;
    button.setAttribute("aria-label", label);
    button.replaceChildren(icon || t("common.copy", "Copy"));
  };
  reset();
  button.addEventListener("click", async e => {
    e.stopPropagation();
    button.disabled = true;
    const result = await copyMedia(src(), clipboardType(name, image));
    const message = result === "copied" ? t("web.clone.copied", "Copied") :
      result === "unsupported" ? t("web.media.copy.unsupported", "This browser cannot copy this file type.") :
      t("gpui.f.note.notcopied", "Not copied");
    button.title = message;
    button.setAttribute("aria-label", message);
    const status = document.createElement("span");
    status.className = "bp-media-copy-status";
    status.setAttribute("role", "status");
    status.textContent = message;
    if (button.parentElement?.classList.contains("bp-mp-files")) button.parentElement.after(status);
    else button.after(status);
    setTimeout(() => { status.remove(); reset(); }, result === "copied" ? 1500 : 3000);
  });
  return button;
}
