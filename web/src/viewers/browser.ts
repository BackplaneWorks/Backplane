// Hub Browser pane for the Backplane web client (phone parity: mobile/ios/Backplane/DataViewer.swift).
// Displays GET /bots/<thread>/screen.jpg (same-origin cookie, cache: "no-store"), refetched on
// `{"t":"shot","bot":<thread>,"n":N}` pushes, and drives the page via the hub's `browser` RPC.

import type { ViewerHostApi } from "../app";
import type { PaneHandle } from "./panes";
import {
  BROWSER_KEY_BUTTONS,
  mapClickToPageCoords,
  mapKeyToBrowserOp,
  normalizeBrowserUrl,
  parseBrowserTabs,
  SerialQueue,
  type BrowserTabItem,
  type BrowserToolbarCommand,
} from "./browser-input";

export function mountBrowserPane(
  stage: HTMLElement,
  api: ViewerHostApi,
  threadId: string
): PaneHandle {
  let alive = true;
  let driving = false;
  let hasFrame = false;
  let objectUrl = "";
  let fetching = false;
  let fetchAgain = false;
  let lastShotN = -1;
  let abortCtrl: AbortController | null = null;
  const queue = new SerialQueue();

  const root = document.createElement("div");
  root.className = "bp-pane bp-browser-pane";
  root.setAttribute("data-testid", "pane-browser");

  // Tab strip (synced from hub `browser.tabs.<thread>` info frames)
  const tabStrip = document.createElement("div");
  tabStrip.className = "bp-browser-tabs";
  tabStrip.setAttribute("data-testid", "browser-tabs");
  tabStrip.hidden = true;

  // Top navigation + takeover toolbar
  const navBar = document.createElement("div");
  navBar.className = "bp-pane-bar bp-browser-nav";

  function mkBtn(label: string, testId: string, title?: string): HTMLButtonElement {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "bp-v-btn";
    b.textContent = label;
    b.setAttribute("data-testid", testId);
    if (title) b.title = title;
    return b;
  }

  const backBtn = mkBtn("←", "browser-back", "Back");
  const fwdBtn = mkBtn("→", "browser-forward", "Forward");
  const reloadBtn = mkBtn("↻", "browser-reload", "Reload");

  const urlForm = document.createElement("form");
  urlForm.className = "bp-browser-url-form";
  const urlInput = document.createElement("input");
  urlInput.type = "text";
  urlInput.className = "bp-browser-input";
  urlInput.placeholder = "https://…";
  urlInput.autocomplete = "off";
  urlInput.spellcheck = false;
  urlInput.setAttribute("data-testid", "browser-url");
  const goBtn = mkBtn("Go", "browser-go", "Navigate");
  goBtn.type = "submit";
  urlForm.append(urlInput, goBtn);

  const driveBtn = mkBtn("Take over", "browser-takeover");
  driveBtn.classList.add("is-primary");

  navBar.append(backBtn, fwdBtn, reloadBtn, urlForm, driveBtn);

  // Driving controls bar (key input + quick keys), shown only when driving
  const driveBar = document.createElement("div");
  driveBar.className = "bp-browser-drive-bar";
  driveBar.hidden = true;

  const keysRow = document.createElement("div");
  keysRow.className = "bp-browser-keys-row";
  const keysInput = document.createElement("input");
  keysInput.type = "text";
  keysInput.className = "bp-browser-input";
  keysInput.placeholder = "Type text or press Enter/Tab/Arrows…";
  keysInput.autocomplete = "off";
  keysInput.spellcheck = false;
  keysInput.setAttribute("data-testid", "browser-keys");
  const sendTextBtn = mkBtn("Send", "browser-type-send");
  keysRow.append(keysInput, sendTextBtn);

  const quickRow = document.createElement("div");
  quickRow.className = "bp-browser-quick-keys";
  for (const [label, keyName] of BROWSER_KEY_BUTTONS) {
    const kb = mkBtn(label, `browser-key-${keyName}`);
    kb.addEventListener("click", () => runOp("press", { key: keyName }));
    quickRow.append(kb);
  }
  driveBar.append(keysRow, quickRow);

  // Error bar
  const errEl = document.createElement("div");
  errEl.className = "bp-browser-err";
  errEl.setAttribute("data-testid", "browser-error");
  errEl.hidden = true;

  // Download banner (synced from hub `browser.download` frames)
  const dlEl = document.createElement("div");
  dlEl.className = "bp-browser-download";
  dlEl.setAttribute("data-testid", "browser-download");
  dlEl.hidden = true;

  // Screen stage (focusable for direct keyboard & clipboard paste)
  const frameWrap = document.createElement("div");
  frameWrap.className = "bp-browser-stage";
  frameWrap.tabIndex = 0;
  frameWrap.setAttribute("data-testid", "browser-stage");

  const img = document.createElement("img");
  img.className = "bp-browser-img";
  img.alt = "Hub browser screen";
  img.draggable = false;
  img.hidden = true;
  img.setAttribute("data-testid", "browser-frame");

  const emptyWrap = document.createElement("div");
  emptyWrap.className = "bp-pane-empty";
  emptyWrap.setAttribute("data-testid", "browser-empty");
  const emptyText = document.createElement("div");
  emptyText.textContent = "Loading browser screen…";
  const retryBtn = mkBtn("Retry", "browser-retry", "Reload browser screen");
  retryBtn.hidden = true;
  emptyWrap.append(emptyText, retryBtn);

  frameWrap.append(img, emptyWrap);

  // Driving hint footer
  const hintEl = document.createElement("div");
  hintEl.className = "bp-browser-hint";
  hintEl.textContent =
    "You have the page: click, scroll, type or paste directly on the screen. Hand it back when done.";
  hintEl.hidden = true;

  root.append(tabStrip, navBar, driveBar, errEl, dlEl, frameWrap, hintEl);
  stage.replaceChildren(root);

  let currentTabs: BrowserTabItem[] = [];

  function renderTabs(tabs: BrowserTabItem[], activeUrl: string): void {
    currentTabs = tabs;
    if (activeUrl && document.activeElement !== urlInput) {
      urlInput.value = activeUrl;
    }
    tabStrip.replaceChildren();
    if (tabs.length === 0) {
      tabStrip.hidden = true;
      return;
    }
    tabStrip.hidden = false;
    for (const t of tabs) {
      const el = document.createElement("div");
      el.className = `bp-browser-tab${t.active ? " is-active" : ""}`;
      el.setAttribute("data-testid", `browser-tab-${t.id}`);
      el.title = t.url || t.title;
      const label = document.createElement("span");
      label.className = "bp-browser-tab-title";
      label.textContent = t.title || t.url || "New Tab";
      el.append(label);
      tabStrip.append(el);
    }
  }

  function setError(msg: string): void {
    errEl.textContent = msg;
    errEl.hidden = !msg;
  }

  function syncDrivingUi(): void {
    driveBar.hidden = !driving;
    hintEl.hidden = !driving;
    driveBtn.textContent = driving ? "Hand back" : "Take over";
    driveBtn.setAttribute("data-testid", driving ? "browser-handback" : "browser-takeover");
    driveBtn.classList.toggle("is-on", driving);
    img.classList.toggle("is-driving", driving);
  }

  function runOp(op: string, extra: Record<string, unknown> = {}, onOk?: () => void): void {
    void queue.enqueue(async () => {
      if (!alive) return;
      setError("");
      try {
        await api.hub.rpc("browser", { thread: threadId, op, ...extra });
        if (!alive) return;
        onOk?.();
        // Renew the hub's 2500 ms screencast lease on interaction (zero idle polling when stationary).
        void loadFrame();
      } catch (err) {
        if (!alive) return;
        setError(err instanceof Error ? err.message : String(err));
      }
    });
  }

  function sendToolbar(command: BrowserToolbarCommand): void {
    runOp("toolbar", { command }, () => {
      driving = true;
      syncDrivingUi();
    });
  }

  backBtn.addEventListener("click", () => sendToolbar("back"));
  fwdBtn.addEventListener("click", () => sendToolbar("forward"));
  reloadBtn.addEventListener("click", () => sendToolbar("reload"));

  urlForm.addEventListener("submit", (e) => {
    e.preventDefault();
    const url = normalizeBrowserUrl(urlInput.value);
    if (!url) return;
    urlInput.value = url;
    if (!driving) {
      runOp("takeover", {}, () => {
        driving = true;
        syncDrivingUi();
      });
    }
    runOp("navigate", { url }, () => {
      driving = true;
      syncDrivingUi();
    });
  });

  driveBtn.addEventListener("click", () => {
    if (driving) {
      runOp("handback", {}, () => {
        driving = false;
        syncDrivingUi();
      });
    } else {
      runOp("takeover", {}, () => {
        driving = true;
        syncDrivingUi();
        keysInput.focus();
      });
    }
  });

  function flushTypedText(): void {
    const text = keysInput.value;
    if (!text) return;
    keysInput.value = "";
    runOp("type", { text });
  }

  sendTextBtn.addEventListener("click", flushTypedText);
  keysInput.addEventListener("keydown", (e) => {
    if (!driving) return;
    if (e.key === "Enter") {
      e.preventDefault();
      if (keysInput.value) {
        flushTypedText();
      }
      runOp("press", { key: "Enter" });
      return;
    }
    if (
      e.key === "Tab" ||
      e.key === "Escape" ||
      e.key === "ArrowUp" ||
      e.key === "ArrowDown" ||
      e.key === "ArrowLeft" ||
      e.key === "ArrowRight" ||
      (e.key === "Backspace" && keysInput.value === "")
    ) {
      e.preventDefault();
      runOp("press", { key: e.key });
    }
  });

  img.addEventListener("click", (e) => {
    frameWrap.focus();
    if (!driving || !hasFrame) return;
    const rect = img.getBoundingClientRect();
    const coords = mapClickToPageCoords(e.clientX, e.clientY, {
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
      naturalWidth: img.naturalWidth,
      naturalHeight: img.naturalHeight,
    });
    if (!coords) return;
    runOp("click", coords);
  });

  frameWrap.addEventListener("keydown", (e) => {
    if (!driving || !hasFrame) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "v") {
      // Allow browser paste event to fire so we can send clipboard text via `type`.
      return;
    }
    const mapped = mapKeyToBrowserOp(e);
    if (!mapped) return;
    e.preventDefault();
    runOp(mapped.op, mapped.op === "type" ? { text: mapped.text } : { key: mapped.key });
  });

  frameWrap.addEventListener("paste", (e) => {
    if (!driving || !hasFrame) return;
    const text = e.clipboardData?.getData("text/plain") ?? "";
    if (!text) return;
    e.preventDefault();
    runOp("type", { text });
  });

  retryBtn.addEventListener("click", () => {
    retryBtn.hidden = true;
    emptyText.textContent = "Loading browser screen…";
    void loadFrame();
  });

  img.addEventListener(
    "wheel",
    (e) => {
      if (!driving || !hasFrame) return;
      e.preventDefault();
      const dx = Math.round(e.deltaX);
      const dy = Math.round(e.deltaY);
      if (dx === 0 && dy === 0) return;
      runOp("scroll", { dx, dy });
    },
    { passive: false }
  );

  async function loadFrame(): Promise<void> {
    if (!alive) return;
    if (fetching) {
      fetchAgain = true;
      return;
    }
    fetching = true;
    try {
      do {
        fetchAgain = false;
        abortCtrl = new AbortController();
        const res = await fetch(`/bots/${encodeURIComponent(threadId)}/screen.jpg`, {
          credentials: "same-origin",
          cache: "no-store",
          signal: abortCtrl.signal,
        });
        if (!alive) return;
        if (res.ok) {
          const blob = await res.blob();
          if (!alive) return;
          const nextUrl = URL.createObjectURL(blob);
          const prev = objectUrl;
          objectUrl = nextUrl;
          img.src = nextUrl;
          img.hidden = false;
          emptyWrap.hidden = true;
          retryBtn.hidden = true;
          hasFrame = true;
          setError("");
          if (prev) URL.revokeObjectURL(prev);
        } else if (!hasFrame) {
          img.hidden = true;
          emptyWrap.hidden = false;
          retryBtn.hidden = false;
          emptyText.textContent = "No browser page yet. An agent opens one when it needs the web.";
        }
      } while (alive && fetchAgain);
    } catch {
      if (!alive) return;
      if (!hasFrame) {
        img.hidden = true;
        emptyWrap.hidden = false;
        retryBtn.hidden = false;
        emptyText.textContent = "Browser screen unavailable. Check hub connection and retry.";
      } else {
        setError("Hub connection interrupted — waiting to reconnect…");
      }
    } finally {
      abortCtrl = null;
      fetching = false;
    }
  }

  const tabsKey = `browser.tabs.${threadId}`;
  const driveKey = `drive.${threadId}`;

  const unsub = api.hub.onFrame((f) => {
    if (!alive) return;
    if (f.t === "shot" && f.bot === threadId) {
      if (typeof f.n === "number") {
        if (f.n === lastShotN) return;
        lastShotN = f.n;
      }
      void loadFrame();
      return;
    }
    if (f.t === "info" && f.info && typeof f.info === "object") {
      const info = f.info as Record<string, unknown>;
      if (typeof info[tabsKey] === "string") {
        const parsed = parseBrowserTabs(info[tabsKey] as string);
        renderTabs(parsed.tabs, parsed.url);
      }
      if (typeof info[driveKey] === "string") {
        const nextDriving = (info[driveKey] as string).length > 0;
        if (nextDriving !== driving) {
          driving = nextDriving;
          syncDrivingUi();
        }
      }
      return;
    }
    if (f.t === "browser.download" && f.bot === threadId) {
      const name = typeof f.name === "string" ? f.name : "download";
      const err = typeof f.error === "string" ? f.error : "";
      const id = typeof f.id === "string" ? f.id : "";
      dlEl.replaceChildren();
      if (err || !id) {
        dlEl.textContent = `Download failed (${name}): ${err || "no file"}`;
      } else {
        const a = document.createElement("a");
        a.href = `/browser-download?id=${encodeURIComponent(id)}`;
        a.download = name;
        a.textContent = `Download ready: ${name}`;
        dlEl.append(a);
      }
      dlEl.hidden = false;
      return;
    }
    if (f.t === "hello") {
      // Reconnected to hub: refresh current frame without requiring manual reload.
      lastShotN = -1;
      void loadFrame();
    }
  });

  const onVisible = (): void => {
    if (!document.hidden && alive) {
      void loadFrame();
    }
  };
  document.addEventListener("visibilitychange", onVisible);

  // Silence unused warning when no tabs have arrived yet.
  void currentTabs;

  void loadFrame();

  return {
    destroy() {
      alive = false;
      unsub();
      document.removeEventListener("visibilitychange", onVisible);
      abortCtrl?.abort();
      if (objectUrl) {
        URL.revokeObjectURL(objectUrl);
        objectUrl = "";
      }
    },
  };
}
