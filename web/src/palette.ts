import {shortcut} from "./keybinds";
import { isImeEvent } from "./dom";
// Command Palette DOM modal ("Jump or run a command"):
// Opens from `Commands` rail entry, `> Jump or run a command`, Search icon, Ctrl+K, Ctrl+Shift+P.
import { t, trs } from "./i18n";
import {
  buildPaletteItems,
  filterPaletteItems,
  markRange,
  type PaletteAction,
  type PaletteItem,
  type PaletteSearchResult,
  type PaletteState,
} from "./palette-model";

export type { PaletteAction, PaletteItem, PaletteSearchResult, PaletteState } from "./palette-model";

export interface CommandPaletteCallbacks {
  getState: () => PaletteState;
  onSearch: (q: string) => Promise<PaletteSearchResult>;
  onExecute: (action: PaletteAction) => void;
}

const CJK_RE = /[\u3040-\u30FF\u3130-\u318F\u3400-\u9FFF\uAC00-\uD7AF\uF900-\uFAFF]/;
/** How long rows for the words before stay while the hub looks for the new ones. */
const KEEP_ROWS_MS = 400;

export function isSearchableQuery(q: string): boolean {
  const t = q.trim();
  const n = Array.from(t).length;
  return n >= 2 || (n === 1 && CJK_RE.test(t));
}

export class CommandPalette {
  private root: HTMLElement;
  private cb: CommandPaletteCallbacks;
  private backdrop: HTMLDialogElement | null = null;
  private inputEl: HTMLInputElement | null = null;
  private listEl: HTMLElement | null = null;
  private query = "";
  private activeIdx = 0;
  private listed: PaletteItem[] = [];
  private searchHits: PaletteSearchResult | null = null;
  private searchHitsQuery = "";
  private searchPending = false;
  private searchTimer: number | null = null;
  private searchGen = 0;
  /** When the rows on screen began to wait for the hub's answer; 0 while they answer the words typed. */
  private waitingSince = 0;
  private waitTimer: number | null = null;
  /** Enter was pressed before the answer came: its first row runs when it is there. */
  private runWhenFound = false;
  private prevFocus: HTMLElement | null = null;

  constructor(root: HTMLElement, cb: CommandPaletteCallbacks) {
    this.root = root;
    this.cb = cb;
  }

  public isOpen(): boolean {
    return this.backdrop !== null;
  }

  public open(initialQuery = ""): void {
    if (this.backdrop) {
      if (this.inputEl) {
        this.inputEl.focus();
        this.inputEl.select();
      }
      return;
    }

    this.prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    this.query = initialQuery;
    this.activeIdx = 0;
    this.searchHits = null;
    this.searchHitsQuery = "";
    this.searchPending = false;
    this.searchGen++;
    this.listed = [];
    this.settleWait();

    const backdrop = document.createElement("dialog");
    backdrop.addEventListener("cancel", (e) => { e.preventDefault(); this.close(); });
    backdrop.addEventListener("close", () => { if (this.backdrop === backdrop) this.close(); });
    backdrop.className = "bp-palette-backdrop";
    backdrop.setAttribute("data-testid", "command-palette");
    backdrop.setAttribute("role", "dialog");
    backdrop.setAttribute("aria-modal", "true");
    backdrop.setAttribute("aria-label", t("palette.command.placeholder", "Jump or run a command"));

    const box = document.createElement("div");
    box.className = "bp-palette-box";

    const inputWrap = document.createElement("div");
    inputWrap.className = "bp-palette-input-wrap";
    const input = document.createElement("input");
    input.type = "text";
    input.className = "bp-palette-input";
    input.setAttribute("data-testid", "palette-input");
    input.placeholder = t("gpui.jump.to.a.thread.run", "Jump to a thread, run a command or find what was said");
    input.setAttribute("role", "combobox");
    input.setAttribute("aria-expanded", "true");
    input.setAttribute("aria-controls", "bp-command-options");
    input.value = this.query;
    input.autocomplete = "off";
    input.spellcheck = false;
    inputWrap.appendChild(input);

    const list = document.createElement("div");
    list.className = "bp-palette-list";
    list.id = "bp-command-options";
    list.setAttribute("role", "listbox");
    list.setAttribute("data-testid", "palette-list");

    box.append(inputWrap, list);
    backdrop.appendChild(box);

    backdrop.addEventListener("mousedown", (e) => {
      if (e.target === backdrop) this.close();
    });

    input.addEventListener("input", () => {
      this.query = input.value;
      this.activeIdx = 0;
      this.runWhenFound = false;
      this.scheduleSearch();
      this.renderList();
    });

    input.addEventListener("keydown", (e) => {
      if (isImeEvent(e)) return;
      if (e.key === "Tab") {
        // The only tab stop is the search box. Arrows choose an option, Escape leaves.
        e.preventDefault();
      } else if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        this.close();
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        if (this.listed.length > 0 && !this.waitingSince) {
          this.activeIdx = (this.activeIdx + 1) % this.listed.length;
          this.updateActiveClass(true);
        }
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        if (this.listed.length > 0 && !this.waitingSince) {
          this.activeIdx = (this.activeIdx - 1 + this.listed.length) % this.listed.length;
          this.updateActiveClass(true);
        }
      } else if (e.key === "Enter") {
        e.preventDefault();
        if (this.waitingSince) this.runWhenFound = true;
        else this.runAt(this.activeIdx);
      }
    });

    this.backdrop = backdrop;
    this.inputEl = input;
    this.listEl = list;
    this.root.appendChild(backdrop);
    backdrop.showModal();

    this.renderList();
    if (isSearchableQuery(this.query)) this.scheduleSearch();
    input.focus();
  }

  public close(): void {
    if (this.searchTimer !== null) {
      window.clearTimeout(this.searchTimer);
      this.searchTimer = null;
    }
    this.searchGen++;
    this.settleWait();
    if (this.backdrop) {
      this.backdrop.close();
      this.backdrop.remove();
      this.backdrop = null;
      this.inputEl = null;
      this.listEl = null;
    }
    this.prevFocus?.focus();
    this.prevFocus = null;
  }

  private scheduleSearch(): void {
    if (this.searchTimer !== null) {
      window.clearTimeout(this.searchTimer);
      this.searchTimer = null;
    }
    const q = this.query.trim();
    if (!isSearchableQuery(q)) {
      this.searchHits = null;
      this.searchHitsQuery = "";
      this.searchPending = false;
      return;
    }
    if (q === this.searchHitsQuery) {
      this.searchPending = false;
      return;
    }
    const gen = ++this.searchGen;
    this.searchPending = true;
    this.searchTimer = window.setTimeout(() => {
      this.searchTimer = null;
      void this.cb.onSearch(q)
        .then((res) => {
          if (gen !== this.searchGen || !this.backdrop) return;
          if (this.query.trim() !== q) return;
          this.searchPending = false;
          this.searchHits = res;
          this.searchHitsQuery = q;
          const run = this.runWhenFound;
          this.renderList();
          if (run) this.runAt(0);
        })
        .catch(() => {
          if (gen !== this.searchGen) return;
          this.searchPending = false;
          this.renderList();
        });
    }, 40);
  }

  private settleWait(): void {
    if (this.waitTimer !== null) window.clearTimeout(this.waitTimer);
    this.waitTimer = null;
    this.waitingSince = 0;
    this.runWhenFound = false;
  }

  private runAt(index: number): void {
    const item = this.listed[index];
    if (!item) return;
    this.close();
    this.cb.onExecute(item.action);
  }

  private renderList(scrollActive = false): void {
    if (!this.listEl) return;
    this.inputEl?.removeAttribute("aria-activedescendant");
    const state = this.cb.getState();
    const trimmed = this.query.trim();
    if (this.searchPending && trimmed.length >= 2 && trimmed !== this.searchHitsQuery) {
      // The answer mostly comes within a few milliseconds: the rows stay until then, so the list does not blink at every key.
      const now = Date.now();
      if (!this.waitingSince) {
        this.waitingSince = now;
        this.waitTimer = window.setTimeout(() => this.renderList(), KEEP_ROWS_MS);
      }
      if (this.listed.length > 0 && now - this.waitingSince < KEEP_ROWS_MS) {
        this.updateActiveClass();
        // a screen reader is not told a row of the words before: Enter does not run it now
        this.inputEl?.removeAttribute("aria-activedescendant");
        return;
      }
      this.listed = [];
      const empty = document.createElement("div");
      empty.className = "bp-palette-empty";
      empty.textContent = t("gpui.searching", "Searching…");
      this.listEl.replaceChildren(empty);
      return;
    }
    this.settleWait();
    const all = buildPaletteItems(state, { t, trs });
    const hits = trimmed === this.searchHitsQuery ? this.searchHits : null;
    this.listed = filterPaletteItems(all, this.query, hits, state.projects);
    if (this.activeIdx >= this.listed.length) {
      this.activeIdx = Math.max(0, this.listed.length - 1);
    }

    if (this.listed.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-palette-empty";
      empty.textContent = this.searchPending
        ? t("gpui.searching", "Searching…")
        : t("gpui.nothing.matches", "Nothing matches");
      this.listEl.replaceChildren(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    let activeEl: HTMLElement | null = null;
    for (let i = 0; i < this.listed.length; i++) {
      const it = this.listed[i];
      const row = document.createElement("button");
      row.type = "button";
      row.tabIndex = -1;
      row.id = `bp-command-option-${i}`;
      row.className = "bp-palette-row" + (i === this.activeIdx ? " active" : "");
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", i === this.activeIdx ? "true" : "false");
      row.setAttribute("data-palette-kind", it.kind);

      if (it.dotClass) {
        const dot = document.createElement("span");
        dot.className = `bp-dot ${it.dotClass}`;
        row.appendChild(dot);
      }

      const lbl = document.createElement("span");
      lbl.className = "bp-palette-label" + (it.kind === "you said" || it.kind === "agent said" ? " bp-palette-msg" : "");
      const range = (it.kind === "you said" || it.kind === "agent said") ? markRange(it.label, this.query) : null;
      if (range) {
        const [a, b] = range;
        if (a > 0) lbl.appendChild(document.createTextNode(it.label.slice(0, a)));
        const mark = document.createElement("strong");
        mark.className = "bp-palette-mark";
        mark.textContent = it.label.slice(a, b);
        lbl.appendChild(mark);
        if (b < it.label.length) lbl.appendChild(document.createTextNode(it.label.slice(b)));
      } else {
        lbl.textContent = it.label;
      }
      row.appendChild(lbl);

      if (it.want) {
        const want = document.createElement("span");
        want.className = "bp-palette-want" + (it.want === "failed" ? " dim" : "");
        want.textContent = it.want;
        row.appendChild(want);
      }

      const action=it.action;
      const id=action.type==="rail"?(action.id==="terminal"?"term":action.id):action.type==="new-thread"?"new":action.type.replace(/-thread$/,"");
      const hint=shortcut(id,it.shortcut);
      if (hint) {
        const key = document.createElement("span");
        key.className = "bp-palette-key";
        key.textContent = hint;
        row.appendChild(key);
      }

      const place = document.createElement("span");
      place.className = "bp-palette-place";
      place.textContent = it.place || it.kind;
      row.appendChild(place);

      row.addEventListener("mouseenter", () => {
        if (this.activeIdx !== i) {
          this.activeIdx = i;
          this.updateActiveClass();
        }
      });
      row.addEventListener("click", () => this.runAt(i));

      if (i === this.activeIdx) activeEl = row;
      frag.appendChild(row);
    }

    this.listEl.replaceChildren(frag);
    if (activeEl) this.inputEl?.setAttribute("aria-activedescendant", activeEl.id);
    if (scrollActive && activeEl) {
      activeEl.scrollIntoView({ block: "nearest" });
    }
  }

  private updateActiveClass(scrollActive = false): void {
    if (!this.listEl) return;
    const children = this.listEl.children;
    for (let i = 0; i < children.length; i++) {
      const isAct = i === this.activeIdx;
      if (isAct) this.inputEl?.setAttribute("aria-activedescendant", children[i].id);
      children[i].classList.toggle("active", isAct);
      children[i].setAttribute("aria-selected", isAct ? "true" : "false");
    }
    if (scrollActive) {
      const activeEl = children[this.activeIdx] as HTMLElement | undefined;
      activeEl?.scrollIntoView?.({ block: "nearest" });
    }
  }
}
