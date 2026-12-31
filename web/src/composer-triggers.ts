export interface TriggerMatch {
  sigil: string;
  query: string;
  start: number;
  end: number;
}

const SIGILS = new Set(["@", ">", "%", "#", "&", "~", "$"]);
const BOUNDARY_CHARS = new Set(["(", "[", "{", "\"", "'", "`", ",", ";"]);

function isWhitespace(ch: string): boolean {
  return ch === " " || ch === "\n" || ch === "\t" || ch === "\r" || ch === "\u3000" || /\s/.test(ch);
}

function isQueryChar(sigil: string, ch: string): boolean {
  if (/^[\p{L}\p{N}_-]$/u.test(ch)) return true;
  if (sigil === "~") return ch === ".";
  if (sigil === "&") return ch === "/" || ch === "." || ch === ":" || ch === "+" || ch === "[" || ch === "]";
  if (sigil === "$") return ch === ":";
  return false;
}

/**
 * Find the active composer trigger token ending at `caret`.
 * Supports multiple triggers in one draft (at end or mid-draft), bare sigils,
 * and triggers immediately after opening/list punctuation (`([{"'\`,;`).
 * Never triggers inside identifiers like `user@example.com` or `100%off`.
 */
export function findTriggerAtCaret(text: string, caret: number): TriggerMatch | null {
  const c = Math.max(0, Math.min(caret, text.length));
  const before = text.slice(0, c);

  let wordStart = before.length;
  while (wordStart > 0 && !isWhitespace(before[wordStart - 1])) {
    wordStart -= 1;
  }
  const word = before.slice(wordStart);
  if (!word) return null;

  let sigilOffset = -1;
  for (let i = 0; i < word.length; i += 1) {
    const ch = word[i];
    if (SIGILS.has(ch) && (i === 0 || BOUNDARY_CHARS.has(word[i - 1]))) {
      sigilOffset = i;
    }
  }
  if (sigilOffset < 0) return null;

  const sigil = word[sigilOffset];
  const query = word.slice(sigilOffset + 1);
  if (query.length > 64) return null;
  for (let i = 0; i < query.length; i += 1) {
    if (!isQueryChar(sigil, query[i])) return null;
  }

  return {
    sigil,
    query,
    start: wordStart + sigilOffset,
    end: c,
  };
}

function isCompletionStopChar(ch: string): boolean {
  return isWhitespace(ch) || ch === "," || ch === ";" || ch === ")" || ch === "]" || ch === "}" || ch === "\"" || ch === "'" || ch === "`";
}

/**
 * Replace the trigger token at `caret` (extending to the end of the token if `caret` is mid-word)
 * with `word` (plus a trailing space unless whitespace already follows), returning the updated draft text and caret offset.
 */
export function applyTriggerChoice(
  text: string,
  caret: number,
  word: string,
): { text: string; caret: number } {
  const match = findTriggerAtCaret(text, caret);
  if (!match) return { text, caret: Math.max(0, Math.min(caret, text.length)) };
  let end = match.end;
  while (end < text.length && !isCompletionStopChar(text[end])) {
    end += 1;
  }
  const prefix = text.slice(0, match.start);
  const suffix = text.slice(end);
  if (suffix.startsWith(" ")) {
    return { text: `${prefix}${word}${suffix}`, caret: match.start + word.length + 1 };
  }
  if (suffix.startsWith("\n") || suffix.startsWith("\t") || suffix.startsWith("\r")) {
    return { text: `${prefix}${word}${suffix}`, caret: match.start + word.length };
  }
  return { text: `${prefix}${word} ${suffix}`, caret: match.start + word.length + 1 };
}
