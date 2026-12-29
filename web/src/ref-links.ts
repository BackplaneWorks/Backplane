// A Backplane reference in a message (`t1798070661-…`, `backplane://thread/…`): the hub names it once (an entry's `links`, docs/links.md) and every
// client draws that name, never the id. A reference the hub has not named yet (a reply still being written) is its kind in a word.
import { t } from "./i18n";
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
export function learnLinks(links: MessageLink[] | undefined): void {
  for (const l of links ?? []) {
    if (typeof l?.ref !== "string" || typeof l.text !== "string") continue;
    known.delete(l.ref);
    known.set(l.ref, l);
    if (known.size > KNOWN_MAX) known.delete(known.keys().next().value!);
  }
}

export function linkFor(uri: string, links?: MessageLink[]): MessageLink | undefined {
  const key = keyOf(uri);
  return links?.find((l) => l.ref === key) ?? known.get(key);
}

function rawWords(s: string): boolean {
  const w = s.trim();
  return !w || w.startsWith("backplane://") || /^(?:[A-Za-z0-9._-]+~)?[tbpr]\d{10,}-\d+$/.test(w);
}

function missingText(kind: string, away: boolean): string {
  switch (kind) {
    case "project": return t("ref.project.unknown", "Unknown project");
    case "room": return t("ref.room.unknown", "Unknown room");
    case "bot": return t("ref.bot.unknown", "Unknown bot");
    default: return away ? t("ref.thread.away", "Thread on another machine") : t("ref.thread.unknown", "Unknown thread");
  }
}

/** What the pill says: the hub's name, or the author's own words under the project's name (present/reflabel.rs `said`). */
export function linkWords(uri: string, label: string, link?: MessageLink): string {
  const own = label.replace(/`|\*\*/g, "").trim(); // the pill is plain words
  if (!rawWords(own)) {
    const p = link?.project ?? "";
    return !p || link?.kind !== "thread" || own.startsWith("%") || own.toLowerCase().includes(p.toLowerCase()) ? own : `%${p} · ${own}`;
  }
  if (!link) return pillKindWord(pillKind(uri));
  return link.state === "missing" ? missingText(link.kind, keyOf(uri).includes("~")) : link.text;
}

/** The pill itself: an anchor, so it is reached and pressed as a link; copying it takes the address, which opens anywhere. */
export function linkPill(uri: string, label: string, links: MessageLink[] | undefined, open?: (href: string) => void): HTMLAnchorElement {
  const link = linkFor(uri, links);
  const words = linkWords(uri, label, link);
  const missing = link?.state === "missing";
  const hash = uri.indexOf("#");
  const to = link?.open ? link.open + (hash >= 0 ? uri.slice(hash) : "") : uri;
  const a = document.createElement("a");
  a.className = "bp-md-ref bp-ref-chip bp-ref-pill bp-link-pill" + (missing ? " is-missing" : "");
  a.href = "#";
  a.setAttribute("data-bp-link", to);
  a.setAttribute("data-ref-word", uri);
  a.setAttribute("data-testid", "link-pill");
  a.title = missing ? words : link?.title || words;
  const sigil = /^[%#@]/.test(words) ? words[0] : "";
  if (sigil) {
    const s = document.createElement("span");
    s.className = "bp-ref-sigil";
    s.textContent = sigil;
    a.appendChild(s);
  }
  const l = document.createElement("span");
  l.className = "bp-ref-label";
  l.textContent = words.slice(sigil.length);
  a.appendChild(l);
  a.addEventListener("click", (ev) => {
    ev.preventDefault();
    if (typeof window !== "undefined" && window.getSelection()?.toString()) return;
    open?.(to);
  });
  return a;
}

const REF_RE = /(?<![A-Za-z0-9_\/~.-])(?:backplane:\/\/[a-z]+[/?][^\s<>)"'`]+|(?:[A-Za-z0-9._-]+~)?[tr]\d{10,}-\d+)(?![A-Za-z0-9_-])/g;

/** Plain text (a person's own message) with a pill for each reference in it. */
export function linkedText(text: string, links?: MessageLink[], open?: (href: string) => void): Node {
  const out = document.createDocumentFragment();
  let at = 0;
  for (const m of text.matchAll(REF_RE)) {
    const raw = m[0].replace(/[.,;:!?\]]+$/, "");
    const bare = /(?:^|~)([tr])\d+-\d+$/.exec(raw);
    const uri = raw.startsWith("backplane://") ? raw : bare ? `backplane://${bare[1] === "t" ? "thread" : "room"}/${raw}` : "";
    if (!pillKind(uri)) continue;
    if (m.index > at) out.appendChild(document.createTextNode(text.slice(at, m.index)));
    out.appendChild(linkPill(uri, "", links, open));
    at = m.index + raw.length;
  }
  if (at < text.length) out.appendChild(document.createTextNode(text.slice(at)));
  return out;
}
