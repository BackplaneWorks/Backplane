// A Backplane reference in a message (`t1798070661-…`, `backplane://thread/…`): the hub names it once (an entry's `links`, docs/links.md) and every
// client draws that name, never the id. A draft can reuse a name from the same machine. Without one it shows the kind in a word.
import { trs } from "./i18n";
import { pillKindWord } from "./skill-pill-view";

export interface MessageLink {
  /** The address this page's own Markdown gives the reference, without its fragment. */
  ref: string;
  kind: string;
  id?: string;
  title?: string;
  project?: string;
  /** `%Project · Title`, `%Project`, `#Room`, `@Bot`. */
  text: string;
  /** `ok` or `missing` (the hub cannot find it). */
  state?: string;
  /** What to open, when it is not `ref` (a message of another machine). */
  open?: string;
}

const NAMED = new Set(["thread", "project", "room", "bot"]);
const known = new Map<string, MessageLink>();
const KNOWN_MAX = 500;

/** The kind of a `backplane://` address that is drawn as a pill, or "". */
export function pillKind(uri: string): string {
  const m = /^backplane:\/\/([a-z]+)\/[^/?#]+(?:[?#].*)?$/.exec(uri) ?? /^backplane:\/\/open\?(thread)=[^&#]+$/.exec(uri);
  return m && NAMED.has(m[1]) ? m[1] : "";
}

function keyOf(uri: string): string {
  const open = /^backplane:\/\/open\?thread=([^&#]+)$/.exec(uri);
  return open ? `backplane://thread/${open[1]}` : uri.split(/[?#]/)[0];
}

/** Notes what the hub calls these, so the next draft of a reply that repeats one shows its name at once. */
export function learnLinks(machine: string, links: MessageLink[] | undefined): void {
  for (const l of links ?? []) {
    if (typeof l?.ref !== "string" || typeof l.text !== "string") continue;
    const key = machine + "\0" + l.ref;
    known.delete(key);
    known.set(key, l);
    if (known.size > KNOWN_MAX) known.delete(known.keys().next().value!);
  }
}

export function linkFor(uri: string, links?: MessageLink[], machine?: string): MessageLink | undefined {
  const key = keyOf(uri);
  return links?.find((l) => l.ref === key) ?? (machine === undefined ? undefined : known.get(machine + "\0" + key));
}

function rawWords(s: string): boolean {
  const w = s.trim();
  return !w || w.startsWith("backplane://") || /^(?:[A-Za-z0-9._-]+~)?[tbpr]\d{10,}-\d+$/.test(w);
}

function part(parent: Node, tag: string, cls: string, text: string): HTMLElement {
  const e = document.createElement(tag);
  e.className = cls;
  e.textContent = text;
  parent.appendChild(e);
  return e;
}

/** A link that leaves Backplane: a web address in a new tab, or a mail address. */
export function outsideLink(parent: Node, href: string, text: string): HTMLAnchorElement {
  const a = part(parent, "a", "bp-md-link", text) as HTMLAnchorElement;
  a.href = href;
  if (!href.startsWith("mailto:")) { a.target = "_blank"; a.rel = "noopener noreferrer"; }
  return a;
}

/** What the pill says: the hub's name, or the author's own words under the project's name (present/reflabel.rs `said`). */
export function linkWords(uri: string, label: string, link?: MessageLink): string {
  const own = label.replace(/`|\*\*/g, "").trim(); // the pill is plain words
  if (!rawWords(own)) {
    const p = link?.project ?? "";
    return !p || link?.kind !== "thread" || own.startsWith("%") || own.toLowerCase().includes(p.toLowerCase()) ? own : `%${p} · ${own}`;
  }
  if (!link) return pillKindWord(pillKind(uri));
  return link.state === "missing" ? trs(link.text) : link.text;
}

/** A known message link is an anchor. Outside chat, use the address as written. */
export function linkPill(uri: string, label: string, links: MessageLink[] | undefined, open?: (href: string) => void, machine?: string): HTMLElement {
  const link = linkFor(uri, links, machine);
  const words = linkWords(uri, label, link);
  // An address in a message of another machine, not answered yet: here it may be another thread, so it is not a link until then.
  if (machine && !link) {
    const pending = document.createElement("span");
    pending.className = "bp-md-ref bp-ref-chip bp-ref-pill bp-link-pill";
    part(pending, "span", "bp-ref-label", words);
    return pending;
  }
  const missing = link?.state === "missing";
  const hash = uri.indexOf("#");
  const to = link?.open ? link.open + (hash >= 0 ? uri.slice(hash) : "") : uri;
  const a = document.createElement("a");
  a.className = "bp-md-ref bp-ref-chip bp-ref-pill bp-link-pill" + (missing ? " is-missing" : "");
  a.href = "#";
  a.setAttribute("data-bp-link", to);
  a.setAttribute("data-ref-word", uri);
  a.title = missing ? words : link?.title || words;
  const sigil = /^[%#@]/.test(words) ? words[0] : "";
  if (sigil) part(a, "span", "bp-ref-sigil", sigil);
  part(a, "span", "bp-ref-label", words.slice(sigil.length));
  a.addEventListener("click", (ev) => {
    ev.preventDefault();
    // a drag over the text around it selects, and opens nothing; the press itself selects the whole pill (`user-select: all`)
    const sel = typeof window !== "undefined" ? window.getSelection() : null, bare = (x: string) => x.replace(/\s+/g, "");
    const selected = bare(sel?.toString() ?? "");
    if (selected && selected !== bare(words)) return;
    if (selected) sel?.removeAllRanges();
    open?.(to);
  });
  return a;
}

const ADDRESS_RE = /(?<![A-Za-z0-9])https?:\/\/[^\s<>"'`\0]+|(?<![A-Za-z0-9._%+\/:@-])[A-Za-z0-9_%+-][A-Za-z0-9._%+-]*@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}(?![A-Za-z0-9@\/-]|:\S)/gi;

/** A web address in running text without the punctuation that ends the sentence; a `)` stays when the address opened it. */
export function trimAddress(raw: string): string {
  let u = raw;
  for (;;) {
    const c = u[u.length - 1];
    if (/[.,;:!?*_~\]|]/.test(c) || (c === ")" && u.split(")").length > u.split("(").length)) u = u.slice(0, -1);
    else return u;
  }
}

/** Running text with its web and mail addresses as links; `rest` draws what is between them. */
export function appendAddresses(parent: Node, text: string, rest: (parent: Node, text: string) => void): void {
  let at = 0;
  for (const m of text.matchAll(ADDRESS_RE)) {
    const web = /^https?:/i.test(m[0]);
    const word = web ? trimAddress(m[0]) : m[0];
    let href = "mailto:" + word;
    if (web) { try { const u = new URL(word); if (!u.hostname || u.username || u.password) continue; href = word; } catch { continue; } }
    if (m.index > at) rest(parent, text.slice(at, m.index));
    outsideLink(parent, href, word);
    at = m.index + word.length;
  }
  if (at < text.length) rest(parent, text.slice(at));
}

const REF_RE = /(?<![A-Za-z0-9_\/~.-])(?:backplane:\/\/[a-z]+[/?][^\s<>)"'`]+|(?:[A-Za-z0-9._-]+~)?[tr]\d{10,}-\d+)(?![A-Za-z0-9_-])/g;

/** Plain text (a person's own message) with a pill for each reference in it. */
export function linkedText(text: string, links?: MessageLink[], open?: (href: string) => void, machine?: string): Node {
  const out = document.createDocumentFragment();
  appendAddresses(out, text, (to, part) => appendRefs(to, part, links, open, machine));
  return out;
}

function appendRefs(out: Node, text: string, links?: MessageLink[], open?: (href: string) => void, machine?: string): void {
  let at = 0;
  for (const m of text.matchAll(REF_RE)) {
    const raw = m[0].replace(/[.,;:!?\]]+$/, "");
    const bare = /(?:^|~)([tr])\d+-\d+$/.exec(raw);
    const uri = raw.startsWith("backplane://") ? raw : bare ? `backplane://${bare[1] === "t" ? "thread" : "room"}/${raw}` : "";
    if (!pillKind(uri)) continue;
    if (m.index > at) out.appendChild(document.createTextNode(text.slice(at, m.index)));
    out.appendChild(linkPill(uri, "", links, open, machine));
    at = m.index + raw.length;
  }
  if (at < text.length) out.appendChild(document.createTextNode(text.slice(at)));
}
