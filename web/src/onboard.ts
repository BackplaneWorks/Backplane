// Hub-driven Onboarding Overlay for Backplane Web UI.
// 1:1 visual, copy, and state parity with native/gpui/src/screens/onboard.rs and mobile reference.
// Driven exclusively by the hub presenter (`onboard.view` / `onboard.act` with `{ web: true }`).
import { getLocale, t, trs } from "./i18n";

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

export interface OnboardRow {
  label: string;
  note?: string;
  tone?: string;
  progress?: number;
  buttons?: OnboardButton[];
  fields?: OnboardField[];
  sublink?: OnboardSublink;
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

export interface OnboardTour {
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
  end: string;
  first: boolean;
  quiet_next?: boolean;
  open_url?: string;
  rows?: OnboardRow[];
  choice_cards?: OnboardChoiceCard[];
  enterprise_form?: OnboardEnterpriseForm | null;
  org_configured?: OnboardOrgConfigured | null;
  choices?: Array<{ label: string; action: string; value: string }>;
  steps: OnboardStepRail[];
  state?: string;
  progress?: string;
}

export interface OnboardCallbacks {
  onAction: (action: string, value: string) => void;
  onFieldChange: (name: string, text: string) => void;
  onOpenUrl?: (url: string) => void;
  onOpenAccounts?: () => void;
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

function svgIcon(kind: "cloud" | "laptop" | "check-circle" | "alert-circle" | "clock", size = 18): SVGSVGElement {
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
  return url.startsWith("https://") || url.startsWith("http://");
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

  // Left step rail (hidden <= 620px via CSS)
  const rail = el("nav", "bp-ob-rail");
  rail.setAttribute("aria-label", t("settings.setup", "Setup"));
  let lastGroup = "";
  for (const s of tour.steps || []) {
    if (s.group && s.group !== lastGroup) {
      rail.append(el("div", "bp-ob-rail-group", trs(s.group)));
      lastGroup = s.group;
    }
    const here = s.id === tour.id;
    const item = el("button", `bp-ob-rail-step${here ? " is-active" : ""}`);
    item.type = "button";
    item.setAttribute("data-testid", `ob-rail-${s.id}`);
    item.setAttribute("data-state", s.state || "todo");
    const mark = el("span", `bp-ob-mark is-${s.state || "todo"}${here ? " is-here" : ""}`);
    if (s.state === "done") mark.textContent = "✓";
    else if (s.state === "skipped") mark.textContent = "–";
    const label = el("span", "bp-ob-rail-label", trs(s.title));
    item.append(mark, label);
    item.addEventListener("click", () => cb.onAction("ob-go", s.id));
    rail.append(item);
  }

  const main = el("div", "bp-ob-main");
  const isFocal = tour.focal === true || tour.id === "welcome" || tour.id === "cloud" || tour.id === "done";
  const scroll = el("div", `bp-ob-scroll${isFocal ? " is-focal" : ""}`);
  const ef = tour.enterprise_form && typeof tour.enterprise_form === "object" ? tour.enterprise_form : null;
  const hasCards = Array.isArray(tour.choice_cards) && tour.choice_cards.length > 0;
  let hideFooterPrimary = false;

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

  if (tour.id === "welcome") {
    hideFooterPrimary = true;
    const col = el("div", "bp-ob-focal bp-ob-focal-narrow");
    const logo = el("img", "bp-ob-logo");
    logo.src = document.documentElement.classList.contains("light") ? "/assets/favicon-light.svg" : "/assets/favicon.svg";
    logo.alt = "Backplane";
    col.append(
      logo,
      el("h1", "bp-ob-focal-title", trs(tour.title)),
      el("p", "bp-ob-focal-subhead", trs(tour.body)),
    );
    const cta = el("button", "bp-ob-btn is-primary bp-ob-focal-cta", trs(tour.next || "Get started"));
    cta.type = "button";
    cta.setAttribute("data-testid", "ob-welcome-start");
    cta.addEventListener("click", () => cb.onAction("ob-next", ""));
    col.append(cta);

    // Quiet single-line disclosure for anonymous usage (no bare truncated path)
    const rows = tour.rows || [];
    const usageRow = rows.find((r) => r.label === "Share anonymous usage");
    const usageOn = Boolean(usageRow?.buttons?.[0]?.on);
    const quiet = el("div", "bp-ob-quiet-meta");
    const usageToggle = el("button", "bp-ob-quiet-link", trs(usageOn ? "Anonymous usage: On" : "Anonymous usage: Off"));
    usageToggle.type = "button";
    usageToggle.addEventListener("click", () => cb.onAction("ob-usage", usageOn ? "off" : "on"));
    quiet.append(usageToggle);
    col.append(quiet);
    scroll.append(col);
  } else if (hasCards) {
    const col = el("div", "bp-ob-focal bp-ob-focal-wide");
    if (tour.counter) col.append(el("div", "bp-ob-counter", formatCounter(tour.counter)));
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
    if (tour.body) col.append(el("p", "bp-ob-focal-subhead", trs(tour.body)));

    const stack = el("div", "bp-ob-ef-stack");
    if (ef.mode === "waiting") {
      const openBtn = el("button", "bp-ob-btn is-primary bp-ob-btn-full", trs("Open sign-in page"));
      openBtn.type = "button";
      openBtn.addEventListener("click", () => triggerBtn("open-url", ef.open_url || ""));
      const cancelBtn = el("button", "bp-ob-btn bp-ob-btn-full", trs("Cancel"));
      cancelBtn.type = "button";
      cancelBtn.addEventListener("click", () => cb.onAction("ob-cloud-cancel", ""));
      stack.append(openBtn, cancelBtn);
    } else if (ef.mode === "policy_blocked") {
      stack.append(makeErrorBanner(ef.error_title || "", ef.error_detail || ""));
      const gBtn = el("button", "bp-ob-btn is-primary bp-ob-btn-full", trs("Continue with Google"));
      gBtn.type = "button";
      gBtn.addEventListener("click", () => cb.onAction("ob-cloud-signin", "google"));
      const ghBtn = el("button", "bp-ob-btn bp-ob-btn-full", trs("Continue with GitHub"));
      ghBtn.type = "button";
      ghBtn.addEventListener("click", () => cb.onAction("ob-cloud-signin", "github"));
      const soBtn = el("button", "bp-ob-btn bp-ob-btn-full", trs("Sign out"));
      soBtn.type = "button";
      soBtn.addEventListener("click", () => cb.onAction("ob-cloud-signout", ""));
      stack.append(gBtn, ghBtn, soBtn);
    } else if (ef.mode === "signed_in") {
      const card = el("div", "bp-ob-account-card");
      card.append(el("div", "bp-ob-account-who", ef.who || ""));
      if (ef.seat_line) card.append(el("div", "bp-ob-seat-pill", trs(ef.seat_line)));
      if (ef.link_note) card.append(el("div", "bp-ob-row-note", trs(ef.link_note)));
      const btns = el("div", "bp-ob-row-btns");
      const mBtn = el("button", "bp-ob-btn", trs("Manage"));
      mBtn.type = "button";
      mBtn.addEventListener("click", () => triggerBtn("ob-open-accounts", ""));
      const sBtn = el("button", "bp-ob-btn", trs("Sign out"));
      sBtn.type = "button";
      sBtn.addEventListener("click", () => cb.onAction("ob-cloud-signout", ""));
      btns.append(mBtn, sBtn);
      card.append(btns);
      stack.append(card);
    } else {
      // idle Enterprise Sign-In (Google-first, optional Org, quiet Use API token · Custom server links)
      if (ef.error_title || ef.error_detail) {
        stack.append(makeErrorBanner(ef.error_title || "", ef.error_detail || ""));
      }
      const gBtn = el("button", `bp-ob-btn${ef.show_token ? "" : " is-primary"} bp-ob-btn-full`, trs("Continue with Google"));
      gBtn.type = "button";
      gBtn.setAttribute("data-testid", "ob-ef-google");
      gBtn.addEventListener("click", () => cb.onAction("ob-cloud-signin", "google"));
      const ghBtn = el("button", "bp-ob-btn bp-ob-btn-full", trs("Continue with GitHub"));
      ghBtn.type = "button";
      ghBtn.setAttribute("data-testid", "ob-ef-github");
      ghBtn.addEventListener("click", () => cb.onAction("ob-cloud-signin", "github"));
      stack.append(gBtn, ghBtn);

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
        const goTok = el("button", "bp-ob-btn is-primary bp-ob-btn-full", trs("Connect with token"));
        goTok.type = "button";
        goTok.addEventListener("click", () => cb.onAction("ob-cloud-token", ""));
        tokWrap.append(tokInp, goTok);
        stack.append(tokWrap);
      }
    }
    col.append(stack);
    scroll.append(col);
  } else if (tour.id === "done") {
    hideFooterPrimary = true;
    const col = el("div", "bp-ob-focal bp-ob-focal-narrow");
    const ico = el("div", "bp-ob-status-icon is-ok");
    ico.append(svgIcon("check-circle", 36));
    col.append(ico, el("h1", "bp-ob-focal-title", trs(tour.title)));
    const email = tour.org_configured?.email?.trim() || "";
    if (email) {
      col.append(el("div", "bp-ob-ready-email", email));
    }
    if (tour.body) {
      const sub = el("p", "bp-ob-focal-subhead", translateOrgSummary(tour));
      sub.setAttribute("data-testid", "ob-org-summary");
      col.append(sub);
    }
    const pricing = tour.org_configured?.pricing_line?.trim() || "";
    if (pricing) {
      col.append(el("div", "bp-ob-seat-pill", trs(pricing)));
    }
    const openBtn = el("button", "bp-ob-btn is-primary bp-ob-focal-cta", trs("Open workspace"));
    openBtn.type = "button";
    openBtn.setAttribute("data-testid", "ob-ready-open");
    openBtn.addEventListener("click", () => cb.onAction("ob-uber-open", ""));
    col.append(openBtn);
    if (tour.id === "uber") {
      // Assistant step: show live cat avatar preview + color swatches matching GPUI
      const swatches = ["#d97757", "#6b9bd2", "#68b588", "#c8a24e", "#a87cc4", "#d46a8c"];
      let curColor = swatches[0];
      for (const r of tour.rows || []) {
        for (const f of r.fields || []) {
          if (f.name === "obubercolor" && f.value) curColor = f.value;
        }
      }
      const catWrap = el("div", "bp-ob-cat-card");
      const preview = el("div", "bp-ob-cat-preview");
      preview.append(catAvatarSvg(curColor));
      const swRow = el("div", "bp-ob-swatches");
      for (const hex of swatches) {
        const sw = el("button", `bp-ob-swatch${hex.toLowerCase() === curColor.toLowerCase() ? " is-active" : ""}`);
        sw.type = "button";
        sw.style.backgroundColor = hex;
        sw.title = hex;
        sw.addEventListener("click", () => {
          cb.onFieldChange("obubercolor", hex);
          preview.innerHTML = "";
          preview.append(catAvatarSvg(hex));
          swRow.querySelectorAll(".bp-ob-swatch").forEach((n) => n.classList.remove("is-active"));
          sw.classList.add("is-active");
          const inp = body.querySelector<HTMLInputElement>('input[data-field="obubercolor"]');
          if (inp) inp.value = hex;
        });
        swRow.append(sw);
      }
      catWrap.append(preview, swRow);
      body.append(catWrap);
    }

    if (Array.isArray(tour.rows) && tour.rows.length > 0) {
      const rowsWrap = el("div", "bp-ob-rows bp-ob-rows-compact");
      for (const r of tour.rows) {
        const rowEl = el("div", "bp-ob-row");
        const tc = el("div", "bp-ob-row-text");
        tc.append(el("div", "bp-ob-row-label", trs(r.label)));
        if (r.note) tc.append(el("div", "bp-ob-row-note", trs(r.note)));
        rowEl.append(tc);
        if (r.buttons?.length) {
          const bw = el("div", "bp-ob-row-btns");
          for (const b of r.buttons) {
            const be = el("button", "bp-ob-btn", trs(b.label));
            be.type = "button";
            be.addEventListener("click", () => triggerBtn(b.action, b.value));
            bw.append(be);
          }
          rowEl.append(bw);
        }
        rowsWrap.append(rowEl);
      }
      col.append(rowsWrap);
    }
    scroll.append(col);
  } else {
    // Task steps (Agents, Design tools, Assistant, Always-on, First project): centered balanced column
    const body = el("div", "bp-ob-body");
    const head = el("header", "bp-ob-head");
    if (tour.counter) head.append(el("div", "bp-ob-counter", formatCounter(tour.counter)));
    const titleRow = el("div", "bp-ob-head-row");
    titleRow.append(el("h1", "bp-ob-title", trs(tour.title)));
    if (tour.refresh_action) {
      const refBtn = el("button", "bp-ob-btn", trs("Refresh"));
      refBtn.type = "button";
      refBtn.addEventListener("click", () => cb.onAction(tour.refresh_action!, ""));
      titleRow.append(refBtn);
    }
    head.append(titleRow);
    if (tour.body) head.append(el("p", "bp-ob-subhead", trs(tour.body)));
    body.append(head);

    if (tour.id === "uber") {
      // Assistant step: show live cat avatar preview + color swatches matching GPUI
      const swatches = ["#d97757", "#6b9bd2", "#68b588", "#c8a24e", "#a87cc4", "#d46a8c"];
      let curColor = swatches[0];
      for (const r of tour.rows || []) {
        for (const f of r.fields || []) {
          if (f.name === "obubercolor" && f.value) curColor = f.value;
        }
      }
      const catWrap = el("div", "bp-ob-cat-card");
      const preview = el("div", "bp-ob-cat-preview");
      preview.append(catAvatarSvg(curColor));
      const swRow = el("div", "bp-ob-swatches");
      for (const hex of swatches) {
        const sw = el("button", `bp-ob-swatch${hex.toLowerCase() === curColor.toLowerCase() ? " is-active" : ""}`);
        sw.type = "button";
        sw.style.backgroundColor = hex;
        sw.title = hex;
        sw.addEventListener("click", () => {
          cb.onFieldChange("obubercolor", hex);
          preview.innerHTML = "";
          preview.append(catAvatarSvg(hex));
          swRow.querySelectorAll(".bp-ob-swatch").forEach((n) => n.classList.remove("is-active"));
          sw.classList.add("is-active");
          const inp = body.querySelector<HTMLInputElement>('input[data-field="obubercolor"]');
          if (inp) inp.value = hex;
        });
        swRow.append(sw);
      }
      catWrap.append(preview, swRow);
      body.append(catWrap);
    }

    if (Array.isArray(tour.rows) && tour.rows.length > 0) {
      const rowsWrap = el("div", "bp-ob-rows");
      for (const r of tour.rows) {
        const rowEl = el("div", `bp-ob-row${r.tone === "warn" ? " is-warn" : ""}`);
        const textCol = el("div", "bp-ob-row-text");
        textCol.append(el("div", "bp-ob-row-label", trs(r.label)));
        if (r.note) textCol.append(el("div", "bp-ob-row-note", trs(r.note)));
        if (typeof r.progress === "number" && Number.isFinite(r.progress)) {
          const bar = el("div", "bp-ob-progress");
          const fill = el("div", "bp-ob-progress-fill");
          fill.style.width = `${Math.max(0, Math.min(100, Math.round(r.progress * 100)))}%`;
          bar.append(fill);
          textCol.append(bar);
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
            btnEl.addEventListener("click", () => triggerBtn(b.action, b.value));
            btns.append(btnEl);
          }
          rowEl.append(btns);
        }
        rowsWrap.append(rowEl);
      }
      body.append(rowsWrap);
    }
    scroll.append(body);
  }

  // Footer: Back on left, at most ONE quiet exit ("Skip setup") + Next when not focal
  const hasBack = !tour.first && Boolean(tour.back);
  const hasSkip = Boolean(tour.skip);
  const hasNext = !hideFooterPrimary && Boolean(tour.next);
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
    const errEl = el("div", "bp-ob-refused", refused ? trs(refused) : "");
    const right = el("div", "bp-ob-footer-right");
    if (hasSkip) {
      const skipBtn = el("button", "bp-ob-btn", trs(tour.skip));
      skipBtn.type = "button";
      skipBtn.setAttribute("data-testid", "ob-skip");
      skipBtn.addEventListener("click", () => cb.onAction("ob-skip", ""));
      right.append(skipBtn);
    }
    if (hasNext) {
      const nextBtn = el("button", `bp-ob-btn${tour.quiet_next ? "" : " is-primary"}`, trs(tour.next));
      nextBtn.type = "button";
      nextBtn.setAttribute("data-testid", "ob-next");
      nextBtn.addEventListener("click", () => cb.onAction("ob-next", ""));
      right.append(nextBtn);
    }
    footer.append(left, errEl, right);
    main.append(footer);
  }

  root.append(rail, main);
  host.append(root);
}

/**
 * Live controller mounted inside Backplane Web UI (`app.ts`).
 */
export class OnboardOverlay {
  private host: HTMLElement;
  private drafts: Record<string, string> = {};
  private tour: OnboardTour | null = null;
  private wantOpen = false;
  private rpc: (method: string, params: Record<string, unknown>) => Promise<Record<string, unknown>>;
  private onClose: () => void;
  private onOpenAccounts: () => void;

  constructor(opts: {
    rpc: (method: string, params: Record<string, unknown>) => Promise<Record<string, unknown>>;
    onClose: () => void;
    onOpenAccounts: () => void;
  }) {
    this.rpc = opts.rpc;
    this.onClose = opts.onClose;
    this.onOpenAccounts = opts.onOpenAccounts;
    this.host = el("div", "bp-ob-backdrop bp-hidden");
    document.body.append(this.host);
  }

  public isOpen(): boolean {
    return this.tour !== null;
  }

  public async refresh(force = false): Promise<void> {
    try {
      const res = await this.rpc("onboard.view", { web: true, drafts: this.drafts, force });
      const tour = (res?.tour ?? null) as OnboardTour | null;
      this.applyTour(tour);
    } catch {
      // Older hubs may not return web tour; stay closed.
    }
  }

  public close(): void {
    this.tour = null;
    this.host.classList.add("bp-hidden");
    this.host.innerHTML = "";
  }

  private applyTour(tour: OnboardTour | null): void {
    this.tour = tour;
    if (!tour) {
      this.host.classList.add("bp-hidden");
      this.host.innerHTML = "";
      return;
    }
    if (this.wantOpen && tour.id === "cloud" && tour.open_url && isOpenableUrl(tour.open_url)) {
      this.wantOpen = false;
      window.open(tour.open_url, "_blank", "noopener,noreferrer");
    } else if (tour.id !== "cloud") {
      this.wantOpen = false;
    }
    this.host.classList.remove("bp-hidden");
    renderOnboardTour(this.host, tour, {
      onAction: (action, value) => { void this.act(action, value); },
      onFieldChange: (name, text) => { this.drafts[`@f.${name}`] = text; },
      onOpenAccounts: () => {
        this.close();
        this.onOpenAccounts();
      },
    });
  }

  private async act(action: string, value: string): Promise<void> {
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
      const tour = (res?.tour ?? null) as OnboardTour | null;
      this.applyTour(tour);
      if (res?.ended === true || !tour) {
        this.onClose();
      }
    } catch {
      // keep current state on transient RPC error
    }
  }
}
