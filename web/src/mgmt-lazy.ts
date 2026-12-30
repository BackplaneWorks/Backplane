// Management strip and Plan floorplanner canvas (mgmt.ts, mgmt-model.ts, plan-canvas.ts) live in their own
// lazy chunk (/assets/mgmt.js), prefetched after the first picture is up and idle so projects with mgmt
// data or tab presses wait for nothing while keeping cold start lean.
import type { MgmtCallbacks, MgmtStrip } from "./mgmt";
import { t } from "./i18n";
import { assetUrl } from "./asset-url";

export interface MgmtChunkModule {
  MgmtStrip: typeof MgmtStrip;
}

export type MgmtChunkLoader = (attempt: number) => Promise<MgmtChunkModule>;

let attempts = 0;
let loaded: Promise<MgmtChunkModule> | null = null;

/** Each try has a name of its own (the part after # is not sent): a browser may keep a failed import and answer it from memory. */
const fetchChunk: MgmtChunkLoader = (attempt) =>
  import(/* @vite-ignore */ assetUrl("mgmt.js", attempt ? String(attempt) : ""));

function loadMgmtChunk(load: MgmtChunkLoader): Promise<MgmtChunkModule> {
  if (!loaded) {
    const p = load(attempts++);
    loaded = p;
    p.catch(() => { if (loaded === p) loaded = null; });
  }
  return loaded;
}

export class LazyMgmtStrip {
  private strip: MgmtStrip | null = null;
  private lastProject: string | null = null;
  private queuedInfo: Record<string, unknown> = {};
  private hasQueuedInfo = false;
  private pendingTab: string | null = null;
  private state: "" | "loading" | "failed" = "";
  private mismatch = false;
  private loading = false;
  private placeholderEl: HTMLElement | null = null;
  /** The page is up: from now on a project without its strip fetches the chunk (again, when a try failed). */
  private wanted = false;

  constructor(
    private panelParent: HTMLElement,
    private stripParent: HTMLElement,
    private cb: MgmtCallbacks,
    private load: MgmtChunkLoader = fetchChunk,
  ) {
    this.cb.hub.onState((s) => {
      if (this.state !== "failed" && s === "connected" && this.wanted && this.lastProject) this.prefetch();
      if (this.state !== "failed" || this.mismatch) return;
      if (s === "connected" && this.pendingTab) void this.start(true);
      else this.drawPlaceholder();
    });
  }

  private mustReload(): boolean {
    return this.mismatch || (this.cb.hub.getState() === "connected" && (typeof navigator === "undefined" || navigator.onLine !== false));
  }

  private hidePlaceholder(): void {
    const wasOpen = this.state !== "";
    if (this.placeholderEl) {
      this.placeholderEl.remove();
      this.placeholderEl = null;
    }
    this.state = "";
    if (wasOpen) this.cb.onOpenChange?.(false);
  }

  private drawPlaceholder(): void {
    if (!this.state) return;
    const box = this.placeholderEl ?? document.createElement("div");
    box.className = "bp-viewer-placeholder";
    box.setAttribute("data-testid", `mgmt-chunk-${this.state}`);

    const bar = document.createElement("div");
    bar.className = "bp-viewer-bar";
    const close = document.createElement("button");
    close.type = "button";
    close.className = "icon";
    close.textContent = "×";
    close.setAttribute("aria-label", t("common.close", "Close"));
    close.addEventListener("click", () => this.closePanel());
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

    box.replaceChildren(bar, msg);
    if (!this.placeholderEl) {
      this.placeholderEl = box;
      this.panelParent.append(box);
      this.cb.onOpenChange?.(true);
    }
  }

  private async start(interactive: boolean): Promise<void> {
    if (this.strip) {
      const tab = this.pendingTab;
      this.pendingTab = null;
      this.hidePlaceholder();
      if (tab) this.strip.openTab(tab);
      return;
    }
    if (interactive) {
      this.state = "loading";
      this.drawPlaceholder();
    }
    if (this.loading) return;
    this.loading = true;
    try {
      const mod = await loadMgmtChunk(this.load);
      this.loading = false;
      this.hidePlaceholder();
      const strip = new mod.MgmtStrip(this.panelParent, this.stripParent, this.cb);
      this.strip = strip;
      if (this.hasQueuedInfo) {
        const merged = this.queuedInfo;
        this.queuedInfo = {};
        this.hasQueuedInfo = false;
        strip.handleInfo(merged);
      }
      const proj = this.lastProject;
      if (proj) void strip.watchProject(proj);
      const tab = this.pendingTab;
      this.pendingTab = null;
      if (tab) strip.openTab(tab);
    } catch (e) {
      this.loading = false;
      this.mismatch = e instanceof SyntaxError;
      if (this.pendingTab) {
        this.state = "failed";
        this.drawPlaceholder();
      }
    }
  }

  /** Fetch the chunk quietly in the background once the page is idle. */
  public prefetch(): void {
    this.wanted = true;
    if (this.strip || this.loading || this.mismatch) return;
    if (typeof navigator !== "undefined" && navigator.onLine === false) return;
    void this.start(false);
  }

  public isOpen(): boolean {
    return this.state !== "" || Boolean(this.strip?.isOpen());
  }

  public clear(): void {
    this.lastProject = null;
    this.pendingTab = null;
    this.queuedInfo = {};
    this.hasQueuedInfo = false;
    this.hidePlaceholder();
    this.strip?.clear();
  }

  public async watchProject(path: string): Promise<void> {
    this.lastProject = path;
    if (this.strip) await this.strip.watchProject(path);
    else if (this.wanted) this.prefetch();
  }

  public handleInfo(info: Record<string, unknown>): void {
    if (this.strip) {
      this.strip.handleInfo(info);
      return;
    }
    let relevant = false;
    for (const [key, raw] of Object.entries(info)) {
      if (!key.startsWith("mgmt.") && !key.startsWith("kicad.checks.")) continue;
      this.queuedInfo[key] = raw;
      this.hasQueuedInfo = true;
      relevant = true;
    }
    if (relevant) this.prefetch();
  }

  public getTabs(): ReturnType<MgmtStrip["getTabs"]> {
    return this.strip ? this.strip.getTabs() : [];
  }

  public openTab(id: string): void {
    if (this.strip) {
      this.strip.openTab(id);
      return;
    }
    this.pendingTab = id;
    void this.start(true);
  }

  public closePanel(): void {
    this.pendingTab = null;
    this.hidePlaceholder();
    this.strip?.closePanel();
  }
}
