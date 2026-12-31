// A reference word's pill in a sent message (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`, `$skill`): its
// sigil and the rest of the word in the word's place, every kind the same, with a card that says what it points at
// (pointing at it, or a click or Enter that keeps the card open until a click elsewhere or Escape) and opens it.
import { t } from "./i18n";
import { isImeEvent } from "./dom";
import type { MessageRef } from "./user-refs";

export interface SkillPillOptions {
  /** Opens the skill's SKILL.md (the card offers it for a skill the hub gave a path for). */
  onOpen?: (path: string) => void;
  /** Goes to a thread, project, bot or room by its id; false when this page cannot (the card then has no Open). */
  canOpenRef?: (kind: string, id: string) => boolean;
  onOpenRef?: (kind: string, id: string) => void;
}

/** What a pill is, in a word. */
export function pillKindWord(kind: string): string {
  switch (kind) {
    case "bot": return t("pill.kind.bot", "bot");
    case "thread": return t("pill.kind.thread", "thread");
    case "project": return t("pill.kind.project", "project");
    case "room": return t("pill.kind.room", "room");
    case "model": return t("pill.kind.model", "model");
    case "machine": return t("pill.kind.machine", "machine");
    default: return t("skill.pill.kind", "skill");
  }
}

function pillSpoken(kind: string, name: string): string {
  switch (kind) {
    case "bot": return t("pill.label.bot", "Bot {name}", { name });
    case "thread": return t("pill.label.thread", "Thread {name}", { name });
    case "project": return t("pill.label.project", "Project {name}", { name });
    case "room": return t("pill.label.room", "Room {name}", { name });
    case "model": return t("pill.label.model", "Model {name}", { name });
    case "machine": return t("pill.label.machine", "Machine {name}", { name });
    default: return t("skill.pill.label", "Skill {name}", { name });
  }
}

/** What the card says of the skill's standing in its thread. */
export function skillStateLine(state: string | undefined): string {
  if (state === "missing") return t("skill.pill.missing", "No such skill here");
  if (state === "file") return t("skill.pill.file", "The agent reads this skill from its file");
  return t("skill.pill.ok", "The agent loads this skill itself");
}

let openCard: { el: HTMLElement; owner: HTMLElement; pinned: boolean } | null = null;
let docBound = false;

function closeCard(): void {
  if (!openCard) return;
  openCard.el.remove();
  openCard.owner.removeAttribute("aria-describedby");
  openCard = null;
}

function bindDocument(): void {
  if (docBound || typeof document === "undefined") return;
  docBound = true;
  document.addEventListener("mousedown", (e) => {
    if (!openCard) return;
    const target = e.target as Node | null;
    if (target && (openCard.el.contains(target) || openCard.owner.contains(target))) return;
    closeCard();
  });
  document.addEventListener("keydown", (e) => {
    if (!isImeEvent(e) && e.key === "Escape") closeCard();
  });
  window.addEventListener("scroll", () => closeCard(), true);
  window.addEventListener("resize", () => closeCard());
}

function showCard(owner: HTMLElement, ref: MessageRef, word: string, pinned: boolean, opts: SkillPillOptions): void {
  if (openCard && openCard.owner === owner) {
    openCard.pinned = openCard.pinned || pinned;
    return;
  }
  closeCard();
  bindDocument();
  const card = document.createElement("div");
  card.className = "bp-skill-card";
  card.id = "bp-skill-card";
  card.setAttribute("role", "tooltip");
  card.setAttribute("data-testid", "skill-card");

  const skill = ref.kind === "skill";
  const name = document.createElement("div");
  name.className = "bp-skill-card-name";
  name.textContent = skill ? `$${ref.name || word.slice(1)}` : ref.label || word.slice(1);
  card.appendChild(name);

  if (ref.desc) {
    const desc = document.createElement("div");
    desc.className = "bp-skill-card-desc";
    desc.textContent = ref.desc;
    card.appendChild(desc);
  }
  const state = document.createElement("div");
  state.className = "bp-skill-card-state";
  state.textContent = skill ? skillStateLine(ref.state) : pillKindWord(ref.kind);
  card.appendChild(state);

  const id = ref.id || "";
  if (!skill && id && opts.onOpenRef && (ref.kind === "thread" || ref.kind === "project" || ref.kind === "bot" || ref.kind === "room") && (opts.canOpenRef?.(ref.kind, id) ?? true)) {
    const open = document.createElement("button");
    open.type = "button";
    open.className = "bp-skill-card-open";
    open.setAttribute("data-testid", "pill-open");
    open.textContent = t("pill.open", "Open");
    open.addEventListener("click", (e) => {
      e.preventDefault();
      closeCard();
      opts.onOpenRef?.(ref.kind, id);
    });
    card.appendChild(open);
  }
  if (skill && ref.path && ref.state !== "missing" && opts.onOpen) {
    const open = document.createElement("button");
    open.type = "button";
    open.className = "bp-skill-card-open";
    open.textContent = t("skill.pill.open", "Open SKILL.md");
    open.addEventListener("click", (e) => {
      e.preventDefault();
      const path = ref.path || "";
      closeCard();
      opts.onOpen?.(path);
    });
    card.appendChild(open);
  }

  document.body.appendChild(card);
  const r = owner.getBoundingClientRect();
  const cw = card.offsetWidth;
  const ch = card.offsetHeight;
  const left = Math.max(8, Math.min(r.left, window.innerWidth - cw - 8));
  const below = r.bottom + 4;
  const top = below + ch > window.innerHeight - 8 ? Math.max(8, r.top - ch - 4) : below;
  card.style.left = `${Math.round(left)}px`;
  card.style.top = `${Math.round(top)}px`;
  owner.setAttribute("aria-describedby", card.id);
  openCard = { el: card, owner, pinned };
}

/** The pill for `word` of a message, as the hub's ref describes it. Its text is the word as written, so a copy gives the word. */
export function makeRefPill(word: string, ref: MessageRef, opts: SkillPillOptions = {}): HTMLElement {
  const pill = document.createElement("span");
  const missing = ref.kind === "skill" && ref.state === "missing";
  pill.className = missing ? "bp-ref-chip bp-ref-pill is-missing" : "bp-ref-chip bp-ref-pill";
  pill.setAttribute("data-ref-word", word);
  pill.setAttribute("data-ref-kind", ref.kind);
  if (ref.kind === "skill") pill.setAttribute("data-skill-state", ref.state || "ok");
  pill.setAttribute("data-testid", ref.kind === "skill" ? "skill-pill" : "ref-pill");
  pill.setAttribute("role", "button");
  pill.tabIndex = 0;
  pill.setAttribute("aria-label", pillSpoken(ref.kind, (ref.kind === "skill" ? ref.name : ref.label) || word.slice(1)));

  const sigil = document.createElement("span");
  sigil.className = "bp-ref-sigil";
  sigil.textContent = word.slice(0, 1);
  const label = document.createElement("span");
  label.className = "bp-ref-label";
  label.textContent = word.slice(1);
  pill.append(sigil, label);

  let timer: ReturnType<typeof setTimeout> | null = null;
  pill.addEventListener("mouseenter", () => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => showCard(pill, ref, word, false, opts), 150);
  });
  pill.addEventListener("mouseleave", () => {
    if (timer) clearTimeout(timer);
    timer = null;
    if (openCard && openCard.owner === pill && !openCard.pinned) closeCard();
  });
  pill.addEventListener("click", (e) => {
    e.stopPropagation();
    // a press on a pill is a press, not a selection of its word (a drag across it still takes the word whole)
    // (`user-select: all` selects it from the text around the pill, so the ends of the selection are not in the pill: its words tell)
    const sel = window.getSelection(), bare = (x: string) => x.replace(/\s+/g, "");
    if (sel && bare(sel.toString()) === bare(word)) sel.removeAllRanges();
    if (openCard && openCard.owner === pill && openCard.pinned) closeCard();
    else showCard(pill, ref, word, true, opts);
  });
  pill.addEventListener("keydown", (e) => {
    if (!isImeEvent(e) && (e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      showCard(pill, ref, word, true, opts);
    }
  });
  return pill;
}
