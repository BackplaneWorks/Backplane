// Swarm board view (swarm.ts) lives in its own lazy chunk (/assets/swarm.js),
// prefetched quietly once the page is idle so cold start stays lean while swarm presses feel instant.
import type { SwarmRoom, SwarmView, SwarmViewCallbacks, parseSwarmBoard } from "./swarm";
import { t } from "./i18n";
import { assetUrl } from "./asset-url";

export interface SwarmChunkModule {
  SwarmView: typeof SwarmView;
  parseSwarmBoard: typeof parseSwarmBoard;
}

export type SwarmChunkLoader = (attempt: number) => Promise<SwarmChunkModule>;

export interface LazySwarmCallbacks extends Omit<SwarmViewCallbacks, "onLoad"> {
  onLoadRaw: (room: string, since?: string) => Promise<unknown>;
  onLoaded?: (room: string) => void;
  getHubState?: () => string;
  onHubState?: (fn: (state: string) => void) => void;
}

let attempts = 0;
let loaded: Promise<SwarmChunkModule> | null = null;

/** Each try has a name of its own (the part after # is not sent): a browser may keep a failed import and answer it from memory. */
const fetchChunk: SwarmChunkLoader = (attempt) =>
  import(/* @vite-ignore */ assetUrl("swarm.js", attempt ? String(attempt) : ""));

function loadSwarmChunk(load: SwarmChunkLoader): Promise<SwarmChunkModule> {
  if (!loaded) {
    const p = load(attempts++);
    loaded = p;
    p.catch(() => { if (loaded === p) loaded = null; });
  }
  return loaded;
}

export class LazySwarmView {
  private view: SwarmView | null = null;
  private pendingRoom: string | null = null;
  private state: "" | "loading" | "failed" = "";
  private mismatch = false;
  private loading = false;
  private placeholderEl: HTMLElement | null = null;
  private wanted = false;

  constructor(
    private container: HTMLElement,
    private cb: LazySwarmCallbacks,
    private load: SwarmChunkLoader = fetchChunk,
  ) {
    this.cb.onHubState?.((s) => {
      if (this.state !== "failed" && s === "connected" && this.wanted) this.prefetch();
      if (this.state !== "failed" || this.mismatch) return;
      if (s === "connected" && this.pendingRoom) void this.start(true);
      else this.drawPlaceholder();
    });
  }

  private mustReload(): boolean {
    const connected = !this.cb.getHubState || this.cb.getHubState() === "connected";
    return this.mismatch || (connected && (typeof navigator === "undefined" || navigator.onLine !== false));
  }

  private hidePlaceholder(): void {
    if (this.placeholderEl) {
      this.placeholderEl.remove();
      this.placeholderEl = null;
    }
    this.state = "";
  }

  private drawPlaceholder(): void {
    if (!this.state) return;
    const box = this.placeholderEl ?? document.createElement("section");
    box.className = "bp-swarm bp-viewer-placeholder";
    box.setAttribute("data-testid", `swarm-chunk-${this.state}`);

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

    box.replaceChildren(msg);
    if (!this.placeholderEl) {
      this.placeholderEl = box;
      this.container.append(box);
    }
  }

  private async start(interactive: boolean): Promise<void> {
    if (this.view) {
      const room = this.pendingRoom;
      this.pendingRoom = null;
      this.hidePlaceholder();
      if (room) this.view.open(room);
      return;
    }
    if (interactive) {
      this.state = "loading";
      this.drawPlaceholder();
    }
    if (this.loading) return;
    this.loading = true;
    try {
      const mod = await loadSwarmChunk(this.load);
      this.loading = false;
      this.hidePlaceholder();
      const { onLoadRaw, onLoaded, getHubState: _g, onHubState: _o, ...rest } = this.cb;
      const view = new mod.SwarmView(this.container, {
        ...rest,
        onLoad: async (room, since) => {
          const res = await onLoadRaw(room, since);
          const data = mod.parseSwarmBoard(res);
          onLoaded?.(room);
          return data;
        },
      });
      this.view = view;
      const room = this.pendingRoom;
      this.pendingRoom = null;
      if (room) view.open(room);
    } catch (e) {
      this.loading = false;
      this.mismatch = e instanceof SyntaxError;
      if (this.pendingRoom) {
        this.state = "failed";
        this.drawPlaceholder();
      }
    }
  }

  /** Fetch the chunk quietly in the background once the page is idle. */
  public prefetch(): void {
    this.wanted = true;
    if (this.view || this.loading || this.mismatch) return;
    void this.start(false);
  }

  public open(roomId: string): void {
    if (this.view) {
      this.pendingRoom = null;
      this.hidePlaceholder();
      this.view.open(roomId);
      return;
    }
    this.pendingRoom = roomId;
    void this.start(true);
  }

  public hide(): void {
    this.pendingRoom = null;
    this.hidePlaceholder();
    this.view?.hide();
  }

  public currentRoom(): SwarmRoom | null {
    return this.view?.currentRoom() ?? null;
  }

  public refresh(quiet = false): Promise<void> {
    if (!this.view) return Promise.resolve();
    return this.view.refresh(quiet);
  }

  public connected(): void {
    this.view?.connected();
  }

  public removePost(room: string, id: string): void {
    this.view?.removePost(room, id);
  }
}
