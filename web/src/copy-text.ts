import { t } from "./i18n";

/** Puts `text` on the clipboard. When the browser refuses (no permission, or a page without https), that is said over the page and the promise
 *  is rejected, so that no button says "Copied". */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch (e) {
    const note = document.createElement("div");
    note.className = "bp-editor-notice is-error bp-copy-refused";
    note.setAttribute("role", "alert");
    note.textContent = t("gpui.f.note.notcopied", "Not copied");
    document.querySelector(".bp-copy-refused")?.remove();
    // an open dialog covers the page and everything in it
    (Array.from(document.querySelectorAll("dialog[open]")).pop() ?? document.body).append(note);
    setTimeout(() => note.remove(), 3500);
    throw e;
  }
}
