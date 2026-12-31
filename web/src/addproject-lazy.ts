// Add Project dialog (addproject.ts + clone-model.ts) lives in its own lazy chunk (/assets/addproject.js),
// prefetched quietly once the page is idle so cold start stays lean while New project opens immediately.
import { closeOutside } from "./backdrop";
import { trapDialog } from "./dom";
import type { AddProjectDialog, AddProjectHost, OpenOptions } from "./addproject";
import { t } from "./i18n";
import { assetUrl } from "./asset-url";
import type { DataPush } from "./ws";

export interface AddProjectChunkModule {
  AddProjectDialog: typeof AddProjectDialog;
}

export type AddProjectChunkLoader = (attempt: number) => Promise<AddProjectChunkModule>;

let attempts = 0;
let loaded: Promise<AddProjectChunkModule> | null = null;

/** Each try has a name of its own (the part after # is not sent): a browser may keep a failed import and answer it from memory. */
const fetchChunk: AddProjectChunkLoader = (attempt) =>
  import(/* @vite-ignore */ assetUrl("addproject.js", attempt ? String(attempt) : ""));

function loadAddProjectChunk(load: AddProjectChunkLoader): Promise<AddProjectChunkModule> {
  if (!loaded) {
    const p = load(attempts++);
    loaded = p;
    p.catch(() => { if (loaded === p) loaded = null; });
  }
  return loaded;
}

export class LazyAddProjectDialog {
  private dialog: AddProjectDialog | null = null;
  private pendingOpen: OpenOptions | null = null;
  private state: "" | "loading" | "failed" = "";
  private mismatch = false;
  private backdrop: HTMLElement | null = null;
  private releaseTrap: (() => void) | null = null;
  private loading = false;
  private wanted = false;

  constructor(
    private root: HTMLElement,
    private host: AddProjectHost,
    private load: AddProjectChunkLoader = fetchChunk,
  ) {
    this.host.hub.onState((s) => {
      if (this.state !== "failed" && s === "connected" && this.wanted) this.prefetch();
      if (this.state !== "failed" || this.mismatch) return;
      if (s === "connected" && this.pendingOpen) void this.start(true);
      else this.drawPlaceholder();
    });
  }

  private mustReload(): boolean {
    return this.mismatch || (this.host.hub.getState() === "connected" && (typeof navigator === "undefined" || navigator.onLine !== false));
  }

  private hidePlaceholder(): void {
    this.releaseTrap?.();
    this.releaseTrap = null;
    if (this.backdrop) {
      this.backdrop.remove();
      this.backdrop = null;
    }
    this.state = "";
  }

  private closePlaceholder(): void {
    this.pendingOpen = null;
    this.hidePlaceholder();
  }

  private drawPlaceholder(): void {
    if (!this.state) return;
    const backdrop = this.backdrop ?? document.createElement("div");
    backdrop.className = "bp-modal-backdrop";
    backdrop.setAttribute("data-testid", "addproject-modal");
    const panel = document.createElement("div");
    panel.className = "bp-modal bp-addproject-modal";
    panel.setAttribute("data-testid", `addproject-chunk-${this.state}`);

    const bar = document.createElement("div");
    bar.className = "bp-viewer-bar";
    const close = document.createElement("button");
    close.type = "button";
    close.className = "icon";
    close.textContent = "×";
    close.setAttribute("aria-label", t("common.close", "Close"));
    close.addEventListener("click", () => this.closePlaceholder());
    bar.append(document.createElement("span"), close);

    const msg = document.createElement("div");
    msg.className = "bp-dim bp-viewer-msg";
    msg.setAttribute("role", "status");
    const reload = this.state === "failed" && this.mustReload();
    msg.textContent = this.state === "loading"
      ? t("viewer.loading", "Loading…")
      : reload
        ? t("viewer.reload.page", "This part of the page did not load. Reload the page to use it.")
        : t("gpui.acct.the.hub.is.not.reachable", "The hub is not reachable. Try again.");
    if (this.state === "failed") {
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "bp-v-btn is-primary";
      retry.textContent = reload ? t("common.reload", "Reload") : t("tools.retry", "Retry");
      retry.addEventListener("click", () => {
        if (reload && this.mustReload()) location.reload();
        else void this.start(true);
      });
      msg.append(document.createElement("br"), retry);
    }

    panel.replaceChildren(bar, msg);
    backdrop.replaceChildren(panel);
    if (!this.backdrop) {
      closeOutside(backdrop, () => this.closePlaceholder());
      this.backdrop = backdrop;
      this.root.append(backdrop);
      this.releaseTrap = trapDialog(panel, { onEscape: () => this.closePlaceholder(), label: t("gpui.projects.new", "New project") });
    }
  }

  private async start(interactive: boolean): Promise<void> {
    if (this.dialog) {
      const opts = this.pendingOpen;
      this.pendingOpen = null;
      this.hidePlaceholder();
      if (opts) this.dialog.open(opts);
      return;
    }
    if (interactive) {
      this.state = "loading";
      this.drawPlaceholder();
    }
    if (this.loading) return;
    this.loading = true;
    try {
      const mod = await loadAddProjectChunk(this.load);
      this.loading = false;
      this.hidePlaceholder();
      const dialog = new mod.AddProjectDialog(this.root, this.host);
      this.dialog = dialog;
      const opts = this.pendingOpen;
      this.pendingOpen = null;
      if (opts) dialog.open(opts);
    } catch (e) {
      this.loading = false;
      this.mismatch = e instanceof SyntaxError;
      if (this.pendingOpen) {
        this.state = "failed";
        this.drawPlaceholder();
      }
    }
  }

  /** Fetch the chunk quietly in the background once the page is idle. */
  public prefetch(): void {
    this.wanted = true;
    if (this.dialog || this.loading || this.mismatch) return;
    void this.start(false);
  }

  public isOpen(): boolean {
    return Boolean(this.dialog?.isOpen() || this.backdrop);
  }

  public open(opts: OpenOptions = {}): void {
    if (this.dialog) {
      this.pendingOpen = null;
      this.hidePlaceholder();
      this.dialog.open(opts);
      return;
    }
    this.pendingOpen = opts;
    void this.start(true);
  }

  public escape(): void {
    if (this.dialog?.isOpen()) this.dialog.escape();
    else this.closePlaceholder();
  }

  public refreshLocale(): void {
    this.dialog?.refreshLocale();
    if (this.state) this.drawPlaceholder();
  }

  public reconcile(): void {
    this.dialog?.reconcile();
  }

  public handleFrame(p: DataPush): void {
    this.dialog?.handleFrame(p);
  }
}

/** Test hook: reset the module-level chunk cache between unit tests. */
export function resetAddProjectChunkCacheForTests(): void {
  loaded = null;
  attempts = 0;
}
