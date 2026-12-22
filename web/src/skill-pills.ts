// Reference words drawn as pills, in a sent message and in the draft: `@bot`, `>thread`, `%project`, `#room`, `&model`,
// `~machine` and `$skill`. The text keeps its characters, so what is copied, sent and undone is the text as written; these
// functions only say which words are pills and how the caret treats one.
// The same rules are in the desktop client (native/gpui/src/screens/pills.rs), the hub (agents/skills.rs `mention_tokens`) and
// both phone apps; test/fixtures/skill_pills.json holds the cases all of them pass. Offsets are UTF-16 units here.

export interface PillToken {
  start: number;
  end: number;
  /** The word as written, with its `$`. */
  word: string;
}

/** Changing the order of machines and their projects/threads can change what an existing pill names. */
export function machineScope(tokens: PillToken[]): string {
  return tokens.some(t => t.word.startsWith("~")) ? tokens.map(t => t.word).filter(w => /^[~%>]/.test(w)).join(" ") : "";
}

export type PillRange = [number, number];

/** How a mentioned skill stands in its thread: loaded by the agent itself, read from its file, or no skill at all. */
export type SkillState = "ok" | "file" | "missing";

export interface SkillRef {
  word: string;
  kind: string;
  id?: string;
  label: string;
  name?: string;
  note?: string;
  state?: SkillState | string;
  desc?: string;
  path?: string;
}

function isSpace(ch: string): boolean {
  return ch === " " || ch === "\n" || ch === "\t" || ch === "\r" || /\s/.test(ch);
}

function isOpen(ch: string): boolean {
  return ch === "(" || ch === "[" || ch === "\"" || ch === "'" || ch === "`";
}

function isNameChar(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || ch === "-" || ch === "_" || ch === ":";
}

function isAsciiAlnum(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122);
}

function closes(text: string, at: number): boolean {
  if (at >= text.length) return true;
  const ch = text[at];
  if (isSpace(ch)) return true;
  if (ch === ".") return !(at + 1 < text.length && isAsciiAlnum(text[at + 1]));
  return ch === "," || ch === ";" || ch === "!" || ch === "?" || ch === ")" || ch === "]" || ch === "}" || ch === "\"" || ch === "'" || ch === "`";
}

/**
 * The `$name` words of `text`: a `$` at the start, after white space or after an opening bracket or quote, then letters,
 * digits, `-`, `_` and `:`, ended by the end, white space or closing punctuation (`$HOME/x` and `$a.md` are no words).
 */
export function skillTokens(text: string): PillToken[] {
  const out: PillToken[] = [];
  let i = 0;
  while (i < text.length) {
    if (text[i] !== "$" || !(i === 0 || isSpace(text[i - 1]) || isOpen(text[i - 1]))) {
      i += 1;
      continue;
    }
    let end = i + 1;
    while (end < text.length && isNameChar(text[end])) end += 1;
    if (end > i + 1 && closes(text, end)) out.push({ start: i, end, word: text.slice(i, end) });
    i = Math.max(end, i + 1);
  }
  return out;
}

function isRefSigil(ch: string): boolean {
  return ch === "@" || ch === ">" || ch === "%" || ch === "#" || ch === "&" || ch === "~";
}

function isRefTail(ch: string): boolean {
  return ch === "." || ch === "," || ch === ":" || ch === ";" || ch === "!" || ch === "?" || ch === ")" || ch === "\"" || ch === "'" || ch === "`";
}

/**
 * The other reference words of `text` (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`), as the hub cuts them
 * (session/mention.rs `sigil_words`): a run with no white space, its opening brackets and quotes off the front, its
 * punctuation (and a `]` no `[` opens) off the end, that starts with a sigil and has something after it.
 */
export function refTokens(text: string): PillToken[] {
  const out: PillToken[] = [];
  let i = 0;
  while (i < text.length) {
    if (isSpace(text[i]) || text[i] === "," || text[i] === ";") {
      i += 1;
      continue;
    }
    let stop = i;
    while (stop < text.length && !isSpace(text[stop]) && text[stop] !== "," && text[stop] !== ";") stop += 1;
    let start = i;
    while (start < stop && (isOpen(text[start]) || text[start] === "{")) start += 1;
    let end = stop;
    for (;;) {
      if (end > start && (isRefTail(text[end - 1]) || text[end - 1] === "}")) {
        end -= 1;
        continue;
      }
      if (end > start && text[end - 1] === "]") {
        let open = 0;
        let shut = 0;
        for (let k = start; k < end; k += 1) {
          if (text[k] === "[") open += 1;
          else if (text[k] === "]") shut += 1;
        }
        if (shut > open) {
          end -= 1;
          continue;
        }
      }
      break;
    }
    if (end - start > 1 && isRefSigil(text[start])) out.push({ start, end, word: text.slice(start, end) });
    i = stop;
  }
  return out;
}

/** Every reference word of `text`, in order: its `$skill` words and the words of the other sigils. */
export function pillTokens(text: string): PillToken[] {
  const refs = refTokens(text);
  if (text.indexOf("$") < 0) return refs;
  const skills = skillTokens(text);
  if (refs.length === 0) return skills;
  return [...skills, ...refs].sort((a, b) => a.start - b.start);
}

/**
 * The word being typed (its start), which stays plain text until the caret leaves it: `prev` is the one before this change.
 * A change that types inside a word (no white space, not the whole word at once) makes that word live; a deletion keeps the
 * live word live; anything else (a paste of a whole word, a pick, the caret going elsewhere) ends it.
 */
export function nextLive(prev: number | null, oldText: string, newText: string, caret: number): number | null {
  const tokens = pillTokens(newText);
  const holds = (t: PillToken | undefined): t is PillToken => !!t && caret > t.start && caret <= t.end;
  if (oldText === newText) {
    const t = prev === null ? undefined : tokens.find((x) => x.start === prev);
    return holds(t) ? t.start : null;
  }
  let p = 0;
  const max = Math.min(oldText.length, newText.length);
  while (p < max && oldText[p] === newText[p]) p += 1;
  let s = 0;
  while (s < max - p && oldText[oldText.length - 1 - s] === newText[newText.length - 1 - s]) s += 1;
  const ins = newText.slice(p, newText.length - s);
  if (ins.length === 0) {
    const t = prev === null ? undefined : tokens.find((x) => x.start === prev);
    return holds(t) ? t.start : null;
  }
  for (let k = 0; k < ins.length; k += 1) if (isSpace(ins[k])) return null;
  const t = tokens.find((x) => x.start <= p && p + ins.length <= x.end);
  if (!holds(t) || ins.length >= t.end - t.start) return null;
  return t.start;
}

/** The words drawn as pills: those the hub has a word about (`known`), but for the one being typed. */
export function pillRanges(text: string, known: (word: string) => boolean, live: number | null): PillRange[] {
  return pillTokens(text)
    .filter((t) => t.start !== live && known(t.word))
    .map((t) => [t.start, t.end] as PillRange);
}

function inside(pills: PillRange[], at: number): PillRange | undefined {
  return pills.find(([a, b]) => at > a && at < b);
}

/** A place inside a pill goes to its nearer edge (its end when as near). */
export function snapNearest(pills: PillRange[], at: number): number {
  const p = inside(pills, at);
  if (!p) return at;
  return at - p[0] < p[1] - at ? p[0] : p[1];
}

/** The caret moved from `prev` to `next`: one step into a pill from an edge crosses it, any other place inside goes to the nearer edge. */
export function snapCaret(pills: PillRange[], prev: number, next: number): number {
  const p = inside(pills, next);
  if (!p) return next;
  if (prev === p[1] && next === p[1] - 1) return p[0];
  if (prev === p[0] && next === p[0] + 1) return p[1];
  return snapNearest(pills, next);
}

/** A selection never ends inside a pill: each end goes outward to take the whole pill. */
export function snapSelection(pills: PillRange[], start: number, end: number): PillRange {
  if (start === end) {
    const at = snapNearest(pills, start);
    return [at, at];
  }
  const a = inside(pills, start);
  const b = inside(pills, end);
  return [a ? a[0] : start, b ? b[1] : end];
}

/** Backspace with the caret after a pill removes the pill. */
export function backspaceRange(pills: PillRange[], caret: number): PillRange | null {
  return pills.find(([, b]) => b === caret) ?? null;
}

/** Delete with the caret before a pill removes the pill. */
export function deleteRange(pills: PillRange[], caret: number): PillRange | null {
  return pills.find(([a]) => a === caret) ?? null;
}

/** Left (`dir` -1) or Right (1) from `caret`: across a pill in one step, else null (the key does what it does). */
export function stepOver(pills: PillRange[], caret: number, dir: number): number | null {
  if (dir < 0) {
    const p = pills.find(([, b]) => b === caret);
    return p ? p[0] : null;
  }
  const p = pills.find(([a]) => a === caret);
  return p ? p[1] : null;
}
