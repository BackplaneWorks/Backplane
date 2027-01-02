// The phone's full model picker, for a thumb: a wheel of agents, each agent's models as tiles on a page of its own, and the dock, where effort is a ramp to
// slide along and the model in force stands beside the one that would take its place. Everything here is a draft until Set; putting the sheet away any other
// way changes nothing. A star is kept at once and never moves the draft or the thread. The rules are ModelDeck's (model-deck.ts); iOS and Android have the same
// sheet (ModelDeckSheet). Its own lazy chunk (model-deck-lazy.ts): what it needs of the page comes through DeckHost, its style with it.
import { ModelDeck, keyOf, type DeckAgent, type DeckModel, type DeckOption, type DeckPick } from "./model-deck";

export interface DeckHost {
  /** The hub's `thread.picker`; for one agent of an older hub, by name. null: there is no thread to choose for. */
  load: (provider?: string) => Promise<unknown>;
  set: (deck: ModelDeck, to: DeckPick) => Promise<void>;
  star: (provider: string, model: string, on: boolean) => Promise<void>;
  /** A turn runs on the thread. */
  running: () => boolean;
  closed: () => void;
  t: (key: string, fallback: string, vars?: Record<string, string | number>) => string;
  /** The hub's words in the page's language. */
  trs: (words: string) => string;
  level: (value: string, label: string) => string;
  mark: (provider: string) => HTMLElement;
  starIcon: (on: boolean) => Element;
  agentName: (provider: string) => string;
  matches: (query: string, words: string) => boolean;
  trap: (box: HTMLElement, opts: { onEscape: () => void; label: string }) => () => void;
}

const STARS = "*", MORE = "+", SPOKE = 72;
const CSS = `
.bp-deck-veil{position:fixed;inset:0;z-index:600;background:rgba(0,0,0,.45);display:flex;align-items:flex-end;justify-content:center}
.bp-deck{width:100%;max-width:720px;height:min(92dvh,860px);background:var(--panel);color:var(--text);border-radius:18px 18px 0 0;display:flex;flex-direction:column;overflow:hidden;outline:none;padding-bottom:env(safe-area-inset-bottom);padding-left:env(safe-area-inset-left);padding-right:env(safe-area-inset-right)}
@media (prefers-reduced-motion:no-preference){.bp-deck{animation:bp-deck-in .2s ease-out}}
@keyframes bp-deck-in{from{transform:translateY(40px);opacity:0}}
.bp-deck button{font:inherit;color:inherit;background:none;border:0;padding:0;cursor:pointer;touch-action:manipulation;-webkit-tap-highlight-color:transparent}
.bp-deck button:disabled{cursor:default}
.bp-deck button:focus-visible,.bp-deck-ramp:focus-visible{outline:2px solid var(--accent);outline-offset:2px}
.bp-deck-head{display:grid;grid-template-columns:1fr auto 1fr;align-items:center;min-height:52px;padding:4px 8px 0 14px;font-size:16px}
.bp-deck-head h2{margin:0;font-size:16px;font-weight:600}
.bp-deck .bp-deck-cancel{justify-self:start;color:var(--accent);min-height:44px}
.bp-deck .bp-deck-find{justify-self:end;width:44px;height:44px;font-size:22px;display:grid;place-items:center}
.bp-deck-head.is-search{grid-template-columns:1fr auto}
.bp-deck-head input{min-width:0;height:40px;font-size:16px;color:var(--text);background:var(--input);border:1px solid var(--line);border-radius:10px;padding:0 12px}
.bp-deck-wheel,.bp-deck-pages{display:flex;overflow-x:auto;overflow-y:hidden;scroll-snap-type:x mandatory;scrollbar-width:none;overscroll-behavior:contain}
.bp-deck-wheel::-webkit-scrollbar,.bp-deck-pages::-webkit-scrollbar{display:none}
.bp-deck-wheel{flex:none;height:78px;padding:0 calc(50% - ${SPOKE / 2}px)}
.bp-deck .bp-deck-spoke{flex:none;width:${SPOKE}px;height:72px;scroll-snap-align:center;position:relative;display:grid;place-items:center;will-change:transform}
.bp-deck-disc{width:58px;height:58px;border-radius:50%;display:grid;place-items:center;border:2px solid transparent;background:color-mix(in srgb,currentColor 11%,transparent);font-size:24px}
.bp-deck-spoke[aria-selected=true] .bp-deck-disc{border-color:currentColor;background:color-mix(in srgb,currentColor 20%,transparent)}
.bp-deck-disc .bp-mp-mark{width:28px;height:28px}.bp-deck-disc svg{width:28px;height:28px}
.bp-deck-spoke.is-off .bp-deck-disc>*{opacity:.35}
.bp-deck-dot{position:absolute;top:9px;right:9px;width:9px;height:9px;border-radius:50%;border:2px solid var(--panel);background:var(--ok)}.bp-deck-dot.is-next{background:var(--accent)}
.bp-deck-pages{flex:1;min-height:0}
.bp-deck-page{flex:none;width:100%;scroll-snap-align:start;scroll-snap-stop:always;overflow-y:auto;overscroll-behavior:contain;position:relative;box-sizing:border-box;padding:4px 14px 18px}
.bp-deck-back{position:absolute;right:14px;top:0;opacity:.1;pointer-events:none}.bp-deck-back .bp-mp-mark,.bp-deck-back svg{width:132px;height:132px}
.bp-deck-page h3{margin:0;font-size:24px;line-height:1.2}.bp-deck-page h4{margin:14px 0 8px;font-size:17px}
.bp-deck-note{color:var(--dim);font-size:13px;margin:2px 0 12px}
.bp-deck-miss{border:1px solid var(--line);border-radius:12px;background:var(--bg);padding:14px;color:var(--dim);font-size:14px;margin-top:12px}
.bp-deck-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(148px,100%),1fr));gap:10px}
.bp-deck-tile{position:relative;border:1px solid var(--line);border-radius:12px;background:color-mix(in srgb,var(--bg) 82%,transparent);display:flex}
.bp-deck-tile.is-whole{grid-column:1/-1}
.bp-deck-tile.is-now{border-color:var(--ok);box-shadow:inset 0 0 0 1px var(--ok)}
.bp-deck-tile.is-next{border-color:var(--accent);box-shadow:inset 0 0 0 1px var(--accent);background:color-mix(in srgb,var(--accent) 14%,var(--bg))}
.bp-deck .bp-deck-choose{flex:1;min-width:0;min-height:88px;padding:12px;text-align:left;display:flex;flex-direction:column;align-items:flex-start;gap:3px;border-radius:12px}
.bp-deck-tile.is-whole .bp-deck-choose{min-height:60px}
.bp-deck-name{font-size:16px;font-weight:600;line-height:1.2;overflow-wrap:anywhere}.bp-deck-tile.has-star .bp-deck-name{padding-right:26px}
.bp-deck-choose:disabled .bp-deck-name{color:var(--faint)}
.bp-deck-sub{font-size:12px;color:var(--dim);overflow-wrap:anywhere}.bp-deck-sub.is-id{font-family:var(--mono);font-size:11px}
.bp-deck-tags{display:flex;gap:6px;align-items:center}
.bp-deck-tag{font-size:11px;font-weight:600;border-radius:99px;padding:1px 7px;color:var(--ok);background:color-mix(in srgb,currentColor 15%,transparent)}.bp-deck-tag.is-next{color:var(--accent)}
.bp-deck .bp-deck-star{position:absolute;right:0;top:0;width:44px;height:44px;display:grid;place-items:center;color:var(--faint)}.bp-deck .bp-deck-star[aria-pressed=true]{color:var(--accent)}.bp-deck-star svg{width:18px;height:18px}
.bp-deck .bp-deck-row{width:100%;min-height:48px;text-align:left;border:1px solid var(--line);border-radius:12px;background:var(--bg);padding:8px 14px;margin-bottom:8px;display:block}
.bp-deck .bp-deck-row[aria-checked=true]{border-color:var(--ok)}.bp-deck .bp-deck-row.is-next{border-color:var(--accent);background:color-mix(in srgb,var(--accent) 14%,var(--bg))}
.bp-deck-row small{display:block;color:var(--dim);font-size:12px}
.bp-deck-dock{flex:none;border-top:1px solid var(--line);background:var(--raise);padding:10px 14px;display:flex;flex-direction:column;gap:10px}
.bp-deck-dials{display:flex;flex-wrap:wrap;gap:10px 16px;align-items:flex-end}.bp-deck-dials>:first-child{flex:1 1 180px}
.bp-deck-cap{font-size:12px;color:var(--dim)}.bp-deck-cap b{color:var(--accent);font-size:14px;margin-left:6px}
.bp-deck-ramp{display:flex;align-items:flex-end;height:44px;touch-action:none;cursor:pointer;border-radius:6px}
.bp-deck-step{flex:1;display:flex;justify-content:center;align-items:flex-end;padding:0 2px;height:100%}
.bp-deck-step i{display:block;width:100%;border-radius:4px;background:var(--line)}.bp-deck-step.is-on i{background:var(--accent)}
.bp-deck-step.is-auto i{width:16px;height:16px;border-radius:50%;box-sizing:border-box;border:2px solid var(--faint);background:none;margin-bottom:2px}.bp-deck-step.is-auto.is-at i{border:5px solid var(--accent)}
.bp-deck-speeds{display:flex;border:1px solid var(--line);border-radius:10px;overflow:hidden;margin-top:4px}
.bp-deck .bp-deck-speeds button{min-height:40px;padding:0 12px;font-size:13px}.bp-deck .bp-deck-speeds button[aria-checked=true]{background:var(--accent);color:var(--on-accent)}
.bp-deck-err{color:var(--bad);font-size:13px}.bp-deck-wait{color:var(--warn);font-size:13px}
.bp-deck-swap{display:flex;gap:6px;align-items:stretch}.bp-deck-swap>b{align-self:center;color:var(--accent)}
.bp-deck-side{flex:1;min-width:0;min-height:54px;box-sizing:border-box;border:1px solid var(--line);border-radius:10px;background:var(--bg);padding:5px 10px;display:flex;flex-direction:column;justify-content:center}
.bp-deck-side.is-next{border-color:var(--accent);background:color-mix(in srgb,var(--accent) 14%,var(--bg))}
.bp-deck-side .bp-deck-cap{display:flex;gap:5px;align-items:center;font-size:11px;font-weight:600;color:var(--ok)}.bp-deck-side.is-next .bp-deck-cap{color:var(--accent)}.bp-deck-side .bp-mp-mark,.bp-deck-side svg{width:12px;height:12px}
.bp-deck-side strong,.bp-deck-side small{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.bp-deck-side strong{font-size:14px}.bp-deck-side small{font-size:11px;color:var(--dim)}
.bp-deck .bp-deck-set{min-width:76px;border-radius:10px;border:1px solid var(--line);color:var(--faint);font-weight:600;font-size:15px}
.bp-deck .bp-deck-set:not(:disabled){background:var(--accent);border-color:var(--accent);color:var(--on-accent)}
@media (min-width:600px) and (orientation:landscape){
.bp-deck{max-width:880px;display:grid;grid-template:auto auto minmax(0,1fr)/minmax(0,1fr) min(300px,40%)}
.bp-deck-head{grid-column:1/-1}.bp-deck-wheel,.bp-deck-pages{grid-column:1;min-width:0}.bp-deck>.bp-deck-page{grid-column:1;grid-row:2/4}
.bp-deck-dock{grid-column:2;grid-row:2/4;overflow-y:auto;border-left:1px solid var(--line)}
.bp-deck-dials{flex-direction:column;align-items:stretch}.bp-deck-dials>:first-child{flex:none}.bp-deck-speeds button{flex:1}
.bp-deck-swap{flex-direction:column;margin-top:auto}.bp-deck-side{flex:none}.bp-deck-swap>b{transform:rotate(90deg);line-height:1}.bp-deck .bp-deck-set{min-height:48px}
}
@media (min-width:600px) and (max-height:480px){.bp-deck{height:100dvh;border-radius:0}.bp-deck-swap{flex-flow:row wrap}.bp-deck-swap>b{display:none}.bp-deck-side{flex:1 1 40%}.bp-deck .bp-deck-set{flex:1 1 100%;min-height:42px}}
`;
let styled = false;
function style(): void {
  if (styled) return;
  styled = true;
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(CSS);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text) n.textContent = text;
  return n;
}
function line(d: string, size: number): SVGSVGElement {
  const NS = "http://www.w3.org/2000/svg", s = document.createElementNS(NS, "svg"), p = document.createElementNS(NS, "path");
  for (const [k, v] of Object.entries({ viewBox: "0 0 24 24", width: size, height: size, fill: "none", stroke: "currentColor", "stroke-width": 2, "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" })) s.setAttribute(k, String(v));
  p.setAttribute("d", d);
  s.append(p);
  return s;
}
const SHIELD = "M12 3l7 3v5c0 5-3 8-7 10-4-2-7-5-7-10V6z", GLASS = "M16 16l5 5M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0z";
function button(cls: string, test: string, press: () => void, text = ""): HTMLButtonElement {
  const b = el("button", cls, text);
  b.type = "button";
  b.dataset.testid = test;
  b.addEventListener("click", press);
  return b;
}

export class DeckSheet {
  private readonly veil = el("div", "bp-deck-veil");
  private readonly box = el("div", "bp-deck");
  private readonly head = el("div", "bp-deck-head");
  private readonly wheel = el("div", "bp-deck-wheel");
  private readonly pages = el("div", "bp-deck-pages");
  private readonly found = el("div", "bp-deck-page");
  private readonly dock = el("div", "bp-deck-dock");
  private readonly release: () => void;
  private deck: ModelDeck | null = null;
  private draft: DeckPick | null = null;
  private ids: string[] = [];
  private here = "";
  private err = "";
  private busy = false;
  private searching = false;
  private query = "";
  private gone = false;
  private gen = 0;
  /** The strip a finger (or a press) moves now; the other follows it and does not answer back. */
  private lead: HTMLElement | null = null;
  private rest: ReturnType<typeof setTimeout> | undefined;
  private frame = 0;

  constructor(private readonly host: DeckHost, first: unknown) {
    style();
    const t = host.t, title = t("model.deck.title", "Model");
    this.box.dataset.testid = "model-deck";
    this.found.style.flex = "1";
    this.wheel.setAttribute("role", "tablist");
    this.wheel.setAttribute("aria-label", title);
    this.veil.append(this.box);
    this.veil.addEventListener("click", (e) => { if (e.target === this.veil) this.leave(); });
    for (const strip of [this.wheel, this.pages]) {
      for (const on of ["pointerdown", "touchstart", "wheel"]) strip.addEventListener(on, () => { this.lead = strip; }, { passive: true });
      strip.addEventListener("scroll", () => this.turned(strip), { passive: true });
    }
    document.body.append(this.veil);
    this.release = host.trap(this.box, { onEscape: () => this.leave(), label: title });
    window.addEventListener("resize", this.resized);
    if (first) this.take(first);
    this.layout();
    void this.load();
  }

  /** The person closes it. Not while Set is on its way: a message written then could run before the approval level chosen with it. */
  private leave(): void { if (!this.busy) this.close(); }
  close(): void {
    if (this.gone) return;
    this.gone = true;
    clearTimeout(this.rest);
    cancelAnimationFrame(this.frame);
    window.removeEventListener("resize", this.resized);
    this.veil.remove();
    this.release();
    this.host.closed();
  }
  /** The thread changed somewhere else, or its turn began or ended: "now" follows, the draft stays. */
  refresh(): void { void this.load(); }

  private take(raw: unknown): void {
    const was = this.deck, d = new ModelDeck(raw);
    // what an older hub listed for the other agents stays
    if (was) for (const a of was.agents) if (a.listed && d.agent(a.id)?.listed === false) d.add(a.id, was);
    this.deck = d;
    this.ids = [...(d.stars ? [STARS] : []), ...d.agents.map((a) => a.id), ...(d.approvals.length ? [MORE] : [])];
    if (!this.ids.includes(this.here)) this.here = this.ids.includes(d.now.provider) ? d.now.provider : this.ids[0] ?? "";
  }
  private async load(): Promise<void> {
    const gen = ++this.gen;
    let raw: unknown = null, why = "";
    try { raw = await this.host.load(); } catch (e) { why = e instanceof Error ? e.message : String(e); }
    if (this.gone || gen !== this.gen) return;
    if (raw) { this.take(raw); this.err = ""; } else this.err = why;
    this.layout();
  }

  private get plain(): string { const w = this.host.t("common.default", "default"); return w.charAt(0).toUpperCase() + w.slice(1); }
  private name(m: DeckModel): string { return m.value && m.name ? m.name : this.plain; }
  private sub(m: DeckModel): string { const s = this.host.trs(m.ok ? m.sub : m.why); return m.ok ? s : s.charAt(0).toUpperCase() + s.slice(1); }
  private get pick(): DeckPick { return this.draft ?? this.deck!.now; }

  /** Every part again: a new list, or the search opened or closed. */
  private layout(): void {
    const was = new Map([...this.pages.children].map((p) => [(p as HTMLElement).dataset.id, p.scrollTop]));
    this.drawHead();
    const d = this.deck;
    if (!d) {
      const wait = el("div", "bp-deck-page", this.err ? this.host.trs(this.err) : "…");
      wait.style.flex = "1";
      wait.setAttribute("role", "status");
      this.box.replaceChildren(this.head, wait);
      return;
    }
    if (this.searching) { this.box.replaceChildren(this.head, this.found, this.dock); this.drawFound(); this.drawDock(); return; }
    this.box.replaceChildren(this.head, this.wheel, this.pages, this.dock);
    this.drawWheel();
    this.pages.replaceChildren(...this.ids.map((id) => this.page(id)));
    this.drawDock();
    this.go(this.here, false);
    for (const p of this.pages.children) p.scrollTop = was.get((p as HTMLElement).dataset.id) ?? 0;
  }

  /** The draft or a star changed: the same parts, where they stand, and the focus with them. */
  private redraw(): void {
    const focus = (document.activeElement as HTMLElement | null)?.dataset?.testid;
    if (this.searching) this.drawFound();
    else {
      this.drawWheel();
      for (const p of [...this.pages.children] as HTMLElement[]) { const y = p.scrollTop, n = this.page(p.dataset.id!); p.replaceWith(n); n.scrollTop = y; }
    }
    this.drawDock();
    if (focus) [...this.box.querySelectorAll<HTMLElement>("[data-testid]")].find((n) => n.dataset.testid === focus && !n.closest("[inert]"))?.focus({ preventScroll: true });
  }

  private drawHead(): void {
    const t = this.host.t, label = t("gpui.search.models", "Search models");
    this.head.classList.toggle("is-search", this.searching);
    if (this.searching) {
      if (this.head.querySelector("input")) return;
      const input = el("input");
      input.type = "search";
      input.value = this.query;
      input.placeholder = label;
      input.setAttribute("aria-label", label);
      input.dataset.testid = "deck-search";
      input.addEventListener("input", () => { this.query = input.value; this.drawFound(); });
      const shut = button("bp-deck-find", "deck-search-close", () => { this.searching = false; this.query = ""; this.layout(); }, "×");
      shut.setAttribute("aria-label", t("common.close", "Close"));
      this.head.replaceChildren(input, shut);
      input.focus();
      return;
    }
    const find = button("bp-deck-find", "deck-find", () => { if (this.deck) { this.searching = true; this.layout(); } });
    find.append(line(GLASS, 20));
    find.setAttribute("aria-label", label);
    this.head.replaceChildren(button("bp-deck-cancel", "deck-cancel", () => this.leave(), t("common.cancel", "Cancel")), el("h2", "", t("model.deck.title", "Model")), find);
  }

  // ---- the wheel and the pages under it: one turns the other

  private drawWheel(): void {
    const d = this.deck!, t = this.host.t, x = this.wheel.scrollLeft;
    this.wheel.replaceChildren(...this.ids.map((id) => {
      const a = d.agent(id), disc = el("span", "bp-deck-disc");
      const said = [id === STARS ? t("gpui.picker.favorites", "Favorites") : id === MORE ? t("native.thread.permissions", "Permissions") : this.host.agentName(id)];
      const b = button("bp-deck-spoke" + (a && !a.ok ? " is-off" : ""), `deck-agent-${id === STARS ? "stars" : id === MORE ? "more" : id}`, () => this.go(id, true));
      if (a) { const m = this.host.mark(id); b.style.color = m.style.color; disc.append(m); }
      else if (id === STARS) { b.style.color = "var(--accent)"; disc.append(this.host.starIcon(true)); }
      else { b.style.color = "var(--dim)"; disc.append(line(SHIELD, 26)); }
      b.append(disc);
      if (a && !a.ok) said.push(this.host.trs(a.why));
      const now = id === d.now.provider, next = !now && id === this.pick.provider;
      if (now || next) { b.append(el("span", "bp-deck-dot" + (next ? " is-next" : ""))); said.push(now ? t("model.deck.now", "Now") : t("model.deck.next", "Next")); }
      b.setAttribute("role", "tab");
      b.setAttribute("aria-label", said.filter(Boolean).join(", "));
      b.setAttribute("aria-selected", String(id === this.here));
      return b;
    }));
    this.wheel.scrollLeft = x;
    this.bend();
  }
  /** The one in the middle whole, its neighbours smaller and lower: marks on the rim of a wheel. */
  private bend(): void {
    const at = this.wheel.scrollLeft / SPOKE;
    [...this.wheel.children].forEach((n, i) => {
      const far = Math.min(Math.abs(at - i), 4);
      (n as HTMLElement).style.transform = `translateY(${(far * far * 1.6).toFixed(1)}px) scale(${(1 - Math.min(far, 1) * 0.26).toFixed(3)})`;
    });
  }
  private at(strip: HTMLElement): number { return strip.scrollLeft / (strip === this.wheel ? SPOKE : strip.clientWidth || 1); }
  private turned(strip: HTMLElement): void {
    if (strip === this.wheel && !this.frame) this.frame = requestAnimationFrame(() => { this.frame = 0; this.bend(); });
    if (strip !== this.lead) return;
    this.show(this.ids[Math.round(this.at(strip))] ?? this.here);
    clearTimeout(this.rest);
    this.rest = setTimeout(() => { if (this.lead === strip && !this.gone) this.follow(strip === this.wheel ? this.pages : this.wheel, true); }, 90);
  }
  private follow(strip: HTMLElement, smooth: boolean): void {
    const x = this.ids.indexOf(this.here) * (strip === this.wheel ? SPOKE : strip.clientWidth);
    if (Math.abs(strip.scrollLeft - x) > 1) strip.scrollTo({ left: x, behavior: smooth && !matchMedia("(prefers-reduced-motion: reduce)").matches ? "smooth" : "instant" });
  }
  private go(id: string, smooth: boolean): void {
    this.lead = null;
    this.show(id);
    this.follow(this.wheel, smooth);
    this.follow(this.pages, smooth);
    this.bend();
  }
  private readonly resized = (): void => { if (this.deck && !this.searching) this.go(this.here, false); };
  private show(id: string): void {
    this.here = id;
    this.ids.forEach((x, i) => {
      this.wheel.children[i]?.setAttribute("aria-selected", String(x === id));
      (this.pages.children[i] as HTMLElement | undefined)?.toggleAttribute("inert", x !== id); // only the page on show is read and reached
    });
    if (this.deck?.agent(id)?.listed === false) void this.list(id);
  }
  /** An older hub lists another agent's models when asked for it by name. */
  private async list(id: string): Promise<void> {
    try {
      const other = new ModelDeck(await this.host.load(id));
      if (this.gone || this.deck?.agent(id)?.listed !== false) return;
      this.deck.add(id, other);
    } catch (e) { this.err = e instanceof Error ? e.message : String(e); }
    if (!this.gone) this.redraw();
  }

  // ---- a page

  private page(id: string): HTMLElement {
    const d = this.deck!, t = this.host.t, p = el("section", "bp-deck-page"), a = d.agent(id);
    p.dataset.id = id;
    p.toggleAttribute("inert", id !== this.here);
    if (id === STARS) {
      p.append(el("h3", "", t("gpui.picker.favorites", "Favorites")));
      p.append(d.stars?.length ? this.grid(d.stars, true) : el("div", "bp-deck-note", t("model.favorites.none", "No favorites yet: star models in the picker")));
    } else if (id === MORE) this.more(p);
    else if (a) this.models(p, a);
    return p;
  }
  private models(p: HTMLElement, a: DeckAgent): void {
    // the agent's mark behind its models, large and faint: where you are, without reading
    const back = el("div", "bp-deck-back"), mark = this.host.mark(a.id);
    back.style.color = mark.style.color;
    back.setAttribute("aria-hidden", "true");
    back.append(mark);
    p.append(back, el("h3", "", this.host.agentName(a.id)));
    if (!a.ok) { const why = this.host.trs(a.why); p.append(el("div", "bp-deck-miss", why.charAt(0).toUpperCase() + why.slice(1))); return; }
    if (!a.listed) { p.append(el("div", "bp-deck-note", "…")); return; }
    const n = a.models.filter((m) => m.value).length;
    p.append(el("div", "bp-deck-note", a.update ? this.host.trs(a.update) : this.host.t("model.deck.count", "{n, plural, one {# model} other {# models}}", { n })), this.grid(a.models, false));
  }
  private grid(models: DeckModel[], mark: boolean): HTMLElement {
    const g = el("div", "bp-deck-grid");
    g.append(...models.map((m) => this.tile(m, mark)));
    return g;
  }
  private tile(m: DeckModel, mark: boolean): HTMLElement {
    const d = this.deck!, t = this.host.t, key = keyOf(m), is = (p: DeckPick) => p.provider === m.provider && p.model === m.value;
    const now = is(d.now), next = !now && is(this.pick), sub = this.sub(m), star = d.stars && m.value;
    const box = el("div", "bp-deck-tile" + (now ? " is-now" : next ? " is-next" : "") + (m.value ? "" : " is-whole") + (star ? " has-star" : ""));
    const b = button("bp-deck-choose", `deck-model-${key}`, () => this.change({ ...this.pick, provider: m.provider, model: m.value }));
    b.disabled = !m.ok;
    b.setAttribute("aria-pressed", String(next));
    if (mark || now || next) {
      const tags = el("span", "bp-deck-tags");
      if (mark) { const g = this.host.mark(m.provider); g.title = this.host.agentName(m.provider); tags.append(g); }
      if (now || next) tags.append(el("span", "bp-deck-tag" + (next ? " is-next" : ""), now ? t("model.deck.now", "Now") : t("model.deck.next", "Next")));
      b.append(tags);
    }
    b.append(el("span", "bp-deck-name", this.name(m)));
    if (sub) b.append(el("span", "bp-deck-sub" + (m.ok && !sub.includes(" ") ? " is-id" : ""), sub));
    box.append(b);
    if (star) {
      const on = d.starred(m), s = button("bp-deck-star", `deck-star-${key}`, () => void this.star(m));
      s.setAttribute("aria-pressed", String(on));
      s.setAttribute("aria-label", `${on ? t("gpui.picker.favorite.remove", "Remove from favorites") : t("gpui.picker.favorite.add", "Add to favorites")}, ${this.name(m)}`);
      s.append(this.host.starIcon(on));
      box.append(s);
    }
    return box;
  }
  private more(p: HTMLElement): void {
    const d = this.deck!;
    p.append(el("h3", "", this.host.t("native.thread.permissions", "Permissions")), el("div", "bp-deck-note"));
    const group = el("div");
    group.setAttribute("role", "radiogroup");
    for (const r of d.approvals) {
      const on = r.value === this.pick.runtime;
      const b = button("bp-deck-row" + (on && r.value !== d.now.runtime ? " is-next" : ""), `deck-runtime-${r.value}`, () => this.change({ ...this.pick, runtime: r.value }), this.host.trs(r.label));
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", String(on));
      b.disabled = !r.ok;
      const sub = r.ok ? r.note : r.why;
      if (sub) b.append(el("small", "", this.host.trs(sub)));
      group.append(b);
    }
    p.append(group);
  }
  private drawFound(): void {
    const out: HTMLElement[] = [];
    for (const a of this.deck?.agents ?? []) {
      const hits = a.ok ? a.models.filter((m) => this.host.matches(this.query, [m.value, this.name(m), m.sub, a.id, this.host.agentName(a.id)].join(" "))) : [];
      if (hits.length) out.push(el("h4", "", this.host.agentName(a.id)), this.grid(hits, false));
    }
    this.found.replaceChildren(...(out.length ? out : [el("div", "bp-deck-note", this.host.t("gpui.nothing.matches", "Nothing matches"))]));
  }

  // ---- what is drafted, and Set

  private change(p: DeckPick): void { this.draft = p; this.err = ""; this.redraw(); }

  private async star(m: DeckModel): Promise<void> {
    const on = !this.deck!.starred(m);
    this.deck!.star(m, on);
    this.redraw();
    try { await this.host.star(m.provider, m.value, on); } catch (e) {
      if (this.gone) return;
      this.deck!.star(m, !on);
      this.err = e instanceof Error ? e.message : String(e);
      this.redraw();
    }
  }
  private async set(): Promise<void> {
    const d = this.deck, to = this.draft;
    if (!d || !to || this.busy || !d.changed(to)) return;
    this.busy = true;
    this.err = "";
    this.drawDock();
    try { await this.host.set(d, d.settled(to)); this.close(); } catch (e) {
      if (this.gone) return;
      const said = e instanceof Error ? e.message : String(e);
      await this.load(); // what the hub took before it refused, if anything
      this.busy = false;
      this.err = said;
      this.drawDock();
    }
  }

  private drawDock(): void {
    const d = this.deck!, t = this.host.t, to = d.settled(this.pick), now = d.settled(d.now), m = d.model(to), moved = d.changed(this.pick);
    const waits = this.host.running() && to.provider !== now.provider, out: HTMLElement[] = [];
    if (m) {
      const dials = el("div", "bp-deck-dials");
      if (m.efforts.length) dials.append(this.ramp(m.efforts, to.effort));
      else dials.append(el("div", "bp-deck-cap", t("gpui.picker.no.effort", "{agent} takes no effort setting", { agent: this.host.agentName(m.provider) })));
      if (m.speeds.length) dials.append(this.speeds(m.speeds, to.speed));
      out.push(dials);
    }
    if (this.err || waits) {
      const say = el("div", this.err ? "bp-deck-err" : "bp-deck-wait", this.err ? this.host.trs(this.err) : t("model.deck.busy", "A turn is running. Stop it first to change the provider."));
      say.setAttribute("role", "status");
      out.push(say);
    }
    const swap = el("div", "bp-deck-swap");
    swap.append(this.side(now, to, false));
    if (moved) { const arrow = el("b", "", "→"); arrow.setAttribute("aria-hidden", "true"); swap.append(arrow, this.side(to, to, true)); }
    const set = button("bp-deck-set", "deck-set", () => void this.set(), this.busy ? "…" : t("common.set", "Set"));
    set.disabled = !moved || waits || this.busy;
    swap.append(set);
    out.push(swap);
    this.dock.replaceChildren(...out);
  }
  private side(p: DeckPick, to: DeckPick, next: boolean): HTMLElement {
    const d = this.deck!, t = this.host.t, m = d.model(p), box = el("div", "bp-deck-side" + (next ? " is-next" : "")), cap = el("span", "bp-deck-cap");
    box.dataset.testid = next ? "deck-next" : "deck-now";
    cap.append(this.host.mark(p.provider), next ? t("model.deck.next", "Next") : t("model.deck.now", "Now"));
    const effort = m?.efforts.find((e) => e.value === p.effort), speed = p.speed ? m?.speeds.find((s) => s.value === p.speed) : undefined;
    const rule = to.runtime !== d.now.runtime ? d.approvals.find((r) => r.value === p.runtime) : undefined;
    const rest = [effort && this.host.level(effort.value, effort.label), speed && this.host.trs(speed.label), rule && this.host.trs(rule.label)].filter(Boolean).join(" · ");
    box.append(cap, el("strong", "", m ? this.name(m) : p.model || this.plain));
    if (rest) box.append(el("small", "", rest));
    return box;
  }
  /** Effort as a ramp: one step for each level the model takes, a finger slides along it. "Auto", the model's own, is the ring before the first step. */
  private ramp(levels: DeckOption[], at: string): HTMLElement {
    const t = this.host.t, n = levels.length, box = el("div"), cap = el("div", "bp-deck-cap", t("native.thread.effort", "Effort")), word = el("b"), r = el("div", "bp-deck-ramp");
    cap.append(word);
    let i = -1;
    r.append(...levels.map((l, j) => {
      const s = el("span", "bp-deck-step" + (l.value ? "" : " is-auto")), bar = el("i");
      if (l.value) { bar.style.height = `${10 + (34 * j) / Math.max(n - 1, 1)}px`; bar.style.opacity = String(0.45 + (0.55 * j) / Math.max(n - 1, 1)); }
      s.append(bar);
      return s;
    }));
    const go = (j: number, keep: boolean): void => {
      const k = Math.max(0, Math.min(n - 1, j));
      if (k === i) return;
      i = k;
      word.textContent = this.host.level(levels[k]!.value, levels[k]!.label);
      r.setAttribute("aria-valuenow", String(k));
      r.setAttribute("aria-valuetext", word.textContent);
      [...r.children].forEach((s, x) => { s.classList.toggle("is-on", x <= k); s.classList.toggle("is-at", x === k); });
      if (keep) this.draft = { ...this.pick, effort: levels[k]!.value };
    };
    go(Math.max(0, levels.findIndex((l) => l.value === at)), false);
    r.tabIndex = 0;
    r.dataset.testid = "deck-effort";
    r.setAttribute("role", "slider");
    r.setAttribute("aria-label", t("native.thread.effort", "Effort"));
    r.setAttribute("aria-valuemin", "0");
    r.setAttribute("aria-valuemax", String(n - 1));
    // (the ramp stays the same element while a finger is on it; the cards follow when it lets go)
    const slide = (e: PointerEvent): void => { const b = r.getBoundingClientRect(); go(Math.floor(((e.clientX - b.left) / b.width) * n), true); };
    r.addEventListener("pointerdown", (e) => { r.setPointerCapture(e.pointerId); slide(e); });
    r.addEventListener("pointermove", (e) => { if (r.hasPointerCapture(e.pointerId)) slide(e); });
    for (const off of ["pointerup", "pointercancel"]) r.addEventListener(off, () => this.drawDock());
    r.addEventListener("keydown", (e) => {
      const by = ({ ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1, Home: -n, End: n } as Record<string, number>)[e.key];
      if (!by) return;
      e.preventDefault();
      go(i + by, true);
      this.redraw();
    });
    box.append(cap, r);
    return box;
  }
  private speeds(list: DeckOption[], at: string): HTMLElement {
    const box = el("div"), row = el("div", "bp-deck-speeds"), label = this.host.t("gpui.picker.speed", "Speed");
    row.setAttribute("role", "radiogroup");
    row.setAttribute("aria-label", label);
    for (const s of list) {
      const b = button("", `deck-speed-${s.value || "normal"}`, () => this.change({ ...this.pick, speed: s.value }), this.host.trs(s.label));
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", String(s.value === at));
      if (s.cost || s.note) b.title = this.host.trs(s.cost || s.note);
      row.append(b);
    }
    box.append(el("div", "bp-deck-cap", label), row);
    return box;
  }
}
