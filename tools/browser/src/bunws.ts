// Playwright's connectOverCDP under Bun: playwright-core's vendored `ws`
// client never completes the WebSocket upgrade there, while Bun's own
// WebSocket does. BunWs is the slice of `ws` that Playwright's
// WebSocketTransport uses, over Bun's WebSocket.
//
// playwright-core must read it: patchCore() rewrites the one line of
// lib/coreBundle.js that picks `ws` (utilsBundle.ws is a read-only getter, so
// it has to be a source transform), and useBunWs() sets the global it reads.
// build.ts applies the patch while bundling; init.ts does the same by other
// means when running from source. Unless useBunWs() ran, the patched line
// picks the stock `ws`, so chrome mode (which talks over a pipe) is unchanged.
import { EventEmitter } from "node:events";

export class BunWs extends EventEmitter {
  static CONNECTING = 0; static OPEN = 1; static CLOSING = 2; static CLOSED = 3;
  CONNECTING = 0; OPEN = 1; CLOSING = 2; CLOSED = 3;
  w: WebSocket;
  late: LateAttach | null;
  constructor(url: string, _protocols: string[], opts: any = {}) {
    super();
    this.late = lateNext ? new LateAttach((m) => this.w.send(JSON.stringify(m)), (data) => this.emit("message", { data })) : null; lateNext = false;
    this.w = new WebSocket(url, { headers: opts.headers } as any);
    this.w.onopen = () => this.emit("open");
    this.w.onmessage = (e) => { const ev = { data: typeof e.data === "string" ? e.data : Buffer.from(e.data as ArrayBuffer).toString() }; if (!this.late || this.late.keep(ev.data)) this.emit("message", ev); };
    this.w.onclose = (e) => this.emit("close", { code: e.code, reason: e.reason, wasClean: e.wasClean });
    this.w.onerror = () => this.emit("error", { type: "error", message: "websocket error" });
  }
  get readyState() { return this.w.readyState; }
  addEventListener(ev: string, f: (...a: any[]) => void) { this.on(ev, f); }
  removeEventListener(ev: string, f: (...a: any[]) => void) { this.off(ev, f); }
  send(s: string) {
    // This transport is CEF-only. Playwright's synthetic focus obtains a
    // Chromium capture handle (stay_hidden=false), which keeps minimized
    // native widgets painting. CEF uses real X focus; retain CDP's reply
    // and native input semantics without that permanent visibility lock.
    if (s.includes('"Emulation.setFocusEmulationEnabled"')) {
      const message = JSON.parse(s);
      if (message.method === "Emulation.setFocusEmulationEnabled" && message.params?.enabled) {
        message.params.enabled = false;
        s = JSON.stringify(message);
      }
    }
    if (!this.late || this.late.sent(s)) this.w.send(s);
  }
  close(code?: number, reason?: string) { this.w.close(code, reason); }
}

// The desktop's engine, attached to from outside: while a browser-wide auto-attach is on there, whatever its filter and pausing, a window that a page
// opens (window.open, "Sign in with Google") stops for good once it is attached to: it stays blank and answers nothing. So Playwright's browser-wide
// Target.setAutoAttach never reaches that engine. It is answered here, and each page is attached by its target instead: those there are, then each new
// one when it has become a page (a new window is of type "other" before that). Playwright takes these attaches for its own. A page's own auto-attach,
// for its frames and workers, goes through.
const OWN = 1_000_000_000; // ids Playwright does not reach
export class LateAttach {
  attached = new Set<string>(); on = false; n = OWN; first = 0; asked = 0; waiting = new Set<number>();
  constructor(private tell: (m: object) => void, private answer: (s: string) => void) {}
  private ask(method: string, params: object): number { const id = this.n++; this.tell({ id, method, params }); return id; }
  // a command of Playwright's: whether it goes to the engine
  sent(s: string): boolean {
    if (!s.includes('"Target.setAutoAttach"')) return true;
    const m = JSON.parse(s);
    if (m.sessionId || !m.params?.autoAttach) return true;
    this.on = true; this.asked = m.id; this.first = this.ask("Target.setDiscoverTargets", { discover: true });
    this.waiting.add(this.first);
    return false;
  }
  // a message of the engine's: whether Playwright gets it
  keep(s: string): boolean {
    if (!this.on || !(s.includes('"Target.') || s.includes('"id":1000'))) return true;
    const m = JSON.parse(s);
    if (typeof m.id === "number") {
      if (m.id < OWN) return true;
      // the pages there were are all attached: now Playwright's own question has its answer
      if (this.waiting.delete(m.id) && !this.waiting.size && this.asked) { const id = this.asked; this.asked = 0; this.answer(JSON.stringify({ id, result: {} })); }
      return false;
    }
    if (m.sessionId) return true;
    const t = m.params?.targetInfo;
    if (m.method === "Target.targetDestroyed") this.attached.delete(m.params.targetId);
    else if ((m.method === "Target.targetCreated" || m.method === "Target.targetInfoChanged") && t?.type === "page" && !this.attached.has(t.targetId)) {
      this.attached.add(t.targetId);
      const id = this.ask("Target.attachToTarget", { targetId: t.targetId, flatten: true });
      if (this.asked) this.waiting.add(id);
    }
    return true;
  }
}
let lateNext = false;

// make the next CDP connections use BunWs (cef mode); `late`: the next one is to the desktop's engine
export function useBunWs(late = false): void {
  lateNext = late;
  (globalThis as any).__bpWs = BunWs;
}

const WS_LINE = 'ws = require("./utilsBundle").ws;';
// a constructor chosen when a transport is made, not when the module loads
const WS_PATCHED =
  'ws = function ws(...a) { const W = globalThis.__bpWs ?? require("./utilsBundle").ws; return new W(...a); };';

// fails the build when a playwright-core update moves the line
export function patchCore(text: string): string {
  if (!text.includes(WS_LINE)) throw new Error("playwright-core changed: the BunWs patch no longer matches coreBundle.js");
  return text.replace(WS_LINE, WS_PATCHED);
}

// a `ws` constructor that picks BunWs when useBunWs() ran, else `stock`
export function wsChooser(stock: any): any {
  return function ws(...a: any[]) {
    const W = (globalThis as any).__bpWs ?? stock;
    return new W(...a);
  };
}
