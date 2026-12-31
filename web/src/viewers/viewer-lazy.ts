// The viewer pane (viewer-pane.ts and all it draws: board, schematic, 3D, Files, Diff, Review, Browser) is a chunk of its own,
// /assets/viewer-pane.js, fetched when a pane first opens: a page on which none is opened never downloads it.
// `mountViewerPane` answers at once; what is asked of the pane before its code is here is kept and done when it is.
import type { RailHas, ViewerHostApi, ViewerMountFn } from "../app";
import { t } from "../i18n";
import { assetUrl } from "../asset-url";

type Mount = (container: HTMLElement, api: ViewerHostApi) => Required<ReturnType<ViewerMountFn>>;
type Load = (attempt: number) => Promise<{ mountViewerPane: Mount }>;
type CssLoad = (attempt: number) => Promise<void>;
type TermMod = { mountTerminalPane?: (s: HTMLElement, a: ViewerHostApi, t: string, l: boolean) => { setTheme(light: boolean): void; destroy(): void } };
type TermLoad = (attempt: number) => Promise<TermMod>;

let attempts = 0;
let loaded: Promise<Mount> | null = null;
/** Each try has a name of its own (the part after # is not sent): a browser may keep a failed import and answer it from memory. */
const fetchChunk: Load = (attempt) => import(/* @vite-ignore */ assetUrl("viewer-pane.js", attempt ? String(attempt) : ""));

let cssAttempts = 0;
let cssLoaded: Promise<void> | null = null;
const fetchPaneCss: CssLoad = (attempt) => {
  if (typeof document === "undefined" || !document.head || typeof document.getElementById !== "function") {
    return Promise.resolve();
  }
  if (document.getElementById("bp-viewer-pane-css")) return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const link = document.createElement("link");
    link.id = "bp-viewer-pane-css";
    link.rel = "stylesheet";
    link.href = assetUrl("viewer-pane.css", attempt ? String(attempt) : "");
    link.onload = () => resolve();
    link.onerror = () => {
      link.remove();
      reject(new TypeError("viewer-pane.css failed to load"));
    };
    document.head.appendChild(link);
  });
};

let termAttempts = 0;
let termLoaded: Promise<TermMod> | null = null;
const fetchTermChunk: TermLoad = (attempt) => import(/* @vite-ignore */ assetUrl("terminal.js", attempt ? String(attempt) : ""));

export function loadTerminalChunk(load: TermLoad = fetchTermChunk): Promise<TermMod> {
  if (!termLoaded) {
    const p = load(termAttempts++);
    termLoaded = p;
    p.catch(() => { if (termLoaded === p) termLoaded = null; });
  }
  return termLoaded;
}

function loadJs(load: Load): Promise<Mount> {
  if (!loaded) {
    const p = load(attempts++).then((m) => m.mountViewerPane);
    loaded = p;
    p.catch(() => { if (loaded === p) loaded = null; });
  }
  return loaded;
}

function loadCss(cssLoad: CssLoad): Promise<void> {
  if (!cssLoaded) {
    const p = cssLoad(cssAttempts++);
    cssLoaded = p;
    p.catch(() => { if (cssLoaded === p) cssLoaded = null; });
  }
  return cssLoaded;
}

function loadPane(load: Load, cssLoad: CssLoad = fetchPaneCss): Promise<Mount> {
  return Promise.all([loadJs(load), loadCss(cssLoad)]).then(([mount]) => mount);
}

export interface ViewerNetInfo {
  saveData?: boolean;
  effectiveType?: string;
}

export function shouldPrefetchViewer(conn?: ViewerNetInfo | null): boolean {
  const c = conn !== undefined
    ? conn
    : (typeof navigator !== "undefined" ? (navigator as Navigator & { connection?: ViewerNetInfo }).connection : undefined);
  if (!c) return true;
  if (c.saveData) return false;
  if (c.effectiveType === "2g" || c.effectiveType === "slow-2g") return false;
  return true;
}

export function prefetchViewerPane(load: Load = fetchChunk, conn?: ViewerNetInfo | null, cssLoad: CssLoad = fetchPaneCss): void {
  if ((loaded && cssLoaded) || !shouldPrefetchViewer(conn)) return;
  void loadPane(load, cssLoad).catch(() => {});
}

export class ViewerPrefetchGate {
  private baseDone = false;
  private threadDrawn = false;
  private scheduled = false;
  constructor(private readonly schedule: (run: () => void) => void, private readonly prefetch: () => void) {}
  markBasePrefetched(): void { this.baseDone = true; this.maybeRun(); }
  markFirstThreadDrawn(): void { this.threadDrawn = true; this.maybeRun(); }
  private maybeRun(): void {
    if (this.scheduled || !this.baseDone || !this.threadDrawn) return;
    this.scheduled = true;
    this.schedule(this.prefetch);
  }
}

/** `ready` runs once the pane's own elements are in `container`. `load`, `termLoad`, and `cssLoad` are the tests'. */
export function mountViewerPane(
  container: HTMLElement,
  api: ViewerHostApi,
  ready?: () => void,
  load: Load = fetchChunk,
  termLoad: TermLoad = fetchTermChunk,
  cssLoad: CssLoad = fetchPaneCss,
): ReturnType<Mount> {
  let pane: ReturnType<Mount> | null = null;
  let waiting: Parameters<ReturnType<Mount>["open"]> | null = null;
  let has: RailHas | null = null;
  let state: "" | "loading" | "failed" = "";
  /** The chunk came but does not fit this page (it wants a name app.js does not give): the hub was updated since the page was loaded. */
  let mismatch = false;
  /** Asking again can't help, or did not although the hub answers: only a fresh page can. */
  const mustReload = (): boolean => mismatch || (api.hub.getState() === "connected" && navigator.onLine !== false);

  function draw(): void {
    const box = document.createElement("div");
    box.className = "bp-viewer-placeholder";
    box.setAttribute("data-testid", `viewer-pane-${state}`);
    if (!api.hideClose) {
      const bar = document.createElement("div");
      bar.className = "bp-viewer-bar";
      const close = document.createElement("button");
      close.type = "button";
      close.className = "icon";
      close.textContent = "×";
      close.setAttribute("aria-label", t("common.close", "Close"));
      close.addEventListener("click", () => api.closeViewer());
      bar.append(document.createElement("span"), close);
      box.append(bar);
    }
    const msg = document.createElement("div");
    msg.className = "bp-dim bp-viewer-msg";
    msg.setAttribute("role", "status");
    const reload = state === "failed" && mustReload();
    msg.textContent = state === "loading" ? t("viewer.loading", "Loading…")
      : reload ? t("viewer.reload.page", "This part of the page did not load. Reload the page to use it.")
      : t("gpui.acct.the.hub.is.not.reachable", "The hub is not reachable. Try again.");
    box.append(msg);
    if (state === "failed") {
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "bp-v-btn is-primary";
      retry.textContent = reload ? t("common.reload", "Reload") : t("tools.retry", "Retry");
      retry.addEventListener("click", () => { if (reload && mustReload()) location.reload(); else start(); }); // offline meanwhile: a reload would lose the page
      msg.append(document.createElement("br"), retry);
    }
    container.replaceChildren(box);
  }

  function start(): void {
    if (pane || state === "loading") return;
    state = "loading";
    draw();
    loadPane(load, cssLoad).then((mount) => {
      state = "";
      pane = mount(container, api);
      ready?.();
      if (!waiting) return; // closed meanwhile
      pane.open(...waiting);
      pane.refreshHeader();
      if (has) pane.reconcileHas(has);
    }, (e) => {
      state = "failed";
      mismatch = e instanceof SyntaxError;
      draw();
    });
  }

  // the connection is back: asked again without a press; it is lost: said so
  api.hub.onState((s) => {
    if (state !== "failed" || mismatch) return;
    if (s === "connected" && waiting) start(); else draw();
  });

  return {
    open(kind, threadId, target) {
      if (pane) { pane.open(kind, threadId, target); return; }
      waiting = [kind, threadId, target];
      has = null;
      if (kind === "terminal") void loadTerminalChunk(termLoad).catch(() => {});
      start();
    },
    close() {
      waiting = null;
      pane?.close();
    },
    reconcileHas(h) {
      if (pane) pane.reconcileHas(h); else has = h;
    },
    refreshHeader() { pane?.refreshHeader(); },
    page: () => pane?.page() ?? "",
  };
}
