import { resumed } from "./pair-resume";
import { sidebarDesign, designFiles, type DesignFiles, type DesignPaths } from "./sidebar-design";
import { PressOnce } from "./press-once";
import { closeOutside } from "./backdrop";
import type { Params, Plain, Sent } from "./methods";
import { isImeEvent, pathIcon, safeSlice, trapDialog } from "./dom";
import { openEditor, opensProgram } from "./editor";
import { SandboxBadge, type SandboxAct, type SandboxPage, type SandboxThread } from "./sandbox";
import {connectKeys,isAltGr,matchesKey,refreshKeys,shortcut,shortcutKey} from "./keybinds";
// Backplane Web UI main shell matching GPUI native-chat.png:
// Unified top bar (breadcrumb, STATE dot+word, Pin/Settle with icons, command box, gear),
// sidebar (This computer, ACTIVE/BOTS/ROOMS, bottom-left Connected status),
// bottom-anchored chat timeline, tall composer + toolbar row, hub-driven right rail
// with PR #1367 `has` reconciliation + `railGen` staleness guard, and Settings › Devices modal.
import { AlertCoordinator, alertClaimKey } from "./alert-coord";
import { HeldReply } from "./held-reply";
import { HiddenDefer } from "./hidden-defer";
import type { AccountsPanel } from "./accounts";
import { LazyAddProjectDialog } from "./addproject-lazy";
import { DEV_PROFILE, devStart } from "./dev-profile";
import { workspacePhase } from "./workspace";
import { SnapshotCache } from "./snapshot-cache";
import { parseIds, parseParas } from "./live-paras";
import { FocusView } from "./focus";
import { goToEntry as wayToEntry } from "./go-to-entry";
import { PicturePending } from "./picture-state";
import { ChatView, pushLinkTarget, type EntryItem, type ReviewBar, type UnansweredNotice } from "./chat";
import type { MessageRef } from "./user-refs";
import { ComposerView, holdsParts, tooMuch, type Completion, type MentionItem, type PendingAttachment, type SlashCommand } from "./composer";
import { DraftStore } from "./drafts";
import { DraftPictures } from "./draft-pictures";
import { imageTokens } from "./image-tokens";
import { AskWords } from "./ask-words";
import { DESK_LOOK_BEAT_MS, DeskPresenceTracker } from "./desk-presence";
import type { DeliveryView } from "./delivery-ladder";
import { renderMemoryConflicts, type MemoryConflictCard } from "./memory-conflicts";
import { renderSecondMachinePrompt, type SecondMachinePromptView } from "./second-machine";
import { ensureLocale, folderSilent, getLocale, NOT_FOR_BROWSER, onLocaleChange, refusedLine, setLocale, t, trs } from "./i18n";
import { deleteError, deleteParams, postDeleteParams } from "./message-delete";
import { isTransientSendError, WebOutbox } from "./outbox";
import { claimLeft, newPage, sameWords, SentOnce, withoutLeft } from "./sent-once";
import { PostOnce } from "./post-once";
import {
  discard, Outgoing, parts, sendAgain, sendMessage as dispatchSendMessage, takeBack, withFiles,
  type OutgoingMessage, type SendMessageContext, type SendVideoAttachment, type WirePicture,
} from "./send-message";
import { base64Of } from "./image-upload";
import { FileUploads } from "./file-uploads";
import { browserLine, pictureKey, PictureUpload, PictureUploads } from "./picture-uploads";
import { parseWork, WorkStrip, type Work } from "./work-strip";
import { SubViewPane } from "./sub-view";
import { draftWithEdit, parseQueue, queueActParams, pressQueue, QueueRefreshGate, QueueStrip, restoreQueueEdit } from "./queue-strip";
import { signOut } from "./logout";
import { RUN_IN_TERMINAL_EVENT, parseShareRoute } from "./md";
import { BrowserReveal, browserOffered } from "./browser-reveal";
import { LazyMgmtStrip } from "./mgmt-lazy";
import { NotifySoundPlayer } from "./notify-sound";
import { WebNotifier, type WebNotifyTarget } from "./web-notify";
import { LazyOnboardOverlay } from "./onboard-lazy";
import { CommandPalette, type PaletteAction, type PaletteSearchResult } from "./palette";
import { ProjectHomeView, type HomeThreadRow } from "./project-home";
import { setDeck } from "./model-deck";
import { parseProjectHome, projectCrumbTarget, rawProjectId } from "./project-home-model";
import { LazySwarmView } from "./swarm-lazy";
import { isLocalNoProviderError, parseNoProvider, type NoProviderNotice } from "./provider-notice";
import { parseRingList } from "./ring-model";
import { openUberbotDialog } from "./cat-picker";
import { SidebarSaver } from "./sidebar-save";
import {
  buildProjectRailParams,
  frameAffectsRail,
  stepAffectsRail,
  projectRailNeedsEnsure,
  RailView,
  railLayoutEntry,
  resolveRailTarget,
  type RailEntry,
  isFilePage,
  railShows,
} from "./rail";
import { needAfter, needPress } from "./swarm-need";
import type { SettingsRow } from "./settings";
import { LazySettingsModal } from "./settings-lazy";
import { assetUrl } from "./asset-url";
import { beginEarlyOpen, EarlyPushBuffer, pickEarlyOpenThread, settleEarlyOpen, type EarlyThreadOpen } from "./reload-open";
import { ParallelReview } from "./review-together";
import {
  MIRROR_PENDING_TTL_MS,
  PermissionModeController,
} from "./model-picker-model";
import {
  parseLocalePref,
  parseThemePref,
  resolveTheme,
  type WebLocalePref,
  type WebThemePref,
} from "./prefs-model";
import { ThreadContextDialog } from "./thread-context";
import { clampWebViewerWidth, resolveWebViewerFullscreen } from "./viewers/viewer-tools";
import {
  CHATS,
  SidebarView,
  clearSidebarCache,
  loadSidebarCache,
  moveTargets,
  rawThreadId,
  saveSidebarCache,
  type BotItem,
  type PlanModeInfo,
  type ProjectItem,
  type RoomItem,
  type SectionProjectRow,
  type SectionThreadRow,
  type SidebarSection,
  type SideTab,
  type ThreadItem,
  newChatKeyHint,
} from "./sidebar";
import { loadMachinePick, machineChips, menuKeys, placeUnder, saveMachinePick } from "./machine-switch";
import { VoiceController } from "./voice";
import { CHANGE_EVENT as STREAMER_EVENT, Masker, StreamerDom, emptyIds, idsFromHub, isStreamerOn, mergeIds, setStreamer, type Ids } from "./streamer";
import { HubClient, HubRpcError, type DataPush, type HelloFrame, type FleetInfo, type HomeInfo, type PresenceInfo } from "./ws";
import { roomHasNoPage, swarmOfRoomLink } from "./linkroom";
import { ViewerPopoutHost, canPopOut, runPopoutWindow } from "./viewer-popout";
import { overflowEdges } from "./overflow-edges";
import { parsePopoutHash, popoutTabs, type PopoutSpec } from "./viewer-popout-model";
import { isSolidCraftCad } from "./viewers/files-model";
import { PaneDestination } from "./viewers/host-pane-state";
import { mountViewerPane, prefetchViewerPane, ViewerPrefetchGate } from "./viewers/viewer-lazy";
import { outsideLink } from "./ref-links";

// What the viewer pane and lazy chunks take from this one instead of a second copy (build.ts VIEWER_SHARED / SETTINGS_SHARED)
export { addWords, folderSilent, getLocale, onLocaleChange, refusedLine, t, trs } from "./i18n";
export { assetUrl } from "./asset-url";
export { copyText } from "./copy-text";
export { renderMarkdown } from "./md";
export { editorButton, editorTarget, openEditor, opensProgram } from "./editor";
export { mediaCopyButton } from "./media-copy";
export { fleetLineText, fleetMachineLines, formatAge, GLYPH_PATHS } from "./sidebar";
export { ChatFeed } from "./chat-feed";
export { preparePostImage } from "./image-upload";
export { Pictures } from "./picture-again";
export { showSmallPicture } from "./small-picture";
export { ImageUrlCache } from "./snapshot-cache";
export { pictureState } from "./picture-state";
export { DeleteAsk, postDeletable, withoutEntry } from "./message-delete";
export { compactModelLabel, matchesModelQuery, parsePickerResponse } from "./model-picker-model";
export { mountMediaPlayer } from "./viewers/media-player";
export { kicadIcon, kicadLabel } from "./viewers/kicad-icons";
export { loadTerminalChunk } from "./viewers/viewer-lazy";
export { canPopOut } from "./viewer-popout-model";
export { isFilePage } from "./rail";
export { keybindPage } from "./keybinds";
export { machineToolsLine, machineToolsLines } from "./machines-tools";
export { catPicker } from "./cat-picker";
export { CHANGE_EVENT, isStreamerOn, setStreamer } from "./streamer";
export { clampNotifyVolume } from "./notify-sound";
export { formatArgValue } from "./bot-tasks";
export { el, isAltGr, isImeEvent, isMac, shortcutKey, trapDialog } from "./dom";
export { formatCloudProgress, isSafeAuthUrl, parseLocalePref, parseThemePref, resolveTheme } from "./prefs-model";
export { makeProviderMarkSvg, makeToolLogo, providerBadge } from "./provider-mark";
export { shieldIcon } from "./sandbox";

export interface RailHas {
  board?: boolean;
  schematic?: boolean;
  mech?: boolean;
  gerbers?: boolean;
  system?: boolean;
}

export interface ViewerHostApi {
  hub: HubClient;
  getThreadId: () => string;
  closeViewer: () => void;
  openLink?: (href: string, project?: string) => void;
  setViewerFullscreen?: (on: boolean) => void;
  isViewerFullscreen?: () => boolean;
  getSplitEntry?: () => RailEntry | undefined;
  toggleSplit?: (path?: string) => void;
  openStudio?: (path?: string) => void;
  getHostThread?: () => { id: string; title: string } | null;
  onOpenThread?: (threadId: string) => void;
  /** Main window: move this page into a window of its own (viewer-popout.ts). */
  popOut?: (kind: string, target?: { path?: string }) => void;
  /** Popped-out window: no ✕ in the pane header (the window's own header has Dock back). */
  hideClose?: boolean;
  /** The pane's page or file changed (the popped-out window reports it to the main one and titles itself). */
  onPageChange?: (kind: string, label: string, file: string, path: string) => void;
  /** Surface a late refusal (e.g. a file operation that failed after switching threads). */
  onError?: (msg: string) => void;
  /** Puts lines into the thread's message (what a box in the viewer holds). */
  insertDraft?: (text: string) => void;
  /** Sends a picture of the view with words, as a message of the thread on show. */
  sendPicture?: (text: string, png: Blob) => Promise<void>;
}

export type ViewerMountFn = (el: HTMLElement, api: ViewerHostApi) => {
  open: (kind: string, threadId: string, target?: { path?: string; line?: number; files?: DesignFiles }) => void;
  close: () => void;
  reconcileHas?: (has: RailHas) => void;
  refreshHeader?: () => void;
  /** The page it shows now: a file opened from the System page is on another one than the rail's. */
  page?: () => string;
};

type SubId = number | string;

const makeMiniIcon = (paths: string[]) => pathIcon(paths, 13);

function stateDotClass(th: ThreadItem | null): string {
  if (!th) return "bp-dot-idle";
  const s = th.status || th.state;
  if (s === "active" || s === "working") return "bp-dot-work";
  if (s === "finished") return "bp-dot-done";
  if (s === "waiting" || s === "asking" || s === "blocked" || s === "failed" || (th.waiting ?? 0) > 0) return "bp-dot-need";
  return "bp-dot-idle";
}

/** A thread's age as the sidebar writes it: now, 5m, 3h, 2d. */
function ageText(ts: number): string {
  if (!ts) return "";
  const ms = ts < 10_000_000_000 ? ts * 1000 : ts;
  const sec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (sec < 60) return "now";
  if (sec < 3600) return `${Math.floor(sec / 60)}m`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h`;
  return `${Math.floor(sec / 86400)}d`;
}

function hasForKind(has: RailHas | undefined, kind: string): boolean {
  if (!has) return true;
  if (has.system === true && isFilePage(kind)) return true; // the System page opens its boards and assembly there
  if (kind === "board" || kind === "3d") return has.board !== false;
  if (kind === "schematic") return has.schematic !== false;
  if (kind === "split") return has.board !== false;
  if (kind === "mech") return has.mech !== false;
  if (kind === "gerbers") return has.gerbers !== false;
  if (kind === "system") return has.system !== false;
  return true;
}

let hubTheme: "dark" | "light" = "dark";
let themePref: WebThemePref = (() => {
  try { return parseThemePref(localStorage.getItem("bp.theme.pref")); } catch { return "auto"; }
})();
let hubLocale: string | null = null;
let localePref: WebLocalePref = (() => {
  try { return parseLocalePref(localStorage.getItem("bp.locale")); } catch { return "auto"; }
})();

function applyEffectiveTheme(): void {
  const resolved = resolveTheme(themePref, hubTheme);
  document.documentElement.classList.toggle("light", resolved === "light");
  try { localStorage.setItem("bp.theme", resolved); } catch { /* ignore */ }
}

function applyHubTheme(theme: string | undefined): void {
  if (!theme) return;
  hubTheme = theme === "light" ? "light" : "dark";
  applyEffectiveTheme();
}

function applyEffectiveLocale(): void {
  if (localePref !== "auto") {
    setLocale(localePref);
  } else if (hubLocale) {
    setLocale(hubLocale);
  } else if (typeof navigator !== "undefined" && navigator.language) {
    if (!setLocale(navigator.language)) setLocale("en");
  }
}

function makeClientId(): string {
  return `web-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

function mountApp(): void {
  const root = document.getElementById("root");
  if (!root) return;

  try {
    if (localStorage.getItem("bp.theme") === "light") hubTheme = "light";
    if (resolveTheme(themePref, hubTheme) === "light") document.documentElement.classList.add("light");
    if (localePref !== "auto") setLocale(localePref);
  } catch { /* ignore */ }

  // Unified GPUI-style top bar
  const topbar = document.createElement("header");
  topbar.className = "bp-topbar";
  topbar.setAttribute("data-testid", "topbar");

  const sideToggle = document.createElement("button");
  sideToggle.type = "button";
  sideToggle.className = "icon bp-side-toggle";
  sideToggle.textContent = "☰";
  sideToggle.title = "Toggle sidebar";
  sideToggle.setAttribute("aria-label", "Toggle sidebar");

  const brand = document.createElement("div");
  brand.className = "bp-brand";
  const logo = document.createElement("img");
  logo.src = assetUrl("favicon.svg");
  logo.alt = "Backplane";
  logo.className = "bp-logo";
  const brandName = document.createElement("span");
  brandName.className = "bp-brand-name bp-hide-phone";
  brandName.textContent = "Backplane";
  const sep1 = document.createElement("span");
  sep1.className = "bp-crumb-sep bp-hide-phone";
  sep1.textContent = "/";
  const projCrumb = document.createElement("button");
  projCrumb.type = "button";
  projCrumb.className = "bp-crumb-proj bp-hide-phone";
  projCrumb.setAttribute("data-testid", "crumb-project");
  projCrumb.disabled = true;
  let projCrumbTargetId = "";
  projCrumb.addEventListener("click", () => {
    const bot = botCrumb(threads.find((x) => x.id === selectedThreadId));
    if (bot && !projCrumbTargetId) { void openThread(bot.thread); return; }
    if (projCrumbTargetId) openProjectHome(projCrumbTargetId);
  });
  // another machine's thread: "ci-fleet · on cloud-hub", as the desktop's bar says it
  const placeCrumb = document.createElement("span");
  placeCrumb.className = "bp-crumb-place bp-hide-phone bp-hidden";
  placeCrumb.setAttribute("data-testid", "crumb-machine");
  const sep2 = document.createElement("span");
  sep2.className = "bp-crumb-sep bp-hide-phone";
  sep2.textContent = "/";
  const threadCrumb = document.createElement("span");
  threadCrumb.className = "bp-crumb-thread";
  threadCrumb.setAttribute("data-testid", "thread-title");
  const planTopBadge = document.createElement("span");
  planTopBadge.className = "bp-plan-top-badge bp-hidden";
  planTopBadge.setAttribute("data-testid", "plan-top-badge");
  // The one create control: `+ New` in the sidebar's head, and in the top bar while the sidebar is not on show (placeCreate moves it).
  const menuButton = document.createElement("button");
  menuButton.type = "button";
  menuButton.className = "bp-app-trigger";
  menuButton.setAttribute("data-testid", "create-menu");
  menuButton.setAttribute("aria-haspopup", "menu");
  const menuLabel = document.createElement("span");
  const menuPlus = document.createElement("i");
  menuPlus.className = "bp-app-plus";
  menuPlus.textContent = "+";
  menuButton.append(menuPlus, menuLabel, "⌄");
  const menu = document.createElement("div");
  menu.popover = "auto";
  menu.className = "bp-app-menu";
  menu.setAttribute("role", "menu");
  menuButton.popoverTargetElement = menu;
  const threadItem = document.createElement("button");
  const projectItem = document.createElement("button");
  const chatItem = document.createElement("button");
  for (const [el, id] of [[threadItem, "create-thread"], [projectItem, "create-project"], [chatItem, "create-chat"]] as const) {
    el.type = "button";
    el.setAttribute("role", "menuitem");
    el.setAttribute("data-testid", id);
  }
  menu.addEventListener("beforetoggle", (e) => {
    const open = (e as ToggleEvent).newState === "open";
    menuButton.setAttribute("aria-expanded", String(open));
    if (!open) return;
    threadItem.hidden = !sidebar.newThreadTarget();
    placeUnder(menu, menuButton);
  });
  menu.addEventListener("toggle", (e) => { if ((e as ToggleEvent).newState === "open") menu.querySelector<HTMLElement>("button:not([hidden])")?.focus(); });
  menu.addEventListener("keydown", (e) => menuKeys(menu, e));
  threadItem.onclick = () => {
    menu.hidePopover();
    const projectId = sidebar.newThreadTarget();
    if (projectId) executePaletteAction({ type: "new-thread", projectId });
  };
  projectItem.onclick = () => executePaletteAction({ type: "new-project" });
  chatItem.onclick = () => { menu.hidePopover(); executePaletteAction({ type: "new-chat" }); };
  menu.append(threadItem, projectItem, chatItem);
  const createTop = document.createElement("div");
  createTop.className = "bp-create-top";
  brand.append(logo, brandName, createTop, sep1, projCrumb, placeCrumb, sep2, threadCrumb, planTopBadge);

  // STATE indicator (desktop)
  const stateBox = document.createElement("div");
  stateBox.className = "bp-top-state bp-hide-phone bp-hidden";
  const stateLbl = document.createElement("span");
  stateLbl.className = "bp-top-state-lbl";
  stateLbl.textContent = "STATE";
  const stateDot = document.createElement("span");
  stateDot.className = "bp-dot bp-dot-idle";
  const stateWord = document.createElement("span");
  stateWord.className = "bp-top-state-word";
  stateBox.append(stateLbl, stateDot, stateWord);

  // Thread action buttons in top bar (Pin, Settle, ▾ menu)
  const topActs = document.createElement("div");
  topActs.className = "bp-top-acts bp-hide-phone bp-hidden";

  const pinBtn = document.createElement("button");
  pinBtn.type = "button";
  pinBtn.className = "bp-btn-ghost bp-top-act bp-hide-phone";
  const pinLbl = document.createElement("span");
  pinLbl.textContent = t("menu.pin", "Pin");
  pinBtn.append(makeMiniIcon(["M12 17v5", "M9 3h6l1 7 3 3H5l3-3 1-7z"]), pinLbl);

  const settleBtn = document.createElement("button");
  settleBtn.type = "button";
  settleBtn.className = "bp-btn-ghost bp-top-act bp-hide-phone";
  const settleLbl = document.createElement("span");
  settleLbl.textContent = t("menu.settle", "Settle");
  settleBtn.append(makeMiniIcon(["M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z", "M9 12l2 2 4-4"]), settleLbl);

  const menuWrap = document.createElement("div");
  menuWrap.className = "bp-menu-wrap";
  const threadMenuBtn = document.createElement("button");
  threadMenuBtn.type = "button";
  threadMenuBtn.className = "bp-btn-ghost bp-top-act";
  threadMenuBtn.textContent = "▾";
  threadMenuBtn.title = "Thread menu";
  threadMenuBtn.setAttribute("aria-label", "Thread menu");
  threadMenuBtn.setAttribute("data-testid", "thread-menu-btn");
  const threadMenuPop = document.createElement("div");
  threadMenuPop.className = "bp-popover bp-hidden";
  threadMenuPop.setAttribute("data-testid", "thread-menu");
  menuWrap.append(threadMenuBtn, threadMenuPop);

  // The OS sandbox this thread's agent runs in: shield, profile and mechanism; a press shows what it allows.
  const sandboxAct: SandboxAct = (action, value, fields, project) => hub.rpc<SandboxPage>("sandbox.page.act", { action, value, fields, project });
  const sandboxBadge = new SandboxBadge({
    thread: () => (hub.hasFeature("sandbox") ? selectedThreadId : ""),
    load: (thread) => hub.rpc<SandboxThread>("sandbox.thread", { thread }),
    act: sandboxAct,
    openSettings: () => { void settings.open("agents"); },
  });

  topActs.append(pinBtn, settleBtn, menuWrap);

  // Right controls: Improvements, command box, settings gear
  const topRight = document.createElement("div");
  topRight.className = "bp-top-right";

  const focusBtn = document.createElement("button");
  focusBtn.type = "button";
  focusBtn.className = "bp-btn-ghost bp-top-act bp-hide-tablet";
  focusBtn.setAttribute("data-testid", "focus-btn");
  focusBtn.hidden = true;
  focusBtn.style.display = "none";
  const focusLbl = document.createElement("span");
  focusLbl.textContent = t("gpui.focus", "Focus");
  const focusBadge = document.createElement("span");
  focusBadge.className = "bp-focus-top-badge";
  focusBadge.hidden = true;
  focusBtn.append(makeMiniIcon(["M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20z", "M16.24 7.76l-2.12 6.36-6.36 2.12 2.12-6.36 6.36-2.12z"]), focusLbl, focusBadge);

  const impBtn = document.createElement("button");
  impBtn.type = "button";
  impBtn.className = "bp-btn-ghost bp-top-act bp-hide-tablet";
  impBtn.setAttribute("data-testid", "improvements-btn");
  const impLbl = document.createElement("span");
  impLbl.textContent = t("gpui.improvements", "Improvements");
  impBtn.append(makeMiniIcon(["M12 2l2.4 7.4H22l-6.2 4.5 2.4 7.4L12 16.8l-6.2 4.5 2.4-7.4L2 9.4h7.6z"]), impLbl);

  const cmdBox = document.createElement("button");
  cmdBox.type = "button";
  cmdBox.className = "bp-cmd-box bp-hide-tablet";
  cmdBox.textContent = "> Jump or run a command";

  const settingsBtn = document.createElement("button");
  settingsBtn.type = "button";
  settingsBtn.className = "icon bp-top-icon";
  settingsBtn.title = t("palette.settings", "Settings");
  settingsBtn.setAttribute("aria-label", t("palette.settings", "Settings"));
  settingsBtn.setAttribute("data-testid", "settings-btn");
  settingsBtn.appendChild(makeMiniIcon([
    "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
    "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z",
  ]));

  // the crew: Bub and the switcher (SidebarView draws it), first in the group so the command box gives up room before it does
  const crewHost = document.createElement("div");
  // while a viewer is popped out: where it is, and one click to bring it up or back (viewer-popout.ts)
  const popoutChip = document.createElement("div");
  popoutChip.className = "bp-popout-chip";
  popoutChip.setAttribute("data-testid", "popout-chip");
  popoutChip.hidden = true;
  popoutChip.setAttribute("role", "group");
  const popoutChipSep = document.createElement("span");
  popoutChipSep.className = "bp-popout-chip-sep";
  popoutChipSep.setAttribute("aria-hidden", "true");
  const popoutFocusBtn = document.createElement("button");
  popoutFocusBtn.type = "button";
  popoutFocusBtn.className = "bp-popout-chip-btn";
  popoutFocusBtn.setAttribute("data-testid", "popout-focus-btn");
  const popoutDockBtn = document.createElement("button");
  popoutDockBtn.type = "button";
  popoutDockBtn.className = "bp-popout-chip-btn is-primary";
  popoutDockBtn.setAttribute("data-testid", "popout-dock-btn");
  popoutChip.append(popoutFocusBtn, popoutChipSep, popoutDockBtn);
  topRight.append(crewHost, focusBtn, impBtn, cmdBox, settingsBtn);
  topRight.prepend(popoutChip);
  topbar.append(sideToggle, brand, stateBox, sandboxBadge.el, topActs, topRight); // the shield is its own top-bar item: a phone hides the thread's other actions, never what the agent may touch

  const body = document.createElement("div");
  body.className = "bp-body";

  const sidebarEl = document.createElement("aside");
  sidebarEl.className = "bp-sidebar";
  sidebarEl.setAttribute("data-testid", "sidebar");

  const centerEl = document.createElement("main");
  centerEl.className = "bp-center";
  // narrow layout: the sidebar's foot, which says how the line stands, is in the closed drawer (renderConnStatus)
  const lineGoneEl = document.createElement("div");
  lineGoneEl.className = "bp-line-gone";
  lineGoneEl.setAttribute("role", "status");
  lineGoneEl.hidden = true;
  let lineGoneTimer: number | undefined;
  centerEl.append(lineGoneEl);

  const rightAreaEl = document.createElement("div");
  rightAreaEl.className = "bp-right-area bp-hidden";
  rightAreaEl.setAttribute("data-testid", "right-area");

  const resizeHandleEl = document.createElement("div");
  resizeHandleEl.className = "bp-right-resize";
  resizeHandleEl.setAttribute("data-testid", "viewer-resize-handle");

  const rightTopEl = document.createElement("div");
  rightTopEl.className = "bp-right-top";

  const viewerEl = document.createElement("section");
  viewerEl.className = "bp-viewer-pane bp-hidden";
  viewerEl.setAttribute("data-testid", "viewer-pane");

  const splitDividerEl = document.createElement("div");
  splitDividerEl.className = "bp-split-divider bp-hidden";
  splitDividerEl.setAttribute("role", "separator");
  splitDividerEl.setAttribute("aria-orientation", "vertical");
  splitDividerEl.setAttribute("data-testid", "viewer-split-divider");

  const secondaryViewerEl = document.createElement("section");
  secondaryViewerEl.className = "bp-viewer-pane bp-viewer-secondary bp-hidden";
  secondaryViewerEl.setAttribute("data-testid", "viewer-pane-secondary");

  rightTopEl.append(viewerEl, splitDividerEl, secondaryViewerEl);
  rightAreaEl.append(resizeHandleEl, rightTopEl);

  const railEl = document.createElement("nav");
  railEl.className = "bp-rail bp-rail-wait"; // until the first thread names its buttons
  railEl.setAttribute("aria-label", "Viewer rail");
  railEl.setAttribute("data-testid", "viewer-rail");

  body.append(sidebarEl, centerEl, rightAreaEl, railEl);
  root.append(topbar, body);

  const hub = new HubClient();
  hub.words = (english) => english === NOT_FOR_BROWSER ? refusedLine() : folderSilent(english) ?? english;
  let sections: SidebarSection[] | null = null;
  const alertCoord = new AlertCoordinator();
  const notifySound = new NotifySoundPlayer(alertCoord);
  notifySound.installUnlockListeners();
  /** One notification of the browser's, from one of its tabs. The sound is settled apart (NotifySoundPlayer): another tab may be the one that can play. */
  function popUp(f: Record<string, unknown>): void {
    alertCoord.run(alertClaimKey(f), () => { webNotifier.onNotify(f); });
  }
  function clearPopUp(f: Record<string, unknown>): void {
    if (f.all === true) alertCoord.cancelAll();
    for (const k of [f.key, ...(Array.isArray(f.keys) ? f.keys : [])]) if (typeof k === "string") alertCoord.cancel(k);
    webNotifier.onClearFrame(f);
  }
  async function navigateNotifyTarget(target: WebNotifyTarget): Promise<void> {
    if (!target.account && !target.settings) {
      settings.close();
    }
    if (target.account || target.settings === "accounts") {
      void settings.open("accounts");
      return;
    }
    if (target.settings) {
      void settings.open(target.settings);
      return;
    }
    if (target.room) {
      subView.close();
      openSwarm(target.room);
      return;
    }
    if (target.thread) {
      await openThread(target.thread);
      if (selectedThreadId !== target.thread || homeProjectId || selectedSwarmId) return;
      if (target.sub && hub.hasFeature("subview")) {
        subView.show(target.thread, target.sub);
      } else {
        subView.close();
        if (target.ask || target.secret || target.kind === "ask" || target.kind === "needs_you") {
          chat.scrollToAsk(target.ask || undefined);
        }
      }
      return;
    }
    if (target.link && (target.link.startsWith("backplane://") || target.link.startsWith("bpgpui://"))) {
      await handleMessageLink(target.link);
    }
  }
  const webNotifier = new WebNotifier({
    getViewedThread: () => (selectedSwarmId || homeProjectId || settings.isOpen() ? "" : selectedThreadId),
    onNavigate: (target) => { void navigateNotifyTarget(target); },
    suppressed: isStreamerOn,
  });
  const openSectionFolds = new Set<string>();
  let sectionsGen = 0;
  let sectionsRefreshTimer: number | null = null;
  let projects: ProjectItem[] = [];
  let threads: ThreadItem[] = [];
  let bots: BotItem[] = [];
  /** The hub has said its bots: until then "no uberbot" is not known. */
  let botsKnown = false;
  let rooms: RoomItem[] = [];
  let hostDisplayName = "";
  let favoriteModels: string[] = [];
  let railItems: RailEntry[] = [];
  let helloCommands: SlashCommand[] = [];
  let selectedThreadId = "";
  let threadGen = 0;
  let railGen = 0;
  let threadSubId: SubId | null = null;
  let olderCursor: string | null = null;
  let olderInFlightCursor: string | null = null;
  const seenOlderCursors = new Set<string>();
  let activeRailKind = "";
  let secondaryRailKind = "";
  let lastDesignKind = "board";
  let viewerFullscreen = false;
  let viewerWidthPx: number | null = null;
  let viewerController: ReturnType<ViewerMountFn> | null = null;
  let secondaryViewerController: ReturnType<ViewerMountFn> | null = null;
  // a viewer popped out into a window of its own (viewer-popout.ts): one at a time, kept in step with this window
  const popout = new ViewerPopoutHost({
    onChange: (st) => {
      rail.setPopped(st?.kind ?? "");
      renderPopoutChip();
      viewerController?.refreshHeader?.();
      secondaryViewerController?.refreshHeader?.();
    },
    onSend: (thread, text) => {
      if (thread === selectedThreadId) void sendMessage(text);
    },
    onDraft: (thread, text) => {
      if (thread !== selectedThreadId) return;
      const body = text.trim();
      const cur = composer.getDraft();
      const prefix = !cur || cur.endsWith("\n\n") ? "" : cur.endsWith("\n") ? "\n" : "\n\n";
      composer.setDraft(`${cur}${prefix}${body}\n\n`);
    },
    onDock: (kind, thread, target) => {
      try { window.focus(); } catch { /* ignore */ }
      if (thread !== activeViewerThread()) return;
      openViewer(kind, thread, target);
    },
  });

  function renderPopoutChip(): void {
    const st = popout.state();
    popoutChip.hidden = !st;
    if (!st) return;
    const page = railItems.find((it) => it.id === st.kind)?.label;
    const name = page ? trs(page) : st.kind.charAt(0).toUpperCase() + st.kind.slice(1);
    const where = `${name} ${t("web.popout.where", "in its own window")}`;
    popoutChip.setAttribute("aria-label", where);
    popoutChip.title = where;
    popoutFocusBtn.textContent = t("web.popout.focus.viewer", "Focus viewer");
    popoutFocusBtn.title = t("web.popout.focus.tip", "Bring the viewer window to the front");
    popoutDockBtn.textContent = t("web.popout.dock.back", "Dock back");
    popoutDockBtn.title = t("web.popout.dock.back.tip", "Put the viewer back in this window and close its own");
  }
  popoutFocusBtn.addEventListener("click", () => popout.focus());
  popoutDockBtn.addEventListener("click", () => popout.dockBack());

  function popOutViewer(kind: string, target: { path?: string } | undefined, secondary: boolean): void {
    const thread = activeViewerThread();
    if (!thread || !canPopOut(kind)) return;
    const rect = (secondary ? secondaryViewerEl : viewerEl).getBoundingClientRect();
    if (!popout.popOut(kind, thread, target, rect)) {
      composer.showError(t("web.popout.blocked", "The browser blocked the new window: allow pop-ups for this page to pop the viewer out."));
      return;
    }
    popout.setContext(popoutContext(thread));
    // the whole pane leaves: both inline panes close (the second one first, or closing the first would promote it)
    closeSecondaryViewer(false);
    closeViewer(true, true);
  }

  /** What the pop-out's header names and which project its BOM / Checks / Plan strip watches. */
  function popoutContext(thread: string): { thread: string; title: string; project: string; root: string } {
    const th = threads.find((x) => x.id === thread);
    const proj = th?.project ? projects.find((p) => p.id === th.project) : homeProjectId ? projects.find((p) => p.id === homeProjectId) : undefined;
    return { thread, title: th?.title?.trim() || "", project: proj?.title?.trim() || "", root: proj?.root || "" };
  }

  function threadTitleOf(id: string): string {
    return threads.find((x) => x.id === id)?.title?.trim() || "";
  }
  const projectHostThread = new Map<string, string>();
  // Each open pane shares its destination with its thread's saved state.
  const hostPaneState = new Map<string, { primary: PaneDestination; secondary?: PaneDestination }>();
  let primaryDestination: PaneDestination | undefined;
  let secondaryDestination: PaneDestination | undefined;
  const draftStore = new DraftStore<PendingAttachment>();
  const askWords = new AskWords(draftStore);
  const pictures = new DraftPictures(window.indexedDB);
  const attachedTo = (thread: string) => thread === selectedThreadId ? composer.getAttachments() : draftStore.getAttachments(thread);
  /** The pictures and files a draft had when the page was closed, if its text still has all their marks and nothing else is attached. */
  async function bringPictures(thread: string): Promise<void> {
    const kept = await pictures.read(thread);
    if (!kept.length) return;
    const here = thread === selectedThreadId, count = kept.filter((k) => k.key).length;
    const marks = new Set(imageTokens(here ? composer.getDraft() : draftStore.get(thread), count).map(({ n }) => n));
    if (marks.size === count && !attachedTo(thread).length) {
      const list = kept.map(({ name, mime, blob, key }): PendingAttachment => ({
        name, mime, key, bytes: blob.size, data: "", previewUrl: mime === "application/pdf" ? "" : URL.createObjectURL(blob),
        ...(key ? { blob, ready: Promise.resolve() } : { file: new File([blob], name, { type: mime }) }),
      }));
      if (here) composer.setAttachments(list);
      else draftStore.setAttachments(thread, list);
      for (const a of list) sendUp(thread, a);
    }
    void pictures.keep(thread, attachedTo(thread));
  }
  /** Words typed at a question that was closed without them go into the message field when it is empty. */
  function wordsBack(entries: readonly EntryItem[]): void {
    for (const { ask } of entries) {
      const words = ask ? askWords.closed(selectedThreadId, ask, composer.getDraft()) : "";
      if (!words) continue;
      draftStore.set(selectedThreadId, words);
      composer.setDraft(words, false, false);
    }
  }
  let shellHashes: Record<string, string> = {};
  const threadCache = new SnapshotCache<{
    entries: EntryItem[];
    ids: string[];
    olderCursor: string | null;
    review: ReviewBar | null;
    unanswered: UnansweredNotice | null;
    rail: RailEntry[];
    hashes: Record<string, string>;
    work?: Work | null;
  }>();

  // Project Home: the page a project's name opens (feature `projecthome`); it covers the thread and its composer until a thread is opened
  let homeProjectId = "";
  let homeGen = 0;
  const projectHome = new ProjectHomeView(centerEl, {
    onEditor: id => void openEditor(hub, `project-home-${id}`, "", 1),
    onNewThread: (projectId) => { void createThread(projectId); },
    onOpenThread: (id) => { void openThread(id); },
    onOpenViewer: (kind) => { void openRailAction(kind, false); },
    onMove: project => addProject.open({ project }),
    onRetry: (projectId) => { void openProjectHome(projectId); },
  });

  function closeProjectHome(): void {
    if (!homeProjectId) return;
    homeProjectId = "";
    homeGen++;
    centerEl.classList.remove("bp-home-open");
    projectHome.hide();
    sidebar.setSelectedProject("");
    updateHeader();
  }

  /** A project by the id the hub's requests take: a section row's id may carry its place before a `|`. */
  function projectOf(projectId: string): ProjectItem | undefined {
    return projects.find((p) => p.id === projectId) ?? projects.find((p) => rawProjectId(p.id) === projectId);
  }

  /** The home's thread rows: the hub's own list for the project, in its order. */
  async function loadHomeThreads(projectId: string, gen: number): Promise<void> {
    try {
      const res = await hub.rpc<{ threads?: ThreadItem[] }>("threads.list", { project: projectId, limit: 50, archived: false });
      if (gen !== homeGen || homeProjectId !== projectId) return;
      const rows: HomeThreadRow[] = (res.threads ?? []).filter((th) => !th.swarm).map((th) => ({
        id: th.id,
        title: th.title,
        dot: stateDotClass(th),
        status: th.status || th.state || "",
        age: ageText(th.updatedAt),
        settled: th.settled,
      }));
      projectHome.setThreads(rows);
    } catch {
      if (gen === homeGen && homeProjectId === projectId) projectHome.setThreads([]);
    }
  }

  let selectedSwarmId = "";
  const postOnce = new PostOnce();
  const swarmView = new LazySwarmView(centerEl, {
    onLoadRaw: (room, since) => hub.rpc("swarm.get", since ? { room, since } : { room }),
    onLoaded: (room) => { if (selectedSwarmId === room) updateHeader(); },
    getHubState: () => hub.getState(),
    onHubState: (fn) => { hub.onState(fn); },
    onPost: async (room, text, attachments) => {
      await hub.rpc("swarm.post", { room, text, attachments, clientId: postOnce.start(room, text, attachments, makeClientId) });
      postOnce.done(room);
    },
    drafts: draftStore,
    canDeletePosts: () => hub.hasFeature("delete"),
    onDeletePost: async (room, id) => {
      try { await hub.rpc("room.post.delete", postDeleteParams(room, id)); }
      catch (e) { composer.showError(trs(deleteError(e, "That post is not in this room (it may already be deleted)."))); throw e; }
    },
    onAct: async (room, action, thread) => {
      await hub.rpc("swarm.act", thread ? { room, action, thread } : { room, action });
      void refreshSections();
      void focusView.refresh();
    },
    // Add member, here or on a linked machine: the hub starts it there and refuses in plain words what it cannot (an unlinked or offline machine)
    onLoadPicker: (thread) => hub.rpc("thread.picker", { thread }),
    onAdd: async (room, m) => {
      const p: Record<string, unknown> = { room, action: "add", provider: m.provider };
      if (m.model) p.model = m.model;
      if (m.role) p.role = m.role;
      if (m.machine) p.machine = m.machine;
      await hub.rpc("swarm.act", p);
      void refreshSections();
    },
    onOpenThread: (id) => { void openThread(id); },
    onOpenLink: (href) => { void handleMessageLink(href); },
    onLoadImage: async (entryId, path) => {
      try {
        const params: Record<string, unknown> = { entry: entryId, path };
        if (hub.hasFeature("blobs")) params.metaOnly = true;
        const res = await hub.rpc<{ mime?: string; data?: string; blob?: string }>("message.image", params);
        if (res.blob && res.blob.startsWith("/blob/")) return { url: res.blob };
        if (res.mime && res.data) return { mime: res.mime, data: res.data };
      } catch (e) { if (e instanceof HubRpcError && e.pending) throw new PicturePending(); }
      return null;
    },
  });

  function closeSwarm(): void {
    if (!selectedSwarmId) return;
    selectedSwarmId = "";
    centerEl.classList.remove("bp-swarm-open");
    swarmView.hide();
    updateHeader();
    if (selectedThreadId) void refreshRail(selectedThreadId, threadGen);
  }

  function openSwarm(roomId: string): void {
    const id = rawThreadId(roomId);
    if (!id) return;
    closeProjectHome();
    browserReveal.went(); // the swarm takes the place of the thread: nobody left its Browser
    closeViewer(true);
    voice.cancel();
    composer.closeModelPicker();
    selectedSwarmId = id;
    centerEl.classList.add("bp-swarm-open");
    sidebarEl.classList.remove("bp-sidebar-open");
    sidebar.setSelected(`@room:${id}`);
    swarmView.open(id);
    updateHeader();
    void refreshRail(`@room:${id}`, threadGen);
  }

  function activeViewerThread(): string {
    if (homeProjectId) {
      return projectHostThread.get(homeProjectId) || `project-home-${homeProjectId}`;
    }
    return selectedThreadId;
  }

  function activeHostThreadInfo(): { id: string; title: string } | null {
    if (!homeProjectId) return null;
    const hostId = projectHostThread.get(homeProjectId) || "";
    if (!hostId || hostId.startsWith("project-home-")) return null;
    const th = threads.find((x) => x.id === hostId);
    const title = th?.title?.trim() || "";
    if (!title) return null;
    return { id: hostId, title };
  }

  function saveHostPaneState(hostId?: string): void {
    const key = hostId || activeViewerThread();
    if (!key) return;
    if (!primaryDestination) {
      hostPaneState.delete(key);
    } else {
      hostPaneState.set(key, { primary: primaryDestination, secondary: secondaryDestination });
    }
    lookAtBrowser("");
  }

  // ---- the thread's Browser opens by itself when an agent shows a page there (browser-reveal.ts has the rule)
  const browserReveal = new BrowserReveal((() => { try { return window.localStorage; } catch { return undefined; } })());
  type BrowserWatch = { hello: HelloFrame | null; thread: string; sub?: SubId };
  let browserWatch: BrowserWatch | null = null;
  let browserTabs = "";

  function browserOnShow(): boolean {
    const out = popout.state();
    return out ? out.kind === "browser" && out.thread === selectedThreadId : activeRailKind === "browser" || secondaryRailKind === "browser";
  }

  /** What is on show now; with the tabs info, an agent's new show opens the Browser. */
  function lookAtBrowser(tabs: string): void {
    if (!selectedThreadId || selectedSwarmId || activeViewerThread() !== selectedThreadId) return;
    const go = browserReveal.step(selectedThreadId, tabs, browserOnShow());
    // a phone's window has room for the chat or the page, not both: the question's Open Browser and the rail are the way there
    if (go && window.innerWidth > 600) openViewer("browser", selectedThreadId);
    chat.setBrowserOffered(browserOffered(browserTabs, browserOnShow()));
  }

  /** Follows the open thread's Browser; a subscription belongs to its connection. */
  function watchThreadBrowser(thread: string): void {
    const old = browserWatch;
    const hello = hub.hello;
    if (old?.thread !== thread) browserTabs = "";
    // the pane was put back as this thread had it: no change until here was the person's
    browserReveal.went();
    lookAtBrowser(browserTabs);
    if (old && old.thread === thread && old.hello === hello) return;
    if (old?.sub !== undefined && old.hello === hello) void hub.rpc("unsubscribe", { sub: old.sub }).catch(() => {});
    browserWatch = null;
    if (!thread || !hub.hasFeature("browserTabs")) return;
    const mine: BrowserWatch = { hello, thread };
    browserWatch = mine;
    void hub.rpc<{ sub?: SubId; tabs?: string }>("subscribe", { topic: "browser", thread }).then((r) => {
      if (browserWatch !== mine) {
        if (r.sub !== undefined && hub.hello === hello) void hub.rpc("unsubscribe", { sub: r.sub }).catch(() => {});
        return;
      }
      mine.sub = r.sub;
      browserTabs = r.tabs ?? "";
      lookAtBrowser(browserTabs);
    }).catch(() => { if (browserWatch === mine) browserWatch = null; });
  }

  function restoreHostPaneState(hostId: string): void {
    if (hostId && popout.state()) {
      // detached: the pop-out follows the thread; nothing opens inline until it is docked
      popout.followThread(hostId, threadTitleOf(hostId));
      popout.setContext(popoutContext(hostId));
      return;
    }
    const saved = hostId ? hostPaneState.get(hostId) : undefined;
    if (!saved) {
      if (activeRailKind || secondaryRailKind) {
        closeSecondaryViewer(false);
        closeViewer(false, false);
      }
      return;
    }
    openDestination(saved.primary, hostId, false);
    if (saved.secondary && saved.secondary.rail !== saved.primary.rail) {
      openSecondaryViewer(saved.secondary, hostId, false);
    } else if (secondaryRailKind) {
      closeSecondaryViewer(false);
    }
  }

  function openProjectHome(projectId: string, byPage = false): boolean {
    if (!projectId || !hub.hasFeature("projecthome")) return false;
    closeSwarm();
    voice.cancel();
    if (!byPage) composer.closeModelPicker();
    homeProjectId = projectId;
    const gen = ++homeGen;
    const proj = projectOf(projectId);
    centerEl.classList.add("bp-home-open");
    if (!byPage) sidebarEl.classList.remove("bp-sidebar-open");
    projectHome.show({ id: projectId, title: proj?.title ?? projectId });
    sidebar.setSelectedProject(projectId);
    updateHeader();
    const knownHost = projectHostThread.get(projectId) || "";
    restoreHostPaneState(knownHost);
    void refreshRail(`@project:${projectId}`, threadGen);
    void loadHomeThreads(projectId, gen);
    void hub.rpc("project.home", { project: projectId })
      .then((res) => {
        if (gen === homeGen && homeProjectId === projectId) projectHome.setData(parseProjectHome(res));
      })
      .catch((e) => {
        if (gen !== homeGen || homeProjectId !== projectId) return;
        projectHome.setError(e instanceof Error && e.message ? (e.message === "Project folder is unavailable." ? t("android.hub.err.project.unavailable", e.message) : e.message) : t("web.home.error", "Could not load this project."));
      });
    return true;
  }

  const quickDesign = sidebarDesign({
    current: () => homeProjectId || selectedSwarmId ? "" : selectedThreadId,
    generation: () => threadGen,
    visible: (id, kind) => {
      const out = popout.state();
      return out ? out.thread === id && out.kind === kind
        : activeRailKind === kind && !viewerEl.classList.contains("bp-hidden");
    },
    focus: () => { if (popout.state()) popout.focus(); },
    create: createThread,
    select: (id, show) => openThread(id, false, null, show),
    open: (kind, id, files) => {
      if (popout.state()) popout.setContext(popoutContext(id));
      else if (files) closeSecondaryViewer(false);
      openViewer(kind, id, undefined, true, files);
    },
  });

  const sidebar = new SidebarView(sidebarEl, {
    onSelectThread: (id) => {
      if (id === selectedThreadId && threadSubId !== null) {
        closeProjectHome();
        sidebarEl.classList.remove("bp-sidebar-open");
        return;
      }
      void openThread(id);
    },
    onFilterChange: (q) => {
      sidebarFilterQuery = q;
      if (sidebarFilterTimer !== null) window.clearTimeout(sidebarFilterTimer);
      sidebarFilterTimer = window.setTimeout(() => {
        sidebarFilterTimer = null;
        void refreshSections();
      }, 35);
    },
    onNewThread: (projectId) => { void createThread(projectId); },
    onOpenProject: (projectId) => openProjectHome(rawProjectId(projectId)),
    canOpenProject: () => hub.hasFeature("projecthome"),
    onSelectBot: (bot) => { void openThread(bot.thread); },
    needsUber: () => botsKnown && !bots.some((b) => b.uber),
    onNewUber: () => {
      void hub.rpc<{ presets?: Array<{ name: string; color: string }> }>("cat.rig", {}).catch(() => null).then((rig) => {
        openUberbotDialog(root ?? document.body, rig?.presets ?? [], async (name, color) => {
          const made = await hub.rpc<{ bot?: string }>("bot.create", { name, color });
          await loadLists();
          const b = bots.find((x) => x.id === made.bot);
          if (b?.thread) void openThread(b.thread);
        });
      });
    },
    onDeleteBot: async (bot) => {
      await hub.rpc("bot.delete", { bot: bot.id });
      const res = await hub.rpc<{ bots?: BotItem[]; rooms?: RoomItem[] }>("bots.list", {}).catch(() => null);
      if (res) {
        bots = res.bots ?? [];
        rooms = res.rooms ?? [];
      } else {
        bots = bots.filter((b) => b.id !== bot.id);
      }
      draftStore.clear(bot.thread);
      if (selectedThreadId === bot.thread) {
        selectedThreadId = ""; watchThreadBrowser(""); void sandboxBadge.refresh();
        composer.setDraft("", false, false);
        composer.setAttachments([]);
        chat.setThread(null, [], false, null, null);
        updateHeader();
      }
      sidebar.setData(projects, threads, bots, rooms);
    },
    // the list holds plain rooms only (a swarm is a row of its own, `onSelectSwarm`), and the web has no page for one: the press says so, in the thread it leaves open
    onSelectRoom: (room) => {
      closeSwarm();
      closeProjectHome();
      sidebarEl.classList.remove("bp-sidebar-open");
      composer.showError(roomHasNoPage(room.name));
    },
    onDeleteRoom: async (room) => {
      await hub.rpc("room.delete", { room: room.id });
      const res = await hub.rpc<{ bots?: BotItem[]; rooms?: RoomItem[] }>("bots.list", {}).catch(() => null);
      if (res) {
        bots = res.bots ?? [];
        rooms = res.rooms ?? [];
      } else {
        rooms = rooms.filter((r) => r.id !== room.id);
      }
      sidebar.setData(projects, threads, bots, rooms);
    },
    onQuickOpenViewer: (projectId, kind) => {
      const existing = threads.find(th => th.project === projectId && !th.archived && !th.swarm && th.id === selectedThreadId)
        ?? threads.find(th => th.project === projectId && !th.archived && !th.swarm);
      void quickDesign(projectId, existing?.id, kind);
    },
    onThreadAct: (id, action) => { void runThreadAct(id, action); },
    onSnoozeRow: (value) => {
      void hub.rpc("sidebar.act", { action: "row-snooze", value })
        .then(() => refreshSections())
        .catch(() => {});
    },
    onToggleSection: (toggle) => {
      if (openSectionFolds.has(toggle)) openSectionFolds.delete(toggle);
      else openSectionFolds.add(toggle);
      void refreshSections();
      void focusView.refresh();
    },
    onToggleProjectFold: async (projectKey) => {
      await hub.rpc("sidebar.act", { action: "project-fold", value: projectKey });
      return refreshSections(true);
    },
    onFolderAct: (action, value) => {
      void hub.rpc("sidebar.act", { action, value })
        .then(() => refreshSections())
        .catch(() => {});
    },
    onSidebarAct: (action, value) => {
      if (action === "picker-move") { addProject.open({ project: value }); return; }
      void hub.rpc("sidebar.act", { action, value })
        .then(() => refreshSections())
        .catch(() => {});
    },
    onCollapseSidebar: () => {
      sidebarEl.classList.remove("bp-sidebar-open");
      sidebarEl.classList.add("bp-sidebar-collapsed");
    },
    onShowSidebar: () => {
      sidebarEl.classList.remove("bp-sidebar-collapsed");
      if (window.matchMedia("(max-width: 960px)").matches) sidebarEl.classList.add("bp-sidebar-open");
    },
    onNeedAct: async (a) => {
      const go = needPress(a, true);
      if (!go) return;
      if (go.kind === "board") { openSwarm(go.room); return; }
      if (go.kind === "thread") { void openThread(go.id); return; }
      if (go.kind !== "call") return;
      const next = needAfter(await hub.rpc(go.method, go.params));
      if (next?.kind === "thread") void openThread(next.id);
      if (next?.kind === "account") void settings.openAccount(next.id);
      void refreshSections();
      void focusView.refresh();
    },
    hasRoomView: true,
    onSelectSwarm: (id) => { openSwarm(id); },
    onPickMachine: (value) => {
      machinePick = value;
      saveMachinePick(value);
      notifySound.reset(); // another list is no news
      void refreshSections();
    },
    onManageMachines: (add) => { void settings.open("machines", add ? "machines-linked" : undefined); },
    onSettleSwarm: (roomId) => {
      void hub.rpc("sidebar.act", { action: "swarm-settle", value: roomId })
        .then(() => refreshSections())
        .catch(() => {});
    },
    onNewChat: () => { void createThread(CHATS); },
    onMoveToProject: (id) => openMoveToProject(id),
    onMoveToMachine: (id, targets) => openMoveToMachine(id, targets),
    onDismissHomeMove: () => {
      void hub.rpc<{ home?: HomeInfo }>("home.move.dismiss", {})
        .then((res) => {
          if (res?.home !== undefined) {
            homeInfo = res.home ?? null;
            if (presenceInfo) void hub.rpc<{ presence?: PresenceInfo | null }>("presence.get", {}).then((r) => { presenceInfo = r?.presence ?? null; sidebar.setHome(homeInfo, presenceInfo); }).catch(() => {});
            sidebar.setHome(homeInfo, presenceInfo);
            if (settings.isOpen()) void settings.refresh();
      if (hub.hasFeature("onboard")) void onboard.refresh();
          }
        })
        .catch(() => {});
    },
    onOpenSettings: () => settings.open("machines"),
  }, crewHost);

  const chat = new ChatView(centerEl, {
    onEditor: path => { if (selectedThreadId) void openEditor(hub, selectedThreadId, path); },
    hub,
    onOpenSideTerminal: () => {
      if (activeRailKind !== "terminal") openViewer("terminal");
    },
    onFocusComposer: () => { composer.focus(); },
    onAddProject: () => executePaletteAction({ type: "new-project" }),
    onNewChat: () => { void createThread(CHATS); },
    onStarterPrompt: (text) => {
      composer.setDraft(text);
      composer.focus();
    },
    onOpenPalette: () => { palette.open(); },
    hasProjects: () => projects.length > 0,
    onLoadOlder: () => { void loadOlderEntries(); },
    onGoToEntry: (id) => { void goToEntry(id); },
    onOpenLink: (href, project) => { void handleMessageLink(href, project); },
    // a pill's Open: a thread, a project's page, a bot's conversation (the web has no page for a plain room, so a room's pill has no Open)
    canOpenRef: (kind, id) => kind === "thread" || kind === "project" || (kind === "bot" && bots.some((b) => b.id === id)),
    onOpenRef: (kind, id) => {
      if (kind === "thread") void openThread(id);
      else if (kind === "project") openProjectHome(rawProjectId(id));
      else if (kind === "bot") { const b = bots.find((x) => x.id === id); if (b) void openThread(b.thread); }
    },
    onAckPush: (id, acked) => hub.rpc("push.ack", { id, acked }).then(() => undefined).catch((e) => {
      composer.showError(e instanceof Error && e.message ? e.message : "Could not update notification");
      throw e;
    }),
    onAckAllPush: (threadId) => hub.rpc("push.ack_all", { thread: threadId }).then(() => undefined).catch((e) => {
      composer.showError(e instanceof Error && e.message ? e.message : "Could not mark notifications read");
      throw e;
    }),
    onOpenAccounts: () => { openAccounts(); },
    onOpenBrowser: () => { if (selectedThreadId) openViewer("browser", selectedThreadId); },
    onAnswerAsk: (askId, answer) => {
      if (answer.startsWith("__oauth__:")) {
        const [, authAction, serverId] = answer.split(":");
        if (authAction && serverId) {
          void hub.rpc<{ open_url?: string }>("mcp.page.act", {
            action: authAction,
            value: serverId,
            callback_mode: "hub",
            origin: window.location.origin,
            ui: {},
            fields: {},
          }).then((reply) => {
            if (reply?.open_url && /^https?:\/\//i.test(reply.open_url)) {
              window.open(reply.open_url, "_blank", "noopener,noreferrer");
            }
          }).catch((e) => {
            const msg = e instanceof Error ? e.message : "Could not start sign-in";
            composer.showError(msg);
          });
          return;
        }
      }
      const thread = selectedThreadId;
      void askWords.press(thread, askId, () => hub.rpc("ask.answer", { ask: askId, answer })).catch((e) => {
        const msg = e instanceof Error ? e.message : "Could not send answer";
        if (!chat.showProposalError(askId, msg)) composer.showError(msg);
        if (thread === selectedThreadId) wordsBack(chat.getEntries().filter((x) => x.ask?.id === askId));
      });
    },
    askWords: {
      get: (askId) => askWords.get(selectedThreadId, askId),
      set: (askId, text) => askWords.set(selectedThreadId, askId, text),
    },
    onDecideApproval: async (params) => {
      try {
        const res = await hub.rpc<{ stale?: boolean; label_key?: string }>(
          "approval.cards.act",
          params as unknown as Record<string, unknown>,
        );
        if (res?.stale) {
          chat.showStaleApprovalBanner(res.label_key || "approval.stale");
          return false;
        }
        return true;
      } catch (e) {
        const msg = e instanceof Error ? e.message : "Could not save approval";
        composer.showError(msg);
        return false;
      }
    },
    onOpenPermissions: () => {
      void settings.open("permissions");
    },
    onGetProjectName: (projectId) => {
      const p = projects.find((x) => x.id === projectId) ?? projects.find((x) => rawProjectId(x.id) === projectId);
      return p?.title ?? "";
    },
    onBotTaskAction: async (row, actionId) => {
      const gen = threadGen;
      const tid = selectedThreadId;
      try {
        const updated = await hub.rpc<import("./bot-tasks").TaskRowView>("bot.tasks.act", {
          realm: "realm" in row && typeof row.realm === "string" && row.realm ? row.realm : "personal",
          bot_id: row.bot_id,
          action_id: row.action_id,
          action: actionId,
        });
        const list = await hub.rpc<{ tasks?: import("./bot-tasks").TaskRowView[] }>("bot.tasks.get", {
          bot_id: row.bot_id,
        });
        if (gen !== threadGen || selectedThreadId !== tid) return;
        const tasks = list.tasks ?? (updated ? [updated] : []);
        chat.setBotTasks(tasks, preDispatchForTasks(tasks));
      } catch (e) {
        const msg = e instanceof Error ? e.message : "Could not update task";
        composer.showError(msg);
      }
    },
    onToggleReview: (nextOn) => {
      if (!selectedThreadId) return;
      const gen = threadGen;
      void hub.rpc<{ review?: ReviewBar | null }>("thread.review", { thread: selectedThreadId, on: nextOn })
        .then((r) => { if (gen === threadGen) chat.setReview(r.review ?? null); })
        .catch(sayFailed(selectedThreadId));
    },
    onUnansweredAction: (action, value) => {
      if (!selectedThreadId) return;
      void hub.rpc("thread.act", { thread: selectedThreadId, action, value }).catch(sayFailed(selectedThreadId));
    },
    // feature `delete`: the hub deletes and pushes `entry.removed` (the row goes then); a refusal is its sentence
    canDeleteEntries: () => hub.hasFeature("delete"),
    onDeleteEntry: (entry) => {
      const thread = selectedThreadId;
      if (!thread) return;
      hub.rpc("message.delete", deleteParams(thread, entry.id))
        .then(() => { if (selectedThreadId === thread) chat.removeEntry(entry.id); })
        .catch((e) => composer.showError(trs(deleteError(e, "That message is not in this thread (it may already be deleted)."))));
    },
    onReplyEntry: (entry) => {
      // feature `reply`: the hub keeps the desktop's <in_reply_to> block (docs/PHONE-DATA.md); an older hub: the first line quoted in the draft
      if (!hub.hasFeature("reply")) {
        const firstLine = safeSlice((entry.text || "").split("\n")[0] ?? "", 100);
        if (firstLine) composer.prependDraft(`> ${firstLine}\n`);
        return;
      }
      if (!entry.text || !entry.text.trim() || entry.live || entry.id.startsWith("local-")) return;
      startReply({ id: entry.id, text: entry.text, role: entry.kind === "user" ? "user" : "assistant" });
    },
    onRetryLocal: (cid) => {
      const m = outgoing.get(cid);
      if (m) {
        outgoingGuards.set(m, permissionMode.captureSendGuard(m.thread));
        void sendAgain(sending, m).then(() => flushOutbox());
        return;
      }
      const queued = outbox.all().find((x) => x.clientId === cid);
      if (outbox.retry(cid)) {
        if (queued) sendGuards.set(cid, permissionMode.captureSendGuard(queued.thread));
        syncOutboxBubbles(selectedThreadId);
        void flushOutbox();
      }
    },
    onEditLocal: (cid) => {
      const m = outgoing.get(cid);
      if (m) {
        if (takeBack(sending, m)) void flushOutbox();
        else composer.showError("Send or clear what is in the box first, then press Edit again.");
        return;
      }
      const removed = outbox.remove(cid);
      if (removed && removed.thread === selectedThreadId) {
        composer.setDraft(draftWithEdit(composer.getDraft(), removed.text));
        if (removed.replyTo && !replying) {
          startReply({ id: removed.replyTo.id, text: removed.replyTo.text, role: "assistant" });
        }
      }
      syncOutboxBubbles(selectedThreadId);
    },
    onDismissLocal: (cid) => {
      const m = outgoing.get(cid);
      if (m) {
        discard(sending, m);
        for (const a of m.attachments) dropPicture(a);
        void flushOutbox();
        return;
      }
      outbox.remove(cid);
      syncOutboxBubbles(selectedThreadId);
    },
    onLoadImage: async (entryId, path) => {
      try {
        const params: Record<string, unknown> = { entry: entryId, path };
        if (hub.hasFeature("blobs")) params.metaOnly = true;
        const res = await hub.rpc<{ mime?: string; data?: string; blob?: string }>("message.image", params);
        if (res.blob && res.blob.startsWith("/blob/")) return { url: res.blob };
        if (res.mime && res.data) return { mime: res.mime, data: res.data };
      } catch (e) { if (e instanceof HubRpcError && e.pending) throw new PicturePending(); }
      return null;
    },
  });

  function effectivePlanMode(th: ThreadItem | null): PlanModeInfo | null {
    if (!th) return null;
    if (th.planMode) return th.planMode;
    if (th.provider === "claude") return { phase: "off", interaction: "default", once: false };
    return null;
  }

  function applyPlanModeRpc(method: "thread.planonce" | "thread.pick", params: Params & { action?: Sent<"thread.pick">["action"] }): void {
    if (!selectedThreadId) return;
    const gen = threadGen;
    const tid = selectedThreadId;
    void hub.rpc<{ thread?: ThreadItem }>(method as Plain, params)
      .then((res) => {
        if (gen !== threadGen || selectedThreadId !== tid) return;
        if (res.thread) {
          const idx = threads.findIndex((x) => x.id === res.thread!.id);
          if (idx >= 0) threads[idx] = res.thread;
          else threads.unshift(res.thread);
          sidebar.setData(projects, threads, bots, rooms);
          chat.updateThreadMeta(res.thread);
          updateHeader();
          composer.setState(true, res.thread.state === "working");
        }
      })
      .catch((e) => {
        if (gen === threadGen && selectedThreadId === tid) {
          composer.showError(e instanceof Error ? e.message : "Could not change Plan mode");
        }
      });
  }

  // the thread's Background work, over the composer (work-strip.ts)
  const workStrip = new WorkStrip(centerEl,
    (a) => hub.rpc("work.act", a).then(() => undefined),
    (thread) => { void openThread(thread); },
    (thread, key) => { if (hub.hasFeature("subview")) subView.show(thread, key); });
  // one subagent's own view, over the thread (sub-view.ts)
  const subView = new SubViewPane(centerEl,
    (thread, key) => hub.rpc("thread.sub", { thread, key }),
    (a) => hub.rpc("work.act", a).then(() => undefined));

  // what waits for the agent, over the composer (queue-strip.ts): read again whenever it may have moved
  const m7LiveEl = document.createElement("div");
  m7LiveEl.className = "bp-m7-live";
  m7LiveEl.setAttribute("data-testid", "m7-live-cards");
  m7LiveEl.style.display = "flex";
  m7LiveEl.style.flexDirection = "column";
  m7LiveEl.style.gap = "8px";
  m7LiveEl.style.padding = "6px 8px";

  /** The cards are read again with a list push while one shows (it may be answered on another device), this often at most. */
  const M7_AGAIN_MS = 10_000;
  let m7AskedAt = 0;
  async function refreshM7Live(): Promise<void> {
    m7AskedAt = Date.now();
    try {
      const [smRes, mcRes] = await Promise.all([
        hub.rpc("prompt.second_machine.get", {}).catch(() => null) as Promise<{ prompt?: SecondMachinePromptView | null } | null>,
        hub.rpc("bot.memory.conflicts", { uid: "uber" }).catch(() => null) as Promise<{ conflicts?: MemoryConflictCard[] } | null>,
      ]);
      m7LiveEl.replaceChildren();
      if (smRes?.prompt) {
        const el = renderSecondMachinePrompt(smRes.prompt, { readOnly: true });
        if (el) m7LiveEl.appendChild(el);
      }
      if (mcRes?.conflicts?.length) {
        const el = renderMemoryConflicts(mcRes.conflicts, { readOnly: true });
        if (el) m7LiveEl.appendChild(el);
      }
      sidebar.setCards(m7LiveEl.childElementCount > 0 ? m7LiveEl : null);
    } catch { /* keep current cards */ }
  }

  const queueGate = new QueueRefreshGate();
  async function refreshQueue(thread: string): Promise<void> {
    if (!thread || !hub.hasFeature("queue")) return;
    const seq = queueGate.next(thread);
    try {
      const raw = await hub.rpc("thread.queue", { thread }) as { rows?: Array<{ msg?: string; delivery?: DeliveryView | null }> };
      if (!queueGate.current(thread, seq)) return;
      const q = parseQueue(raw);
      if (thread === selectedThreadId) {
        queueStrip.set(thread, q);
        composer.setDeliveryRows(raw?.rows, (actionId, msgId) => {
          if (actionId === "remove" || actionId === "cancel") {
            void hub.rpc("outbox.remove", { of: thread, msg: msgId }).finally(() => { void refreshQueue(thread); });
          }
        });
      }
    } catch { /* the strip keeps what it shows */ }
  }
  const queueStrip = new QueueStrip(centerEl, async (thread, b) => {
    try {
      const text = await pressQueue(b, () => hub.rpc("queue.act", queueActParams(thread, b)), isTransientSendError, async () => {
        await new Promise((ok) => window.setTimeout(ok, 1_000)); // the page does not know yet that the line is gone
        await online(new AbortController().signal);
        return hub.rpc("thread.queue", { thread });
      });
      if (text) restoreQueueEdit(thread, text, selectedThreadId, composer, draftStore);
    } finally {
      await refreshQueue(thread);
    }
  });

  let voice: VoiceController;
  const permissionMode = new PermissionModeController(typeof window !== "undefined" ? window.localStorage : null);
  const sendGuards = new Map<string, number>();
  const outgoingGuards = new WeakMap<OutgoingMessage, number>();
  let mirrorRefreshTimer: number | null = null;
  function clearMirrorRefreshTimer(): void {
    if (mirrorRefreshTimer !== null) {
      window.clearTimeout(mirrorRefreshTimer);
      mirrorRefreshTimer = null;
    }
  }
  function scheduleMirrorRefresh(tid: string): void {
    clearMirrorRefreshTimer();
    if (!permissionMode.hasPendingMirror(tid)) return;
    mirrorRefreshTimer = window.setTimeout(() => {
      mirrorRefreshTimer = null;
      if (selectedThreadId === tid && composer.isModelPickerOpen()) {
        composer.refreshModelPicker();
      }
    }, MIRROR_PENDING_TTL_MS + 50);
  }
  /** `send`: the request that carries the level, when it goes along with a model; who asked says why it failed. */
  const setPermission = async (tid: string, runtime: string, send?: () => Promise<{ thread?: ThreadItem }>): Promise<void> => {
    const gen = threadGen;
    const prevRuntime = threads.find((x) => x.id === tid)?.runtime;
    await permissionMode.select<ThreadItem>({
      threadId: tid,
      runtime,
      previousRuntime: prevRuntime,
      rpc: (params) => send ? send() : hub.rpc<{ thread?: ThreadItem }>("thread.pick", params),
      isCurrent: () => gen === threadGen && selectedThreadId === tid,
      onApplied: (thread, applied) => {
        if (thread) {
          const idx = threads.findIndex((x) => x.id === thread.id);
          if (idx >= 0) threads[idx] = thread;
          else threads.unshift(thread);
          sidebar.setData(projects, threads, bots, rooms);
          chat.updateThreadMeta(thread);
          updateHeader();
        }
        composer.syncPickerRuntime(applied);
        scheduleMirrorRefresh(tid);
      },
      onError: (e) => {
        if (!send) composer.showError(e instanceof Error ? e.message : "Could not set permissions");
      },
    });
  };
  const composer = new ComposerView(centerEl, {
    onSend: (text, attachments, videos) => {
      if (selectedThreadId) draftStore.clear(selectedThreadId);
      void sendMessage(text, attachments, videos);
    },
    onPicture: (a, here) => {
      if (!here) { dropPicture(a); return; }
      const thread = selectedThreadId;
      if (thread) void a.ready?.then(() => {
        if (takenOut.has(a)) return;
        sendUp(thread, a);
        void pictures.keep(thread, attachedTo(thread));
      });
    },
    onAttachments: (all) => { if (selectedThreadId) void pictures.keep(selectedThreadId, all); },
    onRunCommand: (text, attachments, videos) => {
      if (selectedThreadId) draftStore.clear(selectedThreadId);
      void runSlashCommand(text, attachments, videos);
    },
    commandTakesFiles: (word) => word === "/spawn" && hub.hasFeature("spawnAttachments"),
    onDraftChange: (text) => {
      if (selectedThreadId) draftStore.set(selectedThreadId, text);
    },
    filesStay: () => selectedThreadId.includes("~"),
    onInterrupt: () => {
      stopTurn(selectedThreadId);
    },
    onComplete: (text, caret) => hub.rpc<Completion>("composer.complete", {text, caret, thread: selectedThreadId}),
    onQueryMentions: async (q, kind, before) => {
      try {
        const res = await hub.rpc<{ items?: MentionItem[] }>("mentions.list", { q, kind, before, limit: 10, thread: selectedThreadId });
        return res.items ?? [];
      } catch {
        return [];
      }
    },
    onResolveSkills: async (text) => {
      if (!selectedThreadId || !hub.hasFeature("skillrefs")) return [];
      try {
        const res = await hub.rpc<{ refs?: MessageRef[] }>("mentions.resolve", { thread: selectedThreadId, text });
        return res.refs ?? [];
      } catch {
        return [];
      }
    },
    onToggleVoice: () => { void voice.toggle(); },
    onCyclePlanMode: () => {
      const th = threads.find((x) => x.id === selectedThreadId) ?? null;
      const pm = effectivePlanMode(th);
      if (!pm || !selectedThreadId) return;
      if (pm.interaction !== "plan") {
        applyPlanModeRpc("thread.planonce", { thread: selectedThreadId, on: true });
      } else if (pm.once) {
        applyPlanModeRpc("thread.pick", { thread: selectedThreadId, action: "interaction", value: "plan" });
      } else {
        applyPlanModeRpc("thread.pick", { thread: selectedThreadId, action: "interaction", value: "default" });
      }
    },
    onSetPlanMode: (mode) => {
      if (!selectedThreadId) return;
      if (mode === "once") {
        applyPlanModeRpc("thread.planonce", { thread: selectedThreadId, on: true });
      } else if (mode === "always") {
        applyPlanModeRpc("thread.pick", { thread: selectedThreadId, action: "interaction", value: "plan" });
      } else {
        applyPlanModeRpc("thread.pick", { thread: selectedThreadId, action: "interaction", value: "default" });
      }
    },
    getFavoriteModels: () => favoriteModels,
    onLoadModelPicker: async () => {
      if (!selectedThreadId) return null;
      return hub.rpc("thread.picker", { thread: selectedThreadId });
    },
    reconcilePickerSnapshot: (snap) =>
      selectedThreadId ? permissionMode.reconcilePickerSnapshot(selectedThreadId, snap) : snap,
    onSelectModel: async (provider, model) => {
      if (!selectedThreadId) return;
      const gen = threadGen;
      const tid = selectedThreadId;
      try {
        const res = await hub.rpc<{ thread?: ThreadItem }>("thread.model", { thread: tid, provider, model });
        if (gen !== threadGen || selectedThreadId !== tid) return;
        if (res.thread) {
          const idx = threads.findIndex((x) => x.id === res.thread!.id);
          if (idx >= 0) threads[idx] = res.thread;
          else threads.unshift(res.thread);
          sidebar.setData(projects, threads, bots, rooms);
          chat.updateThreadMeta(res.thread);
          updateHeader();
          composer.setState(true, res.thread.state === "working");
        }
      } catch (e) {
        if (gen === threadGen && selectedThreadId === tid) {
          composer.showError(e instanceof Error ? e.message : "Could not switch model");
        }
      }
    },
    onLoadAgentModels: (provider) => hub.rpc("thread.picker", { thread: selectedThreadId, provider }),
    isRunning: () => threads.find((x) => x.id === selectedThreadId)?.state === "working",
    onSetModel: async (deck, to) => {
      const tid = selectedThreadId;
      if (!tid) return;
      const took = (res: { thread?: ThreadItem }): void => {
        if (!res.thread) return;
        const idx = threads.findIndex((x) => x.id === tid);
        if (idx >= 0) threads[idx] = res.thread;
        sidebar.setData(projects, threads, bots, rooms);
        if (selectedThreadId !== tid) return;
        chat.updateThreadMeta(res.thread);
        updateHeader();
        composer.setState(true, res.thread.state === "working");
      };
      const send = (): Promise<{ thread?: ThreadItem }> =>
        setDeck<ThreadItem>(deck, to, hub.hasFeature("modelSet"), (...[method, params]) =>
          method === "thread.pick" ? hub.rpc(method, { ...params, thread: tid }) : hub.rpc(method, { ...params, thread: tid }), took);
      const { runtime } = deck.request(to);
      if (runtime === undefined) { await send(); return; }
      // the whole Set is the approval change: what is written from now on waits until the hub has taken it, and is not sent when it refuses
      let why: unknown = null;
      await setPermission(tid, runtime, async () => { try { return await send(); } catch (e) { why = e ?? new Error(); throw e; } });
      if (why) throw why;
    },
    onSelectEffort: async (effort) => {
      if (!selectedThreadId) return;
      const gen = threadGen;
      const tid = selectedThreadId;
      try {
        const res = await hub.rpc<{ thread?: ThreadItem }>("thread.pick", { thread: tid, action: "effort", value: effort });
        if (gen !== threadGen || selectedThreadId !== tid) return;
        if (res.thread) {
          const idx = threads.findIndex((x) => x.id === res.thread!.id);
          if (idx >= 0) threads[idx] = res.thread;
          else threads.unshift(res.thread);
          sidebar.setData(projects, threads, bots, rooms);
          chat.updateThreadMeta(res.thread);
          updateHeader();
        }
      } catch (e) {
        if (gen === threadGen && selectedThreadId === tid) {
          composer.showError(e instanceof Error ? e.message : "Could not set effort");
        }
      }
    },
    onSelectPermission: async (runtime) => { if (selectedThreadId) await setPermission(selectedThreadId, runtime); },
    onToggleFavorite: async (provider, model, on) => {
      const res = await hub.rpc<{ favorites?: string[] }>("models.favorite", { provider, model, on });
      if (Array.isArray(res.favorites)) {
        favoriteModels = res.favorites;
        return favoriteModels;
      }
      return null;
    },
    onFetchUsage: async () => {
      if (!selectedThreadId) return null;
      return hub.rpc<{ usage?: import("./usage-popover").UsagePayload | null; combo?: import("./usage-popover").UsageCombo | null }>(
        "thread.usage",
        { thread: selectedThreadId },
      );
    },
    onUsageAction: (act) => {
      if (act === "compact") {
        void sendMessage("/compact", []);
      } else if (act === "accounts") {
        openAccounts();
      }
    },
    onBudgetAction: (action, value) => {
      if (!selectedThreadId) return;
      const tid = selectedThreadId;
      void hub.rpc("thread.budget", { thread: tid, action, value })
        .then(() => { if (selectedThreadId === tid) void openThread(tid); })
        .catch((e) => {
          if (selectedThreadId === tid) {
            composer.showError(e instanceof Error ? e.message : "Could not update task budget");
          }
        });
    },
    onQuotaAction: (action) => {
      if (!selectedThreadId) return;
      const tid = selectedThreadId;
      void hub.rpc("thread.quota", { thread: tid, action })
        .then(() => { if (selectedThreadId === tid) void openThread(tid); })
        .catch((e) => {
          if (selectedThreadId === tid) {
            composer.showError(e instanceof Error ? e.message : "Could not update quota pause");
          }
        });
    },
  });

  voice = new VoiceController(hub, {
    getThreadId: () => selectedThreadId,
    getDraft: () => composer.getDraft(),
    getCaret: () => composer.getCaret(),
    setDraft: (text, caret) => composer.dictate(text, caret),
    setRecording: (active) => composer.setVoiceRecording(active),
    setLevel: (level) => composer.setVoiceLevel(level),
    showError: (msg) => composer.showError(msg),
  });

  function activeSidebarWidth(): number {
    const style = window.getComputedStyle(sidebarEl);
    if (style.display === "none" || style.position === "fixed") return 0;
    return sidebarEl.getBoundingClientRect().width;
  }

  function applyViewerWidth(): void {
    if (viewerFullscreen || viewerWidthPx === null || window.innerWidth <= 600) {
      rightAreaEl.style.width = "";
      return;
    }
    const railW = railEl.getBoundingClientRect().width || 72;
    const sideW = activeSidebarWidth();
    viewerWidthPx = clampWebViewerWidth(
      window.innerWidth,
      window.innerWidth - railW - viewerWidthPx,
      railW,
      sideW
    );
    rightAreaEl.style.width = `${viewerWidthPx}px`;
  }

  function syncRightArea(): void {
    const viewerOpen = activeRailKind !== "";
    const splitOpen = viewerOpen && secondaryRailKind !== "";
    const panelOpen = mgmt.isOpen();
    if (!viewerOpen || activeRailKind !== "mech") {
      viewerFullscreen = false;
    }
    rightAreaEl.classList.toggle("bp-hidden", !viewerOpen && !panelOpen);
    rightAreaEl.classList.toggle("bp-has-viewer", viewerOpen);
    rightAreaEl.classList.toggle("bp-has-split", splitOpen);
    rightAreaEl.classList.toggle("bp-has-mgmt", panelOpen);
    rightAreaEl.classList.toggle("bp-viewer-wide", viewerOpen && (activeRailKind === "mech" || splitOpen));
    body.classList.toggle("bp-has-viewer", viewerOpen);
    body.classList.toggle("bp-viewer-fullscreen", viewerFullscreen);
    splitDividerEl.classList.toggle("bp-hidden", !splitOpen);
    secondaryViewerEl.classList.toggle("bp-hidden", !splitOpen);
    applyViewerWidth();
  }

  let dragActive = false;
  const onResizeMove = (ev: PointerEvent): void => {
    if (!dragActive) return;
    const railW = railEl.getBoundingClientRect().width || 72;
    const sideW = activeSidebarWidth();
    viewerWidthPx = clampWebViewerWidth(window.innerWidth, ev.clientX, railW, sideW);
    rightAreaEl.style.width = `${viewerWidthPx}px`;
  };
  const endResizeDrag = (): void => {
    if (!dragActive) return;
    dragActive = false;
    document.body.classList.remove("bp-resizing");
    window.removeEventListener("pointermove", onResizeMove);
    window.removeEventListener("pointerup", endResizeDrag);
    window.removeEventListener("pointercancel", endResizeDrag);
  };
  resizeHandleEl.addEventListener("pointerdown", (ev) => {
    if (ev.button !== 0 || viewerFullscreen) return;
    ev.preventDefault();
    dragActive = true;
    document.body.classList.add("bp-resizing");
    try { resizeHandleEl.setPointerCapture(ev.pointerId); } catch {}
    window.addEventListener("pointermove", onResizeMove);
    window.addEventListener("pointerup", endResizeDrag);
    window.addEventListener("pointercancel", endResizeDrag);
  });
  resizeHandleEl.addEventListener("dblclick", () => {
    viewerWidthPx = null;
    rightAreaEl.style.width = "";
  });
  window.addEventListener("resize", () => {
    if (viewerWidthPx !== null && !viewerFullscreen) applyViewerWidth();
  });

  const mgmt = new LazyMgmtStrip(rightTopEl, rightAreaEl, {
    hub,
    getThreadId: () => selectedThreadId,
    getThreadGen: () => threadGen,
    onSendText: (text) => { void sendMessage(text); },
    onInsertDraft: (text) => { putInDraft(text); composer.focus(); },
    onOpenChange: () => syncRightArea(),
  });

  function putInDraft(text: string): void {
    const body = text.trim();
    if (!body) return;
    const cur = composer.getDraft();
    const prefix = !cur || cur.endsWith("\n\n") ? "" : cur.endsWith("\n") ? "\n" : "\n\n";
    composer.setDraft(`${cur}${prefix}${body}\n\n`);
  }
  /** A picture of a viewer with its words: a message like one the composer sends. */
  async function sendViewPicture(text: string, png: Blob): Promise<void> {
    if (!selectedThreadId || activeViewerThread() !== selectedThreadId) throw new Error(t("gpui.redline.error", "Could not send the markup"));
    if (!hub.hasFeature("images")) throw new Error(t("gpui.redline.error", "Could not send the markup"));
    await sendMessage(text, [{ name: "markup.png", mime: "image/png", bytes: png.size, data: "", previewUrl: URL.createObjectURL(png), key: pictureKey(), blob: png, ready: Promise.resolve() }]);
  }

  function renameThread(th: ThreadItem): void {
    const next = window.prompt("Rename thread", th.title || "");
    if (!next || !next.trim()) return;
    void hub.rpc<{ thread?: ThreadItem }>("thread.act", { thread: th.id, action: "rename", title: next.trim() })
      .then((res) => {
        if (res.thread) {
          threads = threads.map((x) => (x.id === res.thread!.id ? res.thread! : x));
          updateHeader();
          void refreshSections();
      void focusView.refresh();
        }
      })
      .catch((e) => {
        composer.showError(e instanceof Error ? e.message : "Could not rename thread");
      });
  }

  function executePaletteAction(act: PaletteAction): void {
    switch (act.type) {
      case "project":
        openProjectHome(act.id);
        break;
      case "thread":
        if (act.msg) void openThreadAt(act.id, act.msg);
        else void openThread(act.id);
        break;
      case "rail":
        if (!selectedThreadId && act.id !== "terminal") break;
        if (railShows(viewerController, activeRailKind, act.id)) closeViewer();
        else openViewer(act.id);
        break;
      case "thread-act":
        if (selectedThreadId) void runThreadAct(selectedThreadId, act.action);
        break;
      case "new-thread":
        void createThread(act.projectId);
        break;
      case "new-project":
        if (menu.matches(":popover-open")) menu.hidePopover();
        if (!addProject.isOpen()) addProject.open({ mode: "folder" });
        break;
      case "new-chat":
        void createThread(CHATS);
        break;
      case "move-project":
        if (selectedThreadId) openMoveToProject(selectedThreadId);
        break;
      case "rename": {
        const th = threads.find((x) => x.id === selectedThreadId);
        if (th) renameThread(th);
        break;
      }
      case "prev-thread":
      case "next-thread": {
        const list = threads.filter((x) => !x.archived && !x.swarm);
        if (list.length < 2) break;
        const idx = list.findIndex((x) => x.id === selectedThreadId);
        const step = act.type === "next-thread" ? 1 : -1;
        const next = list[(idx < 0 ? 0 : idx + step + list.length) % list.length];
        if (next) void openThread(next.id);
        break;
      }
      case "command":
        if (act.runDirectly) {
          void runSlashCommand(act.word);
        } else {
          composer.beginCommand(act.word);
          composer.focus();
        }
        break;
      case "improvements":
        void openImprovementsModal();
        break;
      case "sidebar-act":
        void hub.rpc("sidebar.act", { action: act.action, value: act.value })
          .then(() => refreshSections())
          .catch(() => {});
        break;
      case "settings":
        void settings.open();
        break;
      case "sidebar":
        sidebarEl.classList.toggle("bp-sidebar-open");
        sidebarEl.classList.toggle("bp-sidebar-collapsed");
        break;
      case "streamer":
        setStreamer(!isStreamerOn());
        break;
    }
  }

  const palette = new CommandPalette(root, {
    getState: () => ({
      selectedThreadId,
      threads,
      projects,
      bots,
      railItems,
      commands: helloCommands,
      streamerOn: isStreamerOn(),
      sections: sections ?? undefined,
    }),
    onSearch: async (q) => {
      if (!hub.hasFeature("search")) return { threads: [], projects: [], messages: [] };
      return hub.rpc<PaletteSearchResult>("search", { q, limit: 20 });
    },
    onExecute: executePaletteAction,
  });

  function refreshCreate() {
    const group = t("project.create.group", "New");
    menuLabel.textContent = group;
    menuButton.setAttribute("aria-label", group);
    function item(el: HTMLButtonElement, label: string, id: string, hint = shortcut(id)) {
      el.textContent = label;
      if (hint) {
        const key = document.createElement("span");
        key.textContent = hint;
        el.append(key);
      }
    }
    item(threadItem, t("thread.new", "New thread"), "new");
    item(projectItem, t("project.create.menu", "New project…"), "new-project");
    item(chatItem, t("chats.new.noproject", "New chat (no project)"), "new-chat", newChatKeyHint());
  }
  /** One create control, always where it can be seen: in the sidebar's head while that shows, else in the top bar. */
  function placeCreate() {
    const slot = getComputedStyle(sidebarEl).display === "none" ? createTop : sidebar.createSlot;
    if (menuButton.parentElement === slot) return;
    if (menu.matches(":popover-open")) menu.hidePopover();
    slot.append(menuButton, menu);
  }
  placeCreate();
  new ResizeObserver(placeCreate).observe(sidebarEl);
  refreshCreate();
  window.addEventListener("bp-keybinds-changed", refreshCreate);
  const addProject = new LazyAddProjectDialog(root, {
    hub,
    onMoved: (project, warning) => {
      void refreshSections();
      void focusView.refresh();
      if (homeProjectId === project) {
        openProjectHome(project, true);
        projectHome.showWarning(warning);
      } else if (warning) window.alert(warning);
    },
    onProjectAdded: (project) => {
      // as a phone does after project.add (no starter thread from the hub): its first thread, opened
      void refreshSections();
      void focusView.refresh();
      if (project.id) void createThread(project.id);
    },
    onCloneDone: (job) => {
      void refreshSections();
      void focusView.refresh();
      if (job.thread) void openThread(job.thread);
    },
  });

  async function openRailAction(id: string, asSplit: boolean): Promise<void> {
    if (id === "commands") {
      palette.open();
      return;
    }
    if (homeProjectId) {
      const pid = homeProjectId;
      let hostId = projectHostThread.get(pid) || `project-home-${pid}`;
      if (hostId.startsWith("project-home-") && projectRailNeedsEnsure(id) && hub.hasFeature("rail.project")) {
        try {
          const res = await hub.rpc<{ rail?: RailEntry[]; has?: RailHas; host?: string }>("viewer.rail", {
            project: pid,
            page: id,
            system: true,
            ensure: true,
          });
          if (homeProjectId !== pid) return;
          if (typeof res.host === "string" && res.host) {
            hostId = res.host;
            projectHostThread.set(pid, hostId);
          }
          if (Array.isArray(res.rail)) {
            railItems = res.rail;
            rail.setItems(res.rail);
          }
          void refreshSections();
      void focusView.refresh();
          void loadHomeThreads(pid, homeGen);
        } catch {
          return;
        }
      }
      if (asSplit && activeRailKind) {
        if (railShows(secondaryViewerController, secondaryRailKind, id)) closeSecondaryViewer(true);
        else if (activeRailKind !== id) openSecondaryViewer(new PaneDestination(id), hostId, true);
        return;
      }
      if (railShows(viewerController, activeRailKind, id)) closeViewer(true, true);
      else openViewer(id, hostId, undefined, true);
      return;
    }
    if (!selectedThreadId) return;
    if (asSplit && activeRailKind) {
      if (railShows(secondaryViewerController, secondaryRailKind, id)) closeSecondaryViewer(true);
      else if (activeRailKind !== id) openSecondaryViewer(new PaneDestination(id), selectedThreadId, true);
      return;
    }
    if (railShows(viewerController, activeRailKind, id)) closeViewer(true, true);
    else openViewer(id, selectedThreadId, undefined, true);
  }

  const rail = new RailView(
    railEl,
    (id) => { void openRailAction(id, false); },
    (id) => { void openRailAction(id, true); }
  );

  let homeInfo: HomeInfo | null = null;
  let fleetInfo: FleetInfo | null = null;
  let presenceInfo: PresenceInfo | null = null;
  let noProvider: NoProviderNotice | null = null;
  async function openMachineTerminal(link: string,name: string) {
    const url = assetUrl("terminal.js");
    const mod: typeof import("./viewers/terminal") = await import(url);
    mod.openMachineTerminal(hub,link,name);
  }

  const focusView = new FocusView(hub, (snap) => {
    focusBtn.hidden = !snap.enabled;
    focusBtn.style.display = snap.enabled ? "" : "none";
    const n = snap.pendingCount ?? 0;
    focusBadge.hidden = !snap.enabled || n <= 0;
    focusBadge.textContent = n > 0 ? String(n) : "";
    sidebar.setExecutiveFocus(Boolean(snap.enabled), n, () => { void focusView.open(); });
  });

  connectKeys((method,params)=>hub.rpc(method,{...params}));
  const settings = new LazySettingsModal(root, {
    onEnterpriseRead: () => (hub.hasFeature("enterprise") ? (op) => hub.rpc("enterprise", { op }) : undefined),
    onGetCats: () => ({ bots, first: (bots.find((b) => b.thread === selectedThreadId) ?? bots.find((b) => b.uber))?.id ?? null }),
    onGetRig: async (look, color, mood) => (await hub.rpc<{ parts?: import("./cat-lounge").RigPart[] }>("cat.rig", { look, color, mood })).parts ?? [],
    onGetApprovalGrants: async () => {
      const res = await hub.rpc<{ grants?: import("./permissions-grants").PersonalApprovalGrantView[] }>("approval.grants.get", {});
      return res.grants ?? [];
    },
    onRevokeApprovalGrant: async (id) => {
      const res = await hub.rpc<{ grants?: import("./permissions-grants").PersonalApprovalGrantView[] }>("approval.grants.revoke", { id });
      return res.grants ?? [];
    },
    onGetFocusSettings: async () => {
      const snap = await focusView.refresh();
      return { enabled: snap.enabled, soloCalendar: snap.soloCalendar, rhythm: snap.rhythm };
    },
    onSetFocusSetting: async (key, value) => {
      await hub.rpc("focus.setting.set", { key, value });
      const snap = await focusView.refresh();
      return { enabled: snap.enabled, soloCalendar: snap.soloCalendar, rhythm: snap.rhythm };
    },
    onLoadDevices: async () => {
      const res = await hub.rpc<{ rows?: SettingsRow[] }>("devices.page", {});
      return res.rows ?? [];
    },
    machineSetup: {
      allowed: () => hub.getState() === "connected" && hub.hasFeature("machineSetupOwner"),
      page: () => hub.rpc("machines.setup.page", {}),
      act: request => hub.rpc("machines.setup.act", {...request}),
      terminal: (link,name) => void openMachineTerminal(link,name),
    },
    onMachineTerminal: openMachineTerminal,
    onGetHome: () => homeInfo,
    onGetHubName: () => hostDisplayName,
    onGetFleet: () => fleetInfo,
    onGetNoProvider: () => noProvider,
    onGetHostEditor: async () => {
      const thread = selectedThreadId || (homeProjectId && `project-home-${homeProjectId}`);
      if (!thread) return null;
      const info = await hub.rpc<{editor?:string}>("files.reveal", {thread, path:"", how:"editor-info"});
      return info.editor ?? null;
    },
    onGetThemePref: () => themePref,
    onSetThemePref: (next) => {
      themePref = next;
      try {
        if (next === "auto") localStorage.removeItem("bp.theme.pref");
        else localStorage.setItem("bp.theme.pref", next);
      } catch { /* ignore */ }
      applyEffectiveTheme();
    },
    onGetHubTheme: () => hubTheme,
    onGetNotifySound: () => notifySound.isEnabled(),
    onSetNotifySound: (on) => { notifySound.setEnabled(on); },
    onNotifyVolume: (pct) => { if (pct !== undefined) notifySound.setVolume(pct); return notifySound.getVolume(); },
    onTestNotifySound: () => notifySound.playTest(),
    onGetLocalePref: () => localePref,
    onSetLocalePref: (next) => {
      localePref = next;
      try {
        if (next === "auto") {
          localStorage.removeItem("bp.locale");
          document.cookie = "bp_locale=; Path=/; SameSite=Lax; Max-Age=0";
        } else {
          localStorage.setItem("bp.locale", next);
          document.cookie = `bp_locale=${next}; Path=/; SameSite=Lax; Max-Age=31536000`;
        }
      } catch { /* ignore */ }
      applyEffectiveLocale();
    },
    hasRing: () => hub.hasFeature("ringnotes"),
    onRingList: async (q) => parseRingList(await hub.rpc("ring.list", { q })),
    onRingHear: async (note, engine) => { await hub.rpc("ring.hear", { note, engine }); },
    hasMcp: () => hub.hasFeature("mcpsettings"),
    onMcpPage: async (ui, fields) => hub.rpc("mcp.page", { ui, fields }),
    onMcpAct: async (action, value, ui, fields, extra) => hub.rpc("mcp.page.act", { action, value, ui, fields, ...(extra ?? {}) }),
    hasSkills: () => hub.hasFeature("skillsettings"),
    hasSandbox: () => hub.hasFeature("sandbox"),
    onSandboxPage: async () => hub.rpc<SandboxPage>("sandbox.page", {}),
    onSandboxAct: sandboxAct,
    onSandboxChanged: () => sandboxBadge.soon(0),
    onLoadLimits: async (editors, labs) => hub.rpc("limits.get", {editors, labs, thread:selectedThreadId}),
    onInstallBlood: async version => { await hub.rpc("kicad.blood.install", { version, consent: true }); },
    onCancelBlood: async () => { await hub.rpc("kicad.install.cancel", {}); },
    onAccountsPage: async () => hub.rpc("accounts.page", {}),
    onAccountsUsage: () => (hub.hasFeature("accounts.usage") ? (frame) => hub.rpc("accounts.usage", { frame }) : undefined),
    onAccountView: async (profile) => hub.rpc("account.view", { profile }),
    onAccountAct: async (params) => hub.rpc("account.act", params),
    onSetLimit: async (key, value) => {
      await hub.rpc("limits.set", { key, value });
    },
    onOpenThread: (id) => { void openThread(id); },
    onLoadPushStatus: async () => hub.rpc("push.status", {}),
    onNotifyAct: async (action, value, fields) => {
      await hub.rpc("notify.page.act", { action, value, fields: fields ?? {} });
    },
    onPushTest: async (force) => hub.rpc("push.test", { force }),
    onHubUpdateStatus: async () => hub.rpc("update.status", {}),
    onHubUpdateAct: async (act) => {
      if (act === "cancel") return hub.rpc("update.cancel", {});
      if (act === "now") return hub.rpc("update.now", {});
      if (act === "later") return hub.rpc("update.later", {});
      // `ask`: this page offers Restart & install itself, so a look installs nothing that automatic updates would not
      return hub.rpc("update.check", { ask: true });
    },
    onFleetUpdateStatus: async () => hub.rpc("fleet.update.status", {}),
    onFleetUpdateStart: async (machines, providers, retryFailed) => hub.rpc("fleet.update.start", { ...(machines ? { machines } : {}), ...(providers ? { providers } : {}), ...(retryFailed ? { retryFailed: true } : {}) }),
    onFleetUpdateCancel: async () => hub.rpc("fleet.update.cancel", {}),
    onFleetUpdateSettings: async (patch) => hub.rpc("fleet.update.settings", patch),
    onOpenChange: (open) => {
      if (!open) composer.invalidateModelPicker();
      sendDeskLook();
    },
    onLogout: () => signOut(async () => {
      await pictures.forget(); // the computer may be somebody else's
      sidebarSaver.stop();
      try { clearSidebarCache(window.localStorage); } catch { /* ignore */ }
      clearMirrorRefreshTimer();
      sendGuards.clear();
      permissionMode.clearRemembered();
      hub.disconnect();
      window.location.replace("/");
    }),
  }, hub);
  const viewerPrefetchGate = new ViewerPrefetchGate((run) => {
    requestAnimationFrame(() => {
      const ric = (window as unknown as { requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number }).requestIdleCallback;
      if (ric) ric(run, { timeout: 2000 });
      else window.setTimeout(run, 250);
    });
  }, () => prefetchViewerPane());
  let prefetched = false;
  function scheduleIdlePrefetch(): void {
    if (prefetched) return;
    prefetched = true;
    const run = () => { settings.prefetch(); mgmt.prefetch(); swarmView.prefetch(); addProject.prefetch(); composer.prefetchUsage(); viewerPrefetchGate.markBasePrefetched(); };
    requestAnimationFrame(() => {
      const ric = (window as unknown as { requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number }).requestIdleCallback;
      if (ric) ric(run, { timeout: 1500 });
      else window.setTimeout(run, 200);
    });
  }
  const onboardResumeEl = document.createElement("button");
  onboardResumeEl.type = "button";
  onboardResumeEl.className = "bp-ob-resume-banner bp-hidden";
  onboardResumeEl.setAttribute("data-testid", "ob-resume-banner");
  onboardResumeEl.addEventListener("click", () => { void onboard.open("resume"); });
  sidebarEl.prepend(onboardResumeEl);

  let onboardAccountsPanel: AccountsPanel | null = null;
  let onboardAccountsGen = 0;
  let onboardAccountsOf = "";
  /** the press that waits for the accounts chunk */
  let onboardSignIn = false;
  const onboard = new LazyOnboardOverlay({
    rpc: (method, params) => hub.rpc(method, params),
    onOpen: () => { settings.prefetch(); },
    onClose: (land) => {
      onboardAccountsGen++;
      onboardAccountsPanel?.dispose();
      onboardAccountsPanel = null;
      onboardAccountsOf = "";
      onboardSignIn = false;
      sendDeskLook();
      void loadLists().then(() => {
        if (!land) return;
        if (land.kind === "thread") {
          void openThread(land.id);
        } else if (land.kind === "bot") {
          const b = bots.find((x) => x.id === land.id);
          if (b?.thread) void openThread(b.thread);
        }
      });
    },
    onOpenAccounts: () => { void settings.open("accounts"); },
    onResumeChange: (resume) => {
      if (resume?.label) {
        onboardResumeEl.textContent = trs(resume.label);
        onboardResumeEl.classList.remove("bp-hidden");
      } else {
        onboardResumeEl.classList.add("bp-hidden");
      }
    },
    mountConnectPanel: (host, provider, pressed) => {
      // setup draws itself again after every check: the box, its sign-in and what is typed in it stay
      if (onboardAccountsPanel && onboardAccountsOf === provider) {
        host.replaceChildren(onboardAccountsPanel.root);
        if (pressed) void onboardAccountsPanel.begin(provider);
        return;
      }
      if (pressed) onboardSignIn = true;
      if (onboardAccountsOf !== provider) { onboardAccountsOf = provider; onboardSignIn = !!pressed; }
      const gen = ++onboardAccountsGen;
      onboardAccountsPanel?.dispose();
      onboardAccountsPanel = null;
      settings.mountAccountsPanel(
        host,
        {
          page: () => hub.rpc("accounts.page", {}),
          view: (profile) => hub.rpc("account.view", { profile }),
          act: async (params) => {
            const res = await hub.rpc("account.act", params);
            onboard.recheck();
            return res;
          },
          hubName: () => hostDisplayName,
        },
        () => gen === onboardAccountsGen && onboard.isOpen(),
        (panel) => {
          onboardAccountsPanel = panel;
          if (onboardSignIn) { onboardSignIn = false; void panel.begin(provider); }
        },
      );
    },
  }, () => hub.getState() === "connected");
  const deskPresence = new DeskPresenceTracker();

  function activeViewedThread(): string {
    if (homeProjectId || selectedSwarmId || settings.isOpen()) return "";
    return selectedThreadId;
  }

  function sendDeskLook(force = false): void {
    if (hub.getState() !== "connected" || !hub.hasFeature("look")) return;
    const thread = activeViewedThread();
    const focused = document.visibilityState === "visible" && document.hasFocus();
    const payload = deskPresence.poll(thread, focused, Date.now(), force);
    if (!payload) return;
    void hub.rpc("desk.look", { ...payload }).catch(() => {});
  }

  function noteDeskInteraction(): void {
    if (hub.getState() !== "connected" || !hub.hasFeature("look")) return;
    const thread = activeViewedThread();
    const focused = document.visibilityState === "visible" && document.hasFocus();
    const payload = deskPresence.noteInteraction(thread, focused, Date.now());
    if (!payload) return;
    void hub.rpc("desk.look", { ...payload }).catch(() => {});
  }

  const hiddenDefer = new HiddenDefer(() => typeof document !== "undefined" && document.hidden, {
    onHiddenSections: () => { void refreshSections(); },
  });
  function refreshQueueOnPush(thread: string): void {
    if (hiddenDefer.defer("queue")) return;
    void refreshQueue(thread);
  }
  function refreshBots(): void {
    void hub.rpc<{ bots?: BotItem[]; rooms?: RoomItem[] }>("bots.list", {}).then((res) => {
      bots = res.bots ?? [];
      rooms = res.rooms ?? [];
      sidebar.setData(projects, threads, bots, rooms);
    }).catch(() => undefined);
  }
  document.addEventListener("visibilitychange", () => {
    sendDeskLook();
    if (document.hidden) return;
    const stale = hiddenDefer.flush();
    for (const kind of stale) {
      if (kind === "sections") {
        notifySound.rebase();
        void refreshSections();
        focusView.refreshSoon();
        if (m7LiveEl.childElementCount > 0 && Date.now() - m7AskedAt >= M7_AGAIN_MS) void refreshM7Live();
      } else if (kind === "rail") {
        const target = currentRailTarget();
        if (target) void refreshRail(target, threadGen);
      } else if (kind === "queue") {
        if (selectedThreadId) void refreshQueue(selectedThreadId);
      } else if (kind === "sandbox") {
        if (selectedThreadId) sandboxBadge.soon(0);
      } else if (kind === "bots") {
        refreshBots();
      }
    }
  });
  window.addEventListener("focus", () => sendDeskLook());
  window.addEventListener("blur", () => sendDeskLook());
  window.addEventListener("keydown", () => noteDeskInteraction(), { passive: true });
  window.addEventListener("pointerdown", () => noteDeskInteraction(), { passive: true });
  window.addEventListener("wheel", () => noteDeskInteraction(), { passive: true });
  window.addEventListener("touchstart", () => noteDeskInteraction(), { passive: true });
  window.setInterval(() => sendDeskLook(), DESK_LOOK_BEAT_MS);
  function applyNoProvider(next: NoProviderNotice | null): void {
    noProvider = next;
    chat.setNoProvider(next);
    if (settings.isOpen()) void settings.refresh();
  }
  function openAccounts(): void {
    void settings.openToAccounts();
  }
  /** Stop. The agent goes on when that did not reach the hub, so it is said. */
  function stopTurn(thread: string): void {
    if (thread) void hub.rpc("turn.interrupt", { thread }).catch(sayFailed(thread));
  }
  /** What was pressed in `thread` did not get through: said while that thread is open. */
  function sayFailed(thread: string): (e: unknown) => void {
    return (e) => { if (thread === selectedThreadId) showSendError(e, "Not connected to hub"); };
  }
  function showSendError(err: unknown, fallback: string): void {
    const rawMsg = err instanceof Error ? err.message : fallback;
    const rpcErr = err instanceof HubRpcError ? err : null;
    const code = rpcErr?.code;
    const machine = rpcErr?.machine;
    const msg =
      code === "no_provider_remote" && machine
        ? t(
            "provider.notice.senderr.remote",
            "No AI provider connected on {machine}. Open Settings → Accounts on {machine} to connect Claude, Codex, Antigravity, or another provider.",
          ).replaceAll("{machine}", machine)
        : rawMsg;
    composer.showError(
      msg,
      isLocalNoProviderError(rawMsg, code)
        ? { label: t("provider.notice.button", "Open Settings → Accounts"), onClick: openAccounts }
        : undefined,
    );
  }

  pinBtn.addEventListener("click", () => {
    const th = threads.find((x) => x.id === selectedThreadId);
    if (th) void runThreadAct(th.id, th.pinned ? "unpin" : "pin");
  });
  settleBtn.addEventListener("click", () => {
    const th = threads.find((x) => x.id === selectedThreadId);
    if (th) void runThreadAct(th.id, th.settled ? "unsettle" : "settle");
  });
  const threadContext = new ThreadContextDialog(root, (thread, decision) =>
    decision ? hub.rpc("thread.context.mcp", { thread, ...decision }) : hub.rpc("thread.context", { thread }));
  threadMenuBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    const th = threads.find((x) => x.id === selectedThreadId);
    if (!th) return;
    if (!threadMenuPop.classList.contains("bp-hidden")) {
      threadMenuPop.classList.add("bp-hidden");
      return;
    }
    const items: Array<{ label: string; danger?: boolean; testId?: string; run: () => void }> = [
      {
        label: "Rename…",
        run: () => renameThread(th),
      },
      {
        label: t("thread.move_machine", "Move to machine…"),
        testId: "thread-menu-move-machine",
        run: () => {
          const isRemote = th.id.includes("~");
          const targets: Array<{ label: string; value: string; note?: string }> = [];
          if (isRemote) {
            targets.push({ label: "This machine (here)", value: `${th.id}\u001f@here` });
          } else {
            const hereName = (hub.hello?.name || "").toLowerCase();
            for (const m of fleetInfo?.machines ?? []) {
              const name = (m.name || "").trim();
              const mid = (m.mid || "").trim();
              if (!name && !mid) continue;
              if (mid === "here" || mid === "local" || (hereName && name.toLowerCase() === hereName)) continue;
              const to = name || mid;
              const offline = m.state === "away" || m.state === "off" || m.state === "offline";
              targets.push({
                label: name || mid,
                value: `${th.id}\u001f${to}`,
                note: offline ? "Offline — will queue until back" : undefined,
              });
            }
          }
          openMoveToMachine(th.id, targets);
        },
      },
      { label: th.pinned ? t("menu.unpin", "Unpin") : t("menu.pin", "Pin"), run: () => { void runThreadAct(th.id, th.pinned ? "unpin" : "pin"); } },
      { label: th.settled ? t("phone.unsettle", "Unsettle") : t("menu.settle", "Settle"), run: () => { void runThreadAct(th.id, th.settled ? "unsettle" : "settle"); } },
      { label: th.archived ? "Unarchive" : "Archive", run: () => { void runThreadAct(th.id, th.archived ? "unarchive" : "archive"); } },
      {
        label: "Delete",
        danger: true,
        run: () => {
          if (window.confirm("Delete this thread?")) void runThreadAct(th.id, "delete");
        },
      },
    ];
    const me = bots.find((b) => b.thread === th.id && b.mode);
    if (me) {
      const mode = me.mode === "worker" ? "coordinator" : "worker";
      items.unshift({
        label: mode === "worker" ? t("bots.mode.do.chat", "Do long work in this chat") : t("bots.mode.do.own", "Do long work in its own threads"),
        testId: "bot-mode",
        run: () => { void hub.rpc("bot.mode", { bot: me.id, mode }).then(() => { me.mode = mode; }).catch(sayFailed(th.id)); },
      });
    }
    if (hub.hasFeature("threadContext")) items.unshift({ label: t("thread.context.title", "Context & Prompt"), run: () => threadContext.open(th.id) });
    const frag = document.createDocumentFragment();
    for (const it of items) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-popover-item" + (it.danger ? " danger" : "");
      if (it.testId) btn.setAttribute("data-testid", it.testId);
      btn.textContent = it.label;
      btn.addEventListener("click", () => {
        threadMenuPop.classList.add("bp-hidden");
        it.run();
      });
      frag.appendChild(btn);
    }
    threadMenuPop.replaceChildren(frag);
    threadMenuPop.classList.remove("bp-hidden");
  });
  document.addEventListener("click", () => threadMenuPop.classList.add("bp-hidden"));

  async function openImprovementsModal(): Promise<void> {
    const backdrop = document.createElement("div");
    backdrop.className = "bp-modal-backdrop";
    backdrop.setAttribute("data-testid", "improvements-modal");
    const modal = document.createElement("div");
    modal.className = "bp-modal";
    const head = document.createElement("div");
    head.className = "bp-modal-head";
    const h2 = document.createElement("h2");
    h2.textContent = t("gpui.improvements", "Improvements");
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "icon";
    closeBtn.textContent = "×";
    closeBtn.setAttribute("aria-label", t("common.close", "Close"));
    let releaseTrap: (() => void) | null = null;
    const closeModal = () => { releaseTrap?.(); releaseTrap = null; backdrop.remove(); };
    closeBtn.addEventListener("click", closeModal);
    head.append(h2, closeBtn);
    const bodyEl = document.createElement("div");
    bodyEl.className = "bp-modal-body";
    bodyEl.textContent = "Loading…";
    modal.append(head, bodyEl);
    backdrop.appendChild(modal);
    closeOutside(backdrop, closeModal);
    root?.appendChild(backdrop);
    releaseTrap = trapDialog(modal, { onEscape: closeModal, label: h2.textContent || "" });

    try {
      const res = await hub.rpc<{ project?: string; projects?: Array<{ id: string; title?: string; name?: string }> }>("improvements.projects", {});
      const list = res.projects ?? [];
      if (list.length === 0) {
        bodyEl.textContent = "No projects available for Improvements.";
        return;
      }
      const frag = document.createDocumentFragment();
      for (const p of list) {
        const row = document.createElement("div");
        row.className = "bp-set-row";
        const info = document.createElement("div");
        info.className = "bp-set-info";
        info.textContent = p.title || p.name || p.id;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = p.id === res.project ? "primary" : "";
        btn.textContent = p.id === res.project ? "Active" : "Select";
        btn.addEventListener("click", () => {
          void hub.rpc("improvements.project", { project: p.id })
            .then(closeModal)
            .catch(() => {});
        });
        row.append(info, btn);
        frag.appendChild(row);
      }
      bodyEl.replaceChildren(frag);
    } catch (e) {
      bodyEl.textContent = e instanceof Error ? e.message : "Could not load Improvements.";
    }
  }

  /** Move to project…: a chat that belongs to no project goes to the project picked, with all it says (`thread.move_project`). */
  function openMoveToProject(threadId: string): void {
    const th = threads.find((x) => x.id === threadId);
    const backdrop = document.createElement("div");
    backdrop.className = "bp-modal-backdrop";
    backdrop.setAttribute("data-testid", "move-project-modal");
    const modal = document.createElement("div");
    modal.className = "bp-modal";
    const head = document.createElement("div");
    head.className = "bp-modal-head";
    const h2 = document.createElement("h2");
    h2.textContent = t("chats.move", "Move to project…");
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "icon";
    closeBtn.textContent = "×";
    closeBtn.setAttribute("aria-label", t("common.close", "Close"));
    let releaseTrap: (() => void) | null = null;
    const closeModal = () => { releaseTrap?.(); releaseTrap = null; backdrop.remove(); };
    closeBtn.addEventListener("click", closeModal);
    head.append(h2, closeBtn);
    const bodyEl = document.createElement("div");
    bodyEl.className = "bp-modal-body";
    const note = document.createElement("div");
    note.className = "bp-move-note";
    note.textContent = th?.title || "";
    const err = document.createElement("div");
    err.className = "bp-move-err";
    bodyEl.append(note);
    const list = moveTargets(projects);
    if (list.length === 0) {
      const none = document.createElement("div");
      none.textContent = t("chats.move.none", "No project to move it to. Add a project first.");
      bodyEl.appendChild(none);
    }
    for (const p of list) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "bp-move-row";
      row.textContent = p.title || p.id;
      row.setAttribute("data-testid", `move-project-${p.id}`);
      row.addEventListener("click", () => {
        void hub.rpc<{ thread?: ThreadItem }>("thread.move_project", { thread: threadId, project: p.id })
          .then((res) => {
            if (res.thread) threads = threads.map((x) => (x.id === res.thread!.id ? res.thread! : x));
            else threads = threads.map((x) => (x.id === threadId ? { ...x, project: p.id } : x));
            sidebar.setData(projects, threads, bots, rooms);
            updateHeader();
            void refreshSections();
      void focusView.refresh();
            closeModal();
          })
          .catch((e) => { err.textContent = e instanceof Error ? e.message : "Could not move the chat"; });
      });
      bodyEl.appendChild(row);
    }
    bodyEl.appendChild(err);
    modal.append(head, bodyEl);
    backdrop.appendChild(modal);
    closeOutside(backdrop, closeModal);
    root?.appendChild(backdrop);
    releaseTrap = trapDialog(modal, { onEscape: closeModal, label: h2.textContent || "" });
  }

  /** Move to machine…: move or continue a thread on another paired machine (`thread.move_machine`). */
  function openMoveToMachine(
    threadId: string,
    targets: Array<{ label: string; value: string; note?: string }>,
  ): void {
    const th = threads.find((x) => x.id === threadId);
    const backdrop = document.createElement("div");
    backdrop.className = "bp-modal-backdrop";
    backdrop.setAttribute("data-testid", "move-machine-modal");
    const modal = document.createElement("div");
    modal.className = "bp-modal";
    const head = document.createElement("div");
    head.className = "bp-modal-head";
    const h2 = document.createElement("h2");
    h2.textContent = t("thread.move_machine", "Move to machine…");
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "bp-modal-close";
    closeBtn.textContent = "×";
    closeBtn.setAttribute("aria-label", t("common.close", "Close"));
    let releaseTrap: (() => void) | null = null;
    const closeModal = () => { releaseTrap?.(); releaseTrap = null; backdrop.remove(); };
    closeBtn.addEventListener("click", closeModal);
    head.append(h2, closeBtn);

    const bodyEl = document.createElement("div");
    bodyEl.className = "bp-modal-body";
    const intro = document.createElement("p");
    intro.className = "bp-move-note";
    intro.textContent = th?.title
      ? `Move "${th.title}" with its conversation context and git state to another paired machine.`
      : "Move this thread with its conversation context and git state to another paired machine.";
    const noteInput = document.createElement("input");
    noteInput.type = "text";
    noteInput.placeholder = "Optional handoff note for the agent…";
    noteInput.className = "bp-input";
    noteInput.setAttribute("data-testid", "move-machine-note");
    noteInput.style.cssText = "width:100%;margin-bottom:10px;padding:6px 8px;box-sizing:border-box;";
    const err = document.createElement("div");
    err.className = "bp-form-err";
    bodyEl.append(intro, noteInput);

    for (const target of targets) {
      const to = target.value.includes("\u001f") ? target.value.split("\u001f")[1] : target.value;
      const row = document.createElement("button");
      row.type = "button";
      row.className = "bp-move-row";
      row.setAttribute("data-testid", `move-machine-target-${to}`);
      row.textContent = target.note ? `${target.label} (${target.note})` : target.label;
      row.addEventListener("click", () => {
        row.disabled = true;
        err.textContent = "";
        void hub.rpc<{ state?: string; thread?: string; note?: string; machine?: string }>("thread.move_machine", {
          thread: threadId,
          to,
          note: noteInput.value.trim(),
          queue_if_away: true,
        })
          .then((res) => {
            closeModal();
            void refreshSections();
      void focusView.refresh();
            if (res.state === "moved" && res.thread) {
              void openThread(res.thread);
            }
          })
          .catch((e) => {
            row.disabled = false;
            err.textContent = e instanceof Error ? e.message : "Could not move thread";
          });
      });
      bodyEl.appendChild(row);
    }

    bodyEl.appendChild(err);
    modal.append(head, bodyEl);
    backdrop.appendChild(modal);
    closeOutside(backdrop, closeModal);
    root?.appendChild(backdrop);
    releaseTrap = trapDialog(modal, { onEscape: closeModal, label: h2.textContent || "" });
  }

  focusBtn.addEventListener("click", () => { void focusView.open(); });
  impBtn.addEventListener("click", () => { void openImprovementsModal(); });
  cmdBox.addEventListener("click", () => palette.open());
  settingsBtn.addEventListener("click", () => { void settings.open(); });
  sideToggle.addEventListener("click", () => {
    sidebarEl.classList.toggle("bp-sidebar-open");
    sidebarEl.classList.toggle("bp-sidebar-collapsed");
  });
  // the dimmed chat beside an open drawer is the drawer's own ::after: a press there closes the drawer and reaches nothing under it
  const onDim = (e: MouseEvent) => e.target === sidebarEl && e.clientX >= sidebarEl.getBoundingClientRect().right;
  let dimPress = false;
  sidebarEl.addEventListener("pointerdown", (e) => { dimPress = onDim(e); });
  sidebarEl.addEventListener("click", (e) => { if (dimPress && onDim(e)) sidebarEl.classList.remove("bp-sidebar-open"); });

  /** The bot whose own thread `th` is, when the bots are known. */
  function botCrumb(th: ThreadItem | null | undefined): BotItem | undefined {
    return th?.bot ? bots.find((b) => b.id === th.bot) : undefined;
  }

  function updateHeader(): void {
    // a project's home or swarm board is on show: the bar names it and offers nothing of a thread
    const sw = !homeProjectId && selectedSwarmId ? swarmView.currentRoom() : null;
    const th = homeProjectId || selectedSwarmId ? null : threads.find((x) => x.id === selectedThreadId) ?? null;
    const proj = homeProjectId
      ? projectOf(homeProjectId) ?? { id: homeProjectId, title: homeProjectId }
      : sw?.project
        ? projectOf(sw.project)
        : th ? projectOf(th.project) : undefined;
    if (homeProjectId && proj) projectHome.setTitle(proj.title);
    // a chat that belongs to no project says so where a project's name would be
    const chat = !homeProjectId && !selectedSwarmId && th?.project === CHATS;
    projCrumbTargetId = projectCrumbTarget({
      homeProjectId,
      selectedSwarmId,
      swarmProject: sw?.project,
      threadProject: th?.project,
      projects,
      hasProjectHome: hub.hasFeature("projecthome"),
    });
    // a bot's own thread: the bot, by name, where a project would be; a press opens it
    const owner = homeProjectId || selectedSwarmId ? undefined : botCrumb(th);
    projCrumb.textContent = owner ? owner.name : chat ? t("chats.title", "Chats") : (proj?.title ?? "");
    projCrumb.classList.toggle("bp-hidden", !proj && !chat && !owner);
    projCrumb.classList.toggle("is-clickable", Boolean(projCrumbTargetId || owner));
    // on a phone's width a project's name gives way; the bot a thread belongs to stays
    for (const e of [projCrumb, sep2]) e.classList.toggle("bp-hide-phone", !owner);
    // and a bot's chat keeps its menu, which has the bot's long-work mode
    topActs.classList.toggle("bp-hide-phone", !bots.some((b) => b.mode && b.thread === th?.id));
    projCrumb.disabled = !projCrumbTargetId && !owner;
    if (projCrumbTargetId) {
      const tip = t("web.home.open", "Open project home");
      projCrumb.title = tip;
      projCrumb.setAttribute("aria-label", `${tip}: ${proj?.title ?? projCrumbTargetId}`);
    } else {
      projCrumb.removeAttribute("title");
      projCrumb.removeAttribute("aria-label");
    }
    placeCrumb.textContent = th?.mark?.label ? `· ${th.mark.label}` : "";
    placeCrumb.title = th?.mark?.name ?? "";
    placeCrumb.classList.toggle("bp-hidden", !th?.mark?.label);
    sep1.classList.toggle("bp-hidden", !proj && !chat && !owner);
    sep2.classList.toggle("bp-hidden", !th && !selectedSwarmId);
    threadCrumb.textContent = selectedSwarmId
      ? (sw?.name || selectedSwarmId)
      : (th ? (th.title || "Untitled thread") : "");

    const pm = effectivePlanMode(th);
    sendDeskLook();
    composer.setPlanMode(pm);
    if (!pm || pm.phase === "off") {
      planTopBadge.classList.add("bp-hidden");
      planTopBadge.classList.remove("is-exec");
      planTopBadge.textContent = "";
    } else {
      planTopBadge.classList.remove("bp-hidden");
      planTopBadge.classList.toggle("is-exec", pm.phase === "executing");
      planTopBadge.title = t("gpui.planmode.tip", "Plan before acting (1 turn, always, or off)");
      planTopBadge.textContent = pm.phase === "armed" && pm.once
        ? t("gpui.planmode.top.once", "Plan (1 turn)")
        : pm.phase === "armed"
          ? t("gpui.mgmt.plan.tab", "Plan")
          : pm.phase === "planning"
            ? t("gpui.planmode.top.planning", "Planning")
            : pm.phase === "pending"
              ? t("gpui.planmode.top.pending", "Review plan")
              : t("gpui.planmode.top.executing", "Building plan");
    }

    stateBox.classList.toggle("bp-hidden", !th);
    topActs.classList.toggle("bp-hidden", !th);
    if (th) {
      stateDot.className = `bp-dot ${stateDotClass(th)}`;
      const rawState = th.status || th.state || "idle";
      stateWord.textContent = rawState === "active" ? "working" : rawState;
      pinLbl.textContent = th.pinned ? t("menu.unpin", "Unpin") : t("menu.pin", "Pin");
      settleLbl.textContent = th.settled ? t("phone.unsettle", "Unsettle") : t("menu.settle", "Settle");
      const extra = th as ThreadItem & { ctxPct?: number; contextPct?: number };
      composer.setModelChip(th.chip || th.model || "default", th.provider, extra.ctxPct ?? extra.contextPct, th.chipResetAt);
      composer.setMemory(th.memory);
      composer.setSuggestion(th.id, th.suggest, th.state === "working");
    } else {
      composer.setModelChip("default");
      composer.setMemory(null);
      composer.setSuggestion("", "");
    }
  }

  function closeSecondaryViewer(persist = true): void {
    if (!secondaryRailKind) return;
    secondaryRailKind = "";
    secondaryDestination = undefined;
    secondaryViewerEl.classList.add("bp-hidden");
    splitDividerEl.classList.add("bp-hidden");
    secondaryViewerController?.close();
    rail.setActive(activeRailKind, "");
    syncRightArea();
    if (persist) saveHostPaneState();
  }

  function closeViewer(notifyHub = true, persist = true): void {
    railGen++;
    if (secondaryRailKind) {
      const promoted = secondaryDestination ?? new PaneDestination(secondaryRailKind);
      const hostId = activeViewerThread();
      closeSecondaryViewer(false);
      if (hostId) {
        openDestination(promoted, hostId, persist);
        return;
      }
    }
    activeRailKind = "";
    primaryDestination = undefined;
    viewerFullscreen = false;
    rail.setActive("", "");
    viewerEl.classList.add("bp-hidden");
    viewerController?.close();
    syncRightArea();
    if (persist) saveHostPaneState();
    const targetThread = activeViewerThread();
    if (notifyHub && targetThread && hub.getState() === "connected") {
      void hub.rpc("viewer.watch", { thread: targetThread, kind: "" }).catch(() => {});
    }
  }

  /** A web or mail address an agent opened. A browser lets a page open one by itself only when the person allows its pop-ups; else the link shows at the foot of the page for half a minute. */
  function openAgentLink(url: string): void {
    if (!/^(https?:\/\/|mailto:)/i.test(url)) return;
    document.querySelector(".bp-agent-link")?.remove();
    const opened = window.open(url, "_blank");
    if (opened) { opened.opener = null; return; }
    const a = outsideLink(document.body, url, url);
    a.classList.add("bp-agent-link");
    a.addEventListener("click", () => a.remove());
    setTimeout(() => a.remove(), 30_000);
  }

  function triggerRouteOpen(url: string, downloadName?: string): void {
    const a = document.createElement("a");
    a.href = url;
    if (downloadName) a.download = downloadName;
    else {
      a.target = "_blank";
      a.rel = "noopener noreferrer";
    }
    document.body.appendChild(a);
    a.click();
    a.remove();
  }

  function viewerKindForPath(path: string): string {
    const ext = path.split(".").pop()?.toLowerCase() ?? "";
    if (ext === "kicad_pcb" || ext === "pcbdoc") return "board";
    if (ext === "kicad_sch" || ext === "schdoc") return "schematic";
    if (isSolidCraftCad(path)) return "mech";
    return "files";
  }

  async function handleMessageLink(href: string, project?: string): Promise<void> {
    const directShare = parseShareRoute(href);
    if (directShare) {
      triggerRouteOpen(directShare);
      return;
    }
    try {
      const res = await hub.rpc<{
        kind?: string;
        thread?: string;
        msg?: string;
        project?: string;
        room?: string;
        swarm?: boolean;
        path?: string;
        line?: number;
        route?: string;
        name?: string;
        note?: string;
      }>("link.resolve", {
        url: href,
        thread: selectedThreadId,
        ...(project ? { project } : {}),
      });
      switch (res.kind) {
        case "thread":
          if (res.thread) void openThreadAt(res.thread, res.msg ?? "");
          break;
        case "project":
          if (res.project) openProjectHome(res.project);
          break;
        case "room": {
          const swarm = swarmOfRoomLink(res);
          if (swarm) openSwarm(swarm);
          else composer.showError(res.note || "That link does not open here.");
          break;
        }
        case "share": {
          const s = res.route ? parseShareRoute(res.route) : null;
          if (s) triggerRouteOpen(s);
          else composer.showError(res.note || "That link does not open here.");
          break;
        }
        case "file": {
          const targetThread = res.thread || selectedThreadId;
          const relPath = res.path || "";
          if (targetThread && relPath) {
            openViewer(viewerKindForPath(relPath), targetThread, { path: relPath, line: res.line || 0 });
          }
          break;
        }
        case "download":
          if (res.path) {
            triggerRouteOpen(`/file?path=${encodeURIComponent(res.path)}`, res.name || undefined);
          }
          break;
        default:
          composer.showError(res.note || "That link does not open here.");
          break;
      }
    } catch (e) {
      composer.showError(e instanceof Error ? e.message : "Could not open link.");
    }
  }

  function openViewer(
    kind: string,
    overrideThreadId?: string,
    target?: { path?: string; line?: number },
    persist = true,
    files?: DesignFiles,
  ): void {
    openDestination(new PaneDestination(kind, target), overrideThreadId, persist, files);
  }

  function openDestination(destination: PaneDestination, overrideThreadId: string | undefined, persist: boolean, files?: DesignFiles): void {
    const { rail: kind, target } = destination;
    const targetThread = overrideThreadId || activeViewerThread();
    if (!targetThread) return;
    if (popout.state()) {
      // the whole viewer pane is in its own window: every page (rail, file link, palette) opens there, never inline too;
      // Gerbers is shown under Board's button, so Board leaves it as it is
      const st = popout.state()!;
      const folded = railItems.some((it) => it.id === st.kind && it.under === kind);
      if (!folded || target) popout.retarget(kind, targetThread, target, threadTitleOf(targetThread) || undefined);
      popout.focus();
      return;
    }
    railGen++;
    if (kind === "board" || kind === "schematic" || kind === "3d") {
      lastDesignKind = kind;
    }
    if (secondaryRailKind === kind) {
      closeSecondaryViewer(false);
    }
    activeRailKind = kind;
    primaryDestination = destination;
    rail.setActive(kind, secondaryRailKind);
    viewerEl.classList.remove("bp-hidden");
    syncRightArea();
    if (persist) saveHostPaneState(targetThread);
    if (!viewerController) {
      viewerController = mountViewerPane(viewerEl, {
        hub,
        onPageChange: (page, _label, _file, path) => primaryDestination?.navigate(page, path),
        getThreadId: () => activeViewerThread(),
        closeViewer: () => closeViewer(true, true),
        onError: (msg) => composer.showError(msg),
        openLink: (href, project) => { void handleMessageLink(href, project); },
        setViewerFullscreen: (on) => {
          viewerFullscreen = resolveWebViewerFullscreen(viewerFullscreen, on, activeRailKind);
          syncRightArea();
        },
        isViewerFullscreen: () => viewerFullscreen,
        getSplitEntry: () => railLayoutEntry(railItems),
        openStudio: path => openViewer("3d", undefined, { path }),
        toggleSplit: path => {
          if (!activeViewerThread()) return;
          const kind = activeRailKind === "split" ? lastDesignKind : "split";
          openViewer(kind, undefined, path && kind !== "schematic" ? {path} : undefined);
        },
        getHostThread: () => activeHostThreadInfo(),
        onOpenThread: (id) => { void openThread(id); },
        insertDraft: putInDraft,
        sendPicture: sendViewPicture,
        ...(popout.supported ? { popOut: (k: string, tg?: { path?: string }) => popOutViewer(k, tg, false) } : {}),
      });
    }
    // PR #1367 rule (3): direct destination open replaces active watch without a separate stop first.
    viewerController.open(destination.page, targetThread, files ? { ...destination.target, files } : destination.target);
    viewerController.refreshHeader?.();
    scheduleRailRefresh();
  }

  function openSecondaryViewer(destination: PaneDestination, overrideThreadId?: string, persist = true): void {
    const kind = destination.rail;
    const targetThread = overrideThreadId || activeViewerThread();
    if (!targetThread || !activeRailKind || kind === activeRailKind) return;
    if (popout.state()) {
      popout.retarget(kind, targetThread);
      popout.focus();
      return;
    }
    secondaryRailKind = kind;
    secondaryDestination = destination;
    rail.setActive(activeRailKind, secondaryRailKind);
    secondaryViewerEl.classList.remove("bp-hidden");
    splitDividerEl.classList.remove("bp-hidden");
    syncRightArea();
    if (persist) saveHostPaneState(targetThread);
    if (!secondaryViewerController) {
      secondaryViewerController = mountViewerPane(secondaryViewerEl, {
        hub,
        onPageChange: (page, _label, _file, path) => secondaryDestination?.navigate(page, path),
        getThreadId: () => activeViewerThread(),
        closeViewer: () => closeSecondaryViewer(true),
        onError: (msg) => composer.showError(msg),
        openLink: (href, project) => { void handleMessageLink(href, project); },
        getHostThread: () => activeHostThreadInfo(),
        onOpenThread: (id) => { void openThread(id); },
        insertDraft: putInDraft,
        sendPicture: sendViewPicture,
        ...(popout.supported ? { popOut: (k: string, tg?: { path?: string }) => popOutViewer(k, tg, true) } : {}),
      });
    }
    secondaryViewerController.open(destination.page, targetThread, destination.target);
    secondaryViewerController.refreshHeader?.();
  }

  let railRefreshTimer = 0;
  function currentRailTarget(): string {
    const resolved = resolveRailTarget({ homeProjectId, selectedSwarmId, selectedThreadId });
    if (!resolved) return "";
    if (resolved.kind === "project") return `@project:${resolved.id}`;
    if (resolved.kind === "room") return `@room:${resolved.id}`;
    return resolved.id;
  }

  function scheduleRailRefresh(): void {
    const target = currentRailTarget();
    if (!target || !hub.hasFeature("rail")) return;
    if (hiddenDefer.defer("rail")) {
      if (railRefreshTimer) { window.clearTimeout(railRefreshTimer); railRefreshTimer = 0; }
      return;
    }
    if (railRefreshTimer) window.clearTimeout(railRefreshTimer);
    const gen = threadGen;
    railRefreshTimer = window.setTimeout(() => {
      railRefreshTimer = 0;
      if (hiddenDefer.defer("rail")) return;
      const cur = currentRailTarget();
      if (cur === target && gen === threadGen) {
        void refreshRail(target, gen);
      }
    }, 80);
  }

  async function refreshRail(threadId: string, gen: number): Promise<void> {
    if (!threadId || !hub.hasFeature("rail")) {
      if (gen === threadGen) {
        railItems = [];
        rail.setItems([]);
      }
      return;
    }
    const rGen = ++railGen;
    const isProject = threadId.startsWith("@project:");
    const projectId = isProject ? threadId.slice(9) : "";
    try {
      const prefer = isProject ? projectHostThread.get(projectId) || "" : "";
      const hasProjectRail = isProject && hub.hasFeature("rail.project");
      const params = isProject
        ? buildProjectRailParams(projectId, activeRailKind, prefer, hasProjectRail)
        : threadId.startsWith("@room:")
          ? { room: threadId.slice(6), page: activeRailKind, system: true }
          : { thread: threadId, page: activeRailKind, system: true };
      let res: {
        rail?: RailEntry[] | null;
        items?: RailEntry[];
        has?: RailHas;
        mode?: string;
        host?: string;
      };
      try {
        res = await hub.rpc("viewer.rail", params);
      } catch (err) {
        if (isProject && hasProjectRail) {
          res = await hub.rpc("viewer.rail", { thread: `project-home-${projectId}`, page: activeRailKind, system: true });
        } else {
          throw err;
        }
      }
      // PR #1367 rule (2): drop replies older than a newer thread or local rail selection.
      if (gen !== threadGen || rGen !== railGen) return;
      if (isProject && homeProjectId !== projectId) return;
      // Swarm rooms share the active thread's rail rather than collapsing to tools-only.
      if (res.mode === "swarm" && !Array.isArray(res.rail)) return;
      if (isProject && typeof res.host === "string" && res.host) {
        const prevHost = projectHostThread.get(projectId) || "";
        projectHostThread.set(projectId, res.host);
        if (!prevHost && !activeRailKind) {
          restoreHostPaneState(res.host);
        }
      }
      const items = Array.isArray(res.rail) ? res.rail : Array.isArray(res.items) ? res.items : [];
      railItems = items;
      rail.setItems(items);
      viewerController?.refreshHeader?.();
      secondaryViewerController?.refreshHeader?.();
      // PR #1367 rule (1): reconcile open page against `has`, never against entry state.
      if (res.has) {
        viewerController?.reconcileHas?.(res.has);
        secondaryViewerController?.reconcileHas?.(res.has);
        if (popout.state()?.thread === activeViewerThread()) popout.reconcileHas(res.has);
        if (secondaryRailKind && !hasForKind(res.has, secondaryRailKind)) {
          closeSecondaryViewer(true);
        }
        if (activeRailKind && !hasForKind(res.has, activeRailKind)) {
          closeViewer(true, true);
        }
      }
    } catch {
      if (gen === threadGen && rGen === railGen) {
        railItems = [];
        rail.setItems([]);
      }
    }
  }

  function firstSectionThreadId(list: SidebarSection[]): string {
    for (const sec of list) {
      if (sec.kind === "threads") {
        for (const r of sec.rows as SectionThreadRow[]) {
          if (!r.off && (r.nav || r.id) && !(r.nav || "").startsWith("@room:")) return r.nav || r.id;
        }
      } else if (sec.kind === "projects") {
        for (const p of sec.rows as SectionProjectRow[]) {
          for (const th of p.threads ?? []) {
            if (!th.off && (th.nav || th.id) && !(th.nav || "").startsWith("@room:")) return th.nav || th.id;
          }
        }
      }
    }
    return "";
  }

  function hasSectionThreadId(list: SidebarSection[], id: string): boolean {
    for (const sec of list) {
      if (sec.kind === "threads") {
        if ((sec.rows as SectionThreadRow[]).some((r) => (r.nav || r.id) === id)) return true;
      } else if (sec.kind === "projects") {
        for (const p of sec.rows as SectionProjectRow[]) {
          if ((p.threads ?? []).some((th) => (th.nav || th.id) === id)) return true;
        }
      }
    }
    return false;
  }

  const sidebarSaver = new SidebarSaver(() => {
    try {
      return saveSidebarCache(window.localStorage, {
        hostName: hostDisplayName || undefined,
        machines: machineList,
        sections,
        projects,
        threads,
        bots,
        rooms,
        shellHashes,
        openSectionFolds: Array.from(openSectionFolds),
      });
    } catch { return false; }
  }, () => threads.length + projects.length);
  window.addEventListener("pagehide", () => sidebarSaver.flush());
  document.addEventListener("visibilitychange", () => { if (document.hidden) sidebarSaver.flush(); });
  // Files on their way, and a draft the browser's store had no room for, are in this page only: closed or loaded again, it takes them along. The file viewer asks for its own unsaved edits; the browser puts one question for all.
  window.addEventListener("beforeunload", (e) => {
    if (hub.restarting || hub.over || opensProgram() || !(outgoing.carries() || uploads.going() || draftStore.onlyHere() || pictures.onlyHere())) return;
    e.preventDefault();
    e.returnValue = "";
  });

  function syncProjectsFromSections(list: SidebarSection[]): void {
    const out: ProjectItem[] = [];
    for (const sec of list) {
      if (sec.kind !== "projects" && sec.kind !== "waiting") continue;
      for (const p of sec.rows as SectionProjectRow[]) {
        if (sec.kind === "waiting" && p.kind !== "project" && !p.key) continue;
        out.push({ id: p.id, title: p.title, css: p.css, color: p.color });
      }
    }
    if (out.length === 0) return;
    // one machine picked: the sections name only its projects, and the rest are still there (a thread open in one keeps its title)
    const named = new Set(out.map((p) => p.id));
    projects = machinePick ? [...out, ...projects.filter((p) => !named.has(p.id))] : out;
  }

  /** The machine whose work the sidebar shows ("" every one), as this browser last picked it. */
  let machinePick = loadMachinePick();
  let machineList: unknown = null;
  let machineListSig = "";
  /** The switcher's chips as the hub sent them with the sections. A picked machine that is not linked any more is every machine again. */
  function setMachineList(raw: unknown): void {
    machineList = raw;
    const sig = JSON.stringify(machineChips(raw).map((m) => [m.value, m.on, m.away]));
    if (machineListSig && sig !== machineListSig) {
      composer.invalidateModelPicker();
    }
    machineListSig = sig;
    sidebar.setMachines(raw);
    if (machinePick && !machineChips(raw).some((m) => m.on && m.value === machinePick)) { machinePick = ""; saveMachinePick(""); }
  }

  let sidebarFilterQuery = "";
  let sidebarFilterTimer: number | null = null;

  const heldSections = new HeldReply();
  async function refreshSections(foldOnly = false): Promise<boolean> {
    if (!hub.hasFeature("sections")) return false;
    const gen = ++sectionsGen;
    try {
      const reqQuery = sidebarFilterQuery;
      const pick = machinePick;
      const res = await hub.rpcHeld<{ sections?: SidebarSection[]; tabs?: SideTab[]; machines?: unknown }>(heldSections, "sidebar.sections", {
        open: Array.from(openSectionFolds),
        ...(reqQuery ? { query: reqQuery } : {}),
        ...(pick ? { machine: pick } : {}),
      });
      if (gen !== sectionsGen) return true;
      setMachineList(res.machines);
      const list = Array.isArray(res.sections) ? res.sections : [];
      const tabs = Array.isArray(res.tabs) ? res.tabs : null;
      sections = list;
      notifySound.onSections(list);
      syncProjectsFromSections(list);
      sidebar.setData(projects, threads, bots, rooms, false);
      sidebar.setSections(list, bots, rooms, tabs, reqQuery);
      sidebarSaver.changed();
      if (foldOnly) return true;
      updateHeader();
      if (homeProjectId) void loadHomeThreads(homeProjectId, homeGen);
      if (selectedSwarmId) void swarmView.refresh(true);
      return true;
    } catch {
      return false;
    }
  }

  function scheduleSectionsRefresh(): void {
    if (!hub.hasFeature("sections")) return;
    if (hiddenDefer.defer("sections")) {
      if (sectionsRefreshTimer !== null) { window.clearTimeout(sectionsRefreshTimer); sectionsRefreshTimer = null; }
      return;
    }
    if (sectionsRefreshTimer !== null) window.clearTimeout(sectionsRefreshTimer);
    sectionsRefreshTimer = window.setTimeout(() => {
      sectionsRefreshTimer = null;
      if (hiddenDefer.defer("sections")) return;
      void refreshSections();
      focusView.refreshSoon();
      if (m7LiveEl.childElementCount > 0 && Date.now() - m7AskedAt >= M7_AGAIN_MS) void refreshM7Live();
    }, 150);
  }

  let workspaceLoaded = false;
  let workspaceTimedOut = false;
  let workspaceTimer: number | undefined;
  function waitForWorkspace(timeout: number): void {
    workspaceLoaded = false;
    workspaceTimedOut = false;
    window.clearTimeout(workspaceTimer);
    workspaceTimer = window.setTimeout(() => {
      if (workspaceLoaded) return;
      workspaceTimedOut = true;
      renderConnStatus(hub.getState());
    }, timeout);
  }

  let connection = 0;

  type ThreadOpenReply = {
    sub?: SubId;
    thread?: ThreadItem;
    ids?: string[];
    entries?: EntryItem[];
    next?: string | null;
    unanswered?: UnansweredNotice | null;
    rail?: { rail?: RailEntry[]; items?: RailEntry[]; has?: RailHas } | RailEntry[];
    work?: unknown;
    h?: Record<string, string>;
    paras?: unknown;
  };

  function haveForThread(threadId: string): Record<string, string> {
    const have: Record<string, string> = {};
    const cached = threadCache.get(threadId);
    if (cached) {
      for (const [k, v] of Object.entries(cached.hashes)) have[k] = v;
      for (const e of cached.entries) {
        if (e.h) have[e.id] = e.h;
      }
    }
    return have;
  }

  const earlyPushes = new EarlyPushBuffer();

  async function loadLists(): Promise<void> {
    const epoch = connection;
    threadSubId = null;
    earlyPushes.clear();

    let savedLastThread = "";
    try { savedLastThread = localStorage.getItem("bp.lastThread") || ""; } catch { /* ignore */ }
    const earlyId = pickEarlyOpenThread({
      hasOpen: hub.hasFeature("open"),
      selectedThreadId,
      homeProjectId,
      selectedSwarmId,
      urlHash: typeof window !== "undefined" ? window.location.hash : "",
      urlSearch: typeof window !== "undefined" ? window.location.search : "",
      savedLastThread,
    });
    const earlyOpen: EarlyThreadOpen<ThreadOpenReply> | null = earlyId
      ? beginEarlyOpen(
          earlyId,
          hub.rpc<ThreadOpenReply>("thread.open", {
            thread: earlyId,
            limit: 40,
            have: haveForThread(earlyId),
            system: true,
            ...askParas(),
          }),
          earlyPushes,
        )
      : null;
    const discardEarly = () => {
      settleEarlyOpen(earlyOpen, "", false, (sub) => {
        void hub.rpc("unsubscribe", { sub }).catch(() => {});
      }, earlyPushes);
    };

    const earlyReview: Promise<{ review?: ReviewBar | null }> | null =
      earlyId && hub.hasFeature("reviewmode")
        ? hub.rpc<{ review?: ReviewBar | null }>("thread.review", { thread: earlyId })
        : null;
    earlyReview?.catch(() => {});

    const botsPromise = hub.hasFeature("bots")
      ? hub.rpc<{ bots?: BotItem[]; rooms?: RoomItem[] }>("bots.list", {}).catch(() => null)
      : Promise.resolve(null);

    try {
    if (hub.hasFeature("shell")) {
      const have: Record<string, string> = {};
      for (const [k, v] of Object.entries(shellHashes)) {
        if ((k === "@sections" && (!sections || sections.length === 0)) || (k.startsWith("p:") && projects.length === 0)) continue;
        have[k] = v;
      }
      const [bRes, sRes] = await Promise.all([
        botsPromise,
        hub.rpc<{
          projects?: ProjectItem[];
          threads?: ThreadItem[];
          sections?: SidebarSection[] | { sections?: SidebarSection[]; tabs?: SideTab[]; machines?: unknown };
          tabs?: SideTab[];
          removed?: string[];
          h?: Record<string, string>;
          sub?: SubId;
        }>("shell.sync", { have, settled: 25, open: Array.from(openSectionFolds), ...(machinePick ? { machine: machinePick } : {}) }),
      ]);
      if (bRes) {
        bots = bRes.bots ?? [];
        rooms = bRes.rooms ?? [];
        botsKnown = true;
      }
      const removed = new Set(sRes.removed ?? []);
      const updatedPids = new Set((sRes.projects ?? []).map((p) => p.id));
      if (removed.size > 0 || updatedPids.size > 0) {
        projects = [
          ...projects.filter((p) => !removed.has(p.id) && !updatedPids.has(p.id)),
          ...(sRes.projects ?? []),
        ];
        threads = [
          ...threads.filter((t) => !removed.has(t.project) && !updatedPids.has(t.project)),
          ...(sRes.threads ?? []),
        ];
      } else if (Array.isArray(sRes.threads) && sRes.threads.length > 0) {
        const byId = new Map(threads.map((t) => [t.id, t]));
        for (const t of sRes.threads) byId.set(t.id, t);
        threads = Array.from(byId.values());
      }
      let tabs: SideTab[] | null | undefined = Array.isArray(sRes.tabs) ? sRes.tabs : undefined;
      if (sRes.sections !== undefined) {
        const list = Array.isArray(sRes.sections)
          ? sRes.sections
          : Array.isArray(sRes.sections?.sections)
            ? sRes.sections.sections
            : null;
        if (!Array.isArray(sRes.sections) && Array.isArray(sRes.sections?.tabs)) {
          tabs = sRes.sections.tabs;
        }
        if (!Array.isArray(sRes.sections)) setMachineList(sRes.sections?.machines);
        if (list) {
          sections = list;
          notifySound.onSections(list);
          syncProjectsFromSections(list);
        }
      }
      if (sRes.h) shellHashes = sRes.h;
      sidebar.setData(projects, threads, bots, rooms);
      sidebar.setSections(sections, bots, rooms, tabs);
      sidebarSaver.changed();
    } else if (hub.hasFeature("sections")) {
      const [bRes, secRes, tRes] = await Promise.all([
        botsPromise,
        hub.rpcHeld<{ sections?: SidebarSection[]; tabs?: SideTab[]; machines?: unknown }>(heldSections, "sidebar.sections", {
          open: Array.from(openSectionFolds),
          ...(machinePick ? { machine: machinePick } : {}),
        }).catch(() => null),
        hub.rpc<{ threads?: ThreadItem[] }>("threads.list", { limit: 200, archived: false }).catch(() => ({ threads: [] })),
      ]);
      if (bRes) {
        bots = bRes.bots ?? [];
        rooms = bRes.rooms ?? [];
      }
      threads = tRes.threads ?? [];
      if (secRes && Array.isArray(secRes.sections)) {
        let list = secRes.sections;
        setMachineList(secRes.machines);
        let tabs: SideTab[] | null = Array.isArray(secRes.tabs) ? secRes.tabs : null;
        // If all open project sections are empty but a folded section (e.g. Quiet) has projects,
        // expand it once so the user isn't left with a blank sidebar.
        const hasVisibleProj = list.some((s) => s.kind === "projects" && s.rows.length > 0);
        if (!hasVisibleProj) {
          const folded = list.find((s) => s.kind === "projects" && s.fold && s.toggle && (s.count ?? 0) > 0);
          if (folded?.toggle && !openSectionFolds.has(folded.toggle)) {
            openSectionFolds.add(folded.toggle);
            const reopened = await hub.rpcHeld<{ sections?: SidebarSection[]; tabs?: SideTab[] }>(heldSections, "sidebar.sections", {
              open: Array.from(openSectionFolds),
              ...(machinePick ? { machine: machinePick } : {}),
            }).catch(() => null);
            if (reopened && Array.isArray(reopened.sections)) {
              list = reopened.sections;
              if (Array.isArray(reopened.tabs)) tabs = reopened.tabs;
            }
          }
        }
        sections = list;
        syncProjectsFromSections(list);
        sidebar.setData(projects, threads, bots, rooms);
        sidebar.setSections(list, bots, rooms, tabs);
      } else {
        sections = null;
        const pRes = await hub.rpc<{ projects?: ProjectItem[] }>("projects.list", { limit: 100 });
        projects = pRes.projects ?? [];
        sidebar.setSections(null, bots, rooms);
        sidebar.setData(projects, threads, bots, rooms);
      }
      sidebarSaver.changed();
      await hub.rpc("subscribe", { topic: "lists" }).catch(() => {});
    } else {
      sections = null;
      const [bRes, pRes, tRes] = await Promise.all([
        botsPromise,
        hub.rpc<{ projects?: ProjectItem[] }>("projects.list", { limit: 100 }),
        hub.rpc<{ threads?: ThreadItem[] }>("threads.list", { limit: 200, archived: false }),
      ]);
      if (bRes) {
        bots = bRes.bots ?? [];
        rooms = bRes.rooms ?? [];
      }
      projects = pRes.projects ?? [];
      threads = tRes.threads ?? [];
      sidebar.setSections(null, bots, rooms);
      sidebar.setData(projects, threads, bots, rooms);
      sidebarSaver.changed();
      await hub.rpc("subscribe", { topic: "lists" }).catch(() => {});
    }
    } catch (err) {
      discardEarly();
      throw err;
    }

    if (connection !== epoch || hub.getState() !== "connected" || hub.restarting) {
      discardEarly();
      return;
    }
    workspaceLoaded = true;
    scheduleIdlePrefetch();
    window.clearTimeout(workspaceTimer);
    renderConnStatus(hub.getState());
    let targetId = selectedThreadId;
    if (!targetId) {
      const saved = savedLastThread;
      if (saved && ((sections && hasSectionThreadId(sections, saved)) || threads.some((x) => x.id === saved))) {
        targetId = saved;
      } else if (sections) {
        targetId = firstSectionThreadId(sections);
      }
      if (!targetId) {
        const candidate =
          threads.find((x) => !x.archived && !x.swarm && !x.settled) ??
          threads.find((x) => !x.archived && !x.swarm);
        targetId = candidate?.id ?? "";
      }
    }

    const canOpenTarget = Boolean(targetId && ((sections && hasSectionThreadId(sections, targetId)) || threads.some((x) => x.id === targetId)));
    const preloadedOpen = settleEarlyOpen(
      earlyOpen,
      canOpenTarget ? targetId : "",
      homeProjectId === "" && selectedSwarmId === "",
      (sub) => { void hub.rpc("unsubscribe", { sub }).catch(() => {}); },
      earlyPushes,
    );

    if (canOpenTarget) {
      // a reconnect while a project's home or a swarm is on show: the thread under it is opened again, the page stays
      await openThread(targetId, homeProjectId !== "" || selectedSwarmId !== "", preloadedOpen, undefined, preloadedOpen ? earlyReview : null, true);
    } else {
      selectedThreadId = ""; watchThreadBrowser(""); void sandboxBadge.refresh();
      composer.setPickerContext("");
      workStrip.set("", null);
      subView.moved("");
      queueStrip.set("", null);
      railItems = [];
      rail.setItems([]);
      composer.setState(false, false);
      updateHeader();
    }
    // still on show (nothing else was opened meanwhile): what it says is read again
    if (homeProjectId) openProjectHome(homeProjectId, true);
    if (selectedSwarmId) {
      sidebar.setSelected(`@room:${selectedSwarmId}`);
      swarmView.open(selectedSwarmId);
      void refreshRail(`@room:${selectedSwarmId}`, threadGen);
    }
  }

  function preDispatchForTasks(
    tasks: import("./bot-tasks").TaskRowView[],
  ): import("./bot-tasks").PreDispatchView | null {
    const reserved = tasks.find((row) => row.state === "reserved" && row.machine?.name);
    if (!reserved?.machine?.name) return null;
    const argProj = reserved.title_args?.find((a) => a.k === "project")?.v;
    const projectName = (typeof argProj === "string" && argProj) || projects[0]?.title || "";
    if (!projectName) return null;
    return {
      label_key: "task.predispatch.no.revision",
      args: [
        { k: "machine", v: reserved.machine.name },
        { k: "project", v: projectName },
      ],
      machine: reserved.machine,
      revision: reserved.revision,
    };
  }

  /** Finished paragraphs of a reply being written, from a hub that has them (live-paras.ts). */
  const askParas = () => (hub.hasFeature("paras") ? { paras: 1 } : {});

  async function openThread(
    threadId: string,
    keepPage = false,
    preloadedOpen: Promise<ThreadOpenReply> | null = null,
    showDesign?: (files?: DesignFiles) => void,
    preloadedReview: Promise<{ review?: ReviewBar | null }> | null = null,
    byPage = false, // the page opens it (first load, reconnect), not the person: an open drawer and model picker stay
  ): Promise<void> {
    if (!keepPage) { closeProjectHome(); closeSwarm(); }
    const matchedBot = bots.find((b) => b.thread === threadId);
    const taskGen = threadGen + 1;
    if (matchedBot) {
      void hub
        .rpc<{ tasks?: import("./bot-tasks").TaskRowView[] }>("bot.tasks.get", { bot_id: matchedBot.id })
        .then((res) => {
          const tasks = res.tasks ?? [];
          if (taskGen === threadGen && selectedThreadId === threadId) chat.setBotTasks(tasks, preDispatchForTasks(tasks));
        })
        .catch(() => {});
    } else {
      chat.setBotTasks([]);
    }
    if (selectedThreadId && selectedThreadId !== threadId) {
      voice.cancel();
      // After a history fetch keep the exact original page for instant paint.
      // Mixing the older cursor with that page's hashes would skip intervening rows.
      const held = seenOlderCursors.size === 0 ? chat.getEntries() : [];
      if (held.length > 0) {
        const prev = threadCache.get(selectedThreadId);
        threadCache.set(selectedThreadId, {
          entries: held,
          ids: prev?.ids ?? held.map((e) => e.id),
          olderCursor,
          review: prev?.review ?? null,
          unanswered: prev?.unanswered ?? null,
          rail: prev?.rail ?? railItems,
          hashes: prev?.hashes ?? {},
          work: prev?.work ?? null,
        });
      }
      threadCache.leave();
    }

    const gen = ++threadGen;
    railGen++;
    startReply(null);
    const prevSub = threadSubId;
    threadSubId = null;
    if (prevSub !== null) {
      void hub.rpc("unsubscribe", { sub: prevSub }).catch(() => {});
    }

    const otherThread = selectedThreadId !== threadId;
    const prevThreadId = selectedThreadId;
    selectedThreadId = threadId;
    if (otherThread) void sandboxBadge.refresh();
    if (otherThread) {
      const next = draftStore.switchThread(prevThreadId, threadId, composer.getDraft(), composer.getAttachments());
      const draft = next.text || askWords.recover(threadId);
      if (gen === 1) composer.openFirst(threadId, draftStore, draft);
      else {
        composer.setDraft(draft, false, false);
        composer.setAttachments(next.attachments);
      }
      composer.dismissPopup();
      composer.resetSkillPills();
      void bringPictures(threadId);
    }
    if (!byPage) composer.closeModelPicker();
    composer.setPickerContext(threadId);
    const cached = threadCache.get(threadId);
    olderCursor = cached?.olderCursor ?? null;
    olderInFlightCursor = null;
    olderInFlight = null;
    seenOlderCursors.clear();
    try { localStorage.setItem("bp.lastThread", threadId); } catch { /* ignore */ }
    sidebar.setSelected(threadId);
    if (!byPage) sidebarEl.classList.remove("bp-sidebar-open");
    updateHeader();

    let th = threads.find((x) => x.id === threadId) ?? null;
    if (!keepPage && th?.project) {
      projectHostThread.set(rawProjectId(th.project), threadId);
    }
    const files = showDesign ? designFiles(() => hub.rpc<DesignPaths>("viewer.files", { thread: threadId })) : undefined;
    if (!keepPage) {
      if (showDesign) showDesign(files);
      else restoreHostPaneState(threadId);
    }
    watchThreadBrowser(threadId);
    workStrip.set(threadId, cached?.work ?? null);
    subView.moved(threadId);
    queueStrip.set(threadId, null);
    void refreshQueue(threadId);
    if (cached) {
      seenByHub(threadId, cached.entries);
      const merged = [...cached.entries, ...localBubbles(threadId, cached.entries)];
      chat.setThread(th, merged, Boolean(cached.olderCursor), cached.review, cached.unanswered);
      wordsBack(cached.entries);
      railItems = cached.rail;
      rail.setItems(cached.rail);
    } else {
      chat.setLoading(th);
      railItems = [];
      rail.setItems([], hub.hasFeature("rail"));
    }
    composer.setState(true, th?.state === "working");

    const reviewReq = hub.hasFeature("reviewmode")
      ? new ParallelReview<ReviewBar>(
          preloadedReview ?? hub.rpc<{ review?: ReviewBar | null }>("thread.review", { thread: threadId }),
          () => gen === threadGen,
          (nextReview) => {
            const cur = threadCache.get(threadId);
            if (cur) cur.review = nextReview;
            chat.setReview(nextReview);
          },
        )
      : null;

    if (hub.hasFeature("open")) {
      const have = haveForThread(threadId);
      let res: ThreadOpenReply;
      try {
        res = await (preloadedOpen ?? hub.rpc<ThreadOpenReply>("thread.open", { thread: threadId, limit: 40, have, system: true, ...askParas() }));
      } catch (e) {
        if (preloadedOpen) earlyPushes.clear();
        if (gen === threadGen) {
          const msg = e instanceof Error && e.message ? e.message : "Could not load messages.";
          chat.setError(th, msg, () => { void openThread(threadId); });
        }
        return;
      }
      if (gen !== threadGen) {
        if (preloadedOpen) earlyPushes.clear();
        if (res.sub !== undefined && res.sub !== null) {
          void hub.rpc("unsubscribe", { sub: res.sub }).catch(() => {});
        }
        return;
      }
      threadSubId = res.sub ?? null;
      if (res.thread) {
        th = res.thread;
        const idx = threads.findIndex((x) => x.id === res.thread!.id);
        if (idx >= 0) threads[idx] = res.thread;
        else threads.unshift(res.thread);
        updateHeader();
        composer.setState(true, th.state === "working");
      }
      if ("next" in res) olderCursor = res.next ?? null;

      const byId = new Map<string, EntryItem>();
      if (cached) {
        for (const e of cached.entries) byId.set(e.id, e);
      }
      for (const e of res.entries ?? []) byId.set(e.id, e);
      const ids = res.ids ?? cached?.ids ?? (res.entries ?? []).map((e) => e.id);
      const entries = ids.map((id) => byId.get(id)).filter((e): e is EntryItem => Boolean(e));

      let nextRail = cached?.rail ?? [];
      if (res.rail !== undefined) {
        if (Array.isArray(res.rail)) {
          nextRail = res.rail;
        } else {
          nextRail = Array.isArray(res.rail?.rail)
            ? res.rail.rail
            : Array.isArray(res.rail?.items)
              ? res.rail.items
              : [];
          if (res.rail?.has) {
            viewerController?.reconcileHas?.(res.rail.has);
            if (popout.state()?.thread === threadId) popout.reconcileHas(res.rail.has);
            if (activeRailKind && !hasForKind(res.rail.has, activeRailKind)) {
              closeViewer(true);
            }
          }
        }
      }
      railItems = nextRail;
      rail.setItems(nextRail);
      viewerController?.refreshHeader?.();

      const review: ReviewBar | null = reviewReq ? reviewReq.resolveForThread(cached?.review ?? null) : (cached?.review ?? null);
      const unanswered = "unanswered" in res ? (res.unanswered ?? null) : (cached?.unanswered ?? null);
      const hashes = res.h ?? cached?.hashes ?? {};
      // sent only when it differs from what this tab holds (its hash is among `hashes`)
      const work = "work" in res ? parseWork(res.work) : (cached?.work ?? null);
      seenByHub(threadId, entries);
      threadCache.set(threadId, { entries, ids, olderCursor, review, unanswered, rail: nextRail, hashes, work });
      chat.setThread(th, [...entries, ...localBubbles(threadId, entries)], Boolean(olderCursor), review, unanswered);
      viewerPrefetchGate.markFirstThreadDrawn();
      wordsBack(entries);
      chat.setParas(parseParas(res.paras));
      workStrip.set(threadId, work);

      if (preloadedOpen) {
        for (const buffered of earlyPushes.take(threadId)) {
          applyThreadPush(buffered.event, buffered.payload);
        }
      }

      void watchMgmtForThread(threadId, gen, files);
      if (!keepPage) {
        viewerController?.refreshHeader?.();
        secondaryViewerController?.refreshHeader?.();
      }
      return;
    }

    let res: {
      thread?: ThreadItem;
      entries?: EntryItem[];
      next?: string | null;
      unanswered?: UnansweredNotice | null;
      budget?: unknown;
      quota?: unknown;
      tokChip?: string;
    };
    composer.closeUsagePopover();
    composer.setPauseNotices(null, null);
    try {
      res = await hub.rpc("thread.entries", { thread: threadId, limit: 40 });
    } catch (e) {
      if (gen === threadGen) {
        const msg = e instanceof Error && e.message ? e.message : "Could not load messages.";
        chat.setError(th, msg, () => { void openThread(threadId); });
      }
      return;
    }
    if (gen !== threadGen) return;
    if (res.thread) {
      const idx = threads.findIndex((x) => x.id === res.thread!.id);
      if (idx >= 0) threads[idx] = res.thread;
      else threads.unshift(res.thread);
      updateHeader();
    }
    const extraMeta = (res.thread ?? th) as (ThreadItem & { ctxPct?: number; contextPct?: number }) | null;
    composer.setUsageChip(res.tokChip, extraMeta?.ctxPct ?? extraMeta?.contextPct);
    composer.setPauseNotices(res.budget ?? null, res.quota ?? null);
    olderCursor = res.next ?? null;

    const review: ReviewBar | null = reviewReq ? reviewReq.resolveForThread(cached?.review ?? null) : (cached?.review ?? null);
    const entries = res.entries ?? [];
    seenByHub(threadId, entries);
    const unanswered = res.unanswered ?? null;
    threadCache.set(threadId, {
      entries,
      ids: entries.map((e) => e.id),
      olderCursor,
      review,
      unanswered,
      rail: cached?.rail ?? [],
      hashes: cached?.hashes ?? {},
    });
    chat.setThread(th, [...entries, ...localBubbles(threadId, entries)], Boolean(olderCursor), review, unanswered);
    viewerPrefetchGate.markFirstThreadDrawn();
    wordsBack(entries);

    try {
      const sub = await hub.rpc<{ sub?: SubId; paras?: unknown }>("subscribe", { topic: "thread", thread: threadId, ...askParas() });
      const subVal = sub.sub ?? null;
      if (subVal !== null) {
        if (gen !== threadGen) {
          void hub.rpc("unsubscribe", { sub: subVal }).catch(() => {});
          return;
        }
        threadSubId = subVal;
        chat.setParas(parseParas(sub.paras));
      }
    } catch { /* ignore */ }
    if (gen !== threadGen) return;

    if (!keepPage) void refreshRail(threadId, gen);
    void watchMgmtForThread(threadId, gen, files);
    if (!keepPage) {
      viewerController?.refreshHeader?.();
      secondaryViewerController?.refreshHeader?.();
    }
  }

  async function watchMgmtForThread(threadId: string, gen: number, shared?: DesignFiles): Promise<void> {
    if (!threadId || !hub.hasFeature("mgmt")) {
      if (gen === threadGen) mgmt.clear();
      return;
    }
    const th = threads.find((x) => x.id === threadId);
    let projectPath = th?.project ? (projects.find((p) => p.id === th.project)?.root ?? "") : "";
    if (!projectPath && hub.hasFeature("viewers")) {
      try {
        const files = shared ? await shared() : await hub.rpc<DesignPaths>("viewer.files", { thread: threadId });
        if (gen !== threadGen) return;
        projectPath = files.pcb || files.sch || files.root || "";
      } catch { /* ignore */ }
    }
    if (gen !== threadGen) return;
    if (projectPath) await mgmt.watchProject(projectPath);
    else mgmt.clear();
  }

  let goings = 0;
  /** Go to a message of the thread on show (go-to-entry.ts); another one asked for, or another thread, ends it. */
  async function goToEntry(id: string): Promise<void> {
    const gen = threadGen, going = ++goings;
    await wayToEntry(id, {
      wanted: () => gen === threadGen && going === goings,
      show: (m) => chat.goTo(m),
      cursor: () => olderCursor,
      older: loadOlderEntries,
      gone: () => composer.showError(t("android.message.gone", "That message is no longer in this thread.")),
    });
  }
  /** Open a thread at one of its messages (a search result, a link to a message). */
  async function openThreadAt(threadId: string, msg: string): Promise<void> {
    const opened = openThread(threadId), gen = threadGen;
    await opened;
    if (msg && gen === threadGen && selectedThreadId === threadId) await goToEntry(msg);
  }

  let olderInFlight: Promise<void> | null = null;
  /** The next older page, one at a time: who asks while one is on its way waits for that one. */
  function loadOlderEntries(until = ""): Promise<void> {
    if (olderInFlight) return olderInFlight;
    const read = readOlderEntries(until).finally(() => { if (olderInFlight === read) olderInFlight = null; });
    return (olderInFlight = read);
  }
  async function readOlderEntries(until: string): Promise<void> {
    if (!selectedThreadId || !olderCursor) {
      chat.clearLoadingOlder();
      return;
    }
    const gen = threadGen;
    const threadId = selectedThreadId;
    const cursor = olderCursor;
    if (olderInFlightCursor === cursor) return;
    if (seenOlderCursors.has(cursor)) {
      olderCursor = null;
      chat.setNoMoreOlder();
      return;
    }
    olderInFlightCursor = cursor;
    try {
      const res = await hub.rpc<{ entries?: EntryItem[]; next?: string | null }>("thread.entries", {
        thread: threadId,
        limit: 40,
        before: cursor,
        ...(until ? { until } : {}),
      });
      if (gen !== threadGen || selectedThreadId !== threadId) return;
      seenOlderCursors.add(cursor);
      const next = res.next ?? null;
      olderCursor = next && next !== cursor && !seenOlderCursors.has(next) ? next : null;
      chat.prependEntries(res.entries ?? [], Boolean(olderCursor));
      // ChatView owns the growing scrollback. Keep the original open page's
      // hashes, ids and cursor together until the thread is left.
    } catch {
      if (gen === threadGen && selectedThreadId === threadId) {
        chat.setOlderError("Could not load earlier messages");
      }
    } finally {
      if (olderInFlightCursor === cursor) olderInFlightCursor = null;
    }
  }

  const newThreads = new PressOnce();
  function createThread(projectId: string, select?: (id: string) => Promise<void>): Promise<void> { return newThreads.run(projectId, () => makeThread(projectId, select)); }
  async function makeThread(projectId: string, select?: (id: string) => Promise<void>): Promise<void> {
    try {
      const createParams = await permissionMode.newThreadParams(projectId);
      const res = await hub.rpc<{ thread?: ThreadItem }>("thread.create", createParams);
      if (res.thread) {
        threads = [res.thread, ...threads.filter((x) => x.id !== res.thread!.id)];
        sidebar.setData(projects, threads, bots, rooms);
        void refreshSections();
        void focusView.refresh();
        if (select) return await select(res.thread.id);
        await openThread(res.thread.id);
        composer.focus();
      }
    } catch (e) {
      showSendError(e, "Could not create thread");
    }
  }

  /** Reply on a message (feature `reply`): the message the composer's strip answers, for the selected thread only. */
  let replying: { id: string; text: string; role: "user" | "assistant" } | null = null;
  function replyLine(t0: string): string {
    return safeSlice(t0.split("\n").map((l) => l.trim()).find((l) => l.length > 0) ?? "", 200);
  }
  function startReply(r: { id: string; text: string; role: "user" | "assistant" } | null): void {
    replying = r;
    composer.setReply(
      r ? { who: r.role === "user" ? t("secret.you", "You") : t("model.col.agent", "Agent"), line: replyLine(r.text) } : null,
      () => { if (replying) void goToEntry(replying.id); },
      () => startReply(null),
    );
  }

  async function uploadAttachedFile(threadId: string, file: File, shown?: string, signal?: AbortSignal, moved?: (bytes: number) => void): Promise<{ name: string; path: string }> {
    // the composer's chip name (an unnamed pasted file has one of its own, e.g. document-1.pdf): the hub's chip and its kind come from it
    const name = shown || file.name || "video.mp4";
    return { name, path: await files.send(threadId, file, name, signal, moved) };
  }

  const outbox = new WebOutbox(typeof window !== "undefined" ? window.localStorage : null);
  const page = newPage();
  const sentOnce = new SentOnce(typeof window !== "undefined" ? window.localStorage : null, page);
  void claimLeft(sentOnce, page, navigator.locks, window.sessionStorage).then((left) => {
    for (const u of left) {
      const apply = () => {
        const here = u.thread === selectedThreadId;
        const text = draftWithEdit(here ? composer.getDraft() : draftStore.get(u.thread), u.text);
        draftStore.set(u.thread, text);
        if (here) composer.setDraft(text, false, false);
        // the thread may have been drawn already, with the message in it
        seenByHub(u.thread, threadCache.get(u.thread)?.entries ?? []);
      };
      if (u.thread === selectedThreadId) composer.afterComposition(apply);
      else apply();
    }
  }, () => { /* the words stay where they are, for the next page */ });
  const outgoing = new Outgoing();
  const pictureOf = new WeakMap<PictureUpload, PendingAttachment>();
  const takenOut = new WeakSet<PendingAttachment>();
  const whenBack = (fn: () => void) => hub.onState((state) => { if (state === "connected") fn(); });
  const uploads = new PictureUploads(browserLine(whenBack), (u) => {
    const a = pictureOf.get(u);
    if (!a) return;
    composer.showProgress(a);
    for (const m of outgoing.with(a)) noteOutgoing(m);
  });
  const files = new FileUploads({
    ...browserLine(whenBack, () => 0),
    online,
    asks: (signal) => fetch("/", { cache: "no-store", credentials: "same-origin", signal: AbortSignal.any([signal, AbortSignal.timeout(10_000)]) })
      .then(async (r) => { await r.text(); return r.ok; }).catch(() => false),
    key: pictureKey,
  }, () => t("upload.network", "the upload did not reach the hub"));
  hub.onState((state) => { if (state === "connected") { uploads.lineIsNew(); files.lineIsNew(); } });

  /** On its way to the hub, once; null for a hub that takes pictures inside the message only. */
  function sendUp(thread: string, a: PendingAttachment): PictureUpload | null {
    if (!a.up && a.blob && a.key && hub.hasFeature("attachPictures")) {
      a.up = new PictureUpload(thread, a.key, a.name, a.mime, a.blob);
      pictureOf.set(a.up, a);
      uploads.add(a.up);
      composer.showProgress(a);
    }
    return a.up ?? null;
  }

  /** Neither in a draft nor in a message any more. */
  function dropPicture(a: PendingAttachment): void {
    takenOut.add(a);
    if (a.up) uploads.drop(a.up);
    if (a.previewUrl.startsWith("blob:")) URL.revokeObjectURL(a.previewUrl);
  }

  async function picturesFor(m: OutgoingMessage, gone: boolean): Promise<WirePicture[]> {
    const { signal } = m.stop;
    const stopped = new Promise<void>((ok) => signal.addEventListener("abort", () => ok()));
    await Promise.race([stopped, Promise.all(m.attachments.map((a) => a.ready))]);
    if (signal.aborted) return [];
    if (m.attachments.some((a) => !a.blob)) throw new Error("Could not read this picture. Try pasting a PNG.");
    if (tooMuch(m.attachments)) throw new Error("Send these images in smaller groups.");
    const ups = m.attachments.map((a) => sendUp(m.thread, a));
    if (gone) for (const u of ups) if (u) uploads.again(u);
    noteOutgoing(m);
    await Promise.race([stopped, Promise.all(ups.map((u) => u?.settled()))]);
    if (signal.aborted) return [];
    const byKey = hub.hasFeature("attachPictures");
    return Promise.all(m.attachments.map(async (a) => byKey && a.up?.state === "there" ? a.up.named
      : { name: a.name, mime: a.mime, data: await base64Of(a.blob!) }));
  }

  function noteOutgoing(m: OutgoingMessage): void {
    if (m.entry.localState !== "uploading") return;
    const ups = m.attachments.flatMap((a) => a.up ?? []);
    const size = ups.reduce((n, u) => n + u.blob.size, 0) + m.videos.reduce((n, v) => n + v.file.size, 0);
    const sent = ups.reduce((n, u) => n + u.sent, 0) + (m.went ?? []).reduce((n, b) => n + b, 0);
    if (sent < size) m.shown = Math.max(m.shown ?? 0, Math.floor(100 * sent / size));
    m.entry.localNote = !isOutboxOnline() ? t("send.waiting.line", "Waiting for the connection…")
      : sent < size ? t("send.uploading", "Uploading… {pct}%", { pct: m.shown ?? 0 })
      : t("native.thread.sending", "Sending…");
    if (m.thread === selectedThreadId) chat.setLocalNote(m.entry.id, m.entry.localNote);
  }

  /** Until there is a connection to ask the hub again on. A hub without `attachPictures` is not asked twice. */
  async function tryAgain(signal: AbortSignal): Promise<boolean> {
    if (!hub.hasFeature("attachPictures")) return false;
    await new Promise((ok) => window.setTimeout(ok, 1_000));
    await online(signal);
    return !signal.aborted;
  }

  /** Until the page has its connection, or `signal`. */
  async function online(signal: AbortSignal): Promise<void> {
    if (isOutboxOnline() || signal.aborted) return;
    await new Promise<void>((ok) => {
      const done = () => { off(); signal.removeEventListener("abort", done); ok(); };
      const off = hub.onState(() => { if (isOutboxOnline()) window.setTimeout(done, 0); });
      signal.addEventListener("abort", done);
    });
  }

  /** The last pictures this page sent are shown from here and not brought back from the hub. */
  const ownPictures = new Map<string, string>();
  function keepPictures(m: OutgoingMessage, entry: EntryItem): void {
    const pictures = (entry.attachments ?? []).filter((x) => x.id && x.mime?.startsWith("image/"));
    if (pictures.length !== m.attachments.length) return;
    m.attachments.forEach((a, i) => {
      const id = pictures[i].id!;
      if (!a.blob || ownPictures.has(id)) return;
      const url = URL.createObjectURL(a.blob);
      ownPictures.set(id, url);
      chat.ownPicture(id, url);
    });
    for (const [id, url] of ownPictures) {
      if (ownPictures.size <= 16) break;
      URL.revokeObjectURL(url);
      ownPictures.delete(id);
    }
  }

  function localBubbles(threadId: string, entries: readonly EntryItem[]): EntryItem[] {
    const words = outbox.bubbleEntries(threadId, isOutboxOnline(), entries);
    if (outgoing.last(threadId)) for (const e of words) if (e.localState === "queued") e.localWhy = t("send.after.pictures", "Goes after the pictures");
    return [...outgoing.bubbles(threadId, entries), ...words];
  }
  let outboxFlushing = false;

  /** Entries the hub has: what waited for a sign of them is over. A message that came after its error takes the error and its unchanged draft along. */
  function seenByHub(threadId: string, entries: readonly EntryItem[]): void {
    outbox.ackSeen(threadId, entries);
    for (const { m, entry } of outgoing.among(threadId, entries)) keepPictures(m, entry);
    for (const s of sentOnce.arrived(threadId, entries)) {
      const here = threadId === selectedThreadId;
      if (outgoing.remove(s.clientId) && here) chat.removeEntry(`local-${s.clientId}`);
      if (here) composer.clearError();
      const reconcileDraft = () => {
        const nowHere = threadId === selectedThreadId;
        if (nowHere ? composer.holds(s.text, s.parts) : sameWords(draftStore.get(threadId), s.text) && holdsParts(draftStore.getAttachments(threadId), s.parts)) {
          draftStore.clear(threadId);
          if (!nowHere) return;
          composer.setAttachments([]);
          composer.setDraft("", false);
          if (replying?.id === s.reply) startReply(null);
          return;
        }
        const rest = withoutLeft(nowHere ? composer.getDraft() : draftStore.get(threadId), s);
        if (rest === null) return;
        draftStore.set(threadId, rest);
        if (nowHere) composer.setDraft(rest, false);
      };
      if (here) composer.afterComposition(reconcileDraft);
      else reconcileDraft();
    }
  }

  function isOutboxOnline(): boolean {
    return hub.getState() === "connected" && !hub.restarting;
  }

  function syncOutboxBubbles(threadId: string | null, scrollToBottom = false): void {
    if (!threadId || threadId !== selectedThreadId) return;
    const cached = threadCache.get(threadId)?.entries ?? [];
    chat.syncLocalEntries(localBubbles(threadId, cached), scrollToBottom);
  }

  async function flushOutbox(): Promise<void> {
    if (outboxFlushing) return;
    outboxFlushing = true;
    try {
      while (isOutboxOnline()) {
        const it = outbox.next((thread) => outgoing.last(thread) !== undefined);
        if (!it) break;
        outbox.markInFlight(it.clientId);
        syncOutboxBubbles(it.thread);
        try {
          const guard = sendGuards.get(it.clientId) ?? 0;
          await permissionMode.awaitPendingForThread(it.thread, guard);
          if (!isOutboxOnline()) {
            outbox.clearInFlight(it.clientId);
            syncOutboxBubbles(it.thread);
            break;
          }
          const params: Record<string, unknown> = {
            thread: it.thread,
            text: it.text,
            clientId: it.clientId,
          };
          if (it.replyTo) params.replyTo = { id: it.replyTo.id, text: it.replyTo.text };
          const res = await hub.rpc<{ entry?: EntryItem }>("message.send", params);
          sendGuards.delete(it.clientId);
          outbox.ack(it.clientId);
          void refreshQueue(it.thread);
          if (selectedThreadId === it.thread) {
            if (res.entry) chat.upsertEntry(res.entry);
            syncOutboxBubbles(it.thread);
          }
        } catch (e) {
          if (isTransientSendError(e)) {
            outbox.clearInFlight(it.clientId);
            syncOutboxBubbles(it.thread);
            break;
          }
          const why = e instanceof Error && e.message ? e.message : "Failed to send message";
          sendGuards.delete(it.clientId);
          outbox.fail(it.clientId, why);
          syncOutboxBubbles(it.thread);
        }
      }
    } finally {
      outboxFlushing = false;
    }
  }

  const sending: SendMessageContext = {
    getSelectedThreadId: () => selectedThreadId,
    getThreadGen: () => threadGen,
    getReplying: () => replying,
    setReplying: (r) => startReply(r),
    hasReplyFeature: () => hub.hasFeature("reply"),
    makeClientId,
    sent: sentOnce,
    outgoing,
    replyLine,
    queuePlainText: (item) => {
      sendGuards.set(item.clientId, permissionMode.captureSendGuard(item.thread));
      outbox.push(item);
      syncOutboxBubbles(item.thread, true);
      void flushOutbox();
    },
    upsertEntry: (entry) => {
      const m = entry.clientId ? outgoing.get(entry.clientId) : undefined;
      if (m && !outgoingGuards.has(m)) {
        outgoingGuards.set(m, permissionMode.captureSendGuard(m.thread));
      }
      if (entry.localState === "uploading" && m) { noteOutgoing(m); entry = { ...m.entry }; }
      chat.upsertEntry(entry);
    },
    removeEntry: (id) => chat.removeEntry(id),
    uploadAttachedFile,
    progress: noteOutgoing,
    pictures: picturesFor,
    tryAgain,
    delivered: (m, entry) => {
      if (entry) keepPictures(m, entry);
      for (const a of m.attachments) if (a.previewUrl.startsWith("blob:")) URL.revokeObjectURL(a.previewUrl);
    },
    rpc: async (method, params) => {
      const tid = typeof params?.thread === "string" ? params.thread : "";
      const cid = typeof params?.clientId === "string" ? params.clientId : "";
      if (method === "message.send" && tid) {
        const m = cid ? outgoing.get(cid) : undefined;
        await permissionMode.awaitPendingForThread(tid, m ? (outgoingGuards.get(m) ?? 0) : undefined);
      }
      return hub.rpc(method, params);
    },
    refreshQueue: (threadId) => { void refreshQueue(threadId); },
    composer,
    restoreElsewhere: (thread, text, attachments) => {
      if (draftStore.get(thread) || draftStore.getAttachments(thread).length) return false;
      draftStore.set(thread, text);
      if (draftStore.get(thread) !== (text.trim() ? text : "")) return false; // too long to keep
      draftStore.setAttachments(thread, attachments);
      return true;
    },
    showSendError,
  };

  async function sendMessage(text: string, attachments: PendingAttachment[] = [], videos: SendVideoAttachment[] = []): Promise<void> {
    await dispatchSendMessage(sending, text, attachments, videos);
    void flushOutbox(); // words written after the pictures waited for them
  }

  async function runSlashCommand(text: string, attachments: PendingAttachment[] = [], videos: SendVideoAttachment[] = []): Promise<void> {
    if (!selectedThreadId) return;
    const gen = threadGen;
    const threadId = selectedThreadId;
    const sendGuard = permissionMode.captureSendGuard(threadId);
    const held = parts({ attachments, videos });
    const refused = (error: unknown) => {
      const here = selectedThreadId === threadId;
      composer.restoreCommand(threadId, here, draftStore, text, held);
      if (here) showSendError(error, "Command refused");
    };
    type CommandResult = { kind?: string; thread?: string; q?: string; a?: string; text?: string; repo?: string;
      error?: string; errorCode?: string; machine?: string; note?: string; unsent?: string };
    let res: CommandResult;
    try {
      if (held.length && !isOutboxOnline()) throw new Error(t("send.waiting.line", "Waiting for the connection…"));
      const files: Array<{ path: string }> = [];
      for (const v of videos) files.push(await uploadAttachedFile(threadId, v.file, v.name));
      const params: { text: string } & Record<string, unknown> = { thread: threadId, text: withFiles(text, files) };
      const m: OutgoingMessage = { thread: threadId, clientId: "", text, reply: null, attachments, videos, stop: new AbortController(), over: Promise.resolve(),
        entry: { id: "", kind: "user", text, at: 0 } };
      if (attachments.length) params.attachments = await picturesFor(m, false);
      try {
        await permissionMode.awaitPendingForThread(threadId, sendGuard);
        res = await hub.rpc<CommandResult>("composer.run", params);
      } catch (e) {
        // the hub gave up pictures that waited too long, and has made nothing: once more, with them sent up again
        if (!attachments.length || !(e instanceof HubRpcError) || e.code !== "attachment.gone") throw e;
        params.attachments = await picturesFor(m, true);
        await permissionMode.awaitPendingForThread(threadId, sendGuard);
        res = await hub.rpc<CommandResult>("composer.run", params);
      }
    } catch (e) {
      refused(e);
      return;
    }
    if (res.error) {
      refused(new HubRpcError(res.error, { code: res.errorCode, machine: res.machine }));
      return;
    }
    if (res.thread && res.unsent !== undefined && !draftStore.get(res.thread) && !draftStore.getAttachments(res.thread).length) {
      draftStore.set(res.thread, res.unsent);
      for (const a of attachments) a.up = undefined; // it went up for the thread it came from
      draftStore.setAttachments(res.thread, held);
    } else {
      for (const a of held) if (a.previewUrl.startsWith("blob:")) URL.revokeObjectURL(a.previewUrl);
    }
    if (gen !== threadGen || selectedThreadId !== threadId) return;
    if (res.kind === "btw" && typeof res.a === "string") {
      chat.showBtw(res.q ?? "", res.a);
    } else if (res.kind === "edit" && typeof res.text === "string") {
      composer.applyIntentEdit(res.text);
    } else if (res.kind === "made" && res.thread) {
      // Navigation failure must never put a successful launch back into the source draft.
      try {
        await openThread(res.thread);
        if (res.note && selectedThreadId === res.thread) composer.showError(res.note);
      } catch (e) {
        showSendError(e, "Could not open the new thread");
      }
    } else if (res.kind === "project") {
      addProject.open({ mode: "folder" });
    } else if (res.kind === "clone") {
      addProject.open({ mode: "clone", repo: res.repo ?? "", text: res.text ?? "" });
    }
  }

  async function runThreadAct(threadId: string, action: string): Promise<void> {
    try {
      const res = await hub.rpc<{ thread?: ThreadItem }>("thread.act", { thread: threadId, action });
      if (res.thread) {
        threads = threads.map((x) => (x.id === res.thread!.id ? res.thread! : x));
        sidebar.setData(projects, threads, bots, rooms);
        if (res.thread.id === selectedThreadId) {
          chat.updateThreadMeta(res.thread);
          updateHeader();
        }
      }
      void refreshSections();
      void focusView.refresh();
    } catch (e) {
      composer.showError(e instanceof Error ? e.message : `Action "${action}" not allowed`);
    }
  }

  // While the hub is away after it said it was restarting: its words, for 5 minutes at most (then the usual Reconnecting…)
  function restartWords(r: { reason: string; build: string; text: string; at: number } | null, now: number): string {
    if (!r || !r.text || now - r.at >= 300_000) return "";
    const short = r.build.split("-").pop() ?? "";
    if (r.reason === "build" && short) return t("hub.restarting.build", r.text, { build: short });
    if (r.reason === "stop") return t("hub.stopped", r.text);
    return t("hub.restarting", r.text);
  }

  function renderConnStatus(state: ReturnType<HubClient["getState"]>): void {
    const restart = restartWords(hub.restarting, Date.now());
    const phase = workspacePhase(state, workspaceLoaded, restart, workspaceTimedOut);
    const text = phase === "starting" ? t("gpui.startup.title", "Starting Backplane…")
      : phase === "restarting" ? restart
      : phase === "revoked" ? t("gpui.acct.sign.in.expired", "Sign-in expired")
      : phase === "unavailable" ? t("gpui.the.hub.is.not.answering", "The hub is not answering") : "";
    sidebar.setWorkspaceStatus(phase === "starting" ? t("gpui.startup.workspace", "Loading projects and conversations…") : text);
    chat.setWorkspaceStatus(text);
    if (phase === "disconnected" || phase === "restarting") {
      lineGoneEl.textContent = text || t("web.popout.reconnecting", "Reconnecting to the hub…");
      // most lines are back within three seconds
      lineGoneTimer ??= window.setTimeout(() => { lineGoneEl.hidden = false; }, 3_000);
    } else {
      window.clearTimeout(lineGoneTimer);
      lineGoneTimer = undefined;
      lineGoneEl.hidden = true;
    }
    if (state === "revoked") {
      sidebar.setConnStatus(text, "bp-bad");
    } else if (text) {
      sidebar.setConnStatus(phase === "starting" ? t("gpui.startup.hub", "Starting hub…") : text, phase === "unavailable" ? "bp-warn" : "");
    } else if (state === "connected") {
      sidebar.setConnStatus(t("gpui.acct.connected", "Connected"), "bp-ok");
    } else if (state === "reconnecting") {
      sidebar.setConnStatus("Reconnecting…", "bp-warn");
    } else {
      sidebar.setConnStatus("Connecting…", "");
    }
  }

  onLocaleChange(() => {
    renderConnStatus(hub.getState());
    impLbl.textContent = t("gpui.improvements", "Improvements");
    settingsBtn.title = t("palette.settings", "Settings");
    settingsBtn.setAttribute("aria-label", t("palette.settings", "Settings"));
    updateHeader();
    sidebar.refreshLocale();
    refreshCreate();
    chat.refreshLocale();
    composer.refreshLocale();
    rail.render();
    settings.refreshLocale();
    projectHome.refreshLocale();
    addProject.refreshLocale();
  });

  hub.onState((state, hello: HelloFrame | null) => {
    const epoch = ++connection;
    settings.resetMachineSetup();
    if (state === "connected" && hello) {
      refreshKeys();
      chat.connected();
      swarmView.connected();
      if (hello.locale) {
        hubLocale = hello.locale;
        applyEffectiveLocale();
      }
      void ensureLocale(getLocale());
      if (hello.theme) applyHubTheme(hello.theme);
      if (typeof hello.notifySound === "boolean") notifySound.setEnabled(hello.notifySound);
      if (typeof hello.notifySoundVolume === "number") notifySound.setVolume(hello.notifySoundVolume);
      if (hello.name) {
        hostDisplayName = hello.name;
        sidebar.setHostName(hello.name);
      }
      if (Array.isArray(hello.favoriteModels)) {
        favoriteModels = hello.favoriteModels;
        composer.updateFavoriteModels(favoriteModels);
      }
      composer.invalidateModelPicker();
      homeInfo = hello.home ?? null;
      presenceInfo = hello.presence ?? null;
      sidebar.setHome(homeInfo, presenceInfo);
      fleetInfo = hello.fleet ?? null;
      if (settings.isOpen()) void settings.refresh();
      applyNoProvider(parseNoProvider(hello.noProvider));
      if (hub.hasFeature("onboard")) void onboard.refresh();
      renderConnStatus(state);
      sendDeskLook(true);
      // back after a crash (hello.hubBack): said once, for a few seconds
      const back = typeof (hello as { hubBack?: unknown }).hubBack === "string" ? String((hello as { hubBack?: unknown }).hubBack) : "";
      if (back) { try { const b = JSON.parse(back) as { reason?: string; text?: string }; if (b.reason === "crash") { sidebar.setConnStatus(t("hub.back.crash", b.text ?? ""), "bp-warn"); window.setTimeout(() => renderConnStatus(hub.getState()), 6000); } } catch { /* nothing to say */ } }
      composer.setFeatures(hub.hasFeature("images"), hub.hasFeature("voice"));
      if (Array.isArray(hello.commands)) {
        helloCommands = hello.commands as SlashCommand[];
        composer.setCommands(helloCommands);
      } else {
        helloCommands = [];
      }
      const sync = () => {
        if (epoch !== connection || hub.restarting) return;
        void loadLists().then(() => refreshM7Live(), () => {
          if (epoch !== connection || workspaceLoaded || hub.restarting) return;
          window.setTimeout(sync, 3000);
        });
      };
      hiddenDefer.clear();
      sync();
      // a clone's pushes may have been missed while the socket was down
      addProject.reconcile();
      void flushOutbox();
      if (selectedThreadId) watchThreadBrowser(selectedThreadId);
    } else {
      chat.setParas([]);
      deskPresence.reset();
      outbox.clearInFlight();
      syncOutboxBubbles(selectedThreadId);
      if (state === "revoked") {
        webNotifier.clearAll();
        sidebarSaver.stop();
        try { clearSidebarCache(window.localStorage); } catch { /* ignore */ }
        clearMirrorRefreshTimer();
        sendGuards.clear();
        permissionMode.clearRemembered();
      }
      voice.lineLost();
      renderConnStatus(state);
    }
  });

  function applyThreadPush(ev: string, p: Record<string, unknown>): boolean {
    if (earlyPushes.capture(ev, p)) return true;
    switch (ev) {
      case "entry": {
        if (p.entry && typeof p.thread === "string") {
          const entry = p.entry as EntryItem;
          seenByHub(p.thread, [entry]);
          if (p.thread === selectedThreadId) {
            chat.upsertEntry(entry, parseIds(p.paras));
            wordsBack([entry]);
            if (!homeProjectId && !selectedSwarmId && stepAffectsRail(entry, railItems)) scheduleRailRefresh();
            // a message of the person's (from here or another client) joins or leaves the queue
            if (entry.kind === "user") refreshQueueOnPush(selectedThreadId);
          }
        }
        return true;
      }
      case "paras": {
        if (p.thread === selectedThreadId && p.sub === threadSubId) chat.applyParas(p);
        return true;
      }
      case "queue": {
        if (typeof p.thread === "string" && p.thread === selectedThreadId) refreshQueueOnPush(p.thread);
        return true;
      }
      case "work": {
        // the thread's background work as it is now (null: none left)
        if (typeof p.thread === "string") {
          const work = parseWork(p.subs);
          const held = threadCache.get(p.thread);
          if (held) { held.work = work; delete held.hashes["@work"]; }
          if (p.thread === selectedThreadId) { workStrip.set(p.thread, work); subView.moved(p.thread); }
        }
        return true;
      }
      case "entry.removed": {
        if (p.thread === selectedThreadId && typeof p.id === "string") chat.removeEntry(p.id);
        return true;
      }
      case "turn": {
        if (p.thread === selectedThreadId) {
          const st = String(p.state ?? "idle");
          composer.setState(true, st === "working");
          if (st === "working") composer.setSuggestion(selectedThreadId, "", true); // (its row comes a moment later)
          if (!hiddenDefer.defer("rail")) void refreshRail(selectedThreadId, threadGen);
          refreshQueueOnPush(selectedThreadId);
        }
        scheduleSectionsRefresh();
        return true;
      }
      case "unanswered": {
        if (p.thread === selectedThreadId) {
          chat.setUnanswered((p.unanswered as UnansweredNotice | null) ?? null);
        }
        return true;
      }
      default:
        return false;
    }
  }

  hub.onFrame((frame) => {
    if (frame.t === "hub.restarting") {
      waitForWorkspace(300_000);
      renderConnStatus(hub.getState());
      outbox.clearInFlight();
      syncOutboxBubbles(selectedThreadId);
      return;
    }
    if (frame.t === "notify") {
      notifySound.onNotifyFrame(frame);
      popUp(frame as Record<string, unknown>);
      return;
    }
    if (frame.t === "notify.clear") {
      clearPopUp(frame as Record<string, unknown>);
      return;
    }
    if (frame.t === "link.open") { // an agent opened a link for the person (the hub's files/openlink.rs)
      const url = typeof frame.url === "string" ? frame.url : "";
      if (pushLinkTarget(url) === "hub") { if (url.startsWith("backplane://")) void handleMessageLink(url); }
      else openAgentLink(url);
      return;
    }
    if (frame.t === "voice") {
      voice.handleFrame(frame as Record<string, unknown>);
      return;
    }
    if (frame.t === "mcp.oauth") {
      settings.refreshMcpIfOpen();
      return;
    }
    if (frame.t === "info" && frame.info && typeof frame.info === "object") {
      const info = frame.info as Record<string, unknown>;
      if (Object.prototype.hasOwnProperty.call(info, "mcp")) {
        settings.refreshMcpIfOpen();
      }
      if (Object.prototype.hasOwnProperty.call(info, "provider.notice")) {
        applyNoProvider(parseNoProvider(info["provider.notice"]));
      }
      if(info["keybinds.changed"]) refreshKeys();
      if (Object.prototype.hasOwnProperty.call(info, "sandbox.caps") && !hiddenDefer.defer("sandbox")) sandboxBadge.soon();
      mgmt.handleInfo(info);
      const tabs = browserWatch ? info[`browser.tabs.${browserWatch.thread}`] : undefined;
      if (typeof tabs === "string" && browserWatch?.thread === selectedThreadId) {
        browserTabs = tabs;
        lookAtBrowser(tabs);
      }
      if ((homeProjectId || selectedThreadId || selectedSwarmId) && frameAffectsRail(frame as Record<string, unknown>)) {
        scheduleRailRefresh();
      }
      return;
    }
    if ((homeProjectId || selectedThreadId || selectedSwarmId) && frameAffectsRail(frame as Record<string, unknown>)) {
      scheduleRailRefresh();
    }
    if (frame.t === "enterprise") {
      if (onboard.isOpen()) void onboard.refresh();
      return;
    }
    if (frame.t !== "d") return;
    // a start, a stop or a settings change may have changed the thread's sandbox; many deltas make one question
    if (selectedThreadId && !hiddenDefer.defer("sandbox")) sandboxBadge.soon(900);
    const p = frame as DataPush;
    if (p.k === "info") {
      settings.refreshMcpIfOpen();
    }
    if (onboard.isOpen() && (p.k === "enterprise" || p.k === "enterprise.status" || p.k === "info" || p.k === "setting" || p.k === "onboard" || p.k === "project" || p.k === "bot" || p.k === "accounts")) {
      void onboard.refresh();
    }
    if (p.k === "notifySound") {
      if (typeof p.notifySound === "boolean") notifySound.setEnabled(p.notifySound);
      if (typeof p.notifySoundVolume === "number") notifySound.setVolume(p.notifySoundVolume);
      if (settings.isOpen()) void settings.refresh();
      return;
    }
    if (p.k === "notify") {
      notifySound.onNotifyFrame(p);
      popUp(p as unknown as Record<string, unknown>);
      scheduleSectionsRefresh();
      return;
    }
    if (p.k === "clear" || p.k === "notify.clear") {
      clearPopUp(p as unknown as Record<string, unknown>);
      scheduleSectionsRefresh(); // the Unread head and its count follow the notifications too
      return;
    }
    if (p.k === "clone" || p.k === "clone.repos" || p.k === "clone.signin") {
      addProject.handleFrame(p);
      return;
    }
    switch (p.k) {
      // the bots or the plain rooms moved: the Crew list is read again, and the projects' rows with their rooms
      case "bots": {
        if (!hiddenDefer.defer("bots")) refreshBots();
        scheduleSectionsRefresh();
        break;
      }
      case "project": {
        const proj = p.project as ProjectItem | undefined;
        if (!proj) break;
        const idx = projects.findIndex((x) => x.id === proj.id);
        if (idx >= 0) projects[idx] = proj;
        else projects.unshift(proj);
        sidebar.setData(projects, threads, bots, rooms);
        updateHeader();
        scheduleSectionsRefresh();
        break;
      }
      case "thread": {
        const th = p.thread as ThreadItem | undefined;
        if (!th) break;
        const idx = threads.findIndex((x) => x.id === th.id);
        if (idx >= 0) threads[idx] = th;
        else threads.unshift(th);
        sidebar.setData(projects, threads, bots, rooms);
        if (th.id === selectedThreadId) {
          chat.updateThreadMeta(th, threadSubId !== null && p.sub === threadSubId);
          updateHeader();
          composer.setState(true, th.state === "working");
          composer.syncPickerRuntime(permissionMode.reconcileRuntime(th.id, th.runtime));
        }
        scheduleSectionsRefresh();
        break;
      }
      case "thread.removed": {
        const id = String(p.id ?? "");
        threads = threads.filter((x) => x.id !== id);
        sidebar.setData(projects, threads, bots, rooms);
        if (id && selectedThreadId === id) {
          const hasDraft = Boolean(composer.getDraft().trim()) || composer.getAttachments().length > 0;
          if (hasDraft) {
            composer.showError(t("web.error.unknown_thread", "This thread is no longer available. Your draft is still here."));
          } else {
            selectedThreadId = ""; watchThreadBrowser(""); void sandboxBadge.refresh();
            composer.setState(false, false);
            composer.setDraft("", false, false);
            composer.setAttachments([]);
            chat.setThread(null, [], false, null, null);
            queueStrip.set("", null);
            workStrip.set("", null);
            subView.close();
            updateHeader();
          }
        }
        scheduleSectionsRefresh();
        break;
      }
      case "entry":
      case "paras":
      case "queue":
      case "work":
      case "entry.removed":
      case "turn":
      case "unanswered": {
        applyThreadPush(p.k, p);
        break;
      }
      case "room.post.removed": {
        if (typeof p.room === "string" && typeof p.id === "string") swarmView.removePost(p.room, p.id);
        break;
      }
      case "btw": {
        if (p.thread === selectedThreadId) {
          chat.showBtw(String(p.q ?? ""), String(p.a ?? ""));
        }
        break;
      }
      case "theme": {
        if (typeof p.theme === "string") applyHubTheme(p.theme);
        break;
      }
      case "home": {
        homeInfo = (p.home as HomeInfo | null | undefined) ?? null;
        sidebar.setHome(homeInfo, presenceInfo);
        if (settings.isOpen()) void settings.refresh();
      if (hub.hasFeature("onboard")) void onboard.refresh();
        break;
      }
      case "fleet": {
        fleetInfo = (p.fleet as FleetInfo | null | undefined) ?? null;
        if (settings.isOpen()) void settings.refresh();
        void refreshM7Live();
        break;
      }
      case "secondMachinePrompt": {
        void refreshM7Live();
        break;
      }
      case "fleet.update": {
        if (p.state && typeof p.state === "object") {
          settings.setFleetUpdate(p.state as never);
        }
        break;
      }
      case "presence": {
        presenceInfo = (p.presence as PresenceInfo | null | undefined) ?? null;
        sidebar.setHome(homeInfo, presenceInfo);
        break;
      }
      case "favorites": {
        if (Array.isArray(p.favorites)) {
          favoriteModels = p.favorites.filter((x): x is string => typeof x === "string");
          composer.updateFavoriteModels(favoriteModels);
        }
        break;
      }
      default:
        break;
    }
  });

  window.addEventListener("keydown", (e) => {
    const key = shortcutKey(e);
    if(e.defaultPrevented||isImeEvent(e)||isAltGr(e))return;
    if (addProject.isOpen()) {
      if (e.key === "Escape" || matchesKey(e, "close", "escape")) {
        e.preventDefault();
        addProject.escape();
      }
      return;
    }
    if(!settings.isOpen()&&!palette.isOpen()&&!(e.target instanceof Element&&e.target.closest(".cm-editor,.xterm"))){
      if (matchesKey(e, "new-project", "secondary-alt-p")) {
        e.preventDefault();
        if (!e.repeat) executePaletteAction({ type: "new-project" });
        return;
      }
      const act:Record<string,PaletteAction>={
        term:{type:"rail",id:"terminal"},files:{type:"rail",id:"files"},diff:{type:"rail",id:"diff"},
        sidebar:{type:"sidebar"},prev:{type:"prev-thread"},next:{type:"next-thread"},
        new:{type:"new-thread",projectId:threads.find(t=>t.id===selectedThreadId)?.project||homeProjectId||CHATS}
      };
      for(const [id,a] of Object.entries(act))if(matchesKey(e,id,"")){e.preventDefault();executePaletteAction(a);return}
      if (matchesKey(e, "viewer-window", "") && (popout.state() || (activeRailKind && canPopOut(activeRailKind)))) {
        e.preventDefault();
        if (!e.repeat) {
          if (popout.state()) popout.dockBack();
          else popOutViewer(activeRailKind, undefined, false);
        }
        return;
      }
      if(matchesKey(e,"models","")){e.preventDefault();composer.openModelPicker();return}
      if(matchesKey(e,"search","")){e.preventDefault();palette.open();return}
      if(matchesKey(e,"stop","")&&selectedThreadId){
        e.preventDefault();stopTurn(selectedThreadId);return
      }
      if(matchesKey(e,"settle","")&&selectedThreadId){
        e.preventDefault();void runThreadAct(selectedThreadId,threads.find(t=>t.id===selectedThreadId)?.settled?"unsettle":"settle");return
      }
      for(const tab of mgmt.getTabs())if(matchesKey(e,"mgmt-"+tab.id,"")){
        e.preventDefault();mgmt.openTab(tab.id);return
      }
      if(matchesKey(e,"focus-key","")){e.preventDefault();composer.focus();return}
    }
    if (matchesKey(e,"streamer","secondary-shift-alt-s")) {
      e.preventDefault();
      if (!e.repeat) setStreamer(!isStreamerOn());
    } else if (matchesKey(e,"palette","secondary-k") || ((e.ctrlKey || e.metaKey)&&e.shiftKey&&key==="p")) {
      e.preventDefault();
      if (palette.isOpen()) palette.close();
      else palette.open();
    } else if (matchesKey(e,"new-chat","secondary-shift-n") || (e.shiftKey && e.altKey && e.code==="KeyN")) {
      // New chat. A browser keeps Ctrl/Cmd+Shift+N for itself (it never arrives here); Alt+Shift+N always does
      e.preventDefault();
      void createThread(CHATS);
    } else if (e.key === "Escape" || matchesKey(e, "close", "escape")) {
      const box = document.querySelector('[data-testid="move-project-modal"],[data-testid="move-machine-modal"],[data-testid="improvements-modal"]');
      if (box) { box.remove(); return; }
      if (!threadMenuPop.classList.contains("bp-hidden")) { threadMenuPop.classList.add("bp-hidden"); threadMenuBtn.focus(); return; }
      if (palette.isOpen()) palette.close();
      else if (composer.isModelPickerOpen()) composer.closeModelPicker();
      else if (settings.isOpen()) settings.handleEscape();
      else if (chat.closePlanRevise()) { /* handled by plan revise drawer */ }
      else if (mgmt.isOpen()) mgmt.closePanel();
      else if (viewerFullscreen) {
        viewerFullscreen = false;
        syncRightArea();
        viewerController?.refreshHeader?.();
      }
    }
  });

  try {
    const cached = loadSidebarCache(window.localStorage);
    if (cached) {
      if (cached.hostName) {
        hostDisplayName = cached.hostName;
        sidebar.setHostName(cached.hostName);
      }
      if (cached.machines) { machineList = cached.machines; sidebar.setMachines(cached.machines); }
      projects = cached.projects;
      threads = cached.threads;
      bots = cached.bots;
      rooms = cached.rooms;
      sections = cached.sections;
      shellHashes = cached.shellHashes;
      for (const f of cached.openSectionFolds) openSectionFolds.add(f);
      sidebar.setData(projects, threads, bots, rooms);
      sidebar.setSections(sections, bots, rooms);
    }
  } catch { /* ignore */ }

  // Run in terminal (md.ts, the desktop's copyable.rs run_button): the chat's terminal opens with the command typed in, not run.
  // The terminal pane is its own chunk: the command waits on `window` until its shell is at the prompt (viewers/terminal.ts).
  window.addEventListener(RUN_IN_TERMINAL_EVENT, (e) => {
    const cmd = String((e as CustomEvent<{ cmd?: string }>).detail?.cmd ?? "");
    if (!cmd.trim()) return;
    if (!selectedThreadId) {
      composer.showError(t("gpui.c.term.nothread", "Open a thread first: the terminal works in its folder."));
      return;
    }
    (window as Window & { bpTermPrefill?: { cmd: string; at: number } | null }).bpTermPrefill = { cmd, at: Date.now() };
    if (activeRailKind !== "terminal") openViewer("terminal");
    window.dispatchEvent(new CustomEvent("bp-term-prefill"));
  });

  // Streamer mode (streamer.ts, the desktop's streamer.rs): the page's own projects and groups at once, the hub's identifiers
  // (privacy.ids: account emails and labels, machines, home, login) as soon as they come
  const streamerDom = new StreamerDom(document.body, () => setStreamer(!isStreamerOn()), brandName);
  let hubIds: Ids = emptyIds();
  const pageIds = (): Ids => {
    const ids = emptyIds();
    for (const p of projects) if (p.title) ids.projects.push({ title: p.title, folder: "" });
    for (const sec of sections ?? []) {
      const g = sec as { id?: string; group?: string; title?: string };
      if ((g.group || g.id?.startsWith("group:")) && g.title) ids.groups.push(g.title);
    }
    return ids;
  };
  let pageIdsKey = "";
  let streamerCheck = false;
  const applyStreamer = (): void => {
    const page = pageIds();
    pageIdsKey = JSON.stringify(page);
    const masker = isStreamerOn() ? new Masker(mergeIds(hubIds, page)) : null;
    composer.setDraftRedactor(masker ? value => masker.maskDraft(value) : null);
    if (masker) webNotifier.clearAll();
    streamerDom.setMasker(masker);
  };
  const refreshStreamerIds = async (): Promise<void> => {
    if (!isStreamerOn() || hub.getState() !== "connected") return;
    try {
      hubIds = idsFromHub(await hub.rpc("privacy.ids", {}));
    } catch {
      /* an older hub, or a policy that denies it: the patterns and the page's own names still apply */
    }
    applyStreamer();
  };
  window.addEventListener(STREAMER_EVENT, () => {
    applyStreamer();
    void refreshStreamerIds();
  });
  window.addEventListener("storage", (e) => {
    const id = selectedThreadId ?? "";
    if (draftStore.follow(e, composer.busy() ? id : "").includes(id)) composer.setDraft(draftStore.get(id), false, false);
    if (e.key === "bp.outbox.v1" && outbox.syncFromStorage()) syncOutboxBubbles(selectedThreadId);
    if (e.key === "bp.streamer") {
      applyStreamer();
      void refreshStreamerIds();
    }
  });
  hub.onState((state) => {
    if (state === "connected") { void refreshStreamerIds(); void focusView.refresh(); }
    else notifySound.reset();
  });
  // a project or group added or renamed: the masker learns its name (the page's lists changed after a push)
  hub.onFrame((frame) => {
    if (!isStreamerOn() || frame.t !== "d") return;
    if (streamerCheck) return;
    streamerCheck = true;
    queueMicrotask(() => {
      streamerCheck = false;
      if (isStreamerOn() && JSON.stringify(pageIds()) !== pageIdsKey) applyStreamer();
    });
  });
  applyStreamer();

  waitForWorkspace(60_000);
  renderConnStatus(hub.getState());
  hub.connect();
  if (DEV_PROFILE) devStart((m, p) => hub.rpc(m, p));
}

/** The popped-out viewer window (`/#bp-popout=…`, viewer-popout.ts): the whole viewer pane on its own hub connection, no chat.
 *  Header: project / thread and a compact tab strip of the rail's pages (switched here); below the viewer, the project's
 *  BOM / Checks / Lifecycle / Plan / Fab strip and its panel, as under the docked pane. */
function mountPopoutApp(spec: PopoutSpec): void {
  const root = document.getElementById("root");
  if (!root) return;
  try {
    if (localStorage.getItem("bp.theme") === "light") hubTheme = "light";
    if (resolveTheme(themePref, hubTheme) === "light") document.documentElement.classList.add("light");
    if (localePref !== "auto") setLocale(localePref);
  } catch { /* ignore */ }
  root.classList.add("bp-popout-root");
  document.body.classList.add("bp-popout-body");

  const head = document.createElement("header");
  head.className = "bp-popout-head";
  head.setAttribute("data-testid", "popout-head");
  const crumb = document.createElement("div");
  crumb.className = "bp-popout-crumb";
  const projEl = document.createElement("span");
  projEl.className = "bp-popout-proj";
  projEl.setAttribute("data-testid", "popout-project");
  const crumbSep = document.createElement("span");
  crumbSep.className = "bp-crumb-sep";
  crumbSep.textContent = "/";
  const threadEl = document.createElement("span");
  threadEl.className = "bp-popout-thread";
  threadEl.setAttribute("data-testid", "popout-thread");
  crumb.append(projEl, crumbSep, threadEl);
  const tabsEl = document.createElement("nav");
  tabsEl.className = "bp-popout-tabs";
  tabsEl.setAttribute("aria-label", t("web.popout.tabs", "Viewer pages"));
  tabsEl.setAttribute("data-testid", "popout-tabs");
  // the window's one exit: back into the main window (closing the window does the same)
  const dockBtn = document.createElement("button");
  dockBtn.type = "button";
  dockBtn.className = "bp-popout-dock";
  dockBtn.textContent = t("web.popout.dock.back", "Dock back");
  dockBtn.setAttribute("data-testid", "popout-dock-btn");
  head.append(crumb, tabsEl, dockBtn);

  const mainRow = document.createElement("div");
  mainRow.className = "bp-popout-main";
  const paneEl = document.createElement("section");
  paneEl.className = "bp-viewer-pane bp-popout-pane";
  paneEl.setAttribute("data-testid", "viewer-pane-popout");
  mainRow.append(paneEl);
  const footEl = document.createElement("div");
  footEl.className = "bp-popout-foot";
  const statusEl = document.createElement("div");
  statusEl.className = "bp-popout-status";
  statusEl.setAttribute("data-testid", "popout-status");
  statusEl.hidden = true;
  root.replaceChildren(head, mainRow, footEl, statusEl);
  overflowEdges(tabsEl, t("web.popout.tabs", "Viewer pages"), "popout-tabs");

  const hub = new HubClient();
  hub.words = (english) => english === NOT_FOR_BROWSER ? refusedLine() : folderSilent(english) ?? english;
  // Popouts boot without mountApp and have their own DOM and hub connection.
  const privacy = new StreamerDom(document.body, () => setStreamer(!isStreamerOn()), crumb);
  let popoutIds = emptyIds();
  function applyPrivacy(): void {
    const on = isStreamerOn();
    privacy.setMasker(on ? new Masker(popoutIds) : null);
    if (on && hub.getState() === "connected") {
      void hub.rpc("privacy.ids", {}).then(raw => {
        popoutIds = idsFromHub(raw);
        if (isStreamerOn()) privacy.setMasker(new Masker(popoutIds));
      }).catch(() => { /* keep local patterns and covered viewer if the hub is offline */ });
    }
  }
  window.addEventListener(STREAMER_EVENT, applyPrivacy);
  window.addEventListener("storage", e => { if (e.key === "bp.streamer" || e.key === null) applyPrivacy(); });
  hub.onState(state => { if (state === "connected") applyPrivacy(); });
  applyPrivacy();
  let curKind = spec.kind;
  let curThread = spec.thread;
  let curPath = spec.target?.path || "";
  let threadGen = 0;
  let railRows: RailEntry[] = [];
  let railGen = 0;
  let ctxRoot = "";

  const fillCrumb = (project: string, title: string): void => {
    if (project && !popoutIds.projects.some(p => p.title === project)) {
      popoutIds.projects.push({ title: project, folder: "" });
      if (isStreamerOn()) privacy.setMasker(new Masker(popoutIds));
    }
    projEl.textContent = project;
    projEl.hidden = !project;
    crumbSep.hidden = !project || !title;
    threadEl.textContent = title;
  };
  fillCrumb("", "");

  let openPage: (kind: string) => void = () => {};
  function renderTabs(): void {
    tabsEl.replaceChildren();
    for (const tab of popoutTabs(railRows, curKind)) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "bp-popout-tab" + (tab.active ? " is-on" : "");
      b.textContent = trs(tab.label);
      b.disabled = tab.disabled;
      if (tab.why) b.title = trs(tab.why);
      b.setAttribute("aria-pressed", tab.active ? "true" : "false");
      b.setAttribute("data-testid", `popout-tab-${tab.id}`);
      b.addEventListener("click", () => { if (!tab.active) openPage(tab.id); });
      tabsEl.append(b);
    }
  }

  async function refreshRail(): Promise<void> {
    if (hub.getState() !== "connected" || !hub.hasFeature("rail")) return;
    const gen = ++railGen;
    try {
      const res = await hub.rpc<{ rail?: RailEntry[] | null; items?: RailEntry[]; has?: RailHas }>("viewer.rail", { thread: curThread, page: curKind, system: true });
      if (gen !== railGen) return;
      railRows = Array.isArray(res.rail) ? res.rail : Array.isArray(res.items) ? res.items : [];
      renderTabs();
      // the page went away here (the board was deleted): show the first page there is, never close the window
      if (res.has && !hasForKind(res.has, curKind)) {
        const next = popoutTabs(railRows, "").find((x) => !x.disabled && hasForKind(res.has, x.id));
        if (next) openPage(next.id);
      }
    } catch { /* keep the tabs there are */ }
  }

  hub.onState((state, hello) => {
    statusEl.hidden = state === "connected";
    statusEl.textContent = state === "connected" ? "" : t("web.popout.reconnecting", "Reconnecting to the hub…");
    if (state === "connected" && hello) {
      if (hello.locale) {
        hubLocale = hello.locale;
        applyEffectiveLocale();
      }
      void ensureLocale(getLocale());
      if (hello.theme) applyHubTheme(hello.theme);
      void refreshRail();
    }
  });
  // the main window changed the theme (Settings): follow it
  window.addEventListener("storage", (e) => {
    if (e.key === "bp.theme.pref") {
      themePref = parseThemePref(e.newValue);
      applyEffectiveTheme();
    } else if (e.key === "bp.theme" && themePref === "auto" && (e.newValue === "light" || e.newValue === "dark")) {
      hubTheme = e.newValue;
      applyEffectiveTheme();
    }
  });

  runPopoutWindow(spec, hub, (papi) => {
    const mgmt = new LazyMgmtStrip(mainRow, footEl, {
      hub,
      getThreadId: () => curThread,
      getThreadGen: () => threadGen,
      onSendText: papi.sendText,
      onInsertDraft: papi.insertDraft,
      onOpenChange: (open) => mainRow.classList.toggle("bp-has-mgmt", open),
    });
    // this window has no thread list to paint first: nothing else would ask for the strip's chunk here
    mgmt.prefetch();
    const watchStrip = async (): Promise<void> => {
      if (!hub.hasFeature("mgmt")) return mgmt.clear();
      const gen = threadGen;
      let path = ctxRoot;
      if (!path && hub.hasFeature("viewers")) {
        try {
          const files = await hub.rpc<{ root?: string; pcb?: string; sch?: string }>("viewer.files", { thread: curThread });
          path = files.pcb || files.sch || files.root || "";
        } catch { /* ignore */ }
      }
      if (gen !== threadGen) return;
      if (path) await mgmt.watchProject(path);
      else mgmt.clear();
    };
    hub.onFrame((frame) => {
      const p = frame as DataPush;
      if (p.k === "theme" && typeof p.theme === "string") applyHubTheme(p.theme);
      if (frame.t === "info" && frame.info && typeof frame.info === "object") {
        const info = frame.info as Record<string, unknown>;
        mgmt.handleInfo(info);
        if (frameAffectsRail(frame as Record<string, unknown>)) void refreshRail();
      }
    });
    hub.onState((state) => { if (state === "connected") void watchStrip(); });

    const syncDock = (): void => {
      const can = papi.canDock();
      dockBtn.disabled = !can;
      dockBtn.title = can
        ? t("web.popout.dock.tip", "Put the viewer back in the main window (Ctrl+Shift+D)")
        : t("web.popout.dock.none", "The main window is closed: open Backplane to dock this");
    };
    dockBtn.addEventListener("click", () => papi.dock(curKind, curPath ? { path: curPath } : undefined));
    const ctl = mountViewerPane(paneEl, {
      hub,
      getThreadId: papi.getThreadId,
      closeViewer: papi.closeViewer,
      hideClose: true,
      onPageChange: (kind, label, file, path) => {
        curPath = path;
        if (kind && kind !== curKind) {
          curKind = kind;
          renderTabs();
          void refreshRail();
        }
        papi.onPageChange(kind, label, file, path);
      },
    }, () => {
      // rows that may not fit a narrow window: one line each, scrolled, with named ‹ › edges when something is cut off
      const actions = paneEl.querySelector<HTMLElement>(".bp-vh-actions");
      if (actions) overflowEdges(actions, t("web.popout.tools", "Viewer tools"), "popout-tools");
      const historyBar = paneEl.querySelector<HTMLElement>(".bp-history-bar");
      if (historyBar) overflowEdges(historyBar, t("web.popout.history", "History"), "popout-history");
    });
    const open = (kind: string, thread: string, target?: { path?: string; line?: number }): void => {
      if (thread !== curThread) {
        curThread = thread;
        threadGen++;
        ctxRoot = "";
        fillCrumb("", "");
        void watchStrip();
      }
      curKind = kind;
      renderTabs();
      ctl.open(kind, thread, target);
      ctl.refreshHeader?.();
      void refreshRail();
    };
    openPage = (kind) => open(kind, curThread);
    const strip = footEl.querySelector<HTMLElement>(".bp-mgmt-strip");
    if (strip) overflowEdges(strip, t("web.popout.project.tools", "Project tools"), "popout-strip");
    syncDock();
    return {
      open,
      // `has` from the main window: re-read the tabs (the pane picks another page rather than closing the window)
      reconcileHas: () => { void refreshRail(); },
      refreshHeader: () => {
        syncDock();
        ctl.refreshHeader?.();
      },
      setContext: (ctx) => {
        fillCrumb(ctx.project, ctx.title);
        if (ctx.root !== ctxRoot) {
          ctxRoot = ctx.root;
          void watchStrip();
        }
      },
    };
  });
  hub.connect();
}

function boot(): void {
  resumed(() => sessionStorage);
  const params = new URLSearchParams(window.location.search);
  if (params.get("mode") === "wasm" || window.location.hash === "#wasm") {
    window.location.replace("/wasm.html" + window.location.search);
    return;
  }
  let hash = window.location.hash;
  const opaque = /^#viewer=([A-Za-z0-9_-]{1,64})$/.exec(hash);
  if (opaque) {
    const key = "bp.viewer." + opaque[1];
    const url = history.state?.viewer || sessionStorage.getItem(key);
    if (typeof url === "string" && url.startsWith("/#")) {
      hash = url.slice(1);
      history.replaceState({ viewer: url }, "", window.location.href);
      sessionStorage.removeItem(key);
    }
  }
  const popout = parsePopoutHash(hash);
  if (popout) mountPopoutApp(popout);
  else mountApp();
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", boot);
} else {
  boot();
}
