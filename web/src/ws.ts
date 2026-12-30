// data/1 JSON + binary CBOR WebSocket client for Backplane web UI.
// Authenticates strictly via the HttpOnly __Host-bp_web cookie (never ?token=).
import { JsonPatch } from "./jsonPatch";
import { RawInflater } from "./inflate";
import { resultText, type HeldReply, type Said } from "./held-reply";
import { DEV_PROFILE, devRecord } from "./dev-profile";
import type { Call } from "./methods";
import type { NoProviderNotice } from "./provider-notice";

export interface HomeMoving {
  to: string;
  state: "moving" | "failed";
  step?: string;
  note?: string;
  done?: number;
  total?: number;
}

export interface HomeInfo {
  kind: "local" | "peer" | "boat";
  id: string;
  name: string;
  online: boolean;
  awaySince?: number;
  queuedCount: number;
  canMoveHere: boolean;
  moving?: HomeMoving;
  /** The Machines page's checklist and list, read-only, when the hub sends them (settings-model.ts machinesView). */
  steps?: Array<{ label: string; note?: string; step?: string; tone?: string; intro?: boolean; sub?: boolean; phase?: string }>;
  /** `tools`: whether the bot may run builds and tools there, the sentence alone (machines-tools.ts). */
  machines?: Array<{ name: string; kind?: string; note?: string; tone?: string; tools?: string; terminalLink?: string }>;
}

/** A value of a presence line: `as: "time"` is unix ms, written as this browser's clock does. */
export interface PresenceArg { k: string; v: string | number; as?: string }
export interface PresenceAction { id: string; label_key: string; requires_interactive?: boolean }
export interface PresenceMachine { mid: string; link?: string; name: string; here: boolean; online: boolean; queued: number; awaySince?: number }
/** A bot's presence (feature `presence`, docs/PHONE-DATA.md): where it lives, where it works, its one line as a catalog key and values. */
export interface PresenceInfo {
  bid: string;
  name: string;
  home: { mid: string; name: string; kind: "cloud" | "org" | "selfhosted" | "desktop"; here: boolean; online: boolean; awaySince?: number };
  state: string;
  reason_code: string;
  label_key: string;
  args: PresenceArg[];
  tone: string;
  attention: boolean;
  worksOn: PresenceMachine[];
  standby: PresenceMachine[];
  queued: number;
  allowed_actions: PresenceAction[];
  revision: string;
}

/** The fleet bar (feature `fleet`, present/fleet.rs): which version the person's machines are on, as a catalog key and values. Null for one machine. */
export interface FleetInfo {
  label_key: string;
  reason_code?: string | null;
  args: PresenceArg[];
  tone: string;
  calm?: boolean;
  machines?: Array<{ mid: string; name: string; version: string; state: string; label_key?: string }>;
  revision?: string;
}

export interface HelloFrame {
  t: "hello";
  proto: string;
  hub: string;
  name: string;
  version: string;
  epoch: string;
  now: number;
  z?: string;
  jsonPatch?: number;
  home?: HomeInfo;
  presence?: PresenceInfo | null;
  fleet?: FleetInfo | null;
  features?: string[];
  commands?: Array<{ word: string; label: string; desc: string }>;
  theme?: string;
  locale?: string;
  notifySound?: boolean;
  notifySoundVolume?: number;
  favoriteModels?: string[];
  notice?: unknown;
  noProvider?: NoProviderNotice | null;
}

export interface DataPush {
  t: "d";
  sub?: string;
  k: string;
  [key: string]: unknown;
}

export type JsonFrame = HelloFrame | DataPush | { t: string; [key: string]: unknown };
export type ConnState = "connecting" | "connected" | "reconnecting" | "revoked";

export class HubRpcError extends Error {
  public code?: string;
  public machine?: string;
  public thread?: string;
  /** The hub says the thing is not ready yet, not that it failed (a picture still being made). */
  public pending?: boolean;
  constructor(message: string, opts?: { code?: string; machine?: string; thread?: string; pending?: boolean }) {
    super(message);
    this.name = "HubRpcError";
    this.code = opts?.code;
    this.machine = opts?.machine;
    this.thread = opts?.thread;
    this.pending = opts?.pending;
  }
}

/** The shortest time a call took on this connection, in ms: about the line's round trip, and next to nothing when the hub is on this machine. */
export let quickestAnswer = Infinity;

/** So long after the line was lost the page tries again about every second; a hub that restarts is back within it. Later up to `SLOW` apart. */
const SOON_FOR = 60_000;
/** The longest wait between two attempts, in ms: within `SOON_FOR`, and after it. */
const SOON = 1_000, SLOW = 8_000;
/** Pages that lost the same hub do not all come back at once: each wait is this much shorter or longer. */
const SPREAD = 0.2;
/** A line that fell sooner than this after its hello never held (a hub that crashes on start): its loss does not start a new `SOON_FOR`. */
const HELD = 10_000;

interface PendingCall {
  sent: number;
  scene: boolean;
  /** The answer is wanted with its own text (`rpcHeld`). */
  text: boolean;
  resolve: (v: unknown) => void;
  reject: (e: Error) => void;
  timer: number;
}

/** How long a sent message waits for the hub's answer. The answer may take long (a drive that does not answer), and a refusal nobody waits for is lost: the message would stand as queued. A line that falls ends the wait at once. */
const SEND_MS = 300_000;

export class HubClient {
  /** A refusal's text as the person reads it. The app sets it (i18n.ts folderSilent): this file knows no catalog. */
  words: (english: string) => string = (english) => english;
  private ws: WebSocket | null = null;
  private nextId = 1;
  private pending = new Map<number, PendingCall>();
  private state: ConnState = "connecting";
  private reconnectDelay = 500;
  /** When the line was lost, and when the line there is now said hello (0: not yet); wall clock, as `heard`. */
  private lostAt = 0;
  private upAt = 0;
  private reconnectTimer: number | null = null;
  private closed = false;
  /** When the hub was last heard (wall clock: it goes on while the computer sleeps); it sends a frame every 15 s. */
  private heard = 0;
  private watching = false;
  private lost: (() => void) | null = null;
  private requests: JsonPatch | null = null;
  private replies: JsonPatch | null = null;
  private inflater: RawInflater | null = null;
  private textDecoder = new TextDecoder();

  public hello: HelloFrame | null = null;
  /** The hub said it is restarting (`hub.restarting`, docs/PHONE-DATA.md, Restarts): what it said and when; gone at the next hello. */
  public restarting: { reason: string; build: string; text: string; at: number } | null = null;
  private features = new Set<string>();

  private stateListeners = new Set<(s: ConnState, hello: HelloFrame | null) => void>();
  private frameListeners = new Set<(f: JsonFrame) => void>();
  private binaryListeners = new Set<(buf: ArrayBuffer) => void>();

  public connect(): void {
    this.closed = false;
    this.openSocket();
    if (this.watching) return;
    this.watching = true;
    window.setInterval(() => this.checkLine(35_000), 5_000);
    // somebody looks at the page now: this line's own pace says how long an answer may take. Nothing answered on it yet: the usual 5 s
    const awake = (): void => this.checkLine(16_000, Math.min(5_000, Math.max(1_500, 4 * quickestAnswer)));
    window.addEventListener("online", awake);
    document.addEventListener("visibilitychange", () => { if (!document.hidden) awake(); });
  }

  /** A line can die without a close (sleep, another network). After `quiet` ms of silence ask the hub something; `more` ms without a frame, and the page connects anew. */
  private checkLine(quiet: number, more = 5_000): void {
    const ws = this.ws, asked = Date.now();
    // a board's scene is one frame, and nothing else is heard while a slow line brings it
    if (!ws || asked - this.heard < quiet || [...this.pending.values()].some((p) => p.scene)) return;
    void this.rpc("focus.get").catch(() => { /* the frame counts, not the answer */ });
    const drop = (): void => { if (this.ws === ws && this.heard < asked) { this.lost?.(); ws.close(); } };
    // the end of the wait begins when the page is free: one that was busy meanwhile takes the answer that lies there before it judges
    window.setTimeout(() => window.setTimeout(drop, 250), more - 250);
  }

  /** Signed out: nothing goes to the hub from this page any more. */
  get over(): boolean { return this.closed; }

  public disconnect(): void {
    this.closed = true;
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.ws?.close();
    this.ws = null;
    this.rejectAllPending("Connection closed");
  }

  public getState(): ConnState {
    return this.state;
  }

  public hasFeature(name: string): boolean {
    return this.features.has(name);
  }

  public onState(fn: (s: ConnState, hello: HelloFrame | null) => void): () => void {
    this.stateListeners.add(fn);
    return () => { this.stateListeners.delete(fn); };
  }

  public onFrame(fn: (f: JsonFrame) => void): () => void {
    this.frameListeners.add(fn);
    return () => { this.frameListeners.delete(fn); };
  }

  public onBinary(fn: (buf: ArrayBuffer) => void): () => void {
    this.binaryListeners.add(fn);
    return () => { this.binaryListeners.delete(fn); };
  }

  /** Only the requests of methods.ts, which the hub's tests hold against what a browser may send. */
  public rpc<T = Record<string, unknown>>(...call: Call): Promise<T>;
  public rpc<T = Record<string, unknown>>(method: string, params: Record<string, unknown> = {}, timeoutMs = method === "message.send" ? SEND_MS : 20_000): Promise<T> {
    return this.ask<T>(method, params, timeoutMs, false);
  }

  /** `rpc` for an answer read again and again: the hub may send what changed in the one `held` has (held-reply.ts). */
  public rpcHeld<T = Record<string, unknown>>(held: HeldReply, ...[method, params, timeoutMs]: Call): Promise<T> {
    return held.read((have) => this.ask<Said>(method, { ...params, have }, timeoutMs ?? 20_000, true)) as Promise<T>;
  }

  /** `text`: the answer is a `Said`, the result with its own text. */
  private ask<T>(method: string, params: Record<string, unknown>, timeoutMs: number, text: boolean): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
        reject(new Error("Not connected to hub"));
        return;
      }
      const id = this.nextId++;
      const t0 = DEV_PROFILE ? performance.now() : 0;
      const timer = window.setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`RPC timeout: ${method}`));
      }, timeoutMs);
      this.pending.set(id, {
        sent: performance.now(),
        scene: method === "kicad.blood.scene",
        text,
        resolve: DEV_PROFILE ? (v: unknown) => { devRecord("rpc." + method, performance.now() - t0); (resolve as (v: unknown) => void)(v); } : resolve as (v: unknown) => void,
        reject,
        timer,
      });
      const frame = JSON.stringify({ id, m: method, p: params });
      this.ws.send(this.requests?.request(frame) ?? frame);
    });
  }

  private setState(next: ConnState): void {
    this.state = next;
    for (const fn of this.stateListeners) fn(next, this.hello);
  }

  private rejectAllPending(reason: string): void {
    for (const [, p] of this.pending) {
      window.clearTimeout(p.timer);
      p.reject(new Error(reason));
    }
    this.pending.clear();
  }

  private openSocket(): void {
    if (this.closed) return;
    this.requests = this.replies = null;
    this.inflater = null;
    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    const url = `${proto}//${window.location.host}/ws?data=1&enc=json&z=deflate`;
    const ws = new WebSocket(url);
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    this.heard = Date.now();
    quickestAnswer = Infinity;

    const handleJson = (text: string): void => {
      if (DEV_PROFILE) { const t0 = performance.now(); try { handleJsonInner(text); } finally { devRecord("ws.frame", performance.now() - t0); } return; }
      handleJsonInner(text);
    };
    const handleJsonInner = (text: string): void => {
      let frame: JsonFrame;
      try {
        frame = JSON.parse(text) as JsonFrame;
      } catch {
        return;
      }
      if (frame.t === "hub.restarting") {
        this.restarting = { reason: String(frame.reason ?? ""), build: String(frame.build ?? ""), text: String(frame.text ?? ""), at: Date.now() };
      }
      if (frame.t === "hello") {
        this.restarting = null;
        this.hello = frame as HelloFrame;
        this.features = new Set(this.hello.features ?? []);
        this.inflater = this.hello.z === "deflate" ? new RawInflater() : null;
        if (this.inflater && this.hello.jsonPatch === 1) {
          this.requests = new JsonPatch();
          this.replies = new JsonPatch();
        }
        this.upAt = Date.now();
        this.setState("connected");
      } else if (frame.t === "reply" && typeof frame.id === "number") {
        const call = this.pending.get(frame.id);
        if (call) {
          this.pending.delete(frame.id);
          quickestAnswer = Math.min(quickestAnswer, performance.now() - call.sent);
          window.clearTimeout(call.timer);
          if (frame.ok) {
            call.resolve(call.text ? { result: frame.result ?? {}, text: resultText(text, frame.id) } : frame.result ?? {});
          } else {
            const errObj = frame.error;
            const msg =
              typeof errObj === "string"
                ? errObj
                : (errObj && typeof errObj === "object" && "message" in errObj)
                  ? String((errObj as { message: unknown }).message)
                  : "Request failed";
            const code = typeof frame.errorCode === "string" ? frame.errorCode : undefined;
            const machine = typeof frame.machine === "string" ? frame.machine : undefined;
            const thread = typeof frame.thread === "string" ? frame.thread : undefined;
            call.reject(new HubRpcError(this.words(msg), { code, machine, thread, pending: (errObj as { pending?: unknown } | null | undefined)?.pending === true }));
          }
        }
        return;
      }
      for (const fn of this.frameListeners) fn(frame);
    };

    ws.addEventListener("message", (ev) => {
      if (this.ws !== ws) return;
      this.heard = Date.now();
      if (ev.data instanceof ArrayBuffer) {
        if (this.inflater) {
          let raw: Uint8Array;
          try {
            const b = new Uint8Array(ev.data);
            // Large copper pours can have over a million vertices in one
            // scene. Keep the default cap outside a pending scene request,
            // and always respect the patch decoder's smaller explicit cap.
            const limit = [...this.pending.values()].some(p => p.scene) ? 64 << 20 : undefined;
            raw = this.replies ? this.replies.reply(b, (x, max) => this.inflater!.feed(x, max ?? limit)) : this.inflater.feed(b, limit);
          } catch {
            // Broken deflate stream: close and reconnect.
            ws.close();
            return;
          }
          // Treat frames starting with '{' (0x7b) as JSON text; everything else (plots, binary CBOR) goes to binary listeners.
          if (raw.length > 0 && raw[0] === 0x7b) {
            handleJson(this.textDecoder.decode(raw));
          } else {
            const copy = new Uint8Array(raw).buffer;
            for (const fn of this.binaryListeners) fn(copy);
          }
          return;
        }
        for (const fn of this.binaryListeners) fn(ev.data);
        return;
      }
      if (typeof ev.data !== "string") return;
      handleJson(ev.data);
    });

    const gone = (code: number): void => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.rejectAllPending("Connection closed");
      if (this.closed) return;
      const now = Date.now();
      if (!this.lostAt || (this.upAt && now - this.upAt >= HELD)) {
        this.lostAt = now;
        this.reconnectDelay = 500;
      }
      this.upAt = 0;

      // Explicit unauthorized/revoked close codes return immediately to pairing page.
      if (code === 4001 || code === 4401 || code === 1008) {
        this.handleRevoked();
        return;
      }
      void this.probeSessionOrReconnect(code !== 0);
    };
    ws.addEventListener("close", (ev) => gone(ev.code));
    this.lost = () => gone(0); // a dead line's own close comes late or never, and a page asked over it would wait too

    ws.addEventListener("error", () => {
      // close event follows and handles reconnect/revocation
    });
  }

  private async probeSessionOrReconnect(probe: boolean): Promise<void> {
    if (probe) try {
      // Probe root with no-store; if revoked/expired, hub returns 401 or serves pair.html.
      const res = await fetch("/", {
        method: "GET",
        credentials: "same-origin",
        cache: "no-store",
        signal: AbortSignal.timeout(5_000),
      });
      if (res.status === 401 || res.status === 403) {
        this.handleRevoked();
        return;
      }
      if (res.ok) {
        const html = await res.text();
        if (html.includes('id="pair-root"')) {
          this.handleRevoked();
          return;
        }
      }
    } catch {
      // Network hiccup: fall through to reconnect
    }
    this.setState("reconnecting");
    const longest = Date.now() - this.lostAt < SOON_FOR ? SOON : SLOW;
    const delay = Math.min(this.reconnectDelay, longest / (1 + SPREAD)) * (1 - SPREAD + 2 * SPREAD * Math.random());
    this.reconnectDelay = Math.min(longest, this.reconnectDelay * 1.6);
    this.reconnectTimer = window.setTimeout(() => {
      this.reconnectTimer = null;
      this.openSocket();
    }, delay);
  }

  private handleRevoked(): void {
    this.closed = true;
    this.setState("revoked");
    window.location.replace("/");
  }
}
