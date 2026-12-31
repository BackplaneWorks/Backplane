import { pathIcon } from "./dom";
import { editorButton } from "./editor";
// Safe, zero-dependency Markdown -> DOM renderer (never assigns untrusted innerHTML).
// Supports fenced code blocks (with copy button), headings (h1-h6), hr, tables,
// nested & task lists, blockquotes, inline code, bold, italic, strikethrough,
// inline images, safe http(s) links, /s/ shares, file:// and project file links.
import { t } from "./i18n";
import { blockIsCommand, inlineKind } from "./copy-kind";
import { fileName } from "./picture-state";
import { appendAddresses, linkPill, outsideLink, pillKind, trimAddress, type MessageLink } from "./ref-links";

export interface MarkdownFileLink {
  path: string;
  name?: string;
  size?: number;
  open?: string;
  project?: string;
  absPath?: string;
  relPath?: string;
}

export interface RenderMarkdownOptions {
  /** Files preview only. Chat may draw only hub shares and blobs. */
  document?: { thread: string; path: string };
  onEditor?: (path: string) => void;
  onOpenLink?: (href: string, project?: string) => void;
  files?: MarkdownFileLink[];
  /** What the hub calls the Backplane references of the text (an entry's `links`). */
  links?: MessageLink[];
  /** Source of a chat message. Empty for this machine, absent outside chat. */
  linkMachine?: string;
  /** Whether bare relative paths (e.g. `mech/case_top.stl`) are auto-linkified. False in bot / unbound conversations. */
  allowRelativePaths?: boolean;
  /** Run in terminal: the chat's terminal opens with the command typed in, not run. Default: the `bp-run-in-terminal` window event. */
  onRunInTerminal?: (cmd: string) => void;
}

/** The window event a Run in terminal button sends when no `onRunInTerminal` is given; the app opens the terminal and types it. */
export const RUN_IN_TERMINAL_EVENT = "bp-run-in-terminal";

function runInTerminal(cmd: string, opts?: RenderMarkdownOptions): void {
  if (opts?.onRunInTerminal) opts.onRunInTerminal(cmd);
  else if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent(RUN_IN_TERMINAL_EVENT, { detail: { cmd } }));
}

const TERMINAL_PATHS = ["M4 17l6-6-6-6", "M12 19h8"];

/** The desktop's run button (copyable.rs run_button): a terminal icon, with its words on a block, as a tooltip inline. */
function makeRunButton(cmd: string, opts: RenderMarkdownOptions | undefined, word: boolean): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = word ? "bp-btn-ghost bp-code-run" : "bp-inline-copy bp-inline-run";
  btn.setAttribute("data-bp-no-copy", "1");
  btn.setAttribute("data-testid", "run-in-terminal");
  const label = t("gpui.c.term.run", "Run in terminal");
  btn.setAttribute("aria-label", label);
  btn.title = label;
  btn.appendChild(makeTinySvg(TERMINAL_PATHS));
  if (word) btn.appendChild(document.createTextNode(label));
  btn.addEventListener("mousedown", (e) => {
    e.preventDefault();
    e.stopPropagation();
  });
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    runInTerminal(cmd, opts);
  });
  return btn;
}

const COPY_PATHS = ["M9 9h11v11H9z", "M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1"];
const CHECK_PATHS = ["M20 6L9 17l-5-5"];

const makeTinySvg = (paths: string[]) => pathIcon(paths, 11, 2);

export function exactCopyText(text: string): string {
  return text.replace(/[\r\n]+$/, "");
}

function triggerInlineCopy(wrap: HTMLElement, btn: HTMLButtonElement, rawText: string): void {
  const exact = exactCopyText(rawText);
  const clip = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
  if (!clip?.writeText) return;
  clip.writeText(exact).then(() => {
    wrap.classList.add("is-copied");
    btn.classList.add("is-copied");
    btn.replaceChildren(makeTinySvg(CHECK_PATHS));
    const copiedLbl = t("web.clone.copied", "Copied");
    btn.setAttribute("aria-label", copiedLbl);
    btn.title = copiedLbl;
    const setTimer = typeof window !== "undefined" ? window.setTimeout.bind(window) : setTimeout;
    setTimer(() => {
      wrap.classList.remove("is-copied");
      btn.classList.remove("is-copied");
      btn.replaceChildren(makeTinySvg(COPY_PATHS));
      const copyLbl = t("common.copy", "Copy");
      btn.setAttribute("aria-label", copyLbl);
      btn.title = copyLbl;
    }, 1200);
  }).catch(() => {});
}

function makeInlineCopyButton(wrap: HTMLElement, rawText: string): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "bp-inline-copy";
  btn.setAttribute("data-bp-no-copy", "1");
  const copyLbl = t("common.copy", "Copy");
  btn.setAttribute("aria-label", copyLbl);
  btn.title = copyLbl;
  btn.appendChild(makeTinySvg(COPY_PATHS));
  btn.addEventListener("mousedown", (e) => {
    e.preventDefault();
    e.stopPropagation();
  });
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    triggerInlineCopy(wrap, btn, rawText);
  });
  return btn;
}

const SHARE_ROUTE_RE = /^\/s\/[0-9a-fA-F]{48}\/(?:[A-Za-z0-9._~-]|%[0-9a-fA-F]{2})+$/;
const BACKPLANE_ID_RE = /^(?:[A-Za-z0-9._-]+~)?([tr])(\d{10,})-(\d+)$/;

/** A mail address and at most a subject, a text and copies: nothing that attaches a file. */
export const MAILTO_RE = /^mailto:[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z0-9-]+(?:\?(?:subject|body|cc|bcc)=[^&\s]*(?:&(?:subject|body|cc|bcc)=[^&\s]*)*)?$/i;

export function parseBackplaneId(raw: string): string | null {
  const m = BACKPLANE_ID_RE.exec(raw);
  if (!m) return null;
  return `backplane://${m[1] === "t" ? "thread" : "room"}/${raw}`;
}

export function parseShareRoute(raw: string): string | null {
  const clean = raw.trim().split("#")[0].split("?")[0];
  if (!SHARE_ROUTE_RE.test(clean)) return null;
  const last = clean.slice(clean.lastIndexOf("/") + 1);
  if (!last || last === "." || last === "..") return null;
  try {
    const dec = decodeURIComponent(last);
    if (!dec || dec === "." || dec === ".." || dec.includes("/") || dec.includes("\\") || dec.includes("\0")) return null;
  } catch {
    return null;
  }
  return clean;
}

export function parseFileUrl(raw: string): string | null {
  const t = raw.trim();
  if (!/^file:\/\//i.test(t)) return null;
  let rest = t.slice(7);
  if (rest.startsWith("localhost/")) rest = rest.slice("localhost".length);
  let anchor = "";
  const hash = rest.indexOf("#");
  if (hash >= 0) {
    const frag = rest.slice(hash + 1);
    rest = rest.slice(0, hash);
    if (/^L\d{1,6}(?:-L?\d{1,6})?$/.test(frag)) anchor = `#${frag}`;
  }
  const q = rest.indexOf("?");
  if (q >= 0) rest = rest.slice(0, q);
  let decoded = rest;
  try { decoded = decodeURIComponent(rest); } catch { /* keep literal on invalid escape */ }
  if (/^\/[A-Za-z]:\//.test(decoded)) decoded = decoded.slice(1);
  if (!decoded || decoded.includes("\0")) return null;
  if (!(decoded.startsWith("/") || decoded.startsWith("~/") || /^[A-Za-z]:\//.test(decoded))) return null;
  return decoded + anchor;
}

export function isAbsoluteOrSelfRootedPath(raw: string): boolean {
  const t = raw.trim();
  if (!t) return false;
  if (parseShareRoute(t) !== null || parseFileUrl(t) !== null) return true;
  if (t.startsWith("backplane://")) return true;
  if ((t.startsWith("/") && !t.startsWith("//")) || t.startsWith("~/")) return true;
  return /^[A-Za-z]:[/\\]/.test(t) || t.startsWith("\\\\");
}

/** `spaces`: the link stood in `<…>`, where a space belongs to the name. */
export function isHubPath(raw: string, spaces = false): boolean {
  const t = spaces ? raw.trim().replace(/ /g, "_") : raw.trim();
  if (!t || t.includes("://")) return false;
  if (parseShareRoute(t) !== null) return true;
  if ((t.startsWith("/") && !t.startsWith("//")) || t.startsWith("~/") || t.startsWith("./") || t.startsWith("../")) {
    return !t.includes("\0") && !/\s/.test(t);
  }
  return /^[\p{L}\p{M}\p{N}_@+%-][\p{L}\p{M}\p{N}_.@+%-]*(?:\/[\p{L}\p{M}\p{N}_.@+%-]+)+(?::\d{1,6}){0,2}(?:#L\d{1,6}(?:-L?\d{1,6})?)?$/u.test(t)
    || /^[\p{L}\p{M}\p{N}_@+%-][\p{L}\p{M}\p{N}_.@+%-]*\.(?:md|markdown|txt|pdf|json|yaml|yml|toml|rs|ts|tsx|js|jsx|py|c|h|cc|cpp|hpp|swift|kt|java|go|sh|css|html|xml|csv|svg|png|jpg|jpeg|webp|kicad_pcb|kicad_sch|kicad_pro|kicad_dru|kicad_sym|kicad_mod|pcbdoc|schdoc|prjpcb|step|stp|sc|solidcraft|iges|igs|stl|3mf|obj|glb|gbr|gbrjob|drl|xln)(?::\d{1,6}){0,2}(?:#L\d{1,6}(?:-L?\d{1,6})?)?$/iu.test(t);
}

function normalizeLinkDest(raw: string): string {
  const t = raw.trim();
  if (t.startsWith("<") && t.indexOf(">", 1) > 0) {
    return t.slice(1, t.indexOf(">", 1)).trim();
  }
  const sp = t.search(/\s/);
  return (sp >= 0 ? t.slice(0, sp) : t).replace(/^<|>$/g, "");
}

function normalizeHubTarget(dest: string): string {
  const fileP = parseFileUrl(dest);
  if (fileP) return fileP;
  if (dest.startsWith("backplane://")) return dest;
  let rest = dest;
  let anchor = "";
  const hash = rest.indexOf("#");
  if (hash >= 0) {
    const frag = rest.slice(hash + 1);
    rest = rest.slice(0, hash);
    if (/^L\d{1,6}(?:-L?\d{1,6})?$/.test(frag)) anchor = `#${frag}`;
  }
  const q = rest.indexOf("?");
  if (q >= 0) rest = rest.slice(0, q);
  try { rest = decodeURIComponent(rest); } catch { /* keep literal */ }
  return rest + anchor;
}

function extractLineAnchor(raw: string): string {
  const hashMatch = /#L\d{1,6}(?:-L?\d{1,6})?$/.exec(raw.trim());
  if (hashMatch) return hashMatch[0];
  const noFrag = raw.trim().split("#")[0];
  const colonMatch = /(?::\d{1,6}){1,2}$/.exec(noFrag);
  return colonMatch ? colonMatch[0] : "";
}

function withLineAnchor(base: string, original: string): string {
  const anchor = extractLineAnchor(original);
  if (!anchor || extractLineAnchor(base)) return base;
  return `${base}${anchor}`;
}

function barePath(raw: string): string {
  const s = (parseFileUrl(raw) ?? raw.trim()).split("#")[0].split("?")[0];
  return s.replace(/(?::\d{1,6}){1,2}$/, "");
}

function matchFileLink(target: string, files?: MarkdownFileLink[]): MarkdownFileLink | undefined {
  if (!files || files.length === 0) return undefined;
  const want = barePath(target);
  if (!want) return undefined;
  return files.find((f) => barePath(f.path) === want || (f.absPath ? barePath(f.absPath) === want : false));
}

function appendPlainWithPaths(parent: HTMLElement, text: string, opts?: RenderMarkdownOptions): void {
  appendAddresses(parent, text, (to, part) => appendPaths(to as HTMLElement, part, opts));
}

function appendPaths(parent: HTMLElement, text: string, opts?: RenderMarkdownOptions): void {
  const pathRe = /(^|[\s(\["'<])((?:backplane:\/\/[a-z]+[/?][^\s<>)"']+|file:\/\/\/?[^\s<>)"']+|\/s\/[0-9a-fA-F]{48}\/(?:[A-Za-z0-9._~-]|%[0-9a-fA-F]{2})+(?:[?#][^\s<>)"']*)?|(?:\.\.?\/|~\/|\/(?=[A-Za-z0-9._-]))[A-Za-z0-9._~+/-]+|[A-Za-z_][A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)+\.[A-Za-z][A-Za-z0-9]{0,9}|(?:[A-Za-z0-9._-]+~)?[tr]\d{10,}-\d+(?=$|[\s.,;:!?)\]"'>])))/g;
  let last = 0;
  let m: RegExpExecArray | null;
  while ((m = pathRe.exec(text)) !== null) {
    const lead = m[1] ?? "";
    const raw = m[2] ?? "";
    const start = m.index + lead.length;
    if (start > last) {
      parent.appendChild(document.createTextNode(text.slice(last, start)));
    }
    if (lead === "<" && text[start + raw.length] === ">" && /^\/[A-Za-z][A-Za-z0-9-]*$/.test(raw)) {
      // the end of a tag (`</details>`), not a file at the top of the disk
      parent.appendChild(document.createTextNode(raw));
      last = start + raw.length;
      continue;
    }
    let path = raw;
    while (path.length > 0 && /[.,;:!?)\]]/.test(path[path.length - 1])) {
      path = path.slice(0, -1);
    }
    const bpRef = parseBackplaneId(path) ?? (pillKind(path) ? path : null);
    if (bpRef) {
      parent.appendChild(linkPill(bpRef, "", opts?.links, opts?.onOpenLink, opts?.linkMachine));
      if (path.length < raw.length) {
        parent.appendChild(document.createTextNode(raw.slice(path.length)));
      }
      last = start + raw.length;
      continue;
    }
    const share = parseShareRoute(path);
    if (share) {
      const a = document.createElement("a");
      a.className = "bp-md-link bp-md-share";
      a.href = share;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      a.setAttribute("data-bp-share", share);
      a.textContent = path;
      if (opts?.onOpenLink) {
        a.addEventListener("click", (e) => {
          e.preventDefault();
          opts.onOpenLink?.(share);
        });
      }
      parent.appendChild(a);
      if (path.length < raw.length) {
        parent.appendChild(document.createTextNode(raw.slice(path.length)));
      }
      last = start + raw.length;
      continue;
    }
    const fileUrlTarget = parseFileUrl(path);
    if (!path || !/[A-Za-z0-9]/.test(path) || (path.includes("://") && !fileUrlTarget && !path.startsWith("backplane://file/"))) {
      parent.appendChild(document.createTextNode(raw));
      last = start + raw.length;
      continue;
    }
    const resolvedInput = fileUrlTarget ?? path;
    const matched = matchFileLink(resolvedInput, opts?.files);
    if (opts?.allowRelativePaths === false && !isAbsoluteOrSelfRootedPath(resolvedInput) && !matched?.absPath) {
      parent.appendChild(document.createTextNode(raw));
      last = start + raw.length;
      continue;
    }
    const wrap = document.createElement("span");
    wrap.className = "bp-path-wrap";
    const span = document.createElement("span");
    span.className = "bp-md-path";
    span.textContent = path;
    span.setAttribute("data-bp-link", resolvedInput);
    if (matched?.project) span.setAttribute("data-bp-project", matched.project);
    if (opts?.onOpenLink) {
      span.addEventListener("click", () => {
        if (typeof window !== "undefined" && window.getSelection()?.toString()) return;
        const resolved = matched?.absPath ? withLineAnchor(matched.absPath, resolvedInput) : resolvedInput;
        opts.onOpenLink?.(resolved, matched?.project);
      });
    }
    const btn = makeInlineCopyButton(wrap, path);
    wrap.append(span, btn);
    if (opts?.onEditor) wrap.append(editorButton(() => opts.onEditor?.(resolvedInput), true));
    parent.appendChild(wrap);
    if (path.length < raw.length) {
      parent.appendChild(document.createTextNode(raw.slice(path.length)));
    }
    last = start + raw.length;
  }
  if (last < text.length) {
    parent.appendChild(document.createTextNode(text.slice(last)));
  }
}

function safeUrl(raw: string): string | null {
  try {
    const u = new URL(raw, window.location.origin);
    if (u.protocol === "https:" || u.protocol === "http:") return u.href;
  } catch {
    // ignore invalid URLs
  }
  return null;
}

function appendStyledText(parent: HTMLElement, text: string, opts?: RenderMarkdownOptions, inLink = false): void {
  const re = /(\*\*(?!\s)[^*\n]+?(?<!\s)\*\*|(?<![A-Za-z0-9_])__(?!\s)[^_\n]+?(?<!\s)__(?![A-Za-z0-9_])|~~(?!\s)[^~\n]+?(?<!\s)~~|\*(?!\s)[^*\n]+?(?<!\s)\*|(?<![A-Za-z0-9_])_(?!\s)[^_\n]+?(?<!\s)_(?![A-Za-z0-9_]))/g;
  let last = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    if (m.index > last) {
      const pre = text.slice(last, m.index);
      if (inLink) parent.appendChild(document.createTextNode(pre));
      else appendPlainWithPaths(parent, pre, opts);
    }
    const tok = m[0];
    if (tok.startsWith("__") && tok.endsWith("__") && /^[A-Za-z0-9]+$/.test(tok.slice(2, -2))) {
      if (inLink) parent.appendChild(document.createTextNode(tok));
      else appendPlainWithPaths(parent, tok, opts);
    } else if ((tok.startsWith("**") && tok.endsWith("**")) || (tok.startsWith("__") && tok.endsWith("__"))) {
      const strong = document.createElement("strong");
      appendInline(strong, tok.slice(2, -2), opts, inLink);
      parent.appendChild(strong);
    } else if (tok.startsWith("~~") && tok.endsWith("~~")) {
      const del = document.createElement("del");
      appendInline(del, tok.slice(2, -2), opts, inLink);
      parent.appendChild(del);
    } else {
      const em = document.createElement("em");
      appendInline(em, tok.slice(1, -1), opts, inLink);
      parent.appendChild(em);
    }
    last = re.lastIndex;
  }
  if (last < text.length) {
    const tail = text.slice(last);
    if (inLink) parent.appendChild(document.createTextNode(tail));
    else appendPlainWithPaths(parent, tail, opts);
  }
}

function matchBracketLink(text: string, idx: number): { isImg: boolean; label: string; rawDest: string; end: number } | null {
  const isImg = text[idx] === "!";
  const st = isImg ? idx + 1 : idx;
  if (text[st] !== "[") return null;
  let d = 0;
  let j = st;
  let close = -1;
  while (j < text.length) {
    if (text[j] === "\\") { j += 2; continue; }
    if (text[j] === "[") d++;
    else if (text[j] === "]") { d--; if (d === 0) { close = j; break; } }
    j++;
  }
  if (close < 0 || close + 1 >= text.length || text[close + 1] !== "(") return null;
  let pd = 0;
  let k = close + 1;
  // in `<…>` a bracket belongs to the name
  const angle = /^\(\s*<[^<>\n]*>(?=\s*[)"'])/.exec(text.slice(k));
  if (angle) { pd = 1; k += angle[0].length; }
  let end = -1;
  while (k < text.length) {
    if (text[k] === "\\") { k += 2; continue; }
    if (text[k] === "(") pd++;
    else if (text[k] === ")") { pd--; if (pd === 0) { end = k; break; } }
    k++;
  }
  if (end < 0) return null;
  return {
    isImg,
    label: text.slice(st + 1, close),
    rawDest: text.slice(close + 2, end),
    end: end + 1,
  };
}

/** Where the `**` that closes a bold run opened just before `start` stands: past code spans, on the same line, after a word. -1: none. */
function strongEnd(text: string, start: number): number {
  let j = start;
  while (j < text.length) {
    const ch = text[j];
    if (ch === "\n") return -1;
    if (ch === "\\") { j += 2; continue; }
    if (ch === "`") { const e = text.indexOf("`", j + 1); if (e < 0) return -1; j = e + 1; continue; }
    if (ch === "*" && text[j + 1] === "*" && j > start && !/\s/.test(text[j - 1])) return text[j + 2] === "*" ? j + 1 : j;
    j++;
  }
  return -1;
}

/** Paths in a document are relative to the note, or to the project for /path. */
function documentPath(path: string, src: string): string | null {
  let rel: string;
  try { rel = decodeURIComponent(src.split(/[?#]/)[0]); } catch { return null; }
  if (!rel || /^(?:[a-z][a-z\d+.-]*:|\/\/|~\/)|[\\\0-\x1f]/i.test(rel)) return null;
  const parts = rel.startsWith("/") ? [] : path.split("/").slice(0, -1);
  for (const part of rel.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") { if (!parts.length) return null; parts.pop(); }
    else parts.push(part);
  }
  return parts.join("/") || null;
}

function documentImage(doc: RenderMarkdownOptions["document"], src: string): string | null {
  if (!doc) return null;
  if (/^https?:\/\//i.test(src)) {
    const url = safeUrl(src);
    return url && `/webimg?url=${encodeURIComponent(url)}`;
  }
  const path = documentPath(doc.path, src);
  return path && `/files/get?thread=${encodeURIComponent(doc.thread)}&path=${encodeURIComponent(path)}&inline=1`;
}

// Recognise only an image, optionally wrapped in a link. Never parse arbitrary
// markup into a DOM (even an inert document could fetch the original src).
function attributes(tag: string): Map<string, string> {
  const attrs = new Map<string, string>();
  for (const m of tag.matchAll(/\s+([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>]+))/g)) {
    const value = m[2] ?? m[3] ?? m[4];
    attrs.set(m[1].toLowerCase(), value.replace(/&(?:amp|quot|lt|gt|#39);/g, s =>
      ({ "&amp;": "&", "&quot;": '"', "&lt;": "<", "&gt;": ">", "&#39;": "'" }[s] ?? s)));
  }
  return attrs;
}

function htmlPicture(text: string, start: number, inLink: boolean) {
  const match = /(?:(<a\s[^<>]*>)\s*)?(<img\s(?:[^<>"']|"[^"]*"|'[^']*')*>)/iy;
  match.lastIndex = start;
  const m = match.exec(text);
  if (!m) return null;
  if (m[1]) {
    const close = /^\s*<\/a\s*>/i.exec(text.slice(match.lastIndex));
    if (!close || inLink) return null;
    return { isImg: false, label: m[2], rawDest: attributes(m[1]).get("href") ?? "", end: match.lastIndex + close[0].length };
  }
  const attrs = attributes(m[2]);
  return { isImg: true, label: attrs.get("alt") ?? "", rawDest: attrs.get("src") ?? "", attrs, end: match.lastIndex };
}

function imageDimensions(img: HTMLImageElement, attrs: Map<string, string>): void {
  for (const name of ["width", "height"]) {
    const m = /^(\d+(?:\.\d+)?)(%|px)?$/i.exec(attrs.get(name)?.trim() ?? "");
    if (!m || !(Number(m[1]) > 0)) continue;
    const percent = m[2] === "%";
    img.setAttribute(name, String(Math.min(Number(m[1]), percent ? 100 : 4000)) + (percent ? "%" : ""));
  }
  // The attributes reserve the requested ratio until load. Once known, fit
  // the intrinsic ratio inside both limits, including a height-only request.
  const height = img.getAttribute("height");
  if (height) img.addEventListener("load", () => {
    if (!img.naturalHeight) return;
    const cap = parseFloat(height) * img.naturalWidth / img.naturalHeight + (height.endsWith("%") ? "%" : "px");
    const width = img.getAttribute("width");
    img.style.width = width ? `min(${width}${width.endsWith("%") ? "" : "px"}, ${cap})` : cap;
  });
}

function appendInline(parent: HTMLElement, text: string, opts?: RenderMarkdownOptions, inLink = false): void {
  let last = 0;
  let i = 0;
  const flushPlain = (end: number) => {
    if (end > last) appendStyledText(parent, text.slice(last, end), opts, inLink);
  };
  while (i < text.length) {
    const c = text[i];
    if (c === "\\") { i += 2; continue; }
    // a web address is read whole: a `_` or `*` in it is no emphasis
    if (c === "h" && !inLink && /^https?:\/\//.test(text.slice(i, i + 8)) && !/[A-Za-z0-9]/.test(text[i - 1] ?? "")) {
      const word = trimAddress(/^[^\s<>"'`\0]+/.exec(text.slice(i))![0]);
      flushPlain(i);
      appendAddresses(parent, word, (to, part) => to.appendChild(document.createTextNode(part)));
      i += word.length;
      last = i;
      continue;
    }
    // a bold run with a code span or a link inside it (`**build (\`123\`)**`): the runs below would split it at the code span and leave both `**`
    // as text, so it is read whole here; a bold run of plain words stays with appendStyledText
    if (c === "*" && text[i + 1] === "*" && i + 2 < text.length && text[i + 2] !== "*" && !/\s/.test(text[i + 2])) {
      const e = strongEnd(text, i + 2);
      const inner = e > i + 2 ? text.slice(i + 2, e) : "";
      if (inner && (inner.includes("`") || inner.includes("](") || inner.includes("://"))) {
        flushPlain(i);
        const strong = document.createElement("strong");
        appendInline(strong, inner, opts, inLink);
        parent.appendChild(strong);
        i = e + 2;
        last = i;
        continue;
      }
    }
    if (c === "`") {
      const e = text.indexOf("`", i + 1);
      if (e > i) {
        flushPlain(i);
        const codeText = text.slice(i + 1, e);
        const wrap = document.createElement("span");
        wrap.className = "bp-code-wrap";
        const code = document.createElement("code");
        code.className = "bp-code-inline";
        code.textContent = codeText;
        const bpRef = !inLink
          ? (parseBackplaneId(codeText) ?? (/^backplane:\/\/[^\s<>"'`\0]+$/.test(codeText) ? codeText : null))
          : null;
        if (bpRef && pillKind(bpRef)) {
          parent.appendChild(linkPill(bpRef, "", opts?.links, opts?.onOpenLink, opts?.linkMachine));
          i = e + 1;
          last = i;
          continue;
        }
        if (bpRef) {
          const a = document.createElement("a");
          a.className = "bp-md-link bp-md-ref";
          a.href = "#";
          a.setAttribute("data-bp-link", bpRef);
          a.title = bpRef;
          a.addEventListener("click", (ev) => {
            ev.preventDefault();
            if (typeof window !== "undefined" && window.getSelection()?.toString()) return;
            opts?.onOpenLink?.(bpRef);
          });
          a.appendChild(code);
          const btn = makeInlineCopyButton(wrap, codeText);
          wrap.append(a, btn);
          parent.appendChild(wrap);
          i = e + 1;
          last = i;
          continue;
        }
        const webHref = !inLink && /^https?:\/\/[^\s<>"'`\0]+$/i.test(codeText) ? safeUrl(codeText) : null;
        if (webHref) {
          const a = document.createElement("a");
          a.className = "bp-md-link";
          a.href = webHref;
          a.target = "_blank";
          a.rel = "noopener noreferrer";
          a.title = codeText;
          a.appendChild(code);
          const btn = makeInlineCopyButton(wrap, codeText);
          wrap.append(a, btn);
          parent.appendChild(wrap);
          i = e + 1;
          last = i;
          continue;
        }
        // as the hub says (md/copy.rs): only a command, path, address, hash or id gets a copy button; a name or a snippet is just code
        const kind = inlineKind(codeText);
        if (!kind) {
          code.classList.add("bp-code-plain");
          wrap.append(code);
          parent.appendChild(wrap);
          i = e + 1;
          last = i;
          continue;
        }
        const btn = makeInlineCopyButton(wrap, codeText);
        let clickTimer: ReturnType<typeof setTimeout> | undefined;
        const clearTimer = typeof window !== "undefined" ? window.clearTimeout.bind(window) : clearTimeout;
        const setTimer = typeof window !== "undefined" ? window.setTimeout.bind(window) : setTimeout;
        code.addEventListener("dblclick", () => {
          if (clickTimer !== undefined) {
            clearTimer(clickTimer);
            clickTimer = undefined;
          }
        });
        code.addEventListener("click", (ev) => {
          if (ev.detail && ev.detail !== 1) return;
          if (typeof window !== "undefined" && window.getSelection()?.toString()) return;
          if (clickTimer !== undefined) clearTimer(clickTimer);
          clickTimer = setTimer(() => {
            clickTimer = undefined;
            if (typeof window !== "undefined" && window.getSelection()?.toString()) return;
            triggerInlineCopy(wrap, btn, codeText);
          }, 220);
        });
        wrap.append(code, btn);
        if (kind === "cmd") {
          wrap.classList.add("bp-code-cmd");
          wrap.append(makeRunButton(codeText, opts, false));
        }
        parent.appendChild(wrap);
        i = e + 1;
        last = i;
        continue;
      }
    }
    if (c === "<" || (c === "!" && text[i + 1] === "[") || (!inLink && c === "[")) {
      const html = c === "<" ? htmlPicture(text, i, inLink) : null;
      const m = c === "<" ? html : matchBracketLink(text, i);
      if (m) {
        flushPlain(i);
        if (m.isImg) {
          const src = html ? html.rawDest.trim() : normalizeLinkDest(m.rawDest);
          const shareSrc = parseShareRoute(src);
          const blobSrc = /^\/blob\/[A-Za-z0-9._-]+$/.test(src) && !src.includes("..") ? src : null;
          const imgSrc = shareSrc ?? blobSrc ?? documentImage(opts?.document, src);
          if (imgSrc) {
            const img = document.createElement("img");
            img.className = shareSrc ? "bp-md-img bp-md-img-share" : "bp-md-img";
            img.alt = m.label || src;
            img.loading = "lazy";
            img.decoding = "async";
            if (html?.attrs) imageDimensions(img, html.attrs);
            img.addEventListener("error", () => img.replaceWith(document.createTextNode(img.alt)));
            img.src = imgSrc;
            if (shareSrc && !inLink) {
              img.setAttribute("data-bp-share", shareSrc);
              if (opts?.onOpenLink) {
                img.addEventListener("click", (e) => {
                  e.preventDefault();
                  opts.onOpenLink?.(shareSrc);
                });
              }
            }
            parent.appendChild(img);
          } else if (!opts?.document && opts?.onOpenLink && !inLink && (parseFileUrl(src) ?? (isAbsoluteOrSelfRootedPath(src) && !/^(?:\/(?:s|blob)\/|backplane:)/.test(src) ? src : null))) {
            // the picture itself is drawn under the message (`images`), or its card while it is made; here its words open it
            const target = parseFileUrl(src) ?? src;
            const a = document.createElement("a");
            a.className = "bp-md-link bp-md-file";
            a.href = "#";
            a.title = target;
            a.setAttribute("data-bp-link", target);
            a.textContent = m.label.replace(/^pending(?::\s*|$)/i, "") || fileName(target);
            a.addEventListener("click", (ev) => { ev.preventDefault(); opts.onOpenLink?.(target); });
            parent.appendChild(a);
          } else {
            const span = document.createElement("code");
            span.className = "bp-code-inline";
            span.textContent = m.label && src ? `${m.label} (${src})` : m.label || src;
            parent.appendChild(span);
          }
        } else {
          const dest = html ? html.rawDest.trim() : normalizeLinkDest(m.rawDest);
          const isHttp = /^https?:\/\//i.test(dest);
          const httpHref = isHttp ? safeUrl(dest) : null;
          const shareRoute = parseShareRoute(dest);
          const fileUrl = parseFileUrl(dest);
          const isBp = dest.startsWith("backplane://");
          const local = opts?.document && !isHttp && !shareRoute && !fileUrl && !isBp ? documentPath(opts.document.path, dest) : null;
          const hubPath = !isHttp && !shareRoute && (fileUrl !== null || isBp || (opts?.document ? !!local : isHubPath(dest, !html && m.rawDest.trim().startsWith("<"))));
          const outside = httpHref ?? (MAILTO_RE.test(dest) ? dest : null);
          if (outside) {
            appendInline(outsideLink(parent, outside, ""), m.label, opts, true);
          } else if (shareRoute) {
            const a = document.createElement("a");
            a.className = "bp-md-link bp-md-share";
            a.href = shareRoute;
            a.target = "_blank";
            a.rel = "noopener noreferrer";
            a.setAttribute("data-bp-share", shareRoute);
            if (opts?.onOpenLink) {
              a.addEventListener("click", (ev) => {
                ev.preventDefault();
                opts.onOpenLink?.(shareRoute);
              });
            }
            appendInline(a, m.label || shareRoute, opts, true);
            parent.appendChild(a);
          } else if (isBp && pillKind(dest)) {
            parent.appendChild(linkPill(dest, m.label, opts?.links, opts?.onOpenLink, opts?.linkMachine));
          } else if (hubPath) {
            const target = local ? withLineAnchor(local, dest) : fileUrl ?? normalizeHubTarget(dest);
            const matched = matchFileLink(target, opts?.files);
            if (opts?.allowRelativePaths === false && !isAbsoluteOrSelfRootedPath(dest) && !matched?.absPath) {
              appendInline(parent, m.label || m.rawDest, opts, true);
            } else {
              const a = document.createElement("a");
              a.className = "bp-md-link bp-md-file";
              a.href = "#";
              a.setAttribute("data-bp-link", target);
              a.title = target;
              if (matched?.project) a.setAttribute("data-bp-project", matched.project);
              a.addEventListener("click", (ev) => {
                ev.preventDefault();
                const resolved = matched?.absPath ? withLineAnchor(matched.absPath, target) : target;
                opts?.onOpenLink?.(resolved, matched?.project);
              });
              appendInline(a, m.label || target, opts, true);
              parent.appendChild(a);
              if (opts?.onEditor) parent.appendChild(editorButton(() => opts.onEditor?.(target), true));
            }
          } else if (html) {
            appendInline(parent, m.label, opts, true);
          } else {
            const code = document.createElement("code");
            code.className = "bp-code-inline";
            code.textContent = m.label || m.rawDest;
            parent.appendChild(code);
          }
        }
        i = m.end;
        last = i;
        continue;
      }
    }
    i++;
  }
  flushPlain(text.length);
}

function splitTableRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|")) s = s.slice(0, -1);
  return s.split("|").map((c) => c.trim());
}

function parseTableAlign(line: string): Array<"left" | "center" | "right" | ""> | null {
  const cells = splitTableRow(line);
  if (cells.length === 0) return null;
  const aligns: Array<"left" | "center" | "right" | ""> = [];
  for (const c of cells) {
    if (!/^:?-{3,}:?$/.test(c)) return null;
    if (c.startsWith(":") && c.endsWith(":")) aligns.push("center");
    else if (c.endsWith(":")) aligns.push("right");
    else if (c.startsWith(":")) aligns.push("left");
    else aligns.push("");
  }
  return aligns;
}

const P_OPEN = /^\s*<p[\s>]/i;
const LIST_ITEM_RE = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
const HR_RE = /^\s{0,3}([-*_])(?:\s*\1){2,}\s*$/;

function isBlockStarter(lines: string[], idx: number): boolean {
  const line = lines[idx];
  const t0 = line.trimStart();
  if (!line.trim()) return true;
  if (t0.startsWith("```")) return true;
  if (/^#{1,6}\s+/.test(line)) return true;
  if (HR_RE.test(line)) return true;
  if (line.startsWith("> ") || line === ">") return true;
  if (LIST_ITEM_RE.test(line) || P_OPEN.test(line)) return true;
  if (line.includes("|") && idx + 1 < lines.length && parseTableAlign(lines[idx + 1]) !== null) return true;
  return false;
}

function parseList(lines: string[], start: number, minIndent: number, opts?: RenderMarkdownOptions): [HTMLUListElement | HTMLOListElement, number] {
  const first = LIST_ITEM_RE.exec(lines[start])!;
  const ordered = /\d/.test(first[2]);
  const list = document.createElement(ordered ? "ol" : "ul");
  list.className = "bp-md-list";
  let i = start;

  while (i < lines.length) {
    const m = LIST_ITEM_RE.exec(lines[i]);
    if (!m) break;
    const indent = m[1].length;
    if (indent < minIndent) break;
    if (indent > minIndent) {
      const [sub, next] = parseList(lines, i, indent, opts);
      const lastLi = list.lastElementChild;
      if (lastLi) lastLi.appendChild(sub);
      else list.appendChild(sub);
      i = next;
      continue;
    }
    const isOrd = /\d/.test(m[2]);
    if (isOrd !== ordered) break;

    const li = document.createElement("li");
    const task = /^\[( |x|X)\]\s+(.*)$/.exec(m[3]);
    if (task) {
      li.className = "bp-md-task";
      const box = document.createElement("span");
      box.className = "bp-md-check" + (task[1].toLowerCase() === "x" ? " checked" : "");
      box.textContent = task[1].toLowerCase() === "x" ? "✓" : " ";
      li.appendChild(box);
      appendInline(li, task[2], opts);
    } else {
      appendInline(li, m[3], opts);
    }
    list.appendChild(li);
    i++;
  }
  return [list, i];
}

export function renderMarkdown(
  src: string,
  opts?: RenderMarkdownOptions,
  depth = 0,
): DocumentFragment {
  const frag = document.createDocumentFragment();
  const lines = src.replace(/\r\n/g, "\n").split("\n");
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Fenced code block
    if (line.trimStart().startsWith("```")) {
      const lang = line.trimStart().slice(3).trim();
      const buf: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trimStart().startsWith("```")) {
        buf.push(lines[i]);
        i++;
      }
      if (i < lines.length) i++;
      const codeText = buf.join("\n");

      const wrap = document.createElement("div");
      wrap.className = "bp-code-block";

      const head = document.createElement("div");
      head.className = "bp-code-head";
      const langEl = document.createElement("span");
      langEl.className = "bp-code-lang";
      langEl.textContent = lang || "code";
      const copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "bp-btn-ghost bp-code-copy";
      copyBtn.setAttribute("data-bp-no-copy", "1");
      const copyLabel = t("common.copy", "Copy");
      copyBtn.textContent = copyLabel;
      copyBtn.addEventListener("click", () => {
        navigator.clipboard?.writeText(exactCopyText(codeText)).then(() => {
          copyBtn.textContent = "✓";
          window.setTimeout(() => { copyBtn.textContent = copyLabel; }, 1200);
        }).catch(() => {});
      });
      if (blockIsCommand(codeText, lang.split(/[\s,{]/)[0] ?? "")) head.append(langEl, makeRunButton(exactCopyText(codeText), opts, true), copyBtn);
      else head.append(langEl, copyBtn);

      const pre = document.createElement("pre");
      const code = document.createElement("code");
      code.textContent = codeText;
      pre.appendChild(code);

      wrap.append(head, pre);
      frag.appendChild(wrap);
      continue;
    }

    // Blank line
    if (!line.trim()) {
      i++;
      continue;
    }

    // Horizontal rule
    if (HR_RE.test(line)) {
      const hr = document.createElement("hr");
      hr.className = "bp-md-hr";
      frag.appendChild(hr);
      i++;
      continue;
    }

    // Heading
    const hm = /^(#{1,6})\s+(.+)$/.exec(line);
    if (hm) {
      const lvl = Math.min(6, hm[1].length + 1);
      const h = document.createElement(`h${lvl}`);
      h.className = `bp-md-h bp-md-h${hm[1].length}`;
      appendInline(h, hm[2], opts);
      frag.appendChild(h);
      i++;
      continue;
    }

    // Table
    if (line.includes("|") && i + 1 < lines.length) {
      const aligns = parseTableAlign(lines[i + 1]);
      if (aligns !== null) {
        const wrap = document.createElement("div");
        wrap.className = "bp-md-table-wrap";
        const table = document.createElement("table");
        table.className = "bp-md-table";
        const thead = document.createElement("thead");
        const htr = document.createElement("tr");
        const headers = splitTableRow(line);
        for (let c = 0; c < aligns.length; c++) {
          const th = document.createElement("th");
          if (aligns[c]) th.style.textAlign = aligns[c];
          appendInline(th, headers[c] ?? "", opts);
          htr.appendChild(th);
        }
        thead.appendChild(htr);
        table.appendChild(thead);

        const tbody = document.createElement("tbody");
        i += 2;
        while (i < lines.length && lines[i].trim() !== "" && lines[i].includes("|")) {
          const cells = splitTableRow(lines[i]);
          const tr = document.createElement("tr");
          for (let c = 0; c < aligns.length; c++) {
            const td = document.createElement("td");
            if (aligns[c]) td.style.textAlign = aligns[c];
            appendInline(td, cells[c] ?? "", opts);
            tr.appendChild(td);
          }
          tbody.appendChild(tr);
          i++;
        }
        table.appendChild(tbody);
        wrap.appendChild(table);
        frag.appendChild(wrap);
        continue;
      }
    }

    // Blockquote
    if (line.startsWith("> ") || line === ">") {
      const bq = document.createElement("blockquote");
      bq.className = "bp-md-quote";
      const qLines: string[] = [];
      while (i < lines.length && (lines[i].startsWith("> ") || lines[i] === ">")) {
        qLines.push(lines[i] === ">" ? "" : lines[i].slice(2));
        i++;
      }
      if (depth >= 12) {
        appendInline(bq, qLines.join("\n"), opts);
      } else {
        bq.appendChild(renderMarkdown(qLines.join("\n"), opts, depth + 1));
      }
      frag.appendChild(bq);
      continue;
    }

    // List (ordered, unordered, nested, or task)
    const lm = LIST_ITEM_RE.exec(line);
    if (lm) {
      const [listEl, next] = parseList(lines, i, lm[1].length, opts);
      frag.appendChild(listEl);
      i = next;
      continue;
    }

    // HTML picture rows use whitespace between badges, not Markdown hard breaks.
    if (P_OPEN.test(line)) {
      let end = i;
      while (end + 1 < lines.length && !/<\/p>\s*$/i.test(lines[end])
        && lines[end + 1].trim() && !P_OPEN.test(lines[end + 1])) end++;
      const row = /^(<p(?:\s[^<>]*)?>)([\s\S]*)<\/p>$/i.exec(lines.slice(i, end + 1).join(" ").trim());
      if (row && /<img\s/i.test(row[2])) {
        const p = document.createElement("p");
        p.className = "bp-md-p";
        const align = attributes(row[1]).get("align")?.toLowerCase();
        if (align && ["left", "center", "right"].includes(align)) p.setAttribute("align", align);
        appendInline(p, row[2].trim(), opts);
        frag.appendChild(p);
        i = end + 1;
        continue;
      }
    }

    // Paragraph (join consecutive non-special lines)
    const pLines: string[] = [];
    while (i < lines.length && !isBlockStarter(lines, i)) {
      pLines.push(lines[i]);
      i++;
    }
    if (pLines.length === 0) {
      // Defensive: advance on unconsumed line
      pLines.push(lines[i++]);
    }
    const p = document.createElement("p");
    p.className = "bp-md-p";
    for (let j = 0; j < pLines.length; j++) {
      if (j > 0) p.appendChild(document.createElement("br"));
      appendInline(p, pLines[j], opts);
    }
    frag.appendChild(p);
  }

  return frag;
}
