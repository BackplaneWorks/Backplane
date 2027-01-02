import { isImeEvent, isMac, pathIcon, shortcutKey, trapDialog } from "./dom";
import { mediaCopyButton } from "./media-copy";
import { preparePicture } from "./image-upload";
import { pictureKey, type PictureUpload } from "./picture-uploads";
import { sameParts, sameWords } from "./sent-once";
import {matchesKey} from "./keybinds";
import type { DraftStore } from "./drafts";
import { draftWithEdit } from "./queue-strip";
import { BoxUndo } from "./box-undo";
import { imageTokens, discardImages, insertImage } from "./image-tokens";
// Composer matching GPUI native-chat.png:
// Tall bordered input box ("Ask anything: @bot, >thread, ~machine, %project, #room, $skill, /btw"),
// slash-command popup (composer.complete), mentions popup, and bottom toolbar row
// with model chip on the left and accent-blue Send / red Stop on the right.
import { parsePauseNotice, renderPauseNotice } from "./budget-notice";
import type { DeliveryView } from "./delivery-ladder";
import { applyTriggerChoice, findTriggerAtCaret } from "./composer-triggers";
import { Suggestion } from "./suggest";
import { ComposerPills } from "./composer-pills";
import type { MessageRef } from "./user-refs";
import { getLocale, t, trs } from "./i18n";
import {
  applyFavoriteKeysToSnapshot,
  applyRuntimeToSnapshot,
  buildPickerViewModel,
  matchesModelQuery,
  normalizeFavKey,
  normalizeFavKeys,
  parsePickerResponse,
  toggleFavoriteKey,
  type PickerSnapshot,
} from "./model-picker-model";
import type { PlanModeInfo } from "./sidebar";
import { chunk, chunkFailed } from "./lazy-chunk";
import type { renderUsagePopover, UsageActId, UsageCombo, UsagePayload } from "./usage-popover";
import { LazyFavoriteMenu } from "./favorite-models-lazy";
import { makeProviderMarkSvg, providerBadge } from "./provider-mark";
import { deckFits, fetchDeck } from "./model-deck-lazy";
import type { DeckPick, ModelDeck } from "./model-deck";
import type { DeckSheet } from "./model-deck-sheet";

/** Local time until the hub-selected allowance window resets, rounded up to the minute. */
export function chipResetTime(at: number, now: number): string {
  if (!Number.isSafeInteger(at) || at <= now) return "";
  const minutes = Math.ceil((at - now) / 60);
  if (minutes >= 1440) return t("gpui.acct.in.days", "in {d}d {h}h", { d: Math.floor(minutes / 1440), h: Math.floor(minutes / 60) % 24 });
  if (minutes >= 60) return t("gpui.acct.in.hours", "in {h}h {m}m", { h: Math.floor(minutes / 60), m: minutes % 60 });
  return t("gpui.acct.in.minutes", "in {m}m", { m: minutes });
}

export interface SlashCommand {
  word: string;
  label: string;
  desc: string;
  /** the hub refuses it to a browser: not offered, and typed by hand the refusal is shown */
  refused?: boolean;
}

export interface Completion {
  start: number; end: number; hint: string; error?: string; showError?: boolean; mentions?: boolean;
  items: Array<{ word: string; label: string; desc: string; insert: string }>;
}

export interface MentionItem {
  online?: boolean;
  local?: boolean;
  sigil: string;
  id: string;
  label: string;
  detail?: string;
  word: string;
}

/** What a popup row of each sigil is: its pick is a pill at once (composer-pills.ts). */
const PICK_KINDS: Record<string, string> = { "@": "bot", ">": "thread", "%": "project", "#": "room", "&": "model", "~": "machine", "$": "skill" };

export interface PendingAttachment {
  name: string;
  mime: string;
  data: string; // raw base64 of a picture an older hub gets inside the message; made when it is sent
  previewUrl: string;
  bytes?: number;
  failed?: boolean;
  file?: File;
  /** A picture's own: it goes up and is sent under this key. */
  key?: string;
  /** What the hub gets, once `ready`; no blob then = it could not be read. */
  blob?: Blob;
  ready?: Promise<void>;
  up?: PictureUpload;
}

export function holdsParts(list: readonly PendingAttachment[], parts: ReadonlyArray<string | File> | null): boolean {
  return sameParts([...list.filter((a) => !a.file).map((a) => a.key ?? a.data), ...list.flatMap((a) => a.file ?? [])], parts ?? []);
}

/** Over what the hub takes in one message, as base64. */
export function tooMuch(pictures: readonly PendingAttachment[]): boolean {
  return pictures.reduce((sum, a) => sum + (a.blob ? a.blob.size * 4 / 3 : a.data.length), 0) > 36 << 20;
}

export interface ComposerCallbacks {
  onSend: (
    text: string,
    attachments: PendingAttachment[],
    videos?: Array<{ name: string; mime: string; file: File; previewUrl: string }>,
  ) => void;
  /** A picture is in the box, or was taken out of it. */
  onPicture?: (picture: PendingAttachment, here: boolean) => void;
  /** What is attached to the draft now. */
  onAttachments?: (all: readonly PendingAttachment[]) => void;
  onRunCommand: (
    text: string,
    attachments: PendingAttachment[],
    videos: Array<{ name: string; mime: string; file: File; previewUrl: string }>,
  ) => void;
  /** Whether this command takes what is attached along (`/spawn`, on a hub that knows it). */
  commandTakesFiles?: (word: string) => boolean;
  onInterrupt: () => void;
  onComplete?: (text: string, caret: number) => Promise<Completion>;
  onQueryMentions: (q: string, kind?: string, before?: string) => Promise<MentionItem[]>;
  /** The hub's word about the draft's reference words (`mentions.resolve`): the box draws each as a pill. */
  onResolveSkills?: (text: string) => Promise<MessageRef[]>;
  onToggleVoice?: () => void;
  onCyclePlanMode?: () => void;
  onSetPlanMode?: (mode: "once" | "always" | "off") => void;
  onLoadModelPicker?: () => Promise<unknown>;
  reconcilePickerSnapshot?: (snap: PickerSnapshot) => PickerSnapshot;
  onSelectModel?: (provider: string, model: string) => Promise<void> | void;
  onSelectEffort?: (effort: string) => Promise<void> | void;
  /** The phone's picker: one agent's list of an older hub, and a whole draft set at once (rejects when the hub refuses it). */
  onLoadAgentModels?: (provider: string) => Promise<unknown>;
  onSetModel?: (deck: ModelDeck, to: DeckPick) => Promise<void>;
  isRunning?: () => boolean;
  onSelectPermission?: (runtime: string) => Promise<void> | void;
  onToggleFavorite?: (provider: string, model: string, on: boolean) => Promise<string[] | null | void> | void;
  getFavoriteModels?: () => string[];
  onFetchUsage?: () => Promise<{ usage?: UsagePayload | null; combo?: UsageCombo | null } | null>;
  onUsageAction?: (act: UsageActId) => void;
  onBudgetAction?: (action: string, value: string) => void;
  onQuotaAction?: (action: string) => void;
  onDraftChange?: (text: string) => void;
  /** The open thread is on a linked machine: files stay on this one. */
  filesStay?: () => boolean;
}

/** "High": a level's word in the page's language. "" is the model's own: auto, or default where the model has an "auto" of its own. */
function effortWord(value: string, fallback: string, hasExplicitAuto = false): string {
  const key = value === "" ? (hasExplicitAuto ? "default" : "auto") : value.toLowerCase();
  let text: string;
  switch (key) {
    case "default": text = t("model.level.default", "default"); break;
    case "auto": text = t("model.level.auto", "auto"); break;
    case "off": text = t("model.level.off", "off"); break;
    case "none": text = t("model.level.none", "none"); break;
    case "minimal": text = t("model.level.minimal", "minimal"); break;
    case "low": text = t("model.level.low", "low"); break;
    case "medium": text = t("model.level.medium", "medium"); break;
    case "high": text = t("model.level.high", "high"); break;
    case "xhigh":
      text = getLocale() === "en" ? t("ios.effort.xhigh", "Extra high") : t("model.level.xhigh", "xhigh");
      break;
    case "max": text = t("model.level.max", "max"); break;
    case "ultra": text = t("model.level.ultra", "ultra"); break;
    case "persistent": text = t("model.level.persistent", "persistent"); break;
    default: text = (fallback || key).replace(/[_-]+/g, " "); break;
  }
  return text ? text.charAt(0).toUpperCase() + text.slice(1) : text;
}

const SVG_NS = "http://www.w3.org/2000/svg";
import { isAllowedPdfFile, isAllowedVideoFile } from "./video-attach";
const MAX_ATTACHMENTS = 8;
const ALLOWED_IMAGE_MIMES = new Set(["image/bmp", "image/x-ms-bmp", "image/tiff", "image/png", "image/jpeg", "image/webp", "image/gif"]);
const canAttach = (f: File): boolean => ALLOWED_IMAGE_MIMES.has(f.type) || isAllowedVideo(f) || isAllowedPdfFile(f);
function isAllowedVideo(file: File): boolean {
  return isAllowedVideoFile(file);
}

const makeComposerIcon = (paths: string[]) => pathIcon(paths, 15);

function makePlanDocIcon(): SVGSVGElement {
  return makeComposerIcon([
    "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z",
    "M14 2v6h6",
    "M16 13H8",
    "M16 17H8",
    "M10 9H8",
  ]);
}

function makePlanPlayIcon(): SVGSVGElement {
  return makeComposerIcon(["M6 4l14 8-14 8z"]);
}

function makeStarIcon(filled: boolean): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "13");
  svg.setAttribute("height", "13");
  svg.setAttribute("fill", filled ? "currentColor" : "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.8");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(SVG_NS, "path");
  p.setAttribute("d", "M12 2.5l2.9 6 6.6.9-4.8 4.6 1.2 6.5L12 17.4l-5.9 3.1 1.2-6.5-4.8-4.6 6.6-.9z");
  svg.appendChild(p);
  return svg;
}

export class ComposerView {
  private position?: Completion;
  /** The rows and hint on screen are the last text's, kept until this text's come: drawn, never picked from. */
  private held = false;
  private signature = document.createElement("div");
  private popupEl: HTMLElement;
  private attachStripEl: HTMLElement;
  private trayObserver?: ResizeObserver;
  private planBarEl: HTMLElement;
  private fileInput: HTMLInputElement;
  private textarea: HTMLTextAreaElement;
  private undo = new BoxUndo();
  private composing = false;
  private afterCompose: (() => void)[] = [];
  private composeTimer: number | null = null;
  private pills: ComposerPills;
  private memoryEl: HTMLElement;
  private memoryFill: HTMLElement;
  private memoryText: HTMLElement;
  private modelBtn: HTMLButtonElement;
  private favoriteMenu: LazyFavoriteMenu;
  private providerMarkEl: HTMLElement;
  private modelTextEl: HTMLElement;
  private modelChip = "default";
  private resetAt = 0;
  private resetTimer?: number;
  private modelPickerEl: HTMLElement;
  private modelSearchInput: HTMLInputElement;
  private modelPickerBodyEl: HTMLElement;
  private modelPickerEffortsEl: HTMLElement;
  private modelPickerPermissionsEl: HTMLElement;
  private modelPickerOpen = false;
  private releaseModelTrap: (() => void) | null = null;
  private releaseUsageTrap: (() => void) | null = null;
  private modelPickerLoading = false;
  private modelPickerSnap: PickerSnapshot | null = null;
  private modelPickerContext = "";
  private modelPickerGen = 0;
  /** The phone's picker while it is open. */
  private deck: DeckSheet | null = null;
  private deckGen = 0;
  private modelPickerQuery = "";
  private modelPickerFocusIdx = -1;
  private usageBtn: HTMLButtonElement;
  private usagePopoverEl: HTMLElement;
  private usagePopoverOpen = false;
  private usageReqSeq = 0;
  private noticesEl: HTMLElement;
  private deliveryEl: HTMLElement;
  private onDocMouseDown: (e: MouseEvent) => void;
  private onDocKeyDown: (e: KeyboardEvent) => void;
  private planChipBtn: HTMLButtonElement;
  private planChipIconHost: HTMLElement;
  private planChipLbl: HTMLElement;
  private attachBtn: HTMLButtonElement;
  private voiceBtn: HTMLButtonElement;
  private sendBtn: HTMLButtonElement;
  private stopBtn: HTMLButtonElement;
  private errorEl: HTMLElement;
  private replyEl: HTMLElement;
  private cb: ComposerCallbacks;

  private commands: string[] = [];
  private mentionItems: MentionItem[] = [];
  private mentionReqSeq = 0;
  private mentionStart = -1;
  private popupIdx = 0;
  private enabled = false;
  private attachments: PendingAttachment[] = [];
  private readonly bars = new WeakMap<PendingAttachment, HTMLElement>();
  private planMode: PlanModeInfo | null = null;
  private readonly suggestion = new Suggestion();
  private ghostKey: HTMLButtonElement;

  constructor(container: HTMLElement, cb: ComposerCallbacks) {
    this.cb = cb;

    const wrap = document.createElement("div");
    wrap.className = "bp-composer";
    wrap.setAttribute("data-testid", "composer");

    const inner = document.createElement("div");
    inner.className = "bp-composer-inner";

    this.signature.className = "bp-popup-desc";
    this.signature.setAttribute("aria-live", "polite");
    this.popupEl = document.createElement("div");
    this.popupEl.className = "bp-composer-popup bp-hidden";
    this.popupEl.setAttribute("data-testid", "slash-menu");

    this.errorEl = document.createElement("div");
    this.errorEl.className = "bp-composer-err bp-hidden";

    // Reply's strip (the desktop's reply-strip): who wrote the message and its first line; a tap goes to it, × drops the reply
    this.replyEl = document.createElement("div");
    this.replyEl.className = "bp-reply-strip bp-hidden";
    this.replyEl.setAttribute("data-testid", "composer-reply");

    this.attachStripEl = document.createElement("div");
    this.attachStripEl.className = "bp-attach-strip bp-hidden";
    this.attachStripEl.setAttribute("data-testid", "composer-attachments");

    this.planBarEl = document.createElement("div");
    this.planBarEl.className = "bp-plan-bar bp-hidden";
    this.planBarEl.setAttribute("data-testid", "composer-plan-bar");

    this.fileInput = document.createElement("input");
    this.fileInput.type = "file";
    this.fileInput.accept = "image/bmp,image/tiff,image/png,image/jpeg,image/webp,image/gif,video/mp4,video/quicktime,video/webm,video/x-m4v,video/3gpp,application/pdf,.pdf";
    this.fileInput.multiple = true;
    this.fileInput.className = "bp-hidden";
    this.fileInput.setAttribute("data-testid", "composer-file-input");
    this.fileInput.addEventListener("change", () => {
      if (this.fileInput.files) void this.addFiles(Array.from(this.fileInput.files));
      this.fileInput.value = "";
    });

    this.textarea = document.createElement("textarea");
    this.textarea.className = "bp-composer-input";
    this.textarea.rows = 2;
    this.textarea.placeholder = t("composer.placeholder", "Ask anything: @bot, >thread, ~machine, %project, #room, $skill, /btw");
    this.textarea.setAttribute("data-testid", "composer-input");
    this.pills = new ComposerPills(this.textarea, { resolve: cb.onResolveSkills, removeImages: (ns) => this.removeImages(ns) });
    // the ghost text's key: a tap or click takes it too (it is no stop of the Tab key, which takes it itself)
    this.ghostKey = document.createElement("button");
    this.ghostKey.type = "button";
    this.ghostKey.tabIndex = -1;
    this.ghostKey.className = "bp-ghost-key bp-hidden";
    this.ghostKey.textContent = "Tab";
    this.ghostKey.setAttribute("aria-label", t("web.composer.suggest", "Use the suggestion"));
    this.ghostKey.setAttribute("data-testid", "composer-suggestion");
    this.ghostKey.addEventListener("click", () => { this.takeSuggestion(); });
    this.pills.field.append(this.ghostKey);

    // Toolbar row under the input box (matches GPUI native-chat.png)
    const bar = document.createElement("div");
    bar.className = "bp-composer-bar";

    const modelWrap = document.createElement("button");
    modelWrap.type = "button";
    modelWrap.className = "bp-composer-model";
    modelWrap.setAttribute("data-testid", "composer-model-chip");
    modelWrap.setAttribute("aria-haspopup", "dialog");
    modelWrap.setAttribute("aria-expanded", "false");
    modelWrap.title = t("composer.model.tip", "Choose the model and effort");
    this.modelBtn = modelWrap;
    this.providerMarkEl = document.createElement("span");
    this.providerMarkEl.className = "bp-provider-mark";
    this.providerMarkEl.textContent = "●";
    this.modelTextEl = document.createElement("span");
    this.modelTextEl.className = "bp-model-text";
    this.modelTextEl.textContent = "default";
    const modelChevron = document.createElement("span");
    modelChevron.className = "bp-model-caret";
    modelChevron.textContent = "▾";
    modelWrap.append(this.providerMarkEl, this.modelTextEl, modelChevron);
    modelWrap.addEventListener("click", () => { void this.toggleModelPicker(); });
    // held instead of tapped: the favorites, under the same finger
    this.favoriteMenu = new LazyFavoriteMenu(modelWrap, {
      listed: () => this.modelPickerSnap,
      load: () => this.reloadModelPicker(true),
      opening: () => { this.closeModelPicker(); this.closePopup(); },
      pick: (provider, model) => { void this.cb.onSelectModel?.(provider, model); },
      full: () => { if (!this.modelPickerOpen) void this.toggleModelPicker(); },
      failed: (why) => this.showError(why || t("gpui.no.models", "No models")),
      mark: (provider) => this.renderProviderGlyph(provider),
      star: () => makeStarIcon(false),
      trs,
      words: {
        get title() { return t("gpui.picker.favorites", "Favorites"); },
        get none() { return t("model.favorites.none", "No favorites yet: star models in the picker"); },
      },
    });

    this.modelPickerEl = document.createElement("div");
    this.modelPickerEl.className = "bp-model-picker bp-hidden";
    this.modelPickerEl.setAttribute("data-testid", "model-picker");
    this.modelPickerEl.setAttribute("role", "dialog");
    this.modelPickerEl.setAttribute("aria-label", t("model.choose", "Choose model"));
    const mpHead = document.createElement("div");
    mpHead.className = "bp-mp-search-wrap";
    this.modelSearchInput = document.createElement("input");
    this.modelSearchInput.type = "search";
    this.modelSearchInput.className = "bp-mp-search";
    this.modelSearchInput.placeholder = t("gpui.search.models", "Search models");
    this.modelSearchInput.setAttribute("data-testid", "model-picker-search");
    this.modelSearchInput.addEventListener("input", () => {
      this.modelPickerQuery = this.modelSearchInput.value;
      this.modelPickerFocusIdx = -1;
      this.renderModelPicker();
    });
    this.modelSearchInput.addEventListener("keydown", (e) => {
      if (isImeEvent(e)) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        this.closeModelPicker();
        this.textarea.focus();
        return;
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const items = this.modelPickerFocusableButtons();
        if (items.length === 0) return;
        e.preventDefault();
        const delta = e.key === "ArrowDown" ? 1 : -1;
        this.modelPickerFocusIdx =
          this.modelPickerFocusIdx < 0
            ? (delta > 0 ? 0 : items.length - 1)
            : (this.modelPickerFocusIdx + delta + items.length) % items.length;
        this.updateModelPickerKbdFocus(items);
        return;
      }
      if (e.key === "Enter") {
        const items = this.modelPickerFocusableButtons();
        const target =
          this.modelPickerFocusIdx >= 0 && this.modelPickerFocusIdx < items.length
            ? items[this.modelPickerFocusIdx]
            : (this.modelPickerQuery.trim() ? items[0] : undefined);
        if (target) {
          e.preventDefault();
          target.click();
        }
      }
    });
    mpHead.appendChild(this.modelSearchInput);
    this.modelPickerBodyEl = document.createElement("div");
    this.modelPickerBodyEl.className = "bp-mp-body";
    this.modelPickerEffortsEl = document.createElement("div");
    this.modelPickerEffortsEl.className = "bp-mp-efforts bp-hidden";
    this.modelPickerPermissionsEl = document.createElement("div");
    this.modelPickerPermissionsEl.className = "bp-mp-permissions bp-hidden";
    this.modelPickerPermissionsEl.setAttribute("role", "group");
    this.modelPickerPermissionsEl.setAttribute("aria-label", t("native.thread.permissions", "Permissions"));
    this.modelPickerPermissionsEl.setAttribute("data-testid", "model-picker-permissions");
    this.modelPickerEl.append(mpHead, this.modelPickerBodyEl, this.modelPickerEffortsEl, this.modelPickerPermissionsEl);

    this.planChipBtn = document.createElement("button");
    this.planChipBtn.type = "button";
    this.planChipBtn.className = "bp-plan-chip bp-hidden";
    this.planChipBtn.setAttribute("data-testid", "composer-plan-chip");
    this.planChipBtn.setAttribute("aria-pressed", "false");
    this.planChipIconHost = document.createElement("span");
    this.planChipIconHost.className = "bp-plan-chip-ic";
    this.planChipIconHost.appendChild(makePlanDocIcon());
    this.planChipLbl = document.createElement("span");
    this.planChipLbl.textContent = t("gpui.mgmt.plan.tab", "Plan");
    this.planChipBtn.append(this.planChipIconHost, this.planChipLbl);
    this.planChipBtn.addEventListener("click", () => this.cb.onCyclePlanMode?.());

    // infinite context: the memory's bar and the hub's words (bots/recall/progress.rs), shown only for a thread that has it
    this.memoryEl = document.createElement("div");
    this.memoryEl.className = "bp-composer-memory bp-hidden";
    this.memoryEl.setAttribute("data-testid", "composer-memory");
    const meter = document.createElement("div");
    meter.className = "bp-memory-meter";
    this.memoryFill = document.createElement("div");
    this.memoryFill.className = "bp-memory-fill";
    meter.appendChild(this.memoryFill);
    this.memoryText = document.createElement("span");
    this.memoryEl.append(meter, this.memoryText);

    const btns = document.createElement("div");
    btns.className = "bp-composer-btns";

    this.attachBtn = document.createElement("button");
    this.attachBtn.type = "button";
    this.attachBtn.className = "icon bp-composer-tool";
    this.attachBtn.title = t("web.composer.attach", "Attach file");
    this.attachBtn.setAttribute("aria-label", t("web.composer.attach", "Attach file"));
    this.attachBtn.setAttribute("data-testid", "composer-attach");
    this.attachBtn.appendChild(makeComposerIcon([
      "M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48",
    ]));
    this.attachBtn.addEventListener("click", () => this.fileInput.click());

    this.voiceBtn = document.createElement("button");
    this.voiceBtn.type = "button";
    this.voiceBtn.className = "icon bp-composer-tool";
    this.voiceBtn.title = t("web.composer.voice", "Voice dictation");
    this.voiceBtn.setAttribute("aria-label", t("web.composer.voice", "Voice dictation"));
    this.voiceBtn.setAttribute("data-testid", "composer-voice");
    this.voiceBtn.appendChild(makeComposerIcon([
      "M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z",
      "M19 10v2a7 7 0 0 1-14 0v-2",
      "M12 19v4",
      "M8 23h8",
    ]));
    this.voiceBtn.addEventListener("click", () => this.cb.onToggleVoice?.());

    this.stopBtn = document.createElement("button");
    this.stopBtn.type = "button";
    this.stopBtn.className = "primary stop bp-hidden";
    this.stopBtn.textContent = t("composer.stop", "Stop");
    this.stopBtn.setAttribute("data-testid", "composer-stop");
    this.stopBtn.addEventListener("click", () => this.cb.onInterrupt());

    this.sendBtn = document.createElement("button");
    this.sendBtn.type = "button";
    this.sendBtn.className = "primary bp-send-btn";
    this.sendBtn.textContent = t("composer.send", "Send");
    this.sendBtn.setAttribute("data-testid", "composer-send");
    this.sendBtn.addEventListener("click", () => this.submit());

    this.noticesEl = document.createElement("div");
    this.noticesEl.className = "bp-composer-notices";
    this.noticesEl.setAttribute("data-testid", "composer-notices");

    this.deliveryEl = document.createElement("div");
    this.deliveryEl.className = "bp-composer-delivery";
    this.deliveryEl.setAttribute("data-testid", "composer-delivery");

    this.usageBtn = document.createElement("button");
    this.usageBtn.type = "button";
    this.usageBtn.className = "bp-composer-usage bp-hidden";
    this.usageBtn.setAttribute("data-testid", "composer-usage-chip");
    this.usageBtn.setAttribute("aria-haspopup", "dialog");
    this.usageBtn.setAttribute("aria-expanded", "false");
    this.usageBtn.title = t("composer.usage.tip", "Context and token usage");
    this.usageBtn.addEventListener("click", () => { void this.toggleUsagePopover(); });

    this.usagePopoverEl = document.createElement("div");
    this.usagePopoverEl.className = "bp-usage-popover bp-hidden";
    this.usagePopoverEl.setAttribute("data-testid", "usage-popover");
    this.usagePopoverEl.setAttribute("role", "dialog");

    btns.append(this.usageBtn, this.attachBtn, this.voiceBtn, this.stopBtn, this.sendBtn);
    bar.append(modelWrap, this.planChipBtn, this.memoryEl, btns);
    inner.append(this.noticesEl, this.deliveryEl, this.usagePopoverEl, this.modelPickerEl, this.popupEl, this.signature, this.errorEl, this.replyEl, this.attachStripEl, this.planBarEl, this.fileInput, this.pills.field, bar);
    wrap.appendChild(inner);
    container.appendChild(wrap);

    window.addEventListener("resize", () => { if (this.modelPickerOpen) this.fitModelPicker(); });

    this.onDocMouseDown = (e: MouseEvent) => {
      if (!this.modelPickerEl.isConnected) {
        document.removeEventListener("mousedown", this.onDocMouseDown);
        document.removeEventListener("keydown", this.onDocKeyDown);
        return;
      }
      const target = e.target as Node | null;
      if (this.modelPickerOpen && (!target || (!this.modelPickerEl.contains(target) && !this.modelBtn.contains(target)))) {
        this.closeModelPicker();
      }
      if (this.usagePopoverOpen && (!target || (!this.usagePopoverEl.contains(target) && !this.usageBtn.contains(target)))) {
        this.closeUsagePopover();
      }
    };
    this.onDocKeyDown = (e: KeyboardEvent) => {
      if (isImeEvent(e)) return;
      if (e.key === "Escape" && this.modelPickerOpen) {
        e.preventDefault();
        this.closeModelPicker();
        this.textarea.focus();
      }
      if (e.key === "Escape" && this.usagePopoverOpen) {
        e.preventDefault();
        this.closeUsagePopover();
      }
    };
    document.addEventListener("mousedown", this.onDocMouseDown);
    document.addEventListener("keydown", this.onDocKeyDown);

    wrap.addEventListener("dragover", (e) => {
      if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
    });
    wrap.addEventListener("drop", (e) => {
      if (!e.dataTransfer?.files.length) return;
      e.preventDefault();
      e.stopPropagation();
      this.addFiles(Array.from(e.dataTransfer.files));
    });

    this.textarea.addEventListener("paste", (e) => {
      const data = e.clipboardData, files = Array.from(data?.files ?? []);
      // text with a file this box cannot take (another program's own format of it) is pasted as text
      if (!files.length || (data?.getData("text/plain") && (this.cb.filesStay?.() || !files.some(canAttach)))) return;
      e.preventDefault();
      this.addFiles(files);
    });

    this.textarea.addEventListener("beforeinput", (e) => {
      const { selectionStart, selectionEnd } = this.textarea;
      this.undo.at = /Backward$/.test(e.inputType) ? selectionEnd : selectionStart;
      // the browser's own Undo and Redo (its menu, a phone's shake)
      if (/^history/.test(e.inputType) && e.cancelable) {
        e.preventDefault();
        this.stepBack(e.inputType === "historyRedo");
      }
    });

    this.textarea.addEventListener("input", (e) => {
      const { inputType, isComposing } = e as InputEvent;
      if (!isComposing) this.undo.note(this.textarea.value, this.textarea.selectionStart, inputType === "insertText" ? "type" : /^deleteContent/.test(inputType) ? "delete" : "");
      this.autoGrow();
      this.clearError();
      this.updatePopups();
      this.cb.onDraftChange?.(this.textarea.value);
    });

    this.textarea.addEventListener("click", () => {
      this.updatePopups();
    });

    this.textarea.addEventListener("keyup", (e) => {
      if (e.key === "ArrowLeft" || e.key === "ArrowRight" || e.key === "Home" || e.key === "End") {
        this.updatePopups();
      }
    });

    this.textarea.addEventListener("compositionstart", () => {
      this.composing = true;
      if (this.composeTimer !== null) {
        window.clearTimeout(this.composeTimer);
        this.composeTimer = null;
      }
    });

    const endCompose = () => {
      this.composing = false;
      this.flushAfterComposition();
    };
    this.textarea.addEventListener("compositionend", () => {
      this.undo.note(this.textarea.value, this.textarea.selectionStart);
      endCompose();
    });
    this.textarea.addEventListener("blur", endCompose);

    this.textarea.addEventListener("keydown", (e) => this.onKey(e));
  }

  private onKey(e: KeyboardEvent): void {
    if (isImeEvent(e)) return;
    const key = shortcutKey(e);
    if ((isMac ? e.metaKey : e.ctrlKey) && !e.altKey && (key === "z" || (key === "y" && !isMac && !e.shiftKey))) {
      e.preventDefault();
      this.stepBack(key === "y" || e.shiftKey);
      return;
    }
    if (e.key === "Escape" && (this.mentionItems.length || findTriggerAtCaret(this.textarea.value, this.textarea.selectionStart))) {
      e.preventDefault();
      this.dismissPopup();
      return;
    }
    if (this.mentionItems.length) {
      const count = this.mentionItems.length;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        this.popupIdx = (this.popupIdx + (e.key === "ArrowDown" ? 1 : -1) + count) % count;
        this.renderPopup();
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        e.preventDefault();
        this.applyPopupChoice(this.popupIdx);
        return;
      }
    }
    if (e.key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey && this.takeSuggestion()) {
      e.preventDefault();
      return;
    }
    if (e.key === "Escape" && this.suggestion.offer(this.textarea.value)) {
      e.preventDefault();
      this.suggestion.putAway();
      this.autoGrow();
      return;
    }
    if (e.key === "Tab" && e.shiftKey && this.planMode !== null) {
      e.preventDefault();
      this.cb.onCyclePlanMode?.();
      return;
    }
    if (matchesKey(e,"send","enter") || (e.ctrlKey && e.key==="Enter")) {
      e.preventDefault();
      this.submit();
    }
  }

  private stepBack(redo: boolean): void {
    const to = this.enabled && this.undo.step(redo);
    if (!to) return;
    this.closePopup();
    this.textarea.blur(); // focused anew it scrolls to the caret
    this.writeEdit(to);
  }

  public setCommands(cmds: SlashCommand[]): void {
    this.commands = cmds.map(c => c.word.replace(/^\/?/, "/").toLowerCase());
  }

  private renderModelChip(): void {
    window.clearTimeout(this.resetTimer);
    const now = Math.floor(Date.now() / 1000);
    const when = chipResetTime(this.resetAt, now);
    const sep = this.modelChip.lastIndexOf(" · ");
    if (!when || sep < 0) {
      this.modelTextEl.textContent = this.modelChip;
      return;
    }
    const name = document.createElement("span");
    name.className = "bp-model-name";
    name.textContent = this.modelChip.slice(0, sep);
    const limit = document.createElement("span");
    limit.textContent = this.modelChip.slice(sep);
    const reset = document.createElement("span");
    reset.className = "bp-model-reset";
    reset.textContent = " · " + t("gpui.combo.resets", "resets {when}", { when });
    reset.dataset.compact = " · " + when;
    this.modelTextEl.replaceChildren(name, limit, reset);
    const seconds = (this.resetAt - now - 1) % 60 + 1;
    this.resetTimer = window.setTimeout(() => this.renderModelChip(), seconds * 1000);
  }

  public setModelChip(chip: string, provider?: string, ctxPct?: number, resetAt = 0): void {
    const badge = providerBadge(provider);
    const svg = badge.mark ? makeProviderMarkSvg(badge.mark) : null;
    if (svg) this.providerMarkEl.replaceChildren(svg);
    else this.providerMarkEl.textContent = badge.glyph;
    this.providerMarkEl.style.color = badge.color;
    this.providerMarkEl.title = badge.title;
    if (this.modelChip !== chip || this.resetAt !== resetAt) {
      this.modelChip = chip || "default";
      this.resetAt = resetAt;
      this.renderModelChip();
    }
    // Context percentage lives on the dedicated clickable usage chip (usageBtn),
    // never inside the model picker button, so clicking it opens the usage popover.
    if (typeof ctxPct === "number" && Number.isFinite(ctxPct) && ctxPct >= 0) {
      if (!this.usageBtn.textContent || this.usageBtn.dataset.fromPct === "1") {
        this.usageBtn.dataset.fromPct = "1";
        this.setUsageChip(undefined, ctxPct);
      }
    } else if (this.usageBtn.dataset.fromPct === "1") {
      this.setUsageChip("", undefined);
    }
  }

  public setUsageChip(tokChip?: string, ctxPct?: number): void {
    const trimmed = (tokChip || "").trim();
    if (trimmed) {
      delete this.usageBtn.dataset.fromPct;
    }
    const label = trimmed || (
      typeof ctxPct === "number" && Number.isFinite(ctxPct) && ctxPct >= 0
        ? `ctx ${Math.round(ctxPct)}%`
        : ""
    );
    this.usageBtn.textContent = label;
    this.usageBtn.classList.toggle("bp-hidden", !label);
    this.usageBtn.classList.remove("tone-warn", "tone-bad");
    if (typeof ctxPct === "number" && Number.isFinite(ctxPct)) {
      if (ctxPct >= 85) this.usageBtn.classList.add("tone-bad");
      else if (ctxPct >= 60) this.usageBtn.classList.add("tone-warn");
    }
  }

  public setPauseNotices(budget?: unknown, quota?: unknown): void {
    this.noticesEl.replaceChildren();
    const bn = parsePauseNotice(budget);
    if (bn) {
      this.noticesEl.appendChild(
        renderPauseNotice(bn, "budget", (action, value) => this.cb.onBudgetAction?.(action, value)),
      );
    }
    const qn = parsePauseNotice(quota);
    if (qn) {
      this.noticesEl.appendChild(
        renderPauseNotice(qn, "quota", (action) => this.cb.onQuotaAction?.(action)),
      );
    }
  }

  public setDeliveryRows(
    _rows: Array<{ msg?: string; delivery?: DeliveryView | null }> | null | undefined,
    _onAction?: (actionId: string, messageId: string) => void,
  ): void {
    // Delivery status is rendered inline inside each QueueStrip row (one row per message, zero duplicate buttons).
    this.deliveryEl.replaceChildren();
  }

  public closeUsagePopover(): void {
    if (!this.usagePopoverOpen) return;
    this.usagePopoverOpen = false;
    this.releaseUsageTrap?.();
    this.releaseUsageTrap = null;
    this.usagePopoverEl.classList.add("bp-hidden");
    this.usageBtn.setAttribute("aria-expanded", "false");
  }

  public openModelPicker(): void {
    if (!this.modelPickerOpen) {
      void this.toggleModelPicker();
    }
  }

  /** The panel's own code (usage-popover.ts), a chunk: fetched once the page is idle, or by the first press. */
  private loadUsage = chunk<{ renderUsagePopover: typeof renderUsagePopover }>("usage-popover.js");

  public prefetchUsage(): void {
    void this.loadUsage().catch(() => {});
  }

  private async toggleUsagePopover(): Promise<void> {
    if (this.usagePopoverOpen) {
      this.closeUsagePopover();
      return;
    }
    this.closeModelPicker();
    this.usagePopoverOpen = true;
    this.usageBtn.setAttribute("aria-expanded", "true");
    this.usagePopoverEl.classList.remove("bp-hidden");
    this.releaseUsageTrap?.();
    this.releaseUsageTrap = trapDialog(this.usagePopoverEl, { modal: false, label: t("usage.title", "Usage"), onEscape: () => this.closeUsagePopover() });
    await this.fillUsagePopover();
  }

  private async fillUsagePopover(): Promise<void> {
    this.usagePopoverEl.replaceChildren();
    const loading = document.createElement("div");
    loading.className = "bp-usage-sect bp-usage-empty";
    loading.textContent = t("web.usage.loading", "Loading usage…");
    this.usagePopoverEl.appendChild(loading);

    const seq = ++this.usageReqSeq;
    let wrong: unknown;
    const [res, mod] = await Promise.all([
      Promise.resolve(this.cb.onFetchUsage?.()).catch(() => null) as Promise<{ usage?: UsagePayload | null; combo?: UsageCombo | null } | null | undefined>,
      this.loadUsage().catch((e: unknown) => { wrong = e; return null; }),
    ]);
    if (seq !== this.usageReqSeq || !this.usagePopoverOpen) return;
    if (!mod) {
      // the hub answered and still the code did not come: only a fresh page has it
      chunkFailed(this.usagePopoverEl, Boolean(res) || wrong instanceof SyntaxError, () => { void this.fillUsagePopover(); });
      return;
    }
    mod.renderUsagePopover(this.usagePopoverEl, res?.usage ?? null, res?.combo ?? null, {
      onClose: () => this.closeUsagePopover(),
      onAction: (act) => {
        if (act === "model") {
          this.openModelPicker();
          return;
        }
        this.cb.onUsageAction?.(act);
      },
      onBudgetAction: (action, value) => this.cb.onBudgetAction?.(action, value),
    });
  }

  public setFeatures(imagesOn: boolean, voiceOn: boolean): void {
    this.attachBtn.classList.toggle("bp-hidden", !imagesOn);
    this.voiceBtn.classList.toggle("bp-hidden", !voiceOn);
  }

  public setVoiceRecording(active: boolean): void {
    this.voiceBtn.classList.toggle("recording", active);
    this.voiceBtn.setAttribute("aria-pressed", active ? "true" : "false");
  }

  public setVoiceLevel(level: number): void {
    this.voiceBtn.setAttribute("data-level", String(level));
  }

  public setDraftRedactor(redact: ((s: string) => string) | null): void {
    this.pills.setRedactor(redact);
  }

  public getDraft(): string {
    return this.textarea.value;
  }

  /** Another thread is on show: its skills are its own, so the hub is asked again about the draft's reference words. */
  public resetSkillPills(): void {
    this.pills.reset();
  }

  public getCaret(): number {
    return this.textarea.selectionStart ?? this.textarea.value.length;
  }

  /** The thread's memory progress as the hub words it (`thread.memory`), or null for a thread without infinite context. */
  public setMemory(m: MemoryProgress | null | undefined): void {
    this.memoryEl.classList.toggle("bp-hidden", !m);
    if (!m) return;
    const total = m.total ?? 0;
    const fill = total > 0 ? Math.min(1, (m.done ?? 0) / total) : 1;
    this.memoryFill.style.width = `${Math.round(fill * 100)}%`;
    this.memoryFill.dataset.state = m.state ?? "";
    this.memoryText.textContent = m.line ?? "";
    this.memoryEl.title = [m.status, m.lines, m.viewLine].filter(Boolean).join("\n");
  }

  public setPlanMode(mode: PlanModeInfo | null): void {
    this.planMode = mode;
    this.textarea.classList.remove("is-plan", "is-plan-exec");
    this.sendBtn.classList.remove("is-plan", "is-plan-exec");
    this.planChipBtn.classList.remove("is-plan", "is-exec");
    this.planBarEl.classList.remove("is-exec");

    if (!mode) {
      this.planChipBtn.classList.add("bp-hidden");
      this.planChipBtn.setAttribute("aria-pressed", "false");
      this.planBarEl.classList.add("bp-hidden");
      this.planBarEl.replaceChildren();
      this.sendBtn.textContent = t("composer.send", "Send");
      return;
    }

    const phase = mode.phase;
    const active = phase !== "off";
    const isPlanTone = phase === "armed" || phase === "planning" || phase === "pending";
    const isExec = phase === "executing";

    this.planChipBtn.classList.remove("bp-hidden");
    this.planChipBtn.classList.toggle("is-plan", isPlanTone);
    this.planChipBtn.classList.toggle("is-exec", isExec);
    this.planChipBtn.setAttribute("aria-pressed", active ? "true" : "false");
    const tip = `${t("gpui.planmode.tip", "Plan before acting (1 turn, always, or off)")} · Shift+Tab`;
    this.planChipBtn.title = tip;
    this.planChipBtn.setAttribute("aria-label", tip);
    this.planChipIconHost.replaceChildren(isExec ? makePlanPlayIcon() : makePlanDocIcon());
    this.planChipLbl.textContent = isExec
      ? t("gpui.planmode.chip.building", "Building")
      : phase === "pending"
        ? t("gpui.mgmt.fab.reviewbtn", "Review")
        : isPlanTone && mode.once
          ? t("gpui.planmode.chip.once", "Plan · 1t")
          : t("gpui.mgmt.plan.tab", "Plan");

    this.textarea.classList.toggle("is-plan", isPlanTone);
    this.textarea.classList.toggle("is-plan-exec", isExec);
    this.sendBtn.classList.toggle("is-plan", isPlanTone);
    this.sendBtn.classList.toggle("is-plan-exec", isExec);
    this.sendBtn.textContent = isPlanTone
      ? t("gpui.mgmt.plan.tab", "Plan")
      : t("composer.send", "Send");

    if (!active) {
      this.planBarEl.classList.add("bp-hidden");
      this.planBarEl.replaceChildren();
      return;
    }

    this.planBarEl.classList.remove("bp-hidden");
    this.planBarEl.classList.toggle("is-exec", isExec);
    const barIcon = document.createElement("span");
    barIcon.className = "bp-plan-bar-ic";
    barIcon.appendChild(isExec ? makePlanPlayIcon() : makePlanDocIcon());
    const barMsg = document.createElement("span");
    barMsg.className = "bp-plan-bar-text";
    barMsg.textContent = phase === "armed" && mode.once
      ? t("gpui.planmode.bar.once", "Plan mode (1 turn) — explores and proposes a plan before editing")
      : phase === "armed"
        ? t("gpui.planmode.bar.always", "Plan mode — explores and proposes a plan before editing")
        : phase === "planning"
          ? t("gpui.planmode.bar.planning", "Planning — drafting a plan before edits")
          : phase === "pending"
            ? t("gpui.planmode.bar.pending", "Proposed plan awaits review below")
            : t("gpui.planmode.bar.executing", "Building the approved plan");

    const nodes: HTMLElement[] = [barIcon, barMsg];
    if (phase === "armed" || phase === "planning") {
      const scopes = document.createElement("div");
      scopes.className = "bp-plan-scopes";
      const mkScope = (lbl: string, on: boolean, target: "once" | "always" | "off", tid: string) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-plan-scope-btn" + (on ? " active" : "");
        b.textContent = lbl;
        b.disabled = !this.enabled;
        b.setAttribute("data-testid", tid);
        b.addEventListener("click", () => this.cb.onSetPlanMode?.(target));
        return b;
      };
      scopes.append(
        mkScope(t("gpui.planmode.scope.once", "1 turn"), mode.once, "once", "plan-scope-once"),
        mkScope(t("gpui.planmode.scope.always", "Always"), !mode.once, "always", "plan-scope-always"),
        mkScope(t("gpui.bots.recall.off", "Off"), false, "off", "plan-scope-off"),
      );
      nodes.push(scopes);
    }
    this.planBarEl.replaceChildren(...nodes);
  }

  public setState(enabled: boolean, running: boolean): void {
    this.enabled = enabled;
    this.textarea.disabled = !enabled;
    this.sendBtn.disabled = !enabled;
    this.attachBtn.disabled = !enabled;
    this.voiceBtn.disabled = !enabled;
    this.modelBtn.disabled = !enabled;
    if (!enabled) {
      this.closeModelPicker();
      this.composing = false;
      this.flushAfterComposition();
    }
    this.planChipBtn.disabled = !enabled;
    this.planBarEl.querySelectorAll<HTMLButtonElement>(".bp-plan-scope-btn").forEach((b) => { b.disabled = !enabled; });
    if (this.deck && this.stopBtn.classList.contains("bp-hidden") === running) this.deck.refresh(); // a turn began or ended: whether another agent can be set
    this.stopBtn.classList.toggle("bp-hidden", !running);
  }

  public destroy(): void {
    this.trayObserver?.disconnect();
    window.clearTimeout(this.resetTimer);
    if (this.composeTimer != null) {
      window.clearTimeout(this.composeTimer);
      this.composeTimer = null;
    }
    this.composing = false;
    if (this.afterCompose?.length) {
      const steps = this.afterCompose.splice(0);
      for (const fn of steps) fn();
    }
    document.removeEventListener("mousedown", this.onDocMouseDown);
    document.removeEventListener("keydown", this.onDocKeyDown);
  }

  public isModelPickerOpen(): boolean {
    return this.modelPickerOpen;
  }

  public closeModelPicker(): void {
    if (!this.modelPickerOpen) return;
    this.modelPickerOpen = false;
    this.releaseModelTrap?.();
    this.releaseModelTrap = null;
    this.modelPickerFocusIdx = -1;
    this.modelPickerEl.classList.add("bp-hidden");
    this.modelBtn.classList.remove("is-open");
    this.modelBtn.setAttribute("aria-expanded", "false");
  }

  private modelPickerFocusableButtons(): HTMLButtonElement[] {
    return Array.from(this.modelPickerBodyEl.querySelectorAll<HTMLButtonElement>(".bp-mp-row-main:not(:disabled)"));
  }

  private updateModelPickerKbdFocus(items: HTMLButtonElement[]): void {
    items.forEach((btn, idx) => {
      const active = idx === this.modelPickerFocusIdx;
      btn.classList.toggle("is-kbd", active);
      if (active) btn.scrollIntoView({ block: "nearest" });
    });
  }

  public setPickerContext(contextKey: string): void {
    if (contextKey === this.modelPickerContext) return;
    this.modelPickerContext = contextKey;
    this.deckGen++;
    this.deck?.close(); // its draft was for the thread before
    this.favoriteMenu.close();
    this.invalidateModelPicker();
  }

  public invalidateModelPicker(): void {
    this.deck?.refresh();
    this.modelPickerSnap = null;
    this.modelPickerGen++;
    if (this.modelPickerOpen) {
      this.modelPickerLoading = true;
      this.renderModelPicker(false);
      void this.reloadModelPicker();
    }
  }

  public updateFavoriteModels(keys: string[]): void {
    if (!this.modelPickerSnap) return;
    this.modelPickerSnap = applyFavoriteKeysToSnapshot(this.modelPickerSnap, keys);
    if (this.modelPickerOpen) this.renderModelPicker(true);
  }

  public syncPickerRuntime(runtime: string | null | undefined): void {
    if (runtime === undefined || runtime === null || !this.modelPickerSnap) return;
    const next = applyRuntimeToSnapshot(this.modelPickerSnap, runtime);
    if (next === this.modelPickerSnap) return;
    this.modelPickerSnap = next;
    if (this.modelPickerOpen) this.renderModelPicker(true);
  }

  /** Re-fetch authoritative picker state in the background without flashing a loading placeholder. */
  public refreshModelPicker(): void {
    this.deck?.refresh();
    if (!this.modelPickerOpen) return;
    void this.reloadModelPicker();
  }

  private async toggleModelPicker(): Promise<void> {
    if (this.modelBtn.disabled) return;
    if (this.modelPickerOpen) {
      this.closeModelPicker();
      return;
    }
    this.closePopup();
    if (this.cb.onSetModel && this.modelPickerContext && deckFits() && await this.openDeck()) return;
    this.modelPickerOpen = true;
    this.modelPickerQuery = "";
    this.modelPickerFocusIdx = -1;
    this.modelSearchInput.value = "";
    this.modelPickerEl.classList.remove("bp-hidden");
    this.releaseModelTrap?.();
    this.releaseModelTrap = trapDialog(this.modelPickerEl, { modal: false, initialFocus: this.modelSearchInput, keepTextFocus: true });
    this.fitModelPicker();
    this.modelBtn.classList.add("is-open");
    this.modelBtn.setAttribute("aria-expanded", "true");
    this.modelPickerLoading = !this.modelPickerSnap;
    this.renderModelPicker(false);
    this.modelSearchInput.focus();
    await this.reloadModelPicker();
  }

  /** The sheet for a phone (model-deck-sheet.ts); false when its chunk did not come: the list at the composer then. */
  private async openDeck(): Promise<boolean> {
    if (this.deck) return true;
    const gen = ++this.deckGen;
    const mod = await fetchDeck().catch(() => null);
    if (gen !== this.deckGen) return true; // pressed again, or another thread meanwhile
    if (!mod) return false;
    this.modelBtn.setAttribute("aria-expanded", "true");
    this.deck = new mod.DeckSheet({
      load: async (provider) => (provider ? this.cb.onLoadAgentModels?.(provider) : this.cb.onLoadModelPicker?.()),
      set: async (deck, to) => { await this.cb.onSetModel!(deck, to); },
      star: async (provider, model, on) => { await this.cb.onToggleFavorite?.(provider, model, on); },
      running: () => this.cb.isRunning?.() ?? false,
      closed: () => { this.deck = null; this.modelBtn.setAttribute("aria-expanded", "false"); },
      t, trs, level: effortWord, starIcon: makeStarIcon,
      mark: (provider) => this.renderProviderGlyph(provider),
      agentName: (provider) => providerBadge(provider).title,
      matches: matchesModelQuery, trap: trapDialog,
    }, null);
    return true;
  }

  /** The picker grows upwards from the composer: no higher than the room under the top bar, or its search box is cut off in a low window. */
  private fitModelPicker(): void {
    const from = this.modelPickerEl.parentElement?.getBoundingClientRect().top ?? 0;
    this.modelPickerEl.style.maxHeight = `min(440px, 68vh, ${Math.max(150, Math.floor(from) - 48)}px)`;
  }

  /** `tell`: a list that could not be had is an error for the caller too; without it the one before is kept in silence. */
  private async reloadModelPicker(tell = false): Promise<void> {
    if (!this.cb.onLoadModelPicker) {
      this.modelPickerLoading = false;
      this.renderModelPicker(true);
      return;
    }
    const gen = ++this.modelPickerGen;
    const ctx = this.modelPickerContext;
    if (!ctx && !this.enabled) return; // pressed while the page loads: the list comes with the thread (setPickerContext)
    try {
      const raw = await this.cb.onLoadModelPicker();
      if (gen !== this.modelPickerGen || ctx !== this.modelPickerContext) return;
      const parsed = parsePickerResponse(raw, this.cb.getFavoriteModels?.() ?? []);
      this.modelPickerSnap = this.cb.reconcilePickerSnapshot ? this.cb.reconcilePickerSnapshot(parsed) : parsed;
    } catch (err) {
      // keep prior snapshot if reload failed
      if (tell) throw err;
    } finally {
      if (gen === this.modelPickerGen) {
        this.modelPickerLoading = false;
        if (this.modelPickerOpen) this.renderModelPicker(true);
      }
    }
  }

  private async toggleFavoriteInPicker(provider: string, model: string): Promise<void> {
    if (!this.modelPickerSnap) return;
    const prev = this.modelPickerSnap;
    const nk = normalizeFavKey(provider, model);
    if (!nk) return;
    const wasStarred = prev.favoriteKeys.includes(nk);
    const toggled = toggleFavoriteKey(prev.favoriteKeys, provider, model);
    if (toggled.keys.length === prev.favoriteKeys.length && toggled.starred === wasStarred) {
      return;
    }
    this.modelPickerSnap = applyFavoriteKeysToSnapshot(prev, toggled.keys);
    this.renderModelPicker();
    if (!this.cb.onToggleFavorite) return;
    try {
      const next = await this.cb.onToggleFavorite(provider, model, toggled.starred);
      if (Array.isArray(next) && this.modelPickerSnap) {
        this.modelPickerSnap = applyFavoriteKeysToSnapshot(this.modelPickerSnap, normalizeFavKeys(next));
        if (this.modelPickerOpen) this.renderModelPicker();
      }
    } catch (err) {
      if (this.modelPickerSnap) {
        const auth = this.cb.getFavoriteModels?.();
        const reverted = Array.isArray(auth)
          ? normalizeFavKeys(auth)
          : toggleFavoriteKey(this.modelPickerSnap.favoriteKeys, provider, model, !toggled.starred).keys;
        this.modelPickerSnap = applyFavoriteKeysToSnapshot(this.modelPickerSnap, reverted);
        if (this.modelPickerOpen) this.renderModelPicker();
      }
      this.showError(err instanceof Error && err.message ? err.message : "Could not update favorite model");
    }
  }

  private renderProviderGlyph(provider: string): HTMLElement {
    const badge = providerBadge(provider);
    const wrap = document.createElement("span");
    wrap.className = "bp-mp-mark";
    wrap.style.color = badge.color;
    wrap.title = badge.title;
    const svg = badge.mark ? makeProviderMarkSvg(badge.mark) : null;
    if (svg) wrap.appendChild(svg);
    else wrap.textContent = badge.glyph;
    return wrap;
  }

  private makeStarButton(
    provider: string,
    model: string,
    starred: boolean,
    testIdPrefix = "model-star",
  ): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "bp-mp-star" + (starred ? " is-starred" : "");
    const label = starred
      ? t("gpui.picker.favorite.remove", "Remove from favorites")
      : t("gpui.picker.favorite.add", "Add to favorites");
    btn.title = label;
    btn.setAttribute("aria-label", label);
    btn.setAttribute("aria-pressed", starred ? "true" : "false");
    btn.setAttribute("data-testid", `${testIdPrefix}-${provider}-${model}`);
    btn.appendChild(makeStarIcon(starred));
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      void this.toggleFavoriteInPicker(provider, model);
    });
    return btn;
  }

  private renderModelPicker(preserveState = false): void {
    if (!this.modelPickerOpen) return;
    const prevScroll = preserveState ? this.modelPickerBodyEl.scrollTop : 0;
    let prevRowId = "";
    if (preserveState && this.modelPickerFocusIdx >= 0) {
      const prevItems = this.modelPickerFocusableButtons();
      const cur = prevItems[this.modelPickerFocusIdx];
      prevRowId = cur?.closest<HTMLElement>("[data-testid]")?.getAttribute("data-testid") ?? "";
    }
    this.modelPickerFocusIdx = -1;
    if (!this.modelPickerSnap) {
      const empty = document.createElement("div");
      empty.className = "bp-mp-empty";
      empty.textContent = this.modelPickerLoading ? "…" : t("gpui.no.models", "No models");
      this.modelPickerBodyEl.replaceChildren(empty);
      this.modelPickerEffortsEl.classList.add("bp-hidden");
      this.modelPickerEffortsEl.replaceChildren();
      this.modelPickerPermissionsEl.classList.add("bp-hidden");
      this.modelPickerPermissionsEl.replaceChildren();
      return;
    }

    const vm = buildPickerViewModel(this.modelPickerSnap, this.modelPickerQuery);
    const frag = document.createDocumentFragment();

    if (vm.favorites.length > 0) {
      const favSec = document.createElement("div");
      favSec.className = "bp-mp-section bp-mp-favorites";
      favSec.setAttribute("data-testid", "model-picker-favorites");

      const head = document.createElement("div");
      head.className = "bp-mp-head";
      const starIc = document.createElement("span");
      starIc.className = "bp-mp-head-star";
      starIc.appendChild(makeStarIcon(true));
      const title = document.createElement("span");
      title.textContent = t("gpui.picker.favorites", "Favorites");
      head.append(starIc, title);
      favSec.appendChild(head);

      for (const fav of vm.favorites) {
        const row = document.createElement("div");
        row.className = "bp-mp-row" + (fav.on ? " is-active" : "") + (!fav.ok ? " is-disabled" : "");
        row.setAttribute("data-testid", `model-fav-row-${fav.provider}-${fav.model}`);

        const main = document.createElement("button");
        main.type = "button";
        main.className = "bp-mp-row-main";
        main.disabled = !fav.ok;
        if (!fav.ok && fav.why) main.title = fav.why;
        const chk = document.createElement("span");
        chk.className = "bp-mp-check";
        chk.textContent = fav.on ? "✓" : "";
        const name = document.createElement("span");
        name.className = "bp-mp-name";
        name.textContent = fav.label;
        const note = document.createElement("span");
        note.className = "bp-mp-note";
        note.textContent = !fav.ok && fav.why ? trs(fav.why) : (fav.note && fav.note !== fav.label ? trs(fav.note) : fav.provider);
        main.append(chk, this.renderProviderGlyph(fav.provider), name, note);
        main.addEventListener("click", () => {
          if (!fav.ok) return;
          this.closeModelPicker();
          this.textarea.focus();
          void this.cb.onSelectModel?.(fav.provider, fav.model);
        });

        row.append(main, this.makeStarButton(fav.provider, fav.model, true, "model-fav-star"));
        favSec.appendChild(row);
      }
      frag.appendChild(favSec);
    }

    const groupsWrap = document.createElement("div");
    groupsWrap.className = "bp-mp-groups";
    groupsWrap.setAttribute("data-testid", "model-picker-groups");

    if (vm.groups.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-mp-empty";
      empty.textContent = this.modelPickerQuery.trim()
        ? t("gpui.nothing.matches", "Nothing matches")
        : t("gpui.no.models", "No models");
      groupsWrap.appendChild(empty);
    } else {
      for (const grp of vm.groups) {
        const gEl = document.createElement("div");
        gEl.className = "bp-mp-group";
        const gHead = document.createElement("div");
        gHead.className = "bp-mp-group-head";
        const gLbl = document.createElement("span");
        gLbl.className = "bp-mp-group-title";
        gLbl.textContent = grp.label;
        gHead.append(this.renderProviderGlyph(grp.provider), gLbl);
        if (!grp.ok && grp.why) {
          const gWhy = document.createElement("span");
          gWhy.className = "bp-mp-group-why";
          gWhy.textContent = trs(grp.why);
          gHead.appendChild(gWhy);
        }
        gEl.appendChild(gHead);

        for (const m of grp.models) {
          const row = document.createElement("div");
          row.className = "bp-mp-row" + (m.on ? " is-active" : "") + (!m.ok ? " is-disabled" : "");
          row.setAttribute("data-testid", `model-row-${grp.provider}-${m.value || "default"}`);

          const main = document.createElement("button");
          main.type = "button";
          main.className = "bp-mp-row-main";
          main.disabled = !m.ok;
          if (!m.ok && m.why) main.title = m.why;
          const chk = document.createElement("span");
          chk.className = "bp-mp-check";
          chk.textContent = m.on ? "✓" : "";
          const name = document.createElement("span");
          name.className = "bp-mp-name";
          name.textContent = m.label;
          const note = document.createElement("span");
          note.className = "bp-mp-note";
          note.textContent = m.note && m.note !== m.label ? trs(m.note) : "";
          main.append(chk, name, note);
          main.addEventListener("click", () => {
            if (!m.ok) return;
            this.closeModelPicker();
            this.textarea.focus();
            void this.cb.onSelectModel?.(grp.provider, m.value);
          });

          row.appendChild(main);
          if (m.starrable) {
            row.appendChild(this.makeStarButton(grp.provider, m.value, m.starred));
          }
          gEl.appendChild(row);
        }
        groupsWrap.appendChild(gEl);
      }
    }
    frag.appendChild(groupsWrap);
    this.modelPickerBodyEl.replaceChildren(frag);
    if (preserveState) {
      this.modelPickerBodyEl.scrollTop = prevScroll;
      if (prevRowId) {
        const items = this.modelPickerFocusableButtons();
        const idx = items.findIndex((b) => b.closest<HTMLElement>("[data-testid]")?.getAttribute("data-testid") === prevRowId);
        if (idx >= 0) {
          this.modelPickerFocusIdx = idx;
          items[idx].classList.add("is-kbd");
        }
      }
    }

    if (vm.efforts.length > 0) {
      const effFrag = document.createDocumentFragment();
      const lbl = document.createElement("span");
      lbl.className = "bp-mp-efforts-lbl";
      lbl.textContent = t("model.col.effort", "Effort");
      effFrag.appendChild(lbl);
      const hasExplicitAuto = vm.efforts.some((e) => e.value === "auto");
      for (const ef of vm.efforts) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-mp-effort" + (ef.on ? " active" : "");
        b.disabled = !ef.ok;
        b.textContent = effortWord(ef.value, ef.label, hasExplicitAuto);
        const tip = !ef.ok && ef.why ? trs(ef.why) : (ef.note ? trs(ef.note) : "");
        if (tip) b.title = tip;
        b.addEventListener("click", () => {
          if (!ef.ok) return;
          void Promise.resolve(this.cb.onSelectEffort?.(ef.value)).then(() => {
            if (this.modelPickerOpen) void this.reloadModelPicker();
          });
        });
        effFrag.appendChild(b);
      }
      const activeNote = vm.efforts.find((ef) => ef.on && ef.ok && ef.note)?.note || "";
      if (activeNote) {
        const noteEl = document.createElement("div");
        noteEl.className = "bp-mp-effort-note";
        noteEl.textContent = trs(activeNote);
        effFrag.appendChild(noteEl);
      }
      this.modelPickerEffortsEl.replaceChildren(effFrag);
      this.modelPickerEffortsEl.classList.remove("bp-hidden");
    } else {
      this.modelPickerEffortsEl.classList.add("bp-hidden");
      this.modelPickerEffortsEl.replaceChildren();
    }

    if (vm.permissions.length > 0) {
      const activeEl = typeof document !== "undefined" ? (document.activeElement as HTMLElement | null) : null;
      const focusedPermTestId =
        preserveState &&
        activeEl &&
        typeof this.modelPickerPermissionsEl.contains === "function" &&
        this.modelPickerPermissionsEl.contains(activeEl)
          ? (activeEl.getAttribute("data-testid") ?? "")
          : "";
      const permTitle = t("native.thread.permissions", "Permissions");
      this.modelPickerPermissionsEl.setAttribute("aria-label", permTitle);
      const permFrag = document.createDocumentFragment();
      const lbl = document.createElement("span");
      lbl.className = "bp-mp-permissions-lbl";
      lbl.textContent = permTitle;
      permFrag.appendChild(lbl);
      const labelForPermission = (value: string, fallback: string): string => {
        switch (value) {
          case "approval-required": return t("native.thread.permissions.approval", fallback || "Approval required");
          case "auto-accept-edits": return t("native.thread.permissions.edits", fallback || "Auto-accept edits");
          case "auto": return t("native.thread.permissions.auto", fallback || "Auto");
          case "full-access": return t("native.thread.permissions.full", fallback || "Full access");
          default: return trs(fallback || value);
        }
      };
      let restoreFocusBtn: HTMLButtonElement | null = null;
      for (const perm of vm.permissions) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-mp-perm" + (perm.on ? " active" : "");
        b.disabled = !perm.ok;
        b.setAttribute("aria-pressed", perm.on ? "true" : "false");
        const tid = `model-perm-${perm.value}`;
        b.setAttribute("data-testid", tid);
        b.textContent = labelForPermission(perm.value, perm.label);
        const tip = !perm.ok && perm.why ? trs(perm.why) : (perm.note ? trs(perm.note) : "");
        if (tip) b.title = tip;
        b.addEventListener("click", () => {
          if (!perm.ok) return;
          void Promise.resolve(this.cb.onSelectPermission?.(perm.value)).then(() => {
            if (this.modelPickerOpen) void this.reloadModelPicker();
          });
        });
        if (focusedPermTestId && tid === focusedPermTestId && perm.ok) restoreFocusBtn = b;
        permFrag.appendChild(b);
      }
      this.modelPickerPermissionsEl.replaceChildren(permFrag);
      this.modelPickerPermissionsEl.classList.remove("bp-hidden");
      restoreFocusBtn?.focus();
    } else {
      this.modelPickerPermissionsEl.classList.add("bp-hidden");
      this.modelPickerPermissionsEl.replaceChildren();
    }
  }

  /** Being worked on in a way another tab's text must not touch. */
  public busy(): boolean { return this.isComposingActive() || this.attachments.length > 0; }

  private isComposingActive(): boolean {
    if (!this.composing || this.textarea.disabled || this.textarea.hidden) return false;
    if (typeof this.textarea.closest === "function" && this.textarea.closest(".bp-hidden")) return false;
    return true;
  }

  private flushAfterComposition(): void {
    if (!this.afterCompose?.length || this.composeTimer != null) return;
    // Defer to the next task because Firefox fires the final `input` event after `compositionend`.
    this.composeTimer = window.setTimeout(() => {
      this.composeTimer = null;
      if (this.isComposingActive()) return;
      const steps = this.afterCompose.splice(0);
      for (const fn of steps) fn();
    }, 0);
  }

  /** Run a background draft arrival immediately unless an IME composition is active; if composing,
   *  wait until compositionend (next task) so the step re-reads the committed text and selected thread. */
  public afterComposition(fn: () => void): void {
    if (!this.isComposingActive()) {
      fn();
      return;
    }
    if (!this.afterCompose) this.afterCompose = [];
    this.afterCompose.push(fn);
  }

  public setDraft(text: string, focus = true, notify = true): void {
    this.composing = false;
    this.closePopup();
    this.undo.at = this.textarea.selectionStart;
    this.textarea.value = text;
    // put in for the person at work here it can be undone; a thread opened or a message sent begins anew
    if (focus) this.undo.note(text, text.length);
    else this.undo.clear(text);
    this.autoGrow();
    if (notify) this.cb.onDraftChange?.(this.textarea.value);
    if (focus) this.textarea.focus();
    this.flushAfterComposition();
  }

  /** The draft with the words said so far: one step to undo, the caret after them. */
  public dictate(text: string, caret: number): void {
    this.undo.at = this.textarea.selectionStart;
    this.undo.note(text, caret, "say");
    this.setDraft(text);
    this.textarea.setSelectionRange(caret, caret);
    this.undo.at = caret;
  }

  public applyIntentEdit(text: string): void { this.restoreDraftIfEmpty(text); }

  public beginCommand(word: string): void {
    this.setDraft(word + " ");
    this.updatePopups();
  }

  /** The first thread of the page opens: what was typed or attached while it was on its way stays, under the draft the thread has. */
  public openFirst(thread: string, drafts: DraftStore<PendingAttachment>, draft: string): void {
    const text = this.getDraft(), held = this.getAttachments();
    this.setDraft(draft, false, false);
    this.setAttachments(drafts.getAttachments(thread));
    if (held.length || (text.trim() && text.trim() !== draft.trim())) this.restoreCommand(thread, true, drafts, text, held, false);
  }

  public restoreCommand(thread: string, here: boolean, drafts: DraftStore<PendingAttachment>, text: string, held: PendingAttachment[], focus = true): void {
    const current = here ? this.getAttachments() : drafts.getAttachments(thread);
    const offset = current.filter(a => !a.file).length;
    if (offset) {
      for (const {start, end, n} of imageTokens(text, held.filter(a => !a.file).length).reverse()) {
        text = text.slice(0, start) + `[Image ${offset + n}]` + text.slice(end);
      }
    }
    const next = draftWithEdit(here ? this.getDraft() : drafts.get(thread), text);
    if (here) {
      this.setAttachments([...current, ...held]);
      this.setDraft(next, focus);
      this.undo.clear(next); // its pictures came back with it
    } else {
      drafts.set(thread, next);
      drafts.setAttachments(thread, [...current, ...held]);
    }
  }

  /** Restore a failed send's draft and attachments only while the composer is still empty. */
  public restoreDraftIfEmpty(text: string, attachments?: PendingAttachment[]): boolean {
    if (this.textarea.value.trim().length > 0 || this.attachments.length > 0) return false;
    if (attachments) this.setAttachments(attachments);
    this.setDraft(text);
    return true;
  }

  public getAttachments(): PendingAttachment[] {
    return [...this.attachments];
  }

  public setAttachments(list: PendingAttachment[]): void {
    this.attachments = [...list];
    if (list.some(a => a.failed)) this.showError("Remove the unreadable image before sending.");
    this.renderAttachments();
  }

  public dismissPopup(): void {
    this.closePopup();
  }

  /** The reply being written, or null: the strip over the box. Text goes in as text only. */
  public setReply(r: { who: string; line: string } | null, onGo?: () => void, onDrop?: () => void): void {
    if (!r) { this.replyEl.replaceChildren(); this.replyEl.classList.add("bp-hidden"); return; }
    const body = document.createElement("button");
    body.type = "button";
    body.className = "bp-reply-strip-body";
    body.setAttribute("data-testid", "composer-reply-go");
    const who = document.createElement("span");
    who.className = "bp-reply-strip-who";
    who.textContent = r.who;
    const line = document.createElement("span");
    line.className = "bp-reply-strip-line";
    line.textContent = t("gpui.b.replying.to", "↩ Replying to: {line}", { line: r.line });
    body.append(who, line);
    if (onGo) body.addEventListener("click", onGo);
    const drop = document.createElement("button");
    drop.type = "button";
    drop.className = "icon bp-reply-strip-drop";
    drop.textContent = "×";
    const cancel = t("reply.cancel", "Cancel reply");
    drop.title = cancel;
    drop.setAttribute("aria-label", cancel);
    drop.setAttribute("data-testid", "composer-reply-drop");
    if (onDrop) drop.addEventListener("click", onDrop);
    this.replyEl.replaceChildren(body, drop);
    this.replyEl.classList.remove("bp-hidden");
    this.textarea.focus();
  }

  public prependDraft(prefix: string): void {
    const cur = this.textarea.value;
    this.undo.at = this.textarea.selectionStart;
    this.textarea.value = cur ? `${prefix}\n${cur}` : prefix;
    this.undo.note(this.textarea.value, this.textarea.value.length);
    this.autoGrow();
    this.cb.onDraftChange?.(this.textarea.value);
    this.textarea.focus();
  }

  public showError(msg: string, action?: { label: string; onClick: () => void }): void {
    const txt = document.createElement("span");
    txt.textContent = trs(msg);
    if (action) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-composer-err-act";
      btn.setAttribute("data-testid", "composer-err-accounts");
      btn.textContent = action.label;
      btn.addEventListener("click", action.onClick);
      this.errorEl.replaceChildren(txt, btn);
    } else {
      this.errorEl.replaceChildren(txt);
    }
    this.errorEl.classList.remove("bp-hidden");
  }

  /** Whether the box still holds exactly this message. `parts` null: only the words are known, and no picture is in the box. */
  public holds(text: string, parts: ReadonlyArray<string | File> | null): boolean {
    return sameWords(this.textarea.value, text) && holdsParts(this.attachments, parts);
  }

  public clearError(): void {
    this.errorEl.replaceChildren();
    this.errorEl.classList.add("bp-hidden");
  }

  public focus(): void {
    this.textarea.focus();
  }

  public refreshLocale(): void {
    this.renderModelChip();
    this.ghostKey.setAttribute("aria-label", t("web.composer.suggest", "Use the suggestion"));
    this.autoGrow();
    this.attachBtn.title = t("web.composer.attach", "Attach file");
    this.attachBtn.setAttribute("aria-label", t("web.composer.attach", "Attach file"));
    this.voiceBtn.title = t("web.composer.voice", "Voice dictation");
    this.voiceBtn.setAttribute("aria-label", t("web.composer.voice", "Voice dictation"));
    this.modelBtn.title = t("composer.model.tip", "Choose the model and effort");
    this.modelSearchInput.placeholder = t("gpui.search.models", "Search models");
    this.sendBtn.textContent = t("composer.send", "Send");
    this.stopBtn.textContent = t("composer.stop", "Stop");
    this.setPlanMode(this.planMode);
    if (this.modelPickerOpen) this.renderModelPicker();
  }

  /** The next prompt the thread's agent predicted (`thread.suggest`), none for a thread without one. */
  public setSuggestion(thread: string, text: string | null | undefined, running = false): void {
    this.suggestion.set(thread, text, running);
    this.autoGrow();
  }

  /** The suggestion becomes the draft, the caret at its end; false without one on show. Never sends. */
  private takeSuggestion(): boolean {
    const text = this.enabled ? this.suggestion.offer(this.textarea.value) : "";
    if (!text) return false;
    this.setDraft(text);
    this.textarea.setSelectionRange(text.length, text.length);
    return true;
  }

  /** After the box's text changed: its hint (the suggestion while it is empty) and its height. */
  private autoGrow(): void {
    const ghost = this.suggestion.offer(this.textarea.value);
    const hint = ghost || t("composer.placeholder", "Ask anything: @bot, >thread, ~machine, %project, #room, $skill, /btw");
    if (this.textarea.placeholder !== hint) this.textarea.placeholder = hint;
    this.ghostKey.classList.toggle("bp-hidden", !ghost);
    this.textarea.style.height = "auto";
    this.textarea.style.height = `${Math.min(180, Math.max(54, this.textarea.scrollHeight))}px`;
  }

  private updatePopups(): void {
    const val = this.textarea.value;
    const pos = this.textarea.selectionStart ?? val.length;
    // The hub returns the same edit for the command word and its parameters.
    if (this.cb.onComplete && val.trimStart().startsWith("/") && pos === this.textarea.selectionEnd) {
      this.held = true;
      const seq = ++this.mentionReqSeq;
      void this.cb.onComplete(val, pos).then(result => {
        if (seq !== this.mentionReqSeq || val !== this.textarea.value || pos !== this.textarea.selectionStart) return;
        if (result.mentions && findTriggerAtCaret(val, pos)) { this.updateMention(val, pos); return; }
        this.held = false;
        if (result.showError) this.signature.textContent = result.error || "";
        else if (result.hint) {
          const first = result.hint.match(/^[^>\]]+[>\]]/)?.[0] ?? result.hint;
          const active = document.createElement("strong");
          active.className = "bp-popup-name";
          active.textContent = first;
          this.signature.replaceChildren(active, result.hint.slice(first.length));
        } else this.signature?.replaceChildren();
        if (!result.items.length) { this.hideRows(); return; }
        const same = result.items.length === this.mentionItems.length && result.items.every((i, n) => i.word === this.mentionItems[n].word);
        this.position = result;
        if (!same) this.popupIdx = 0;
        this.mentionItems = result.items.map(i => ({...i, id: i.word, sigil: "", detail: i.desc}));
        this.renderPopup();
      }).catch(() => { if (seq === this.mentionReqSeq) this.updateMention(val, pos); });
      return;
    }
    this.updateMention(val, pos);
  }

  private updateMention(val: string, pos: number): void {
    this.held = false;
    this.signature?.replaceChildren();
    const match = findTriggerAtCaret(val, pos);
    if (match && this.textarea.selectionStart === this.textarea.selectionEnd) {
      const sameToken = this.mentionStart === match.start
        && this.mentionItems[0]?.sigil === match.sigil;
      if (!sameToken) this.closePopup();
      const reqSeq = ++this.mentionReqSeq;
      const head = val.slice(0, match.start);
      const before = (match.sigil === "%" || match.sigil === ">") && head.includes("~") ? head : undefined;
      void this.cb.onQueryMentions(match.query, match.sigil, before).then((items) => {
        if (reqSeq !== this.mentionReqSeq) return;
        if (items.length > 0) {
          const selected = sameToken ? this.mentionItems[this.popupIdx]?.word : undefined;
          this.mentionStart = match.start;
          this.mentionItems = items;
          this.popupIdx = Math.max(0, items.findIndex(item => item.word === selected));
          this.renderPopup();
        } else {
          this.closePopup();
        }
      });
      return;
    }

    this.closePopup();
  }

  private closePopup(): void {
    this.held = false;
    this.signature?.replaceChildren();
    this.mentionReqSeq += 1;
    this.hideRows();
  }

  private hideRows(): void {
    this.position = undefined;
    this.mentionItems = [];
    this.popupEl.classList.add("bp-hidden");
    this.popupEl.replaceChildren();
  }

  private renderPopup(): void {
    const frag = document.createDocumentFragment();
    this.mentionItems.forEach((item, idx) => {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "bp-popup-row" + (idx === this.popupIdx ? " active" : "");
      if (this.position?.start === 0) row.dataset.testid = "slash-item-" + item.word.slice(1);
      const name = document.createElement("span");
      name.className = "bp-popup-name";
      name.textContent = item.word || `${item.sigil}${item.label}`;
      const desc = document.createElement("span");
      desc.className = "bp-popup-desc";
      desc.textContent = item.detail || item.label;
      row.append(name, desc);
      if (item.sigil === "~" && item.online !== undefined) {
        row.classList.add("bp-machine-row");
        const badge = document.createElement("span");
        badge.className = "bp-machine-state" + (item.online ? " bp-ok" : "");
        badge.textContent = item.local ? t("settings.threadenv.local", "Local") :
          item.online ? t("enterprise.remote.online", "Online") : t("enterprise.remote.offline", "Offline");
        row.append(badge);
      }
      row.addEventListener("mousedown", (e) => {
        e.preventDefault();
        this.applyPopupChoice(idx);
      });
      frag.appendChild(row);
    });
    this.popupEl.replaceChildren(frag);
    this.popupEl.classList.remove("bp-hidden");
  }

  private applyPopupChoice(idx: number): void {
    const item = this.mentionItems[idx];
    if (!item || this.held) return;
    const text = this.textarea.value;
    const position = this.position;
    if (!position) this.closePopup();
    else {
      const {start, end, items} = position;
      const {insert} = items[idx];
      this.writeEdit({ text: text.slice(0, start) + insert + text.slice(end), caret: start + insert.length });
      this.updatePopups();
      return;
    }
    const word = item.word || item.sigil + item.label;
    const kind = PICK_KINDS[item.sigil];
    if (kind === "skill") this.pills.know(word, { word, kind, label: word.slice(1), name: word.slice(1), state: "ok", desc: item.detail || "" });
    else if (kind) this.pills.know(word, { word, kind, id: item.id, label: item.label, desc: item.detail || "" });
    this.writeEdit(applyTriggerChoice(text, this.textarea.selectionStart, word));
  }

  private writeEdit(edit: { text: string; caret: number }): void {
    this.undo.at = this.textarea.selectionStart;
    this.textarea.value = edit.text;
    this.textarea.selectionStart = this.textarea.selectionEnd = edit.caret;
    this.undo.note(edit.text, edit.caret);
    this.autoGrow();
    this.cb.onDraftChange?.(edit.text);
    this.textarea.focus();
  }

  private removeImages(removed: Set<number>): void {
    let count = 0;
    this.attachments = this.attachments.filter((a) => {
      if (a.file || !removed.has(++count)) return true;
      if (a.previewUrl.startsWith("blob:")) URL.revokeObjectURL(a.previewUrl);
      this.cb.onPicture?.(a, false);
      return false;
    });
    this.closePopup();
    this.writeEdit(discardImages(this.getDraft(), this.getCaret(), count, removed));
    this.undo.clear(this.getDraft()); // a mark never comes back without its picture
    this.renderAttachments();
  }

  private addFiles(files: File[]): void {
    if (!this.enabled) return;
    this.clearError();
    if (files.length && this.cb.filesStay?.()) {
      this.showError(files.every((f) => f.type.startsWith("image/")) ? "Images go to threads on this machine only." : "Files go to threads on this machine only.");
      return;
    }
    const refused = files.filter((f) => !canAttach(f)).map((f) => f.type && f.name ? `${f.name} (${f.type})` : f.name || f.type).join(", ");
    const said = refused ? [t("web.composer.unsupported", "Unsupported media type: {type}", { type: refused })] : [];
    const empty: string[] = [];
    for (const file of files) {
      const isVid = isAllowedVideo(file);
      const isPdf = !isVid && isAllowedPdfFile(file);
      if (!canAttach(file)) continue;
      if (!file.size) { empty.push(file.name); continue; }
      if (this.attachments.length >= MAX_ATTACHMENTS) {
        const limit = document.createElement("div");
        limit.className = "bp-editor-notice bp-limit-notice";
        limit.setAttribute("role", "status");
        limit.textContent = t("web.composer.maximages", "At most {max} attachments per message.", { max: MAX_ATTACHMENTS });
        document.querySelector(".bp-limit-notice")?.remove();
        document.body.append(limit);
        setTimeout(() => limit.remove(), 3500);
        break;
      }
      if (isVid) {
        this.attachments.push({
          name: file.name || `video-${this.attachments.length + 1}.mp4`,
          mime: file.type || "video/mp4",
          data: "",
          previewUrl: URL.createObjectURL(file),
          file,
        });
        continue;
      }
      if (isPdf) {
        // the original file goes to the hub as it is (POST /attach on send), the chip shows its name
        this.attachments.push({
          name: file.name || `document-${this.attachments.length + 1}.pdf`,
          mime: "application/pdf",
          data: "",
          previewUrl: "",
          bytes: file.size,
          file,
        });
        continue;
      }
      if (file.size > 64 * 1024 * 1024) {
        said.push(trs("This image is too large to preview."));
        continue;
      }
      // Reserve both the number and the caret synchronously. FileReader may
      // finish after another paste, a removal or even a thread switch.
      const n = this.attachments.filter((a) => !a.file).length + 1;
      const image: PendingAttachment = {
        name: file.name || `image-${n}.png`, mime: file.type, bytes: file.size, data: "", previewUrl: URL.createObjectURL(file), key: pictureKey(),
      };
      this.attachments.push(image);
      this.closePopup();
      this.writeEdit(insertImage(this.getDraft(), this.getCaret(), n));
      this.undo.clear(this.getDraft());
      image.ready = this.prepareImage(image, file);
      this.cb.onPicture?.(image, true);
    }
    // after the others are in: every file that is not, by its name
    if (empty.length) said.push(`${empty.join(", ")}: ${trs("this file is empty")}`);
    if (said.length) this.showError(said.join(" "));
    this.renderAttachments();
  }

  private async prepareImage(image: PendingAttachment, file: File): Promise<void> {
    try {
      image.blob = await preparePicture(image, file);
    } catch {
      image.failed = true;
      if (this.attachments.includes(image)) {
        this.removeImages(new Set([this.attachments.filter(a => !a.file).indexOf(image) + 1]));
        this.showError("Could not read this picture. Try pasting a PNG.");
      }
    }
  }

  /** How far a picture is on its way to the hub; nothing once it is there. */
  public showProgress(a: PendingAttachment): void {
    const bar = this.bars.get(a);
    if (!bar) return;
    bar.hidden = a.up?.state !== "up";
    if (a.up) bar.style.width = `${Math.round(100 * a.up.sent / a.up.blob.size)}%`;
  }

  private renderAttachments(): void {
    this.cb.onAttachments?.(this.attachments);
    this.trayObserver?.disconnect();
    this.pills.setImages(this.attachments.filter((a) => !a.file).length);
    let number = 0;
    if (this.attachments.length === 0) {
      this.attachStripEl.classList.add("bp-hidden");
      this.attachStripEl.replaceChildren();
      return;
    }
    const old = this.attachStripEl.querySelector<HTMLElement>(".bp-attach-track");
    const previous = old?.children.length ?? 0;
    const track = document.createElement("div");
    track.className = "bp-attach-track";
    const controls = (direction: number) => {
      const button = document.createElement("button");
      button.className = "bp-attach-step";
      button.type = "button";
      button.textContent = direction < 0 ? "‹" : "›";
      button.setAttribute("aria-label", direction < 0 ? "Earlier attachments" : "Later attachments");
      button.onclick = () => track.scrollBy({left: direction * track.clientWidth * .8, behavior:"smooth"});
      return button;
    };
    const back = controls(-1), next = controls(1);
    const update = () => {
      const end = track.scrollWidth - track.clientWidth;
      back.disabled = track.scrollLeft < 1;
      next.disabled = track.scrollLeft >= end - 1;
      track.classList.toggle("more-left", !back.disabled);
      track.classList.toggle("more-right", !next.disabled);
    };
    const appended = this.attachments.length > previous;
    const measure = () => {
      // Measure the chips without the arrow gutters so shrinking the row is reversible.
      const width = Array.from(track.children).reduce((sum, child) => sum + child.getBoundingClientRect().width, 0);
      const gaps = (track.childElementCount - 1) * parseFloat(getComputedStyle(track).columnGap);
      const fits = width + gaps + count.offsetWidth + parseFloat(getComputedStyle(this.attachStripEl).columnGap) <= this.attachStripEl.clientWidth;
      back.hidden = next.hidden = fits;
      update();
    };
    const position = () => {
      measure();
      if (appended) track.scrollLeft = track.scrollWidth;
      update();
    };
    track.onscroll = update;
    this.attachments.forEach((att, idx) => {
      const n = att.file ? 0 : ++number;
      const chip = document.createElement("div");
      chip.className = "bp-attach-chip";
      if (att.file && att.mime === "application/pdf") {
        chip.classList.add("bp-attach-doc");
        chip.title = att.name;
        chip.setAttribute("data-testid", "composer-attachment-file");
        const icon = document.createElement("span");
        icon.className = "bp-attach-doc-kind";
        icon.textContent = "PDF";
        const label = document.createElement("span");
        label.className = "bp-attach-doc-name";
        label.textContent = att.name;
        chip.append(icon, label);
      } else if (att.file) {
        const vid = document.createElement("video");
        vid.src = att.previewUrl;
        vid.muted = true;
        vid.playsInline = true;
        vid.preload = "metadata";
        vid.className = "bp-attach-thumb";
        const badge = document.createElement("span");
        badge.className = "bp-attach-play";
        badge.textContent = "▶";
        chip.append(vid, badge);
      } else {
        const img = document.createElement("img");
        img.src = att.previewUrl;
        img.alt = att.name;
        img.className = "bp-attach-thumb";
        const badge = document.createElement("span");
        badge.className = "bp-image-number";
        badge.textContent = String(n);
        const preview = document.createElement("button");
        preview.type = "button";
        preview.className = "bp-image-preview";
        preview.setAttribute("aria-label", `Preview ${att.name}`);
        const info = document.createElement("span");
        info.className = "bp-image-info";
        const describe = () => {
          const width = Math.round(82 * img.naturalWidth / img.naturalHeight);
          chip.style.width = Math.min(220, Math.max(96, width)) + "px";
          if (img.naturalHeight > img.naturalWidth) img.style.objectPosition = "center top";
          if (track.isConnected) position();
          if (width < 100) info.style.whiteSpace = "normal";
          const kb = (att.bytes ?? att.data.length * .75) / 1024;
          info.textContent = `${img.naturalWidth}×${img.naturalHeight} · ${kb >= 1024 ? (kb / 1024).toFixed(1) + " MB" : Math.ceil(kb) + " KB"}`;
        };
        img.addEventListener("load", describe);
        if (img.naturalWidth) describe();
        const bar = document.createElement("span");
        bar.className = "bp-attach-progress";
        this.bars.set(att, bar);
        this.showProgress(att);
        preview.append(img, badge, info, bar);
        preview.onclick = () => {
          const dialog = document.createElement("dialog");
          dialog.className = "bp-image-dialog";
          dialog.setAttribute("aria-label", att.name);
          const pictures = this.attachments.filter(a => !a.file);
          let index = pictures.indexOf(att);
          const stage = document.createElement("div");
          stage.className = "bp-image-stage";
          const full = new Image();
          stage.append(full);
          const toolbar = document.createElement("div");
          toolbar.className = "bp-image-toolbar";
          const counter = document.createElement("strong");
          const title = document.createElement("span");
          const control = (text: string, label: string, run: () => void) => {
            const button = document.createElement("button");
            button.type = "button";
            button.textContent = text;
            button.setAttribute("aria-label", label);
            button.title = label;
            button.onclick = run;
            toolbar.append(button);
          };
          let scale = 0;
          const zoom = (value: number) => {
            scale = Math.max(0, Math.min(6, value));
            full.style.width = scale ? full.naturalWidth * scale + "px" : "";
            full.classList.toggle("actual", !!scale);
          };
          const show = (delta: number) => {
            index = (index + delta + pictures.length) % pictures.length;
            const picture = pictures[index]!;
            zoom(0);
            full.alt = picture.name;
            dialog.setAttribute("aria-label", picture.name);
            full.onload = () => {
              const kb = Math.ceil((picture.bytes ?? picture.data.length * .75) / 1024);
              counter.textContent = `${index+1} / ${pictures.length}`;
              title.textContent = `${picture.name} · ${full.naturalWidth}×${full.naturalHeight} · ${kb} KB`;
              title.title = title.textContent;
            };
            full.src = picture.previewUrl;
          };
          if (pictures.length > 1) {
            control("‹", "Previous image", () => show(-1));
            control("›", "Next image", () => show(1));
          }
          toolbar.append(counter, title);
          control("Fit", "Fit image", () => zoom(0));
          control("100%", "Actual size", () => zoom(1));
          control("−", "Zoom out", () => zoom((scale || full.width / full.naturalWidth) / 1.25));
          control("+", "Zoom in", () => zoom((scale || full.width / full.naturalWidth) * 1.25));
          control("Save", "Save image as…", () => {
            const link = document.createElement("a");
            link.href = full.src;
            link.download = full.alt;
            link.click();
          });
          toolbar.append(mediaCopyButton("", () => full.src, "", true));
          control("Esc ×", "Close preview", () => dialog.close());
          full.onclick = () => zoom(scale ? 0 : 1);
          dialog.onkeydown = e => {
            if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
              e.preventDefault();
              show(e.key === "ArrowLeft" ? -1 : 1);
            }
          };
          dialog.onclick = e => { if (e.target === dialog || e.target === stage) dialog.close(); };
          dialog.onclose = () => dialog.remove();
          dialog.append(stage, toolbar);
          show(0);
          document.body.append(dialog);
          dialog.showModal();
        };
        chip.append(preview);
      }
      const rm = document.createElement("button");
      rm.type = "button";
      rm.className = "icon bp-attach-rm";
      rm.textContent = "×";
      rm.title = t("common.remove", "Remove");
      rm.setAttribute("aria-label", rm.title);
      rm.addEventListener("click", () => {
        if (n) return this.removeImages(new Set([n]));
        const [removed] = this.attachments.splice(idx, 1);
        if (removed?.file && removed.previewUrl.startsWith("blob:")) URL.revokeObjectURL(removed.previewUrl);
        this.renderAttachments();
      });
      chip.append(rm);
      track.appendChild(chip);
    });
    const count = document.createElement("span");
    count.className = "bp-attach-count";
    const n = this.attachments.length;
    count.textContent = n === number ? (n === 1 ? "1 image" : n + " images") : n + " files";
    this.attachStripEl.replaceChildren(back, track, next, count);
    this.attachStripEl.classList.remove("bp-hidden");
    if (typeof ResizeObserver !== "undefined") {
      this.trayObserver = new ResizeObserver(measure);
      this.trayObserver.observe(this.attachStripEl);
    }
    track.scrollLeft = old?.scrollLeft ?? 0;
    position();
  }

  private submit(): void {
    if (!this.enabled) return;
    const written = this.textarea.value;
    const text = written.trim();
    if (!text && this.attachments.length === 0) return;
    this.closePopup();
    this.clearError();

    const word = text.split(/\s+/, 1)[0].toLowerCase();
    const command = text.startsWith("/") && this.commands.includes(word);
    if (command && this.attachments.length && !this.cb.commandTakesFiles?.(word)) {
      this.showError(t("composer.command.attachments", "Remove attachments before running a command."));
      return;
    }

    if (this.attachments.some((a) => a.failed)) {
      this.showError("Remove the unreadable image before sending.");
      return;
    }
    const outAtts = this.attachments.filter((a) => !a.file);
    if (tooMuch(outAtts)) {
      this.showError("Send these images in smaller groups.");
      return;
    }
    const outVideos = this.attachments
      .filter((a): a is PendingAttachment & { file: File } => Boolean(a.file))
      .map(({ name, mime, file, previewUrl }) => ({ name, mime, file, previewUrl }));
    if (command) {
      if (this.attachments.length) {
        this.attachments = [];
        this.renderAttachments();
      }
      this.textarea.value = "";
      this.undo.clear("");
      this.autoGrow();
      this.cb.onRunCommand(text, outAtts, outVideos);
      return;
    }
    this.attachments = [];
    this.renderAttachments();
    this.suggestion.messageSent();
    this.textarea.value = "";
    this.undo.clear("");
    this.autoGrow();
    // as written, pasted code keeps its indentation; a slash command (an agent has its own too) starts with its slash
    this.cb.onSend(/^(\/[\w:.-]+(\s|$)|$)/.test(text) ? text : written, outAtts, outVideos);
  }
}

/** A thread's memory progress (data/1 `thread.memory`, the hub's bots/recall/progress.rs). Every word is the hub's. */
export interface MemoryProgress {
  pct?: number;
  done?: number;
  total?: number;
  state?: string; // caught | behind | held
  status?: string;
  line?: string;
  lines?: string;
  viewLine?: string;
}
