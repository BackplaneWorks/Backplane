// What every small lazy chunk needs: fetched once, asked for again after a failure, and a line that says what to do when it did not come.
import { assetUrl } from "./asset-url";
import { t } from "./i18n";

/** A loader of one chunk. Each try has a name of its own (the part after # is not sent): a browser may keep a failed import and answer it from memory. */
export function chunk<T>(name: string, load: (attempt: number) => Promise<T> = (n) => import(/* @vite-ignore */ assetUrl(name, n ? String(n) : ""))): () => Promise<T> {
  let attempts = 0;
  let kept: Promise<T> | null = null;
  return () => {
    if (!kept) {
      const p = load(attempts++);
      kept = p;
      p.catch(() => { if (kept === p) kept = null; });
    }
    return kept;
  };
}

/**
 * Says in `host` that a chunk did not come. `reload`: asking again cannot help (the chunk does not fit this page, because the hub was updated
 * since the page was loaded) or did not although the hub answers, so only a fresh page can. Else `retry` asks again.
 */
export function chunkFailed(host: HTMLElement, reload: boolean, retry: () => void): void {
  const msg = document.createElement("div");
  msg.className = "bp-dim bp-viewer-msg";
  msg.setAttribute("role", "status");
  msg.textContent = reload
    ? t("viewer.reload.page", "This part of the page did not load. Reload the page to use it.")
    : t("gpui.acct.the.hub.is.not.reachable", "The hub is not reachable. Try again.");
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "bp-v-btn is-primary";
  btn.textContent = reload ? t("common.reload", "Reload") : t("tools.retry", "Retry");
  btn.addEventListener("click", () => { if (reload) location.reload(); else retry(); });
  msg.append(document.createElement("br"), btn);
  host.replaceChildren(msg);
}
