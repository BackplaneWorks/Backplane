import { pillTokens } from "./skill-pills";

/** What a reference word of a message or a draft points at (the hub's `refs`; docs/PHONE-DATA.md, Pills). */
export interface MessageRef {
  /** The word as written, with its sigil. */
  word: string;
  /** `bot`, `thread`, `project`, `room`, `model`, `machine` or `skill`. */
  kind: string;
  /** What opens: a thread's, a project's, a bot's or a room's id; none for a model, a machine and a skill. */
  id?: string;
  label: string;
  /** What the hub says of it: a summary, a thread's project, a project's folder, a skill's description. */
  desc?: string;
  /** A skill ref: its full name, how it stands in the thread (`ok` | `file` | `missing`), its SKILL.md. */
  name?: string;
  note?: string;
  state?: string;
  path?: string;
}

export type UserSegment =
  | { kind: "text"; text: string }
  | { kind: "pill"; word: string; ref: MessageRef };

const PILL_KINDS = new Set(["bot", "thread", "project", "room", "model", "machine", "skill"]);

/**
 * A user message cut into plain text and a pill for each of its reference words: every occurrence of a word the hub gave
 * a ref for, of any sigil (`pillTokens` cuts them, as the hub and the other clients do). The segments' text and words
 * concatenate to `text`.
 */
export function splitUserRefs(text: string, refs?: MessageRef[]): UserSegment[] {
  if (!text) return [];
  const byWord = new Map<string, MessageRef>();
  for (const r of refs ?? []) if (r.word && PILL_KINDS.has(r.kind) && !byWord.has(r.word)) byWord.set(r.word, r);
  if (byWord.size === 0) return [{ kind: "text", text }];
  const out: UserSegment[] = [];
  let at = 0;
  for (const t of pillTokens(text)) {
    const ref = byWord.get(t.word);
    if (!ref) continue;
    if (t.start > at) out.push({ kind: "text", text: text.slice(at, t.start) });
    out.push({ kind: "pill", word: t.word, ref });
    at = t.end;
  }
  if (at < text.length) out.push({ kind: "text", text: text.slice(at) });
  return out;
}
