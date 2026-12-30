// Pure session-selection and input-gating state machine for the web terminal pane.
// Keeps monotonic selection generations so delayed `term.new` or `term.watch` replies
// can never override a newer explicit shell selection or route input before snapshot ready.

export class TerminalSwitchState {
  gen = 0;
  activeKey = "";
  inputReady = false;
  knownKeys: string[] = [];
  titles = new Map<string, string>();

  beginSelect(targetKey?: string): number {
    this.gen += 1;
    this.inputReady = false;
    if (targetKey !== undefined) {
      this.activeKey = targetKey;
      this.rememberKey(targetKey);
    }
    return this.gen;
  }

  rememberKey(key: string, title?: string): void {
    if (key && !this.knownKeys.includes(key)) {
      this.knownKeys.push(key);
    }
    if (key && title && title.trim()) {
      this.titles.set(key, title.trim());
    }
  }

  labelFor(key: string, primaryKey: string, idx: number): string {
    const custom = this.titles.get(key);
    if (custom) return custom;
    return key === primaryKey ? "Primary" : `Shell ${idx + 1}`;
  }

  /** The page lost its connection: nothing typed goes on, and answers still under way are for nobody. The shell stays chosen. */
  lineLost(): void { this.beginSelect(); }

  forgetKey(key: string): void { this.knownKeys = this.knownKeys.filter((k) => k !== key); }

  isCurrent(gen: number): boolean {
    return gen === this.gen;
  }

  /** Complete an async `term.new` reply. Returns whether this generation is still current and the prior key to unwatch. */
  resolveNew(gen: number, key: string): { applied: boolean; prevKey: string } {
    this.rememberKey(key);
    if (gen !== this.gen) return { applied: false, prevKey: "" };
    const prevKey = this.activeKey;
    this.activeKey = key;
    return { applied: true, prevKey };
  }

  /** Complete an async `term.watch` snapshot. Returns true only if still current for `key`. */
  resolveWatch(gen: number, key: string): boolean {
    if (gen !== this.gen || this.activeKey !== key) return false;
    this.inputReady = true;
    return true;
  }

  /** Whether user typing/paste or resize should be forwarded to `activeKey`. */
  canSendInput(): boolean {
    return this.inputReady && this.activeKey.length > 0;
  }
}

/** Window event dispatched when an inline terminal card requests docking/focusing its session in the right-side terminal pane. */
export const TERM_FOCUS_EVENT = "bp-term-focus-key";

export interface PendingTermFocus {
  key: string;
  title?: string;
}

/** Pure state helpers for inline chat terminal cards (matching GPUI `term.rs` `CARD_ROWS` and `live()`). */
export const INLINE_TERM_COLLAPSED_ROWS = 8;
export const INLINE_TERM_EXPANDED_ROWS = 22;

export function isTermLive(state: string): boolean {
  return state === "" || state === "running" || state.startsWith("done ");
}

/** Whether what the hub says of a shell, its snapshot or its refusal, means that it is over. */
export function shellOver(said: { state?: string } | Error): boolean {
  return said instanceof Error ? said.message === "no such terminal" : !isTermLive(said.state ?? "");
}

/**
 * What a terminal's screen here holds: `o` bytes of the run `g` (docs/PHONE-DATA.md, Terminals). Output printed just before the hub answered with a
 * snapshot is in the snapshot, and can come once more as a push after it: that part is left out.
 */
export class HeldOutput {
  private g: unknown;
  private o: number | undefined;
  /** The answer or push `from` draws the screen anew. */
  snapshot(from: { g?: unknown; o?: unknown }): void {
    this.g = from.g;
    this.o = typeof from.o === "number" ? from.o : undefined;
  }
  /** What of a push's bytes the screen does not have. */
  fresh(push: object, bytes: Uint8Array): Uint8Array {
    const from = push as { g?: unknown; o?: unknown; reset?: unknown };
    if (from.reset) { this.snapshot(from); return bytes; }
    if (typeof from.o !== "number") return bytes;
    const end = from.o + bytes.length;
    const had = from.g === this.g && this.o !== undefined ? Math.max(0, this.o - from.o) : 0;
    if (had < bytes.length) { this.g = from.g; this.o = end; }
    return bytes.subarray(had);
  }
}

export function termStateTone(state: string): "ok" | "bad" | "dim" {
  if (isTermLive(state)) return "ok";
  if (state === "stopped" || state === "failed to start") return "bad";
  if (state.startsWith("exited ") && state !== "exited 0") return "bad";
  return "dim";
}

export function formatTermState(state: string): string {
  if (!state || state === "running") return "Running";
  if (state === "stopped") return "Stopped";
  if (state === "failed to start") return "Failed";
  if (state.startsWith("done ")) return `Done (${state.slice(5)})`;
  if (state.startsWith("exited ")) return `Exited (${state.slice(7)})`;
  return state;
}

export function inlineTermRows(expanded: boolean, requestedRows?: number): number {
  if (expanded) {
    return Math.max(INLINE_TERM_EXPANDED_ROWS, Math.min(40, requestedRows || INLINE_TERM_EXPANDED_ROWS));
  }
  const base = requestedRows && requestedRows > 0 ? Math.min(INLINE_TERM_COLLAPSED_ROWS, requestedRows) : INLINE_TERM_COLLAPSED_ROWS;
  return Math.max(4, base);
}

export function machineSession(link: string, result: { on?: unknown; key?: unknown }): string {
  if (!link || link.includes("~") || result.on !== link || typeof result.key !== "string") return "";
  const prefix = link + "~rterm:";
  return result.key.startsWith(prefix) && /^[A-Za-z0-9_-]+$/.test(result.key.slice(prefix.length)) ? result.key : "";
}

/** Older hubs accept unknown fields on term.new. The separate remote method and destination
 * check keep a refused, absent or misrouted remote transport from opening a thread shell. */
export async function startMachineSession(link: string, supported: boolean, cols: number, rows: number,
  rpc: (method: "machine.term.new", params: Record<string, unknown>) => Promise<{on?: unknown; key?: unknown}>) {
  if (!supported || !link.trim() || link.includes("~")) throw Error("Remote terminal unavailable");
  const result = await rpc("machine.term.new", {on: link, cols, rows});
  const key = machineSession(link, result);
  if (!key) throw Error("Terminal destination mismatch");
  return key;
}
