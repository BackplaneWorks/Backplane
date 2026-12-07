// Pure session-selection and input-gating state machine for the web terminal pane.
// Keeps monotonic selection generations so delayed `term.new` or `term.watch` replies
// can never override a newer explicit shell selection or route input before snapshot ready.

export class TerminalSwitchState {
  gen = 0;
  activeKey = "";
  inputReady = false;
  knownKeys: string[] = [];

  beginSelect(targetKey?: string): number {
    this.gen += 1;
    this.inputReady = false;
    if (targetKey !== undefined) {
      this.activeKey = targetKey;
      this.rememberKey(targetKey);
    }
    return this.gen;
  }

  rememberKey(key: string): void {
    if (key && !this.knownKeys.includes(key)) {
      this.knownKeys.push(key);
    }
  }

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

export function machineSession(link: string, result: { on?: unknown; key?: unknown }): string {
  if (!link || link.includes("~") || result.on !== link || typeof result.key !== "string") return "";
  const prefix = link + "~rterm:";
  return result.key.startsWith(prefix) && /^[A-Za-z0-9_-]+$/.test(result.key.slice(prefix.length)) ? result.key : "";
}

/** Older hubs accept unknown fields on term.new. The separate remote method and destination
 * check keep a refused, absent or misrouted remote transport from opening a thread shell. */
export async function startMachineSession(link: string, supported: boolean, cols: number, rows: number,
  rpc: (method: string, params: Record<string, unknown>) => Promise<{on?: unknown; key?: unknown}>) {
  if (!supported || !link.trim() || link.includes("~")) throw Error("Remote terminal unavailable");
  const result = await rpc("machine.term.new", {on: link, cols, rows});
  const key = machineSession(link, result);
  if (!key) throw Error("Terminal destination mismatch");
  return key;
}
