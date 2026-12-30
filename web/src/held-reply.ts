// An answer that is read again and again and hardly changes (the sidebar's sections): held as the hub wrote it, so that the next one can come as
// what changed in it (docs/PHONE-DATA.md, Byte patches). The phones' HeldReply (BytePatch.kt, BytePatch.swift) does the same.
import { applyPatch } from "./viewers/byte-patch";
import { fnv1a64Hex } from "./viewers/cbor";

/** An answer: its `result`, and that result's own text as the hub wrote it (null when the frame has another form). */
export interface Said { result: Record<string, unknown>; text: string | null }

/** The result's text in a reply's frame. */
export function resultText(frame: string, id: number): string | null {
  const head = `{"t":"reply","id":${id},"ok":true,"result":`;
  return frame.startsWith(head) && frame.endsWith("}") ? frame.slice(head.length, -1) : null;
}

export class HeldReply {
  private held: Uint8Array | null = null;

  /** `ask`: the request, with `have` (the name of the answer held, "" for none). A patch that does not fit is forgotten and the whole asked
   *  for, once. An older hub sends the whole each time. */
  async read(ask: (have: string) => Promise<Said>): Promise<Record<string, unknown>> {
    const base = this.held;
    const said = await ask(base ? fnv1a64Hex(base) : "");
    const { patch, hash } = said.result;
    if (!Array.isArray(patch)) return this.whole(said);
    const bytes = new TextEncoder();
    const now = base && applyPatch(base, patch.map((x) => typeof x === "string" ? bytes.encode(x) : x), String(hash));
    if (now) {
      const result = JSON.parse(new TextDecoder().decode(now)) as Record<string, unknown>;
      this.held = now;
      return result;
    }
    this.held = null;
    const again = await ask("");
    if (Array.isArray(again.result.patch)) throw new Error("a patch of nothing");
    return this.whole(again);
  }

  private whole(said: Said): Record<string, unknown> {
    this.held = said.text === null ? null : new TextEncoder().encode(said.text);
    return said.result;
  }
}
