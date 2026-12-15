// Hub Browser pane for the Backplane web client (phone parity: mobile/ios/Backplane/DataViewer.swift).
// Displays GET /bots/<thread>/screen.jpg (same-origin cookie, cache: "no-store"), refetched on
// `{"t":"shot","bot":<thread>,"n":N}` pushes, and drives the page via the hub's `browser` RPC.

import { t } from "../i18n";
import type { ViewerHostApi } from "../app";
import type { PaneHandle } from "./panes";
import {
  BROWSER_KEY_BUTTONS,
  browserAddress,
  browserTabsOpen,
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
  threadId: string,
  header?: HTMLElement
): PaneHandle {
  let alive = true;
  let driving = false;
  let offline = false;
  let lastHttpStatus = 0;
  let hasFrame = false;
  let objectUrl = "";
  let fetching = false;
  let fetchAgain = false;
  let lastShotN = -1;
  let abortCtrl: AbortController | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let resizeTimer: ReturnType<typeof setTimeout> | null = null;
  let lastViewport = { w: 0, h: 0, dpr: 0 };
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
  navBar.className = "bp-browser-nav";
  navBar.setAttribute("role", "group");
  navBar.setAttribute("aria-label", t("web.browser.navigation", "Browser navigation"));

  function mkBtn(label: string, testId: string, title?: string): HTMLButtonElement {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "bp-v-btn";
    b.textContent = label;
    b.setAttribute("data-testid", testId);
    if (title) {
      b.title = title;
      b.setAttribute("aria-label", title);
    }
    return b;
  }

  // Same line art as the desktop browser. A globe identifies the site,
  // without making claims about the remote browser's certificate state.
  function glyph(path: string): SVGSVGElement {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    const line = document.createElementNS(svg.namespaceURI, "path");
    line.setAttribute("d", path);
    svg.append(line);
    return svg;
  }
  const backBtn = mkBtn("", "browser-back", t("tour.back", "Back"));
  const fwdBtn = mkBtn("", "browser-forward", t("viewer.sch.forward", "Forward"));
  const reloadBtn = mkBtn("", "browser-reload", t("common.reload", "Reload"));
  backBtn.append(glyph("M15 6l-6 6 6 6"));
  fwdBtn.append(glyph("M9 6l6 6-6 6"));
  reloadBtn.append(glyph("M20 10a8 8 0 1 0 0 5M20 4v6h-6"));
  fwdBtn.classList.add("bp-browser-secondary");
  reloadBtn.classList.add("bp-browser-secondary");

  const urlForm = document.createElement("form");
  urlForm.className = "bp-browser-url-form";
  const urlInput = document.createElement("input");
  urlInput.type = "text";
  urlInput.className = "bp-browser-input";
  urlInput.placeholder = "https://…";
  urlInput.autocomplete = "off";
  urlInput.spellcheck = false;
  urlInput.setAttribute("data-testid", "browser-url");
  const goBtn = mkBtn(t("common.go", "Go"), "browser-go", t("web.browser.go", "Navigate"));
  goBtn.type = "submit";
  urlInput.setAttribute("aria-label", t("web.browser.address", "Page address"));
  const addressLabel = document.createElement("span");
  addressLabel.className = "bp-browser-address";
  addressLabel.setAttribute("aria-hidden", "true");
  const site = glyph("M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20");
  const hostLabel = document.createElement("b");
  hostLabel.dir = "ltr";
  const pathLabel = document.createElement("span");
  urlForm.append(urlInput, addressLabel, goBtn);
  let currentUrl = "";
  function showAddress(): void {
    urlInput.title = currentUrl;
    urlInput.value = currentUrl;
    const [host, path] = browserAddress(currentUrl);
    pathLabel.textContent = path;
    hostLabel.textContent = host;
    addressLabel.replaceChildren(hostLabel, pathLabel);
    if (currentUrl.startsWith("https://")) addressLabel.prepend(site);
    urlInput.scrollLeft = 0;
  }
  urlInput.addEventListener("focus", () => {
    urlInput.select();
  });
  urlInput.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      urlInput.blur();
    }
  });
  // Keep the draft intact while focus moves to the submit button.
  urlForm.addEventListener("focusout", (e) => {
    if (!urlForm.contains(e.relatedTarget as Node | null)) showAddress();
  });

  const driveBtn = mkBtn("", "browser-takeover");
  driveBtn.classList.add("bp-browser-control");
  const controlName = document.createElement("span");
  const controlAction = document.createElement("span");
  driveBtn.append(controlName, controlAction);
  const tabsBtn = mkBtn("", "browser-toggle-tabs", t("sidebar.tabs", "Tabs"));
  tabsBtn.append(glyph("M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5"));
  tabsBtn.hidden = true;
  const moreBtn = mkBtn("⋯", "browser-more", t("web.browser.more", "More browser controls"));
  const more = document.createElement("div");
  more.className = "bp-browser-more";
  more.hidden = true;
  function setMore(open: boolean): void {
    more.hidden = !open;
    moreBtn.setAttribute("aria-expanded", String(open));
  }
  setMore(false);
  moreBtn.addEventListener("click", () => {
    setMore(Boolean(more.hidden));
    if (!more.hidden) more.focus();
  });
  more.tabIndex = -1;
  function dismiss(e: Event): void {
    if (!more.hidden && e.target instanceof Node && !more.contains(e.target) && !moreBtn.contains(e.target)) setMore(false);
  }
  document.addEventListener("pointerdown", dismiss);
  document.addEventListener("focusin", dismiss);
  navBar.addEventListener("keydown", (e) => {
    if (!more.hidden && e.key === "Escape") {
      e.stopPropagation();
      setMore(false);
      moreBtn.focus();
    }
  });
  navBar.append(backBtn, fwdBtn, reloadBtn, urlForm, tabsBtn, driveBtn, moreBtn, more);
  // Use the existing viewer row, leaving the host thread, window controls
  // and their refresh lifecycle with the viewer. Standalone embeds own a row.
  if (header) {
    header.classList.add("bp-browser-header");
    header.insertBefore(navBar, header.firstElementChild?.nextSibling ?? null);
  } else {
    const row = document.createElement("div");
    row.className = "bp-vh bp-browser-header";
    row.append(navBar);
    root.append(row);
  }

  const foldedNav = document.createElement("div");
  foldedNav.className = "bp-browser-folded";
  // Number shortcuts only apply inside this open menu, never to page input.
  function menuRow(item: HTMLButtonElement, icon: Node, key: string): void {
    item.prepend(icon);
    const shortcut = document.createElement("kbd");
    shortcut.textContent = key;
    item.append(shortcut);
    item.setAttribute("aria-keyshortcuts", key);
  }
  more.addEventListener("keydown", (e) => {
    if (e.target === keysInput || e.ctrlKey || e.altKey || e.metaKey) return;
    for (const item of foldedNav.querySelectorAll<HTMLButtonElement>("button")) {
      if (item.getAttribute("aria-keyshortcuts") === e.key && item.offsetWidth) {
        e.preventDefault();
        e.stopPropagation();
        item.click();
      }
    }
  });
  const foldedButtons = [fwdBtn, reloadBtn].map((button, index) => {
    const item = mkBtn(button.title, button.dataset.testid + "-more");
    menuRow(item, button.firstElementChild!.cloneNode(true), String(index + 1));
    item.classList.add("bp-browser-secondary");
    item.addEventListener("click", () => {
      setMore(false);
      button.click();
      moreBtn.focus();
    });
    foldedNav.append(item);
    return item;
  });

  // Remote keyboard in More. Direct input stays on the frame.
  const driveBar = document.createElement("div");
  driveBar.className = "bp-browser-drive-bar";
  driveBar.hidden = true;

  const keysRow = document.createElement("div");
  keysRow.className = "bp-browser-keys-row";
  const keysInput = document.createElement("input");
  keysInput.type = "text";
  keysInput.className = "bp-browser-input";
  keysInput.placeholder = t("web.browser.type", "Type text or press Enter/Tab/Arrows…");
  keysInput.autocomplete = "off";
  keysInput.spellcheck = false;
  keysInput.setAttribute("data-testid", "browser-keys");
  keysInput.setAttribute("aria-label", t("web.browser.text", "Text to send to the page"));
  const sendTextBtn = mkBtn(t("composer.send", "Send"), "browser-type-send");
  keysRow.append(keysInput, sendTextBtn);

  const quickRow = document.createElement("div");
  quickRow.className = "bp-browser-quick-keys";
  const quickButtons: HTMLButtonElement[] = [];
  for (const [label, keyName] of BROWSER_KEY_BUTTONS) {
    const kb = mkBtn(label, `browser-key-${keyName}`, keyName);
    kb.addEventListener("click", () => runOp("press", { key: keyName }));
    quickButtons.push(kb);
    quickRow.append(kb);
  }
  const keyboardLabel = document.createElement("strong");
  keyboardLabel.textContent = t("web.browser.keyboard", "Send keys to page");
  driveBar.append(keyboardLabel, keysRow, quickRow);

  // Error bar
  const errEl = document.createElement("div");
  errEl.className = "bp-browser-err";
  errEl.setAttribute("data-testid", "browser-error");
  errEl.hidden = true;
  errEl.setAttribute("role", "status");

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
  img.alt = t("web.browser.frame", "Hub browser screen");
  img.draggable = false;
  img.hidden = true;
  img.setAttribute("data-testid", "browser-frame");

  const emptyWrap = document.createElement("div");
  emptyWrap.className = "bp-pane-empty";
  emptyWrap.setAttribute("data-testid", "browser-empty");
  const emptyText = document.createElement("div");
  emptyText.textContent = t("web.browser.loading", "Loading browser screen…");
  const retryBtn = mkBtn(t("tools.retry", "Retry"), "browser-retry", t("web.browser.retry", "Reload browser screen"));
  retryBtn.hidden = true;
  emptyWrap.append(emptyText, retryBtn);

  frameWrap.append(img, emptyWrap);


  const newTab = mkBtn(t("gpui.c.br.newtab", "New tab"), "browser-new-tab-more");
  newTab.addEventListener("click", () => {
    setMore(false);
    openTab();
  });
  newTab.hidden = !api.hub.hasFeature?.("browserTabs");
  menuRow(newTab, glyph("M12 5v14M5 12h14"), "3");
  foldedNav.append(newTab);
  more.append(foldedNav, driveBar);
  root.append(tabStrip, errEl, dlEl, frameWrap);
  stage.replaceChildren(root);

  let tabCount = 0;
  function setTabsOpen(open: boolean): void {
    tabStrip.hidden = !open;
    tabsBtn.setAttribute("aria-expanded", String(open));
  }
  tabsBtn.addEventListener("click", () => setTabsOpen(Boolean(tabStrip.hidden)));

  function renderTabs(tabs: BrowserTabItem[], activeUrl: string): void {
    currentUrl = activeUrl;
    if (!urlForm.contains(document.activeElement)) showAddress();
    tabsBtn.hidden = !tabs.length;
    newTab.hidden = !tabs.length && !api.hub.hasFeature?.("browserTabs");

    const title = tabs.find((tab) => tab.active)?.title;
    tabsBtn.title = title ? t("sidebar.tabs", "Tabs") + " · " + title : t("sidebar.tabs", "Tabs");
    tabsBtn.setAttribute("aria-label", t("sidebar.tabs", "Tabs") + " (" + tabs.length + ")");
    setTabsOpen(browserTabsOpen(tabCount, tabs.length, !tabStrip.hidden));
    tabCount = tabs.length;
    tabStrip.replaceChildren();
    if (!tabCount) return;
    for (const tab of tabs) {
      const el = document.createElement("div");
      el.className = `bp-browser-tab${tab.active ? " is-active" : ""}`;
      el.setAttribute("data-testid", `browser-tab-${tab.id}`);
      el.title = tab.url || tab.title;
      const selectBtn = document.createElement("button");
      selectBtn.type = "button";
      selectBtn.className = "bp-browser-tab-title";
      selectBtn.textContent = tab.title || tab.url || t("gpui.c.br.newtab", "New tab");
      selectBtn.setAttribute("aria-pressed", String(tab.active));
      selectBtn.disabled = offline;
      selectBtn.addEventListener("click", () => {
        if (!offline && tab.id) sendTab({ selectId: tab.id });
      });
      const closeBtn = document.createElement("button");
      closeBtn.type = "button";
      closeBtn.className = "bp-browser-tab-close";
      closeBtn.title = t("web.browser.close", "Close tab");
      closeBtn.setAttribute("aria-label", t("web.browser.close", "Close tab") + " · " + selectBtn.textContent);
      closeBtn.textContent = "×";
      closeBtn.disabled = offline;
      closeBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        if (!offline && tab.id) sendTab({ closeId: tab.id });
      });
      el.append(selectBtn, closeBtn);
      tabStrip.append(el);
    }
    const newBtn = document.createElement("button");
    newBtn.type = "button";
    newBtn.className = "bp-browser-tab-new";
    newBtn.setAttribute("data-testid", "browser-tab-new");
    newBtn.title = t("gpui.c.br.newtab", "New tab");
    newBtn.textContent = "+";
    newBtn.setAttribute("aria-label", t("gpui.c.br.newtab", "New tab"));
    newBtn.disabled = offline;
    newBtn.addEventListener("click", () => {
      if (!offline) openTab();
    });
    tabStrip.append(newBtn);
  }

  function setError(msg: string): void {
    errEl.textContent = msg;
    errEl.hidden = !msg;
  }

  function syncDrivingUi(): void {
    const canDrive = driving && !offline;
    driveBar.hidden = !canDrive;
    driveBtn.title = offline
      ? t("web.browser.paused", "Reconnecting to remote hub… Controls paused.")
      : driving
        ? t("web.browser.you", "You have control. Click, scroll, type or paste directly on the page.")
        : t("web.browser.agent", "Take over to interact with the page and send keys.");
    controlName.textContent = offline ? t("fleet.offline", "Offline") : driving ? t("secret.you", "You") : t("model.col.agent", "Agent");
    controlAction.textContent = offline ? "" : driving ? t("teach.handback", "Hand back") : t("teach.takeover", "Take over");
    driveBtn.setAttribute("aria-label", controlName.textContent + " · " + controlAction.textContent);
    driveBtn.setAttribute("data-testid", driving ? "browser-handback" : "browser-takeover");
    driveBtn.classList.toggle("is-on", driving && !offline);
    img.classList.toggle("is-driving", canDrive);
    for (const el of [backBtn, fwdBtn, reloadBtn, goBtn, driveBtn, sendTextBtn, ...foldedButtons, ...quickButtons]) {
      el.disabled = offline;
    }
    newTab.disabled = offline;
    urlInput.disabled = offline;
    keysInput.disabled = offline;
    for (const b of tabStrip.querySelectorAll("button")) {
      (b as HTMLButtonElement).disabled = offline;
    }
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

  function tookControl(): void {
    driving = true;
    syncDrivingUi();
  }

  function sendToolbar(command: BrowserToolbarCommand): void {
    runOp("toolbar", { command }, tookControl);
  }

  function sendTab(action: { new: true } | { selectId: string } | { closeId: string }): void {
    runOp("toolbar", { command: "tabs", ...action }, tookControl);
  }

  function openTab(): void {
    sendTab({ new: true });
    urlInput.focus();
    urlInput.value = "";
  }

  backBtn.addEventListener("click", () => sendToolbar("back"));
  fwdBtn.addEventListener("click", () => sendToolbar("forward"));
  reloadBtn.addEventListener("click", () => sendToolbar("reload"));

  urlForm.addEventListener("submit", (e) => {
    e.preventDefault();
    const url = normalizeBrowserUrl(urlInput.value);
    if (!url) return;
    currentUrl = url;
    frameWrap.focus();
    showAddress();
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
        frameWrap.focus();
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
    if (!driving || offline) return;
    // Tab sends a remote Tab. Shift+Tab leaves this field for the other controls.
    if (e.key === "Tab" && e.shiftKey) return;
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
      e.stopPropagation();
      runOp("press", { key: e.key });
    }
  });

  img.addEventListener("click", (e) => {
    frameWrap.focus();
    if (!driving || offline || !hasFrame) return;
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
    if (!driving || offline || !hasFrame) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "v") {
        // Allow browser paste event to fire so we can send clipboard text via `type`.
        return;
      }
      if (k === "c" || k === "x") {
        e.preventDefault();
        const op = k === "c" ? "copy" : "cut";
        void queue.enqueue(async () => {
          if (!alive || offline) return;
          try {
            const res = (await api.hub.rpc("browser", { thread: threadId, op })) as
              | { text?: string; result?: { text?: string } }
              | undefined;
            const copied =
              typeof res?.text === "string"
                ? res.text
                : typeof res?.result?.text === "string"
                  ? res.result.text
                  : "";
            if (copied && navigator.clipboard?.writeText) {
              await navigator.clipboard.writeText(copied).catch(() => {});
            }
          } catch {
            // Fallback to key press if hub policy does not expose copy/cut yet
            runOp("press", { key: k === "c" ? "ControlOrMeta+c" : "ControlOrMeta+x" });
          }
        });
        return;
      }
    }
    const mapped = mapKeyToBrowserOp(e);
    if (!mapped) return;
    e.preventDefault();
    runOp(mapped.op, mapped.op === "type" ? { text: mapped.text } : { key: mapped.key });
  });

  frameWrap.addEventListener("paste", (e) => {
    if (!driving || offline || !hasFrame) return;
    const text = e.clipboardData?.getData("text/plain") ?? "";
    if (!text) return;
    e.preventDefault();
    runOp("type", { text });
  });

  retryBtn.addEventListener("click", () => {
    retryBtn.hidden = true;
    emptyText.textContent = t("web.browser.loading", "Loading browser screen…");
    if (lastHttpStatus === 404) {
      runOp("open");
    } else {
      void loadFrame();
    }
  });

  function scheduleReconnectPoll(): void {
    if (!alive || reconnectTimer !== null) return;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      if (alive && offline) {
        void loadFrame();
      }
    }, 1500);
  }

  img.addEventListener(
    "wheel",
    (e) => {
      if (!driving || offline || !hasFrame) return;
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
    if (!hasFrame && !offline) navBar.setAttribute("aria-busy", "true");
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
        lastHttpStatus = res.status;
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
          if (offline) {
            offline = false;
            syncDrivingUi();
          }
          setError("");
          if (prev) URL.revokeObjectURL(prev);
        } else if (res.status === 502 || res.status === 503 || res.status === 504) {
          offline = true;
          syncDrivingUi();
          if (!hasFrame) {
            img.hidden = true;
            emptyWrap.hidden = false;
            retryBtn.hidden = false;
            emptyText.textContent = t("web.browser.offline", "Remote hub offline — waiting to reconnect…");
          } else {
            setError(t("web.browser.reconnect", "Remote hub offline — reconnecting…"));
          }
          scheduleReconnectPoll();
        } else if (!hasFrame) {
          img.hidden = true;
          emptyWrap.hidden = false;
          retryBtn.hidden = false;
          emptyText.textContent = t("web.browser.empty", "No browser page yet. An agent opens one when it needs the web.");
        }
      } while (alive && fetchAgain);
    } catch {
      if (!alive) return;
      offline = true;
      syncDrivingUi();
      if (!hasFrame) {
        img.hidden = true;
        emptyWrap.hidden = false;
        retryBtn.hidden = false;
        emptyText.textContent = t("web.browser.unavailable", "Browser screen unavailable. Check hub connection and retry.");
      } else {
        setError(t("web.browser.interrupted", "Hub connection interrupted — waiting to reconnect…"));
      }
      scheduleReconnectPoll();
    } finally {
      abortCtrl = null;
      fetching = false;
      navBar.removeAttribute("aria-busy");
    }
  }

  const tabsKey = `browser.tabs.${threadId}`;
  const driveKey = `drive.${threadId}`;

  function applyInfo(tabs: unknown, drive: unknown): void {
    if (typeof tabs === "string") {
      const parsed = parseBrowserTabs(tabs);
      renderTabs(parsed.tabs, parsed.url);
    }
    if (typeof drive === "string" && driving !== Boolean(drive)) {
      driving = Boolean(drive);
      syncDrivingUi();
    }
  }

  // The subscription belongs to this connection. A new hello resets the
  // socket's subscription IDs. Never unsubscribe an old ID on a new socket.
  let watch: { hello: typeof api.hub.hello; sub?: number } | undefined;
  function unwatch(sub: number): void {
    void api.hub.rpc("unsubscribe", { sub }).catch(() => {});
  }
  function watchBrowser(): void {
    if (!api.hub.hasFeature?.("browserTabs") || (watch && watch.hello === api.hub.hello)) return;
    const hello = api.hub.hello;
    watch = { hello };
    void api.hub.rpc<{ sub: number; tabs: string; drive: string }>("subscribe", {
      topic: "browser", thread: threadId,
    }).then(({ sub, tabs, drive }) => {
      if (api.hub.hello !== hello) return;
      if (!alive) return unwatch(sub);
      watch = { hello, sub };
      applyInfo(tabs, drive);
    }).catch((error) => {
      if (alive && api.hub.hello === hello) setError(String(error));
    });
  }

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
      applyInfo(info[tabsKey], info[driveKey]);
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
      const dismissDownload = mkBtn("×", "browser-download-dismiss", t("web.browser.dismiss", "Dismiss download"));
      dismissDownload.addEventListener("click", () => { dlEl.hidden = true; });
      dlEl.append(dismissDownload);
      dlEl.hidden = false;
      return;
    }
    if (f.t === "hello") {
      // Reconnected to hub: refresh current frame without requiring manual reload.
      lastShotN = -1;
      watchBrowser();
      void loadFrame();
    }
  });

  const onVisible = (): void => {
    if (!document.hidden && alive) {
      void loadFrame();
    }
  };
  document.addEventListener("visibilitychange", onVisible);

  let resizeObs: ResizeObserver | null = null;
  if (typeof ResizeObserver !== "undefined") {
    resizeObs = new ResizeObserver((entries) => {
      if (!alive || offline) return;
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      const w = Math.round(rect.width);
      const h = Math.round(rect.height);
      const dpr = Math.min(2, Math.max(1, window.devicePixelRatio || 1));
      if (w < 64 || h < 64) return;
      if (
        Math.abs(w - lastViewport.w) <= 8 &&
        Math.abs(h - lastViewport.h) <= 8 &&
        dpr === lastViewport.dpr
      ) {
        return;
      }
      if (resizeTimer !== null) clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        resizeTimer = null;
        if (!alive || offline) return;
        lastViewport = { w, h, dpr };
        void api.hub.rpc("browser", { thread: threadId, op: "viewport", width: w, height: h, dpr }).catch(() => {});
      }, 300);
    });
    resizeObs.observe(frameWrap);
  }

  syncDrivingUi();
  watchBrowser();
  void loadFrame();

  return {
    destroy() {
      alive = false;
      navBar.remove();
      header?.classList.remove("bp-browser-header");
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("focusin", dismiss);
      unsub();
      if (watch?.sub && api.hub.hello === watch.hello) unwatch(watch.sub);
      document.removeEventListener("visibilitychange", onVisible);
      resizeObs?.disconnect();
      if (reconnectTimer !== null) clearTimeout(reconnectTimer);
      if (resizeTimer !== null) clearTimeout(resizeTimer);
      abortCtrl?.abort();
      if (objectUrl) {
        URL.revokeObjectURL(objectUrl);
        objectUrl = "";
      }
    },
  };
}
