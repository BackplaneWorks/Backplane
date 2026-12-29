// Hub-driven Onboarding Overlay for Backplane Web UI.
// 1:1 visual, copy, and state parity with native/gpui/src/screens/onboard.rs.
// Driven exclusively by the hub presenter (`onboard.view` / `onboard.act` with `{ web: true }`).
import type { Family } from "./methods";
import { renderCloudCostCard, type CloudVmCostCardView } from "./cloud-cost-card";
import { getLocale, t, trs } from "./i18n";
import { makeProviderMarkSvg, providerBadge } from "./provider-mark";
import {
  formatCloudProgress,
  isSafeAuthUrl,
  type CloudProgressInput,
  type CloudProgressView,
} from "./settings-model";

export interface OnboardStepRail {
  id: string;
  title: string;
  group?: string;
  state: "done" | "skipped" | "todo" | string;
}

export interface OnboardChoiceCard {
  id: string;
  icon?: string;
  title: string;
  desc: string;
  cta: string;
  action: string;
  value: string;
  chosen?: boolean;
}

export interface OnboardEnterpriseForm {
  mode: "idle" | "waiting" | "signed_in" | "policy_blocked" | string;
  org?: string;
  server_url?: string;
  show_server?: boolean;
  show_token?: boolean;
  token?: string;
  open_url?: string;
  error_kind?: string;
  error_title?: string;
  error_detail?: string;
  who?: string;
  seat_line?: string;
  seat_tier?: string;
  link_note?: string;
  cloud_progress?: CloudProgressInput | null;
  can_create_hub?: boolean;
  one_bub_action?: string;
  one_bub_label?: string;
  one_bub_value?: string;
}

export interface OnboardButton {
  label: string;
  action: string;
  value: string;
  on?: boolean;
}

export interface OnboardField {
  name: string;
  hint: string;
  secret?: boolean;
  value?: string;
}

export interface OnboardSublink {
  label: string;
  action: string;
  value: string;
}

export interface OnboardCatPreset {
  name: string;
  color: string;
}

export interface OnboardRow {
  kind?: string;
  label: string;
  note?: string;
  tone?: string;
  /** One of a list where some are ready and some are not (setup's agents): "done" draws a tick before the label, "todo" an empty box. */
  mark?: string;
  /** Cat picker: the name an empty name box gets when the bot is made. */
  blank?: string;
  progress?: number;
  buttons?: OnboardButton[];
  fields?: OnboardField[];
  sublink?: OnboardSublink;
  qr?: string[];
  qrnote?: string;
  costCard?: CloudVmCostCardView;
  // Cat picker row fields (`kind === "cat"`)
  act?: string;
  look?: number | null;
  color?: string;
  presets?: OnboardCatPreset[];
  picked?: boolean;
  go?: { label: string } | null;
  words?: {
    color?: string;
    own?: string;
    custom?: string;
    use?: string;
    shuffle?: string;
    auto?: string;
  };
}

export interface OnboardOrgConfigured {
  org?: string;
  email?: string;
  seat_tier?: string;
  pricing_line?: string;
  policy_status?: string;
  policy_title?: string;
  policy_error?: string;
  providers_managed?: boolean;
  policy_enforced?: boolean;
  cloud_bot_home?: boolean;
  skipped_steps?: string[];
  summary?: string;
}

export interface OnboardGuideItem {
  title: string;
  desc: string;
}

export interface OnboardLandTarget {
  kind: "thread" | "bot";
  id: string;
}

export interface OnboardResumeBanner {
  label: string;
  action: string;
  value: string;
}

/** One design tool of step 1, as the hub found it on its computer. */
export interface OnboardTool {
  id: string;
  name: string;
  desc?: string;
  note?: string;
  state: "ready" | "missing" | "installing" | "checking" | "failed" | string;
  version?: string;
  path?: string;
  progress?: number | null;
  buttons?: OnboardButton[];
}

export interface OnboardToolGroup {
  id: string;
  title: string;
  items: OnboardTool[];
}

export interface OnboardAgentAccount {
  id: string;
  label: string;
  detail?: string;
  ready: boolean;
  default?: boolean;
  star?: OnboardButton | null;
}

/** One agent of step 1. `setup` is what the gate counts: installed, answering and signed in. */
export interface OnboardAgent {
  id: string;
  name: string;
  logo?: string;
  installed: boolean;
  working: boolean;
  setup: boolean;
  state?: "ready" | "signin" | "update" | "missing" | "checking" | "unsure" | string;
  status?: string;
  models?: Array<{ id: string; name: string }>;
  accounts?: OnboardAgentAccount[];
  buttons?: OnboardButton[];
}

export interface OnboardProject {
  fields: Array<OnboardField & { label: string }>;
  templates?: Array<{ id: string; label: string; desc?: string; on?: boolean; action: string; value: string }>;
  error?: string;
  existing?: { title: string; root: string } | null;
}

export interface OnboardBotCard {
  id: string;
  title: string;
  body: string;
}

export interface OnboardTour {
  tools?: OnboardToolGroup[];
  agents?: OnboardAgent[];
  add_account?: { label: string; note?: string; buttons: OnboardButton[] } | null;
  /** Rows behind "More options". Step 1: usage, data folder, Git, the 0.14 import, Enterprise. Step 3: where the assistant lives, Pair a phone. */
  extras?: OnboardRow[];
  project?: OnboardProject | null;
  bots?: OnboardBotCard[];
  name_field?: (OnboardField & { label: string; error?: string }) | null;
  manage?: OnboardButton | null;
  /** Continue waits while `ok` is false; `text` says what for. The hub refuses the press as well. */
  gate?: { ok: boolean; text?: string } | null;
  id: string;
  step: number;
  count: number;
  counter: string;
  title: string;
  body: string;
  focal?: boolean;
  refresh_action?: string;
  next: string;
  back: string;
  skip: string;
  skip_action?: string;
  end: string;
  first: boolean;
  quiet_next?: boolean;
  open_url?: string;
  panel?: string;
  rows?: OnboardRow[];
  choice_cards?: OnboardChoiceCard[];
  enterprise_form?: OnboardEnterpriseForm | null;
  org_configured?: OnboardOrgConfigured | null;
  choices?: Array<{ label: string; action: string; value: string }>;
  starters?: string[];
  guide?: OnboardGuideItem[];
  steps: OnboardStepRail[];
  state?: string;
  progress?: string;
}

export interface OnboardCallbacks {
  onAction: (action: string, value: string) => void;
  onFieldChange: (name: string, text: string) => void;
  onOpenUrl?: (url: string) => void;
  onOpenAccounts?: () => void;
  mountConnectPanel?: (host: HTMLElement, provider: string) => void;
}

// Keep all shared onboarding + rail i18n keys in the Web bundle so dynamic hub `trs(...)` strings translate 100% in es/ja.
export function _keepOnboardI18nKeys(): string[] {
  return [
    t("onboard.welcome.title"), t("onboard.welcome.subhead"), t("onboard.welcome.cta"),
    t("onboard.choice.title"), t("onboard.choice.subhead"),
    t("onboard.choice.enterprise.title"), t("onboard.choice.enterprise.desc"), t("onboard.choice.enterprise.cta"),
    t("onboard.choice.local.title"), t("onboard.choice.local.desc"), t("onboard.choice.local.cta"),
    t("onboard.enterprise.title"), t("onboard.enterprise.subhead"),
    t("onboard.enterprise.github"), t("onboard.enterprise.google"), t("onboard.enterprise.browser"),
    t("onboard.enterprise.server.label"), t("onboard.enterprise.token.toggle"), t("onboard.enterprise.token.hide"),
    t("onboard.enterprise.token.cta"), t("onboard.enterprise.waiting.title"), t("onboard.enterprise.waiting.desc"),
    t("onboard.enterprise.waiting.open"), t("onboard.enterprise.waiting.cancel"),
    t("onboard.enterprise.error.title"), t("onboard.enterprise.error.expired"), t("onboard.enterprise.error.unreachable"),
    t("onboard.enterprise.retry"), t("onboard.enterprise.configured.both"), t("onboard.enterprise.configured.policy"),
    t("onboard.enterprise.configured.providers"), t("onboard.enterprise.configured.org"), t("onboard.enterprise.configured.cloud"),
    t("onboard.enterprise.seat.full"), t("onboard.enterprise.seat.botonly"),
    t("onboard.enterprise.pricing.full"), t("onboard.enterprise.pricing.botonly"),
    t("onboard.ready.title"), t("onboard.ready.subhead.local"), t("onboard.ready.subhead.enterprise"), t("onboard.ready.cta"),
    t("onboard.agents.subhead"), t("onboard.tools.subhead"), t("onboard.uber.subhead"),
    t("onboard.alwayson.subhead"), t("onboard.project.subhead"),
    t("onboard.rail.welcome"), t("onboard.rail.signin"), t("onboard.rail.agents"),
    t("onboard.rail.tools"), t("onboard.rail.assistant"), t("onboard.rail.alwayson"),
    t("onboard.rail.project"), t("onboard.rail.ready"),
    t("onboard.skip.setup"), t("enterprise.org.optional"),
    t("enterprise.token.placeholder"),
    t("onboard.enterprise.server.custom"), t("onboard.enterprise.server.hide"),
    t("onboard.enterprise.error.unreachable.title"),
    t("onboard.enterprise.policy.revoked.title"), t("onboard.enterprise.policy.revoked.body"),
    t("onboard.enterprise.policy.unverified.title"), t("onboard.enterprise.policy.unverified.body"),
    t("onboard.enterprise.policy.invalid.title"), t("onboard.enterprise.policy.invalid.body"),
    t("onboard.welcome.usage.on"), t("onboard.welcome.usage.off"),
    t("onboard.welcome.change.folder"), t("onboard.rail.setup"), t("onboard.rail.start"),
    t("onboard.start.create.open"), t("onboard.start.create.start"), t("onboard.start.open"),
    t("onboard.start.skip.project"), t("onboard.start.customize"), t("onboard.setup.done.managing"),
    t("onboard.empty.shortcuts"), t("onboard.empty.first.title"), t("onboard.empty.first.sub"),
    t("onboard.empty.pick.title"), t("onboard.empty.pick.sub"),
    t("onboard.starter.blinky"), t("onboard.starter.review"), t("onboard.starter.enclosure"),
    t("onboard.starter.bot.help"), t("onboard.starter.bot.remind"), t("onboard.starter.bot.new"),
    t("onboard.agents.label"), t("onboard.agents.found.ready"), t("onboard.agents.found.todo"), t("onboard.agents.install.another"),
    t("onboard.assistant.label"), t("onboard.assistant.role"), t("onboard.assistant.name.blank"),
    t("onboard.assistant.name.hint"), t("onboard.assistant.what"), t("onboard.guide.assistant.desc"),
    t("onboard.step.hero"),
    t("onboard.step.hero.sub"),
    t("onboard.step.rail.tools"),
    t("onboard.step.rail.project"),
    t("onboard.step.rail.bots"),
    t("onboard.step.electronics"),
    t("onboard.step.mechanical"),
    t("onboard.step.tool.kicad"),
    t("onboard.step.tool.tscircuit"),
    t("onboard.step.tool.blood"),
    t("onboard.step.tool.experimental"),
    t("onboard.step.tool.solidcraft"),
    t("onboard.step.tool.freecad"),
    t("onboard.step.tool.checking"),
    t("onboard.step.tool.cli"),
    t("onboard.step.tool.waiting"),
    t("onboard.step.agents"),
    t("onboard.step.agents.star"),
    t("onboard.step.star.make"),
    t("onboard.step.star.make.this"),
    t("onboard.step.account.add"),
    t("onboard.step.account.add.first"),
    t("onboard.step.account.add.here"),
    t("onboard.step.signin.needs"),
    t("onboard.step.signin.run"),
    t("onboard.step.signin.unsure"),
    t("onboard.step.signin.vouch"),
    t("onboard.step.signin.vouched"),
    t("onboard.step.update.needed"),
    t("onboard.step.gate.looking"),
    t("onboard.step.gate.none"),
    t("onboard.step.gate.signin"),
    t("onboard.step.gate.first"),
    t("onboard.step.more"),
    t("onboard.step.enterprise.note"),
    t("onboard.step.project.title"),
    t("onboard.step.project.sub"),
    t("onboard.step.project.create"),
    t("onboard.step.project.name"),
    t("onboard.step.project.where"),
    t("onboard.step.project.need.name"),
    t("onboard.step.project.failed"),
    t("onboard.step.project.skip"),
    t("onboard.step.project.from"),
    t("onboard.step.project.empty"),
    t("onboard.step.project.empty.note"),
    t("onboard.step.project.board"),
    t("onboard.step.project.board.note"),
    t("onboard.step.project.part"),
    t("onboard.step.project.part.note"),
    t("onboard.step.bots.title"),
    t("onboard.step.bots.sub"),
    t("onboard.step.bots.orders"),
    t("onboard.step.bots.orders.note"),
    t("onboard.step.bots.email"),
    t("onboard.step.bots.email.note"),
    t("onboard.step.bots.follow"),
    t("onboard.step.bots.follow.note"),
    t("onboard.step.bots.coordinate"),
    t("onboard.step.bots.coordinate.note"),
    t("onboard.step.bots.name"),
    t("onboard.step.bots.where"),
    t("onboard.step.bots.where.note"),
    t("onboard.step.open.bot"),
    t("onboard.step.open.project"),
    t("onboard.step.settings.steps"),
    t("onboard.step.fact.working"),
    t("onboard.step.fact.setup"),
    t("onboard.step.checking"), t("onboard.step.fact.yes"),
    t("onboard.step.fact.no"),
    t("tour.back"), t("common.refresh"), t("agy.install"), t("gpui.install.guide"), t("gpui.f.installed"), t("machines.setup.ui.absent"), t("machines.setup.ui.ready"), t("gpui.acct.cli.login"), t("teach.choice.continue"), t("gpui.f.finish.later"), t("bots.name"), t("gpui.folder"), t("web.accounts.signin"), t("gpui.mgmt.fab.drc.update"), t("gpui.f.check.again"), t("tools.retry"), t("voice.default"), t("mech.group.models"), t("files.download"), t("gpui.clone.change"), t("common.hide"), t("machines.setup.ui.busy.checking"), t("common.copy"), t("gpui.e.privacy.share"), t("gpui.acct.sign.in.expired"),
  ];
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

type IconKind = "cloud" | "laptop" | "check-circle" | "alert-circle" | "clock" | "star" | "check" | "minus" | "cpu" | "box" | "package" | "mail" | "message" | "branch" | "plus";

function svgIcon(kind: IconKind, size = 18): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  const paths: Record<string, string[]> = {
    cloud: ["M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"],
    laptop: ["M20 16V7a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9", "M2 16h20l-1 3H3l-1-3Z"],
    "check-circle": ["M22 11.08V12a10 10 0 1 1-5.93-9.14", "M22 4 12 14.01l-3-3"],
    "alert-circle": ["M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Z", "M12 8v4", "M12 16h.01"],
    star: ["M12 2.6l2.9 5.9 6.5.95-4.7 4.58 1.1 6.47L12 17.45 6.2 20.5l1.1-6.47L2.6 9.45l6.5-.95Z"],
    check: ["M20 6 9 17l-5-5"],
    minus: ["M6 12h12"],
    plus: ["M12 5v14", "M5 12h14"],
    cpu: ["M6 6h12v12H6Z", "M10 10h4v4h-4Z", "M9 2v4", "M15 2v4", "M9 18v4", "M15 18v4", "M2 9h4", "M2 15h4", "M18 9h4", "M18 15h4"],
    box: ["M12 2.5 20.5 7v10L12 21.5 3.5 17V7Z", "M3.5 7 12 11.7 20.5 7", "M12 11.7v9.8"],
    package: ["M12 2.5 20.5 7v10L12 21.5 3.5 17V7Z", "M3.5 7 12 11.7 20.5 7", "M12 11.7v9.8", "M8 4.7l8.5 4.6"],
    mail: ["M3 5h18v14H3Z", "M3 6l9 7 9-7"],
    message: ["M4 4h16v12H9l-5 4Z", "M8 9h8", "M8 12h5"],
    branch: ["M6 4v16", "M6 9h7a4 4 0 0 1 4 4v3", "M4 4h4", "M4 20h4", "M15 18h4"],
    clock: ["M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Z", "M12 6v6l4 2"],
  };
  for (const d of paths[kind] || []) {
    const p = document.createElementNS(ns, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

function isOpenableUrl(url: string): boolean {
  return isSafeAuthUrl(url);
}

function makeCloudStepper(cp: CloudProgressView): HTMLElement {
  const wrap = el("div", `bp-ob-account-card bp-ob-cloud-stepper${cp.isFailed ? " is-failed" : ""}`);
  wrap.setAttribute("data-testid", "ob-cloud-stepper");
  const head = el("div", "bp-ob-card-top");
  head.append(el("div", "bp-ob-field-label", trs("Cloud Hub setup")));
  if (cp.elapsedLabel) {
    const timer = el("span", "bp-ob-counter", cp.elapsedLabel);
    timer.setAttribute("data-testid", "ob-cloud-elapsed");
    head.append(timer);
  }
  wrap.append(head);
  const list = el("div", "bp-ob-cloud-steps");
  for (const s of cp.steps) {
    const item = el("div", `bp-ob-row-labelline is-${s.state}`);
    item.setAttribute("data-testid", `ob-cloud-step-${s.id}`);
    item.setAttribute("data-state", s.state);
    item.append(
      el("span", `bp-ob-mark is-${s.state}`, s.state === "done" ? "✓" : s.state === "active" ? "●" : s.state === "failed" ? "!" : ""),
      el("span", "bp-ob-row-label", trs(s.label)),
    );
    list.append(item);
  }
  wrap.append(list);
  return wrap;
}

function formatCounter(raw: string): string {
  const m = /^(\d+)\s+of\s+(\d+)$/.exec(raw.trim());
  if (!m) return trs(raw);
  const loc = getLocale();
  if (loc === "ja") return `${m[1]} / ${m[2]}`;
  if (loc === "es") return `${m[1]} de ${m[2]}`;
  return `${m[1]} of ${m[2]}`;
}

function translateOrgSummary(tour: OnboardTour): string {
  const raw = (tour.body || "").trim();
  if (!raw) return "";
  const oc = tour.org_configured;
  if (oc && oc.org) {
    const org = oc.org;
    const patterns: Array<[string, string, string]> = [
      [`Providers, policy and Cloud Hub set by ${org}.`, "onboard.enterprise.configured.cloud", "Providers, policy and Cloud Hub set by {org}."],
      [`Providers and policy set by ${org}.`, "onboard.enterprise.configured.both", "Providers and policy set by {org}."],
      [`Providers set by ${org}.`, "onboard.enterprise.configured.providers", "Providers set by {org}."],
      [`Policy set by ${org}.`, "onboard.enterprise.configured.policy", "Policy set by {org}."],
      [`Managed by ${org}.`, "onboard.enterprise.configured.org", "Managed by {org}."],
    ];
    for (const [exact, key, fallback] of patterns) {
      if (raw === exact) return t(key, fallback).replace("{org}", org);
    }
  }
  return trs(raw);
}

function catAvatarSvg(color: string): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("width", "56");
  svg.setAttribute("height", "56");
  svg.setAttribute("viewBox", "0 0 64 64");
  svg.setAttribute("fill", "none");
  const head = document.createElementNS(ns, "path");
  head.setAttribute("d", "M16 26 L12 10 L26 18 Q32 16 38 18 L52 10 L48 26 Q54 34 52 44 Q48 54 32 54 Q16 54 12 44 Q10 34 16 26 Z");
  head.setAttribute("fill", color || "#d97757");
  svg.append(head);
  for (const cx of ["24", "40"]) {
    const eye = document.createElementNS(ns, "circle");
    eye.setAttribute("cx", cx);
    eye.setAttribute("cy", "34");
    eye.setAttribute("r", "3");
    eye.setAttribute("fill", "#111");
    svg.append(eye);
  }
  const nose = document.createElementNS(ns, "path");
  nose.setAttribute("d", "M29 40 L35 40 L32 43 Z");
  nose.setAttribute("fill", "#111");
  svg.append(nose);
  return svg;
}

function makeErrorBanner(title: string, detail: string): HTMLElement {
  const box = el("div", "bp-ob-error-banner");
  box.setAttribute("data-testid", "ob-error-banner");
  const iconWrap = el("span", "bp-ob-error-icon");
  iconWrap.append(svgIcon("alert-circle", 16));
  const textCol = el("div", "bp-ob-error-text");
  if (title) textCol.append(el("div", "bp-ob-error-title", trs(title)));
  if (detail) textCol.append(el("div", `bp-ob-error-detail${title ? "" : " is-solo"}`, trs(detail)));
  box.append(iconWrap, textCol);
  return box;
}

/** Whether coming back to the page asks the hub for its checks again: only on the step that shows them. */
export function recheckOnReturn(tour: OnboardTour | null): boolean {
  return !!tour && tour.id === "setup";
}

function renderCatRow(r: OnboardRow, cb: OnboardCallbacks): HTMLElement {
  const act = r.act || "ob-uber";
  const presets = r.presets?.length
    ? r.presets
    : [
        { name: "Copper", color: "#d97757" },
        { name: "Sky", color: "#6b9bd2" },
        { name: "Mint", color: "#68b588" },
        { name: "Gold", color: "#c8a24e" },
        { name: "Violet", color: "#a87cc4" },
        { name: "Rose", color: "#d46a8c" },
      ];
  const curColor = r.color || "";
  const nameField = r.fields?.[0];
  const customField = r.fields?.[1];

  const wrap = el("div", `bp-ob-cat-card${r.tone === "warn" ? " is-warn" : ""}`);
  wrap.setAttribute("data-testid", "ob-cat-picker");

  const top = el("div", "bp-ob-cat-top");
  const preview = el("div", "bp-ob-cat-preview");
  preview.append(catAvatarSvg(curColor || presets[0]?.color || "#d97757"));
  top.append(preview);

  const controls = el("div", "bp-ob-cat-controls");
  if (nameField) {
    const nameRow = el("div", "bp-ob-fields");
    const inp = el("input", "bp-input bp-ob-input");
    inp.type = "text";
    inp.setAttribute("data-field", nameField.name);
    // an empty box is named by the hub when the bot is made (`blank`): the hint says the name it would get
    inp.placeholder = trs(nameField.hint || "Name");
    if (r.blank) inp.setAttribute("data-blank", r.blank);
    inp.value = nameField.value ?? "";
    inp.autocomplete = "off";
    inp.addEventListener("input", () => cb.onFieldChange(nameField.name, inp.value));
    inp.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        cb.onAction(act, "go");
      }
    });
    nameRow.append(inp);
    if (r.go?.label) {
      const goBtn = el("button", "bp-ob-btn", trs(r.go.label));
      goBtn.type = "button";
      goBtn.setAttribute("data-testid", "ob-cat-save");
      goBtn.addEventListener("click", () => cb.onAction(act, "go"));
      nameRow.append(goBtn);
    }
    controls.append(nameRow);
  }

  const swRow = el("div", "bp-ob-swatches");
  const ownBtn = el("button", `bp-ob-btn bp-ob-btn-sm${!curColor ? " is-active" : ""}`, trs(r.words?.own || "Its own"));
  ownBtn.type = "button";
  ownBtn.setAttribute("data-testid", "ob-cat-color-own");
  ownBtn.addEventListener("click", () => cb.onAction(act, "color\u001f"));
  swRow.append(ownBtn);

  for (const p of presets) {
    const sw = el("button", `bp-ob-swatch${p.color.toLowerCase() === curColor.toLowerCase() ? " is-active" : ""}`);
    sw.type = "button";
    sw.style.backgroundColor = p.color;
    sw.title = p.name;
    sw.setAttribute("data-testid", `ob-cat-swatch-${p.color}`);
    sw.addEventListener("click", () => cb.onAction(act, `color\u001f${p.color}`));
    swRow.append(sw);
  }

  const shufBtn = el("button", "bp-ob-btn bp-ob-btn-sm", trs(r.words?.shuffle || "Different cat"));
  shufBtn.type = "button";
  shufBtn.setAttribute("data-testid", "ob-cat-shuffle");
  shufBtn.addEventListener("click", () => cb.onAction(act, "shuffle"));
  swRow.append(shufBtn);

  if (r.picked) {
    const autoBtn = el("button", "bp-ob-btn bp-ob-btn-sm", trs(r.words?.auto || "The name's cat"));
    autoBtn.type = "button";
    autoBtn.setAttribute("data-testid", "ob-cat-auto");
    autoBtn.addEventListener("click", () => cb.onAction(act, "auto"));
    swRow.append(autoBtn);
  }
  controls.append(swRow);

  if (customField) {
    const customRow = el("div", "bp-ob-fields");
    const cinp = el("input", "bp-input bp-ob-input bp-ob-input-sm");
    cinp.type = "text";
    cinp.setAttribute("data-field", customField.name);
    cinp.placeholder = trs(customField.hint || "#rrggbb");
    cinp.value = customField.value ?? "";
    cinp.autocomplete = "off";
    cinp.addEventListener("input", () => cb.onFieldChange(customField.name, cinp.value));
    cinp.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        cb.onAction(act, "custom");
      }
    });
    const useBtn = el("button", "bp-ob-btn bp-ob-btn-sm", trs(r.words?.use || "Use"));
    useBtn.type = "button";
    useBtn.setAttribute("data-testid", "ob-cat-custom-use");
    useBtn.addEventListener("click", () => cb.onAction(act, "custom"));
    customRow.append(cinp, useBtn);
    controls.append(customRow);
  }

  if (r.note) {
    controls.append(el("div", "bp-ob-row-note", trs(r.note)));
  }

  top.append(controls);
  wrap.append(top);
  return wrap;
}

function renderStandardRow(
  r: OnboardRow,
  tourId: string,
  triggerBtn: (action: string, value: string) => void,
  cb: OnboardCallbacks,
): HTMLElement {
  const rowEl = el("div", `bp-ob-row${r.tone === "warn" ? " is-warn" : ""}`);
  const textCol = el("div", "bp-ob-row-text");
  if (r.mark === "done" || r.mark === "todo") {
    // ready or not, before the name: the same tick and empty box as the desktop's
    rowEl.classList.add("has-mark");
    rowEl.setAttribute("data-mark", r.mark);
    const line = el("div", "bp-ob-row-labelline");
    const mark = el("span", `bp-ob-rowmark is-${r.mark}`, r.mark === "done" ? "✓" : "");
    mark.setAttribute("aria-hidden", "true");
    line.append(mark, el("div", "bp-ob-row-label", trs(r.label)));
    textCol.append(line);
  } else {
    textCol.append(el("div", "bp-ob-row-label", trs(r.label)));
  }
  if (r.note) textCol.append(el("div", "bp-ob-row-note", trs(r.note)));
  if (typeof r.progress === "number" && Number.isFinite(r.progress)) {
    const bar = el("div", "bp-ob-progress");
    const fill = el("div", "bp-ob-progress-fill");
    fill.style.width = `${Math.max(0, Math.min(100, Math.round(r.progress * 100)))}%`;
    bar.append(fill);
    textCol.append(bar);
  }
  if (Array.isArray(r.qr) && r.qr.length > 0) {
    const qrPre = el("pre", "bp-ob-qr", r.qr.join("\n"));
    qrPre.setAttribute("data-testid", "ob-qr");
    textCol.append(qrPre);
    if (r.qrnote) textCol.append(el("div", "bp-ob-qr-note", trs(r.qrnote)));
  }
  if (Array.isArray(r.fields) && r.fields.length > 0) {
    const fieldsWrap = el("div", "bp-ob-fields");
    for (const f of r.fields) {
      const inp = el("input", "bp-input bp-ob-input");
      inp.type = f.secret ? "password" : "text";
      inp.setAttribute("data-field", f.name);
      inp.placeholder = trs(f.hint);
      inp.value = f.value ?? "";
      inp.autocomplete = "off";
      inp.addEventListener("input", () => cb.onFieldChange(f.name, inp.value));
      inp.addEventListener("keydown", (ev) => {
        if (ev.key !== "Enter") return;
        ev.preventDefault();
        // the last step's own boxes launch (the assistant's name too, while it is not inside the cat control, whose Enter is its own)
        if ((f.name === "obproject" || f.name === "obfirst" || f.name === "obubername") && tourId === "start") {
          cb.onAction("ob-finish", "");
        } else if (r.buttons?.[0]) {
          triggerBtn(r.buttons[0].action, r.buttons[0].value);
        }
      });
      fieldsWrap.append(inp);
    }
    textCol.append(fieldsWrap);
  }
  if (r.sublink?.label) {
    const sub = el("button", "bp-ob-sublink", trs(r.sublink.label));
    sub.type = "button";
    sub.addEventListener("click", () => triggerBtn(r.sublink!.action, r.sublink!.value));
    textCol.append(sub);
  }
  rowEl.append(textCol);
  if (Array.isArray(r.buttons) && r.buttons.length > 0) {
    const btns = el("div", "bp-ob-row-btns");
    for (const b of r.buttons) {
      const btnEl = el("button", `bp-ob-btn${b.on ? " is-primary" : ""}`, trs(b.label));
      btnEl.type = "button";
      btnEl.setAttribute("data-action", b.action);
      btnEl.addEventListener("click", () => triggerBtn(b.action, b.value));
      btns.append(btnEl);
    }
    rowEl.append(btns);
  }
  return rowEl;
}

/** The step whose "More options" is open: a redraw (every check that comes back is one) keeps it so. */
let moreOpen = "";

/** Whether step 1 (or any step with a gate) lets the person go on. A hub that sends no gate has none. */
export function gateOpen(tour: Pick<OnboardTour, "gate"> | null): boolean {
  return tour?.gate?.ok !== false;
}

function rowButtons(list: OnboardButton[] | undefined, press: (action: string, value: string) => void, quiet = false): HTMLElement | null {
  if (!list?.length) return null;
  const wrap = el("div", "bp-ob-row-btns");
  for (const b of list) {
    const btn = el("button", `bp-ob-btn bp-ob-btn-sm${b.on && !quiet ? " is-primary" : ""}`, trs(b.label));
    btn.type = "button";
    btn.setAttribute("data-action", b.action);
    btn.setAttribute("data-value", b.value);
    btn.addEventListener("click", () => press(b.action, b.value));
    wrap.append(btn);
  }
  return wrap;
}

function progressBar(v: number): HTMLElement {
  const bar = el("div", "bp-ob-progress");
  const fill = el("div", "bp-ob-progress-fill");
  fill.style.width = `${Math.max(0, Math.min(100, Math.round(v * 100)))}%`;
  bar.append(fill);
  return bar;
}

/** Electronics beside Mechanical CAD: each tool with what was found, or the press that gets it. */
function renderTools(groups: OnboardToolGroup[], press: (action: string, value: string) => void): HTMLElement {
  const wrap = el("div", "bp-ob-tools");
  wrap.setAttribute("data-testid", "ob-tools");
  for (const g of groups) {
    const box = el("section", "bp-ob-toolgroup");
    box.setAttribute("data-testid", `ob-tools-${g.id}`);
    const head = el("h2", "bp-ob-group-title");
    head.append(svgIcon(g.id === "electronics" ? "cpu" : "box", 15), el("span", "", trs(g.title)));
    box.append(head);
    for (const tool of g.items) {
      const row = el("div", "bp-ob-tool");
      row.setAttribute("data-testid", `ob-tool-${tool.id}`);
      row.setAttribute("data-state", tool.state);
      const mark = el("span", `bp-ob-toolmark is-${tool.state}`);
      mark.setAttribute("role", "img");
      mark.setAttribute("aria-label", trs(tool.state === "ready" ? "Installed" : "Not installed"));
      if (tool.state === "ready") mark.append(svgIcon("check", 11));
      const text = el("div", "bp-ob-tool-text");
      const line = el("div", "bp-ob-tool-line");
      line.append(el("span", "bp-ob-tool-name", tool.name));
      if (tool.version) line.append(el("span", "bp-ob-tool-version", tool.version));
      text.append(line);
      if (tool.desc) text.append(el("div", "bp-ob-tool-note", trs(tool.desc)));
      // the box and the button already say installed or not; a note that only repeats them, or the line above, is left out
      if (tool.note && !["Installed", "Not installed"].includes(tool.note) && !tool.desc?.startsWith(tool.note)) text.append(el("div", `bp-ob-tool-note${tool.state === "failed" ? " is-bad" : ""}`, trs(tool.note)));
      if (tool.path) {
        const where = el("div", "bp-ob-tool-path", tool.path);
        where.title = tool.path;
        text.append(where);
      }
      if (typeof tool.progress === "number" && Number.isFinite(tool.progress)) text.append(progressBar(tool.progress));
      row.append(mark, text);
      const btns = rowButtons(tool.buttons, press, true);
      if (btns) row.append(btns);
      box.append(row);
    }
    wrap.append(box);
  }
  return wrap;
}

/** An agent's state in the person's language: the hub puts a command or versions in some of them. */
function agentStatus(raw: string): string {
  let m = /^Needs sign-in\. Run (.+) in a terminal\.$/.exec(raw);
  if (m) return t("onboard.step.signin.run", raw, { cmd: m[1] });
  m = /^Sign-in not confirmed\. Run (.+) in a terminal if needed\.$/.exec(raw);
  if (m) return t("onboard.step.signin.unsure", raw, { cmd: m[1] });
  m = /^Update needed: version (.+) is older than (.+)$/.exec(raw);
  if (m) return t("onboard.step.update.needed", raw, { found: m[1], need: m[2] });
  return trs(raw);
}

function renderAgent(a: OnboardAgent, press: (action: string, value: string) => void): HTMLElement {
  const card = el("article", `bp-ob-agent${a.setup ? " is-setup" : ""}${a.installed ? "" : " is-missing"}`);
  card.setAttribute("data-testid", `ob-agent-${a.id}`);
  card.setAttribute("data-setup", a.setup ? "1" : "0");

  const top = el("div", "bp-ob-agent-top");
  const badge = providerBadge(a.logo || a.id);
  const logo = el("span", "bp-ob-agent-logo");
  logo.style.color = badge.color;
  const svg = badge.mark ? makeProviderMarkSvg(badge.mark) : null;
  if (svg) logo.append(svg);
  else logo.textContent = badge.glyph;
  const id = el("div", "bp-ob-agent-id");
  id.append(el("div", "bp-ob-agent-name", a.name));
  if (a.status) id.append(el("div", "bp-ob-agent-status", agentStatus(a.status)));
  top.append(logo, id);
  // the accent is for Continue and for what an agent already here still needs
  const btns = rowButtons(a.buttons, press, !a.installed);
  if (btns) top.append(btns);
  card.append(top);
  // not on this computer: its mark, name and Install are all there is to say
  if (!a.installed) return card;

  const facts = el("ul", "bp-ob-facts");
  // keys of their own: elsewhere "Working" says busy and "Set up" is a press
  for (const [key, label, ok] of [["installed", trs("Installed"), a.installed], ["working", t("onboard.step.fact.working", "Working"), a.working], ["setup", t("onboard.step.fact.setup", "Set up"), a.setup]] as const) {
    const f = el("li", `bp-ob-fact is-${ok ? "yes" : "no"}`);
    f.setAttribute("data-fact", key);
    f.setAttribute("data-ok", ok ? "1" : "0");
    f.setAttribute("aria-label", `${label}: ${ok ? t("onboard.step.fact.yes", "Yes") : t("onboard.step.fact.no", "No")}`);
    f.append(svgIcon(ok ? "check" : "minus", 11), el("span", "", label));
    facts.append(f);
  }
  card.append(facts);

  if (a.accounts?.length) {
    const list = el("div", "bp-ob-accounts");
    for (const acc of a.accounts) {
      const row = el("div", `bp-ob-account${acc.ready ? "" : " is-waiting"}`);
      row.setAttribute("data-testid", `ob-account-${acc.id}`);
      const text = el("div", "bp-ob-account-text");
      text.append(el("div", "bp-ob-account-label", acc.label === "CLI login" ? trs(acc.label) : acc.label));
      if (acc.detail && acc.detail !== acc.label) text.append(el("div", "bp-ob-account-detail", trs(acc.detail)));
      row.append(text);
      if (acc.default || acc.star) {
        const star = el("button", `bp-ob-star${acc.default ? " is-on" : ""}`);
        star.type = "button";
        star.title = trs(acc.default ? "Default" : "Make this default");
        star.setAttribute("aria-pressed", acc.default ? "true" : "false");
        star.setAttribute("aria-label", `${acc.label}: ${star.title}`);
        star.setAttribute("data-testid", `ob-star-${acc.id}`);
        star.append(svgIcon("star", 15), el("span", "", trs(acc.default ? "Default" : "Make default")));
        const b = acc.star;
        if (b && !acc.default) star.addEventListener("click", () => press(b.action, b.value));
        row.append(star);
      }
      list.append(row);
    }
    card.append(list);
  }

  if (a.models?.length) {
    const models = el("div", "bp-ob-models");
    models.setAttribute("aria-label", trs("Models"));
    for (const m of a.models) models.append(el("span", "bp-ob-model", m.name));
    card.append(models);
  }
  return card;
}

/** A box with its label over it; Enter goes on, as the footer's button does. */
function labelledField(f: OnboardField & { label: string }, cb: OnboardCallbacks): HTMLElement {
  const wrap = el("label", "bp-ob-field-group");
  const inp = el("input", "bp-input bp-ob-input-full");
  inp.type = "text";
  inp.setAttribute("data-field", f.name);
  inp.placeholder = trs(f.hint);
  inp.value = f.value ?? "";
  inp.autocomplete = "off";
  inp.spellcheck = false;
  inp.addEventListener("input", () => cb.onFieldChange(f.name, inp.value));
  inp.addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter") return;
    ev.preventDefault();
    cb.onAction("ob-next", "");
  });
  wrap.append(el("span", "bp-ob-form-label", trs(f.label)), inp);
  return wrap;
}

function renderProject(p: OnboardProject, press: (action: string, value: string) => void, cb: OnboardCallbacks): HTMLElement {
  const form = el("div", "bp-ob-form");
  form.setAttribute("data-testid", "ob-project");
  if (p.existing) {
    const have = el("div", "bp-ob-existing");
    have.append(svgIcon("check", 14), el("span", "bp-ob-tool-name", p.existing.title), el("span", "bp-ob-tool-path", p.existing.root));
    form.append(have);
  }
  for (const f of p.fields ?? []) form.append(labelledField(f, cb));
  if (p.templates?.length) {
    const group = el("div", "bp-ob-templates");
    group.setAttribute("role", "radiogroup");
    group.setAttribute("aria-label", trs("Start from"));
    for (const o of p.templates) {
      const b = el("button", `bp-ob-template${o.on ? " is-on" : ""}`);
      b.type = "button";
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", o.on ? "true" : "false");
      b.setAttribute("data-testid", `ob-template-${o.id}`);
      b.append(el("span", "bp-ob-template-label", trs(o.label)));
      if (o.desc) b.append(el("span", "bp-ob-template-desc", trs(o.desc)));
      b.addEventListener("click", () => press(o.action, o.value));
      group.append(b);
    }
    const wrap = el("div", "bp-ob-field-group");
    wrap.append(el("span", "bp-ob-form-label", trs("Start from")), group);
    form.append(wrap);
  }
  if (p.error) form.append(makeErrorBanner("", p.error));
  return form;
}

function connectPanel(provider: string, press: (action: string, value: string) => void, cb: OnboardCallbacks): HTMLElement {
  const panelWrap = el("div", "bp-ob-connect-panel");
  panelWrap.setAttribute("data-testid", "ob-connect-panel");
  panelWrap.setAttribute("data-provider", provider);
  if (cb.mountConnectPanel) {
    cb.mountConnectPanel(panelWrap, provider);
  } else {
    const note = el("div", "bp-ob-row-note", trs("Connect your provider account in Settings → Accounts."));
    const openBtn = el("button", "bp-ob-btn is-primary", trs("Open Settings → Accounts"));
    openBtn.type = "button";
    openBtn.addEventListener("click", () => press("ob-open-accounts", ""));
    panelWrap.append(note, openBtn);
  }
  return panelWrap;
}

const BOT_ICONS: Record<string, IconKind> = { orders: "package", email: "mail", followup: "message", coordinate: "branch" };

function renderBots(bots: OnboardBotCard[]): HTMLElement {
  const grid = el("div", "bp-ob-bots");
  grid.setAttribute("data-testid", "ob-bots");
  for (const b of bots) {
    const card = el("article", "bp-ob-bot");
    card.setAttribute("data-testid", `ob-bot-${b.id}`);
    const ico = el("span", "bp-ob-bot-icon");
    ico.append(svgIcon(BOT_ICONS[b.id] ?? "message", 18));
    const text = el("div", "bp-ob-bot-text");
    text.append(el("h2", "bp-ob-bot-title", trs(b.title)), el("p", "bp-ob-bot-body", trs(b.body)));
    card.append(ico, text);
    grid.append(card);
  }
  return grid;
}

/**
 * Pure renderer for a hub `tour` object into `host`.
 */
export function renderOnboardTour(
  host: HTMLElement,
  tour: OnboardTour,
  cb: OnboardCallbacks,
  refused = "",
): void {
  host.innerHTML = "";
  const root = el("div", "bp-ob-shell");
  root.setAttribute("data-testid", "onboard-overlay");
  root.setAttribute("data-step", tour.id);

  // Top bar: the logo and the three steps
  const bar = el("header", "bp-ob-bar");
  const brand = el("img", "bp-ob-brand");
  brand.src = document.documentElement.classList.contains("light") ? "/assets/favicon-light.svg" : "/assets/favicon.svg";
  brand.alt = "Backplane";
  const stepper = el("nav", "bp-ob-stepper");
  stepper.setAttribute("aria-label", t("settings.setup", "Setup"));
  const steps = tour.steps || [];
  const at = steps.findIndex((s) => s.id === tour.id);
  steps.forEach((s, i) => {
    const here = i === at;
    const item = el("button", `bp-ob-step${here ? " is-active" : ""} is-${s.state || "todo"}`);
    item.type = "button";
    item.setAttribute("data-testid", `ob-rail-${s.id}`);
    item.setAttribute("data-state", s.state || "todo");
    if (here) item.setAttribute("aria-current", "step");
    // nothing past a shut gate can be reached from here either
    item.disabled = i > at && !gateOpen(tour);
    const mark = el("span", "bp-ob-step-mark");
    if (s.state === "done" && !here) mark.append(svgIcon("check", 12));
    else mark.textContent = String(i + 1);
    item.append(mark, el("span", "bp-ob-step-label", trs(s.title)));
    item.addEventListener("click", () => cb.onAction("ob-go", s.id));
    stepper.append(item);
  });
  bar.append(brand, stepper);

  const main = el("div", "bp-ob-main");
  const isFocal = tour.focal === true || tour.id === "welcome" || tour.id === "cloud";
  const scroll = el("div", `bp-ob-scroll${isFocal && (tour.rows?.length ?? 0) <= 2 ? " is-focal" : ""}`);
  const ef = tour.enterprise_form && typeof tour.enterprise_form === "object" ? tour.enterprise_form : null;
  const hasCards = Array.isArray(tour.choice_cards) && tour.choice_cards.length > 0;

  const triggerBtn = (action: string, value: string): void => {
    if (action === "open-url" && isOpenableUrl(value)) {
      cb.onOpenUrl ? cb.onOpenUrl(value) : window.open(value, "_blank", "noopener,noreferrer");
    } else if (action === "ob-open-accounts" && cb.onOpenAccounts) {
      cb.onOpenAccounts();
    } else if (action === "copy") {
      navigator.clipboard?.writeText(value).catch(() => {});
    } else {
      cb.onAction(action, value);
    }
  };

  if (hasCards) {
    const col = el("div", "bp-ob-focal bp-ob-focal-wide");
    if (tour.id === "welcome") {
      const logo = el("img", "bp-ob-logo");
      logo.src = document.documentElement.classList.contains("light") ? "/assets/favicon-light.svg" : "/assets/favicon.svg";
      logo.alt = "Backplane";
      col.append(logo);
    } else if (tour.counter) {
      col.append(el("div", "bp-ob-counter", formatCounter(tour.counter)));
    }
    col.append(
      el("h1", "bp-ob-focal-title", trs(tour.title)),
      el("p", "bp-ob-focal-subhead", trs(tour.body)),
    );
    const grid = el("div", "bp-ob-cards");
    grid.setAttribute("data-testid", "ob-choice-cards");
    for (const card of tour.choice_cards || []) {
      const box = el("div", `bp-ob-card${card.chosen ? " is-chosen" : ""}`);
      box.setAttribute("data-testid", `ob-card-${card.id}`);
      const top = el("div", "bp-ob-card-top");
      const titleWrap = el("div", "bp-ob-card-title-wrap");
      const ico = el("span", "bp-ob-card-icon");
      ico.append(svgIcon(card.icon === "cloud" ? "cloud" : "laptop", 18));
      titleWrap.append(ico, el("div", "bp-ob-card-title", trs(card.title)));
      top.append(titleWrap);
      if (card.chosen) top.append(el("span", "bp-ob-card-chosen", trs("Chosen")));
      const desc = el("p", "bp-ob-card-desc", trs(card.desc));
      const cta = el("button", "bp-ob-btn bp-ob-btn-full", trs(card.cta));
      cta.type = "button";
      cta.setAttribute("data-testid", `ob-card-btn-${card.id}`);
      cta.addEventListener("click", () => cb.onAction(card.action, card.value));
      const copyWrap = el("div", "bp-ob-card-copy");
      copyWrap.append(top, desc);
      box.append(copyWrap, cta);
      grid.append(box);
    }
    col.append(grid);

    if (tour.id === "welcome") {
      const rows = tour.rows || [];
      const usageRow = rows.find((r) => r.label === "Share anonymous usage");
      const usageOn = Boolean(usageRow?.buttons?.[0]?.on);
      const quiet = el("div", "bp-ob-quiet-meta");
      const usageToggle = el("button", "bp-ob-quiet-link", trs(usageOn ? "Anonymous usage: On" : "Anonymous usage: Off"));
      usageToggle.type = "button";
      usageToggle.setAttribute("data-testid", "ob-usage-toggle");
      usageToggle.addEventListener("click", () => cb.onAction("ob-usage", usageOn ? "off" : "on"));
      quiet.append(usageToggle);
      col.append(quiet);

      // Render any 0.14 import rows below
      const extraRows = rows.slice(2);
      if (extraRows.length > 0) {
        const importWrap = el("div", "bp-ob-rows bp-ob-rows-compact");
        for (const r of extraRows) {
          importWrap.append(renderStandardRow(r, tour.id, triggerBtn, cb));
        }
        col.append(importWrap);
      }
    }
    scroll.append(col);
  } else if (ef) {
    const col = el("div", "bp-ob-focal bp-ob-focal-form");
    if (tour.counter) col.append(el("div", "bp-ob-counter", formatCounter(tour.counter)));
    if (ef.mode === "waiting") {
      const ico = el("div", "bp-ob-status-icon is-accent");
      ico.append(svgIcon("clock", 28));
      col.append(ico);
    } else if (ef.mode === "signed_in") {
      const ico = el("div", "bp-ob-status-icon is-ok");
      ico.append(svgIcon("check-circle", 32));
      col.append(ico);
    }
    col.append(el("h1", "bp-ob-focal-title", trs(tour.title)));
    if (tour.body) col.append(el("p", "bp-ob-focal-subhead", translateOrgSummary(tour)));

    const mkBtn = (cls: string, text: string, onClick: () => void, testid?: string): HTMLButtonElement => {
      const b = el("button", cls, text);
      b.type = "button";
      if (testid) b.setAttribute("data-testid", testid);
      b.addEventListener("click", onClick);
      return b;
    };
    const stack = el("div", "bp-ob-ef-stack");
    const cp = formatCloudProgress(ef.cloud_progress);
    if (ef.mode === "waiting") {
      if (cp) stack.append(makeCloudStepper(cp));
      stack.append(
        mkBtn("bp-ob-btn is-primary bp-ob-btn-full", trs("Open sign-in page"), () => triggerBtn("open-url", ef.open_url || "")),
        mkBtn("bp-ob-btn bp-ob-btn-full", trs("Cancel"), () => cb.onAction("ob-cloud-cancel", "")),
      );
    } else if (ef.mode === "policy_blocked") {
      stack.append(
        makeErrorBanner(ef.error_title || "", ef.error_detail || ""),
        mkBtn("bp-ob-btn is-primary bp-ob-btn-full", trs("Continue with Google"), () => cb.onAction("ob-cloud-signin", "google")),
        mkBtn("bp-ob-btn bp-ob-btn-full", trs("Continue with GitHub"), () => cb.onAction("ob-cloud-signin", "github")),
        mkBtn("bp-ob-btn bp-ob-btn-full", trs("Sign out"), () => cb.onAction("ob-cloud-signout", "")),
      );
    } else if (ef.mode === "signed_in") {
      if (cp) {
        stack.append(makeCloudStepper(cp));
        if (cp.isFailed) {
          stack.append(makeErrorBanner("Cloud Hub setup failed", cp.error || "Cloud Hub setup did not finish."));
          if (cp.canRetry) stack.append(mkBtn("bp-ob-btn is-primary bp-ob-btn-full", trs("Retry"), () => cb.onAction(cp.retryAction, cp.retryValue), "ob-ef-retry"));
        }
      }
      const card = el("div", "bp-ob-account-card");
      card.append(el("div", "bp-ob-account-who", ef.who || ""));
      if (ef.seat_line) card.append(el("div", "bp-ob-seat-pill", trs(ef.seat_line)));
      if (ef.link_note) card.append(el("div", "bp-ob-row-note", trs(ef.link_note)));
      const btns = el("div", "bp-ob-row-btns");
      if (ef.can_create_hub) btns.append(mkBtn("bp-ob-btn is-primary", trs("Create Cloud Hub"), () => cb.onAction("enterprise-vm-create", ""), "ob-ef-create-hub"));
      if (ef.one_bub_action) btns.append(mkBtn("bp-ob-btn is-primary", trs(ef.one_bub_label || "Move Uberbot to Cloud Hub"), () => cb.onAction(ef.one_bub_action!, ef.one_bub_value || ""), "ob-ef-one-bub"));
      btns.append(
        mkBtn("bp-ob-btn", trs("Manage"), () => triggerBtn("ob-open-accounts", "")),
        mkBtn("bp-ob-btn", trs("Sign out"), () => cb.onAction("ob-cloud-signout", "")),
      );
      card.append(btns);
      stack.append(card);
    } else {
      if (ef.error_title || ef.error_detail) {
        stack.append(makeErrorBanner(ef.error_title || "", ef.error_detail || ""));
      }
      stack.append(
        mkBtn(`bp-ob-btn${ef.show_token ? "" : " is-primary"} bp-ob-btn-full`, trs("Continue with Google"), () => cb.onAction("ob-cloud-signin", "google"), "ob-ef-google"),
        mkBtn("bp-ob-btn bp-ob-btn-full", trs("Continue with GitHub"), () => cb.onAction("ob-cloud-signin", "github"), "ob-ef-github"),
      );

      const orgWrap = el("div", "bp-ob-field-group");
      const orgInp = el("input", "bp-input bp-ob-input-full");
      orgInp.type = "text";
      orgInp.placeholder = trs("Organization slug (optional)");
      orgInp.value = ef.org || "";
      orgInp.autocomplete = "off";
      orgInp.addEventListener("input", () => cb.onFieldChange("obcloudorg", orgInp.value));
      orgWrap.append(orgInp);
      stack.append(orgWrap);

      const toggles = el("div", "bp-ob-toggles");
      const tokBtn = el("button", "bp-ob-quiet-link", trs(ef.show_token ? "Hide API token" : "Use API token"));
      tokBtn.type = "button";
      tokBtn.addEventListener("click", () => cb.onAction("ob-cloud-token-toggle", ""));
      const dot = el("span", "bp-ob-toggle-dot", "·");
      const srvBtn = el("button", "bp-ob-quiet-link", trs(ef.show_server ? "Hide custom server" : "Custom server"));
      srvBtn.type = "button";
      srvBtn.addEventListener("click", () => cb.onAction("ob-cloud-server-toggle", ""));
      toggles.append(tokBtn, dot, srvBtn);
      stack.append(toggles);

      if (ef.show_server) {
        const srvWrap = el("div", "bp-ob-field-group");
        srvWrap.append(el("label", "bp-ob-field-label", trs("Server address")));
        const urlInp = el("input", "bp-input bp-ob-input-full");
        urlInp.type = "text";
        urlInp.placeholder = trs("Server address");
        urlInp.value = ef.server_url || "";
        urlInp.autocomplete = "off";
        urlInp.addEventListener("input", () => cb.onFieldChange("obcloudurl", urlInp.value));
        srvWrap.append(urlInp);
        stack.append(srvWrap);
      }

      if (ef.show_token) {
        const tokWrap = el("div", "bp-ob-field-group");
        tokWrap.append(el("label", "bp-ob-field-label", trs("API token")));
        const tokInp = el("input", "bp-input bp-ob-input-full");
        tokInp.type = "password";
        tokInp.placeholder = trs("Personal API token (bpe_u_…)");
        tokInp.value = ef.token || "";
        tokInp.autocomplete = "off";
        tokInp.addEventListener("input", () => cb.onFieldChange("obcloudtoken", tokInp.value));
        tokInp.addEventListener("keydown", (ev) => {
          if (ev.key === "Enter") {
            ev.preventDefault();
            cb.onAction("ob-cloud-token", "");
          }
        });
        const goTok = el("button", "bp-ob-btn is-primary bp-ob-btn-full", trs("Connect with token"));
        goTok.type = "button";
        goTok.addEventListener("click", () => cb.onAction("ob-cloud-token", ""));
        tokWrap.append(tokInp, goTok);
        stack.append(tokWrap);
      }
    }
    col.append(stack);
    scroll.append(col);
  } else {
    // Task steps (Agents & tools, Start building): centered balanced column
    const body = el("div", `bp-ob-body${tour.agents ? " is-wide" : ""}`);
    const head = el("header", "bp-ob-head");
    if (tour.counter && steps.length < 2) head.append(el("div", "bp-ob-counter", formatCounter(tour.counter)));
    const titleRow = el("div", "bp-ob-head-row");
    titleRow.append(el("h1", "bp-ob-title", trs(tour.title)));
    if (tour.refresh_action) {
      const refBtn = el("button", "bp-ob-btn", trs("Refresh"));
      refBtn.type = "button";
      refBtn.setAttribute("data-testid", "ob-refresh");
      refBtn.addEventListener("click", () => cb.onAction(tour.refresh_action!, ""));
      titleRow.append(refBtn);
    }
    head.append(titleRow);
    if (tour.body) head.append(el("p", "bp-ob-subhead", translateOrgSummary(tour)));
    const pricing = tour.org_configured?.pricing_line?.trim() || "";
    if (tour.id === "start" && pricing) {
      head.append(el("div", "bp-ob-seat-pill", trs(pricing)));
    }
    body.append(head);

    if (tour.tools?.length) body.append(renderTools(tour.tools, triggerBtn));
    if (tour.agents) {
      const sec = el("section", "bp-ob-agents");
      const gh = el("h2", "bp-ob-group-title", trs("Agents and accounts"));
      sec.append(gh);
      for (const [here, cls] of [[true, "bp-ob-agent-grid"], [false, "bp-ob-agent-grid is-tiles"]] as const) {
        const list = tour.agents.filter((a) => a.installed === here);
        if (!list.length) continue;
        const grid = el("div", cls);
        grid.setAttribute("data-testid", here ? "ob-agents" : "ob-agents-missing");
        for (const a of list) grid.append(renderAgent(a, triggerBtn));
        sec.append(grid);
      }
      if (tour.add_account && (tour.add_account.buttons?.length || tour.add_account.note)) {
        const add = el("div", "bp-ob-add");
        add.setAttribute("data-testid", "ob-add-account");
        const text = el("div", "bp-ob-add-text");
        const label = el("div", "bp-ob-add-label");
        label.append(svgIcon("plus", 14), el("span", "", trs(tour.add_account.label)));
        text.append(label);
        if (tour.add_account.note) text.append(el("div", "bp-ob-tool-note", trs(tour.add_account.note)));
        add.append(text);
        const btns = rowButtons(tour.add_account.buttons, triggerBtn);
        if (btns) add.append(btns);
        sec.append(add);
      }
      if (tour.panel) sec.append(connectPanel(tour.panel, triggerBtn, cb));
      body.append(sec);
    }
    if (tour.project) body.append(renderProject(tour.project, triggerBtn, cb));
    if (tour.bots?.length) body.append(renderBots(tour.bots));
    if (tour.name_field) {
      const box = el("div", "bp-ob-form");
      box.append(labelledField(tour.name_field, cb));
      if (tour.name_field.error) box.append(makeErrorBanner("", tour.name_field.error));
      body.append(box);
    }

    // `rows` repeats `extras` for clients from before the three steps
    const rows = tour.extras ? [] : tour.rows || [];
    const hasMakeRow = rows.some((r) => r.label === "Make it");
    const starters = Array.isArray(tour.starters) ? tour.starters : [];

    if (rows.length > 0) {
      const rowsWrap = el("div", "bp-ob-rows");
      for (const r of rows) {
        if (r.costCard && hasMakeRow && r.label === "Make it") {
          const cardEl = renderCloudCostCard(r.costCard, { showButtons: false });
          if (cardEl) rowsWrap.append(cardEl);
        }
        if (r.kind === "cat") {
          rowsWrap.append(renderCatRow(r, cb));
        } else {
          rowsWrap.append(renderStandardRow(r, tour.id, triggerBtn, cb));
        }
        if (r.label === "First task" && starters.length > 0) {
          const chips = el("div", "bp-ob-starters");
          chips.setAttribute("data-testid", "ob-starters");
          for (let si = 0; si < starters.length; si++) {
            const prompt = starters[si];
            const chip = el("button", "bp-ob-starter-chip", trs(prompt));
            chip.type = "button";
            chip.setAttribute("data-testid", `ob-starter-${si}`);
            chip.addEventListener("click", () => cb.onAction("ob-starter", prompt));
            chips.append(chip);
          }
          rowsWrap.append(chips);
        }
        if (r.costCard && !hasMakeRow && r.note?.startsWith("Chosen")) {
          const cardEl = renderCloudCostCard(r.costCard, { showButtons: false });
          if (cardEl) rowsWrap.append(cardEl);
        }
      }
      body.append(rowsWrap);
    }

    if (tour.panel && !tour.agents) body.append(connectPanel(tour.panel, triggerBtn, cb));

    // Concise 4-card Quick Guide on Step 3
    const guide = Array.isArray(tour.guide) ? tour.guide : [];
    if (guide.length > 0) {
      const guideGrid = el("div", "bp-ob-guide");
      guideGrid.setAttribute("data-testid", "ob-guide");
      for (const g of guide) {
        const card = el("div", "bp-ob-guide-card");
        card.append(
          el("div", "bp-ob-guide-title", trs(g.title)),
          el("div", "bp-ob-guide-desc", trs(g.desc)),
        );
        guideGrid.append(card);
      }
      body.append(guideGrid);
    }

    // What few people need on the way in, behind one line
    if (tour.extras?.length) {
      const more = el("details", "bp-ob-more");
      more.setAttribute("data-testid", "ob-more");
      more.open = moreOpen === tour.id;
      more.addEventListener("toggle", () => { moreOpen = more.open ? tour.id : moreOpen === tour.id ? "" : moreOpen; });
      const line = el("summary", "bp-ob-more-line", trs("More options"));
      const extras = el("div", "bp-ob-rows bp-ob-extras");
      for (const r of tour.extras) extras.append(r.kind === "cat" ? renderCatRow(r, cb) : renderStandardRow(r, tour.id, triggerBtn, cb));
      more.append(line, extras);
      body.append(more);
    }

    scroll.append(body);
  }

  // Footer: Back on left, at most ONE quiet exit ("Skip setup" or "Skip project") + primary Next
  const showBack = !tour.first || ef?.mode === "idle";
  const hasBack = showBack && Boolean(tour.back);
  const hasSkip = Boolean(tour.skip);
  const hasNext = Boolean(tour.next);
  const showFooter = hasBack || hasSkip || hasNext || Boolean(refused);

  main.append(scroll);
  if (showFooter) {
    const footer = el("footer", "bp-ob-footer");
    const left = el("div", "bp-ob-footer-left");
    if (hasBack) {
      const backBtn = el("button", "bp-ob-btn", trs(tour.back));
      backBtn.type = "button";
      backBtn.setAttribute("data-testid", "ob-back");
      backBtn.addEventListener("click", () => cb.onAction("ob-back", ""));
      left.append(backBtn);
    }
    // what Continue waits for, beside it; a refusal from the hub takes its place
    const open = gateOpen(tour);
    const waits = !refused && !open ? tour.gate?.text || "" : "";
    const errEl = el("div", `bp-ob-refused${waits ? " is-gate" : ""}`, refused ? trs(refused) : waits ? trs(waits) : "");
    errEl.id = "bp-ob-gate";
    errEl.setAttribute("role", "status");
    if (waits) errEl.setAttribute("data-testid", "ob-gate");
    const right = el("div", "bp-ob-footer-right");
    if (tour.manage?.label) {
      const m = tour.manage;
      const b = el("button", "bp-ob-btn", trs(m.label));
      b.type = "button";
      b.setAttribute("data-testid", "ob-manage");
      b.addEventListener("click", () => triggerBtn(m.action, m.value));
      right.append(b);
    }
    if (hasSkip) {
      const skipAct = tour.skip_action || "ob-skip";
      const skipBtn = el("button", "bp-ob-btn", trs(tour.skip));
      skipBtn.type = "button";
      skipBtn.setAttribute("data-testid", "ob-skip");
      skipBtn.addEventListener("click", () => cb.onAction(skipAct, ""));
      right.append(skipBtn);
    }
    if (hasNext) {
      const nextBtn = el("button", `bp-ob-btn${tour.quiet_next ? "" : " is-primary"}`, trs(tour.next));
      nextBtn.type = "button";
      nextBtn.setAttribute("data-testid", "ob-next");
      if (!open) {
        nextBtn.disabled = true;
        nextBtn.setAttribute("aria-describedby", "bp-ob-gate");
      }
      nextBtn.addEventListener("click", () => { if (open) cb.onAction("ob-next", ""); });
      right.append(nextBtn);
    }
    footer.append(left, errEl, right);
    main.append(footer);
  }

  root.append(bar, main);
  host.append(root);
}

/**
 * Live controller mounted inside Backplane Web UI (`app.ts`).
 */
export class OnboardOverlay {
  private host: HTMLElement;
  private drafts: Record<string, string> = {};
  private tour: OnboardTour | null = null;
  private resumeBanner: OnboardResumeBanner | null = null;
  private wantOpen = false;
  /** Presses so far: an answer to a view asked before the last one is old, and is dropped. */
  private presses = 0;
  private drawn = "";
  private poll: ReturnType<typeof setInterval> | undefined;
  private typing: ReturnType<typeof setTimeout> | undefined;
  private rpc: (method: Family<"onboard">, params: Record<string, unknown>) => Promise<Record<string, unknown>>;
  private onClose: (land: OnboardLandTarget | null) => void;
  private onOpenAccounts: () => void;
  private onResumeChange?: (resume: OnboardResumeBanner | null) => void;
  private mountConnectPanel?: (host: HTMLElement, provider: string) => void;
  private keyHandler: (ev: KeyboardEvent) => void;

  constructor(opts: {
    rpc: (method: Family<"onboard">, params: Record<string, unknown>) => Promise<Record<string, unknown>>;
    onClose: (land: OnboardLandTarget | null) => void;
    onOpenAccounts: () => void;
    onResumeChange?: (resume: OnboardResumeBanner | null) => void;
    mountConnectPanel?: (host: HTMLElement, provider: string) => void;
  }) {
    this.rpc = opts.rpc;
    this.onClose = opts.onClose;
    this.onOpenAccounts = opts.onOpenAccounts;
    this.onResumeChange = opts.onResumeChange;
    this.mountConnectPanel = opts.mountConnectPanel;
    this.host = el("div", "bp-ob-backdrop bp-hidden");
    document.body.append(this.host);
    this.keyHandler = (ev: KeyboardEvent) => this.onKeyDown(ev);
    window.addEventListener("keydown", this.keyHandler);
    // back in this tab while setup shows its agents: one installed or signed in somewhere else (a terminal, another tab) is found now
    window.addEventListener("focus", () => {
      if (recheckOnReturn(this.tour)) void this.rpc("onboard.check", {}).catch(() => {});
    });
  }

  public isOpen(): boolean {
    return this.tour !== null;
  }

  public getResume(): OnboardResumeBanner | null {
    return this.resumeBanner;
  }

  public async open(mode: "start" | "resume" = "resume"): Promise<void> {
    await this.act("ob-open", mode);
  }

  public async refresh(force = false): Promise<void> {
    const asked = this.presses;
    try {
      const res = await this.rpc("onboard.view", { web: true, drafts: this.drafts, force });
      if (asked !== this.presses) return;
      const tour = (res?.tour ?? null) as OnboardTour | null;
      const resume = (res?.resume && typeof res.resume === "object" ? res.resume : null) as OnboardResumeBanner | null;
      this.setResume(resume);
      this.applyTour(tour);
    } catch {
      // Older hubs or restricted paired browsers may deny onboard.view; stay closed cleanly.
    }
  }

  public close(): void {
    this.tour = null;
    this.drawn = "";
    clearInterval(this.poll);
    this.poll = undefined;
    this.host.classList.add("bp-hidden");
    this.host.innerHTML = "";
  }

  private setResume(resume: OnboardResumeBanner | null): void {
    this.resumeBanner = resume;
    this.onResumeChange?.(resume);
  }

  private onKeyDown(ev: KeyboardEvent): void {
    if (!this.tour) return;
    if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
    const tag = (ev.target as HTMLElement | null)?.tagName || "";
    // a focused button or link keeps Enter for itself: a star or Install pressed by keyboard must not also leave the step
    const inInput = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || tag === "BUTTON" || tag === "A";
    if (ev.key === "Escape") {
      ev.preventDefault();
      if (this.tour.id === "welcome" && this.tour.enterprise_form?.mode === "idle") {
        void this.act("ob-back", "");
      } else {
        void this.act("ob-skip", "");
      }
      return;
    }
    if (ev.key === "Enter" && !inInput && gateOpen(this.tour)) {
      if (this.tour.next || (this.tour.id === "welcome" && this.tour.choice_cards?.length)) {
        ev.preventDefault();
        void this.act("ob-next", "");
      }
    }
  }

  private applyTour(tour: OnboardTour | null): void {
    const prev = this.tour;
    this.tour = tour;
    if (!tour) {
      clearInterval(this.poll);
      this.poll = undefined;
      this.drawn = "";
      this.host.classList.add("bp-hidden");
      this.host.innerHTML = "";
      return;
    }
    if (this.wantOpen && (tour.id === "welcome" || tour.id === "cloud") && tour.open_url && isOpenableUrl(tour.open_url)) {
      this.wantOpen = false;
      window.open(tour.open_url, "_blank", "noopener,noreferrer");
    } else if (tour.id !== "welcome" && tour.id !== "cloud") {
      this.wantOpen = false;
    }
    // The hub sends this page no word when a check, an install or a sign-in ends, so it is asked while setup is up. What has not changed is not drawn again.
    this.poll ??= setInterval(() => { if (!document.hidden) void this.refresh(); }, 1500);
    const drawn = getLocale() + JSON.stringify(tour);
    if (drawn === this.drawn) return;
    this.drawn = drawn;
    this.host.classList.remove("bp-hidden");
    const keep = prev?.id === tour.id ? this.place() : null;
    renderOnboardTour(this.host, tour, {
      onAction: (action, value) => { void this.act(action, value); },
      onFieldChange: (name, text) => {
        this.drafts[`@f.${name}`] = text;
        // a new name: what the last one was refused for is no longer kept
        if (name === "obubername") delete this.drafts["@ob.uber.err"];
        // the project's folder follows its name until a folder is typed: the hub says it, so ask once the typing pauses
        if (name === "obname") {
          clearTimeout(this.typing);
          this.typing = setTimeout(() => { if (this.tour) void this.refresh(); }, 200);
        }
      },
      onOpenAccounts: () => {
        this.close();
        this.onOpenAccounts();
      },
      mountConnectPanel: this.mountConnectPanel,
    });
    if (keep) this.putBack(keep);
  }

  /** Where the person is on the page: a check that comes back redraws it, and must not scroll it to the top or take the keyboard. */
  private place(): { top: number; focus: string; caret: number | null; text: string } {
    const at = document.activeElement as HTMLInputElement | null;
    const mine = at && this.host.contains(at) ? at : null;
    const attr = ["data-testid", "data-field"].find((n) => mine?.getAttribute(n));
    return {
      top: this.host.querySelector(".bp-ob-scroll")?.scrollTop ?? 0,
      focus: attr ? `[${attr}="${CSS.escape(mine!.getAttribute(attr)!)}"]` : "",
      caret: mine?.tagName === "INPUT" ? mine.selectionStart : null,
      text: mine?.value ?? "",
    };
  }

  private putBack(p: { top: number; focus: string; caret: number | null; text: string }): void {
    const scroll = this.host.querySelector(".bp-ob-scroll");
    if (scroll) scroll.scrollTop = p.top;
    const at = p.focus ? this.host.querySelector<HTMLInputElement>(p.focus) : null;
    at?.focus({ preventScroll: true });
    if (at && p.caret !== null) {
      // what was typed since the hub was asked stays
      at.value = p.text;
      at.setSelectionRange(p.caret, p.caret);
    }
  }

  private async act(action: string, value: string): Promise<void> {
    this.presses++;
    if (action === "ob-cloud-signin") this.wantOpen = true;
    if (action === "ob-cloud-cancel" || action === "ob-cloud-local") this.wantOpen = false;
    try {
      const res = await this.rpc("onboard.act", {
        web: true,
        action,
        value,
        drafts: this.drafts,
      });
      if (res?.drafts && typeof res.drafts === "object") {
        this.drafts = res.drafts as Record<string, string>;
      }
      const resume = (res?.resume && typeof res.resume === "object" ? res.resume : null) as OnboardResumeBanner | null;
      this.setResume(resume);
      const tour = (res?.tour ?? null) as OnboardTour | null;
      this.applyTour(tour);
      if (res?.ended === true || !tour) {
        const rawLand = res?.land as OnboardLandTarget | null | undefined;
        const land = rawLand && typeof rawLand === "object" && rawLand.id ? rawLand : null;
        this.onClose(land);
      }
    } catch {
      // keep current state on transient RPC error
    }
  }
}
