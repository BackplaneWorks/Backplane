// What the hub sends in place of bytes this page holds nearly all of (docs/PHONE-DATA.md, Byte patches): copies out of them and new bytes,
// used only when the hash of the whole is right. The phones' BytePatch.kt and BytePatch.swift do the same.
import { fnv1a64Hex, type CborValue } from "./cbor";

const MOST = 64 << 20;

/** `ops`: an offset and a length (two numbers) of `held`, or new bytes. Null: not a patch of these bytes, or not `hash`. */
export function applyPatch(held: Uint8Array, ops: CborValue[], hash: string): Uint8Array | null {
  const parts: Uint8Array[] = [];
  let size = 0;
  for (let i = 0; i < ops.length; i++) {
    const x = ops[i];
    let part: Uint8Array;
    if (x instanceof Uint8Array) part = x;
    else {
      const n = ops[++i];
      if (typeof x !== "number" || typeof n !== "number" || x < 0 || n < 0 || x + n > held.length) return null;
      part = held.subarray(x, x + n);
    }
    size += part.length;
    if (size > MOST) return null;
    parts.push(part);
  }
  const out = new Uint8Array(size);
  let at = 0;
  for (const part of parts) { out.set(part, at); at += part.length; }
  return fnv1a64Hex(out) === hash ? out : null;
}

/** The frame of the 3D model received last, so that the next one can be a patch of it. */
export class HeldModel {
  private key = "";
  private frame: Uint8Array | null = null;
  clear(): void { this.key = ""; this.frame = null; }
  /** The frame to read in place of `frame` (`map` is what it holds): itself, or the whole one its patch gives. Null: the patch does not
   *  fit; it is dropped, and the whole model is to be asked for. */
  take(frame: Uint8Array, map: Record<string, CborValue>): Uint8Array | null {
    const key = typeof map.key === "string" ? map.key : "";
    if (!Array.isArray(map.patch)) {
      if (map.mesh instanceof Uint8Array && map.part === undefined) { this.key = key; this.frame = frame; }
      return frame;
    }
    const held = this.key === key ? this.frame : null;
    const whole = held && applyPatch(held, map.patch, typeof map.hash === "string" ? map.hash : "");
    if (this.key === key) this.frame = whole;
    return whole;
  }
}
