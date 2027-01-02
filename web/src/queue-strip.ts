// What waits for the agent, over the composer (hub feature `queue`; the desktop's strip, the phones' rows): the messages sent while a turn runs
// or held after a stop, each with the hub's own buttons (session/composer.rs `queue_json`): Steer or Send, Edit (back into the composer), Up,
// Remove, and Resume on the first held one. `thread.open` carries it as `queue`, `thread.queue {thread}` reads it again (after the `queue` and
// `turn` pushes, a message of the person's, a send, a press); a button is `queue.act {thread, action, value}`, whose answer to Edit is the
// message's text. The words are the hub's, shown through the catalog (trs). Model first (tested: test/queue-strip.test.ts), the view below.
import { trs } from "./i18n";
import { renderDeliveryLadder, type DeliveryView } from "./delivery-ladder";

export interface QueueButton { label: string; action: string; value: string }
export interface QueueRow { msg: string; tag: string; text: string; buttons: QueueButton[]; delivery?: DeliveryView | null }
export interface Queue { rows: QueueRow[]; more: string }

const str = (v: unknown): string => (typeof v === "string" ? v : "");

/** The hub's `{rows, more}`: null when nothing waits. */
export function parseQueue(v: unknown): Queue | null {
  if (!v || typeof v !== "object") return null;
  const o = v as Record<string, unknown>;
  if (!Array.isArray(o.rows)) return null;
  const rows = o.rows.filter((r): r is Record<string, unknown> => Boolean(r) && typeof r === "object").map((r) => ({
    msg: str(r.msg), tag: str(r.tag), text: str(r.text),
    buttons: (Array.isArray(r.buttons) ? r.buttons : []).filter((b): b is Record<string, unknown> => Boolean(b) && typeof b === "object")
      .map((b) => ({ label: str(b.label), action: str(b.action), value: str(b.value) })).filter((b) => b.label && b.action),
    delivery: r.delivery && typeof r.delivery === "object" ? (r.delivery as DeliveryView) : null,
  }));
  if (!rows.length) return null;
  return { rows, more: str(o.more) };
}

/** `queue.act`. */
export function queueActParams(thread: string, b: QueueButton): { thread: string; action: string; value: string } {
  return { thread, action: b.action, value: b.value };
}

/** The text an Edit gives back for the composer (the hub's answer), "" for every other button. */
export function queueEditText(b: QueueButton, reply: unknown): string {
  if (b.action !== "q-edit" && b.action !== "o-edit") return "";
  return reply && typeof reply === "object" ? str((reply as Record<string, unknown>).text) : "";
}

/** Press a row's button; the text an Edit gives back. An Edit whose answer was lost with the line (`cut`) may have taken the message out: when the
 *  line is back (`again` reads the queue) and it does not wait there any more, its words are those the button held. */
export async function pressQueue(b: QueueButton, press: () => Promise<unknown>, cut: (e: unknown) => boolean, again: () => Promise<unknown>): Promise<string> {
  try {
    return queueEditText(b, await press());
  } catch (e) {
    const [msg, text] = b.value.split(/\x1f([^]*)/);
    if (!cut(e) || !queueEditText(b, { text }) || parseQueue(await again())?.rows.some((r) => r.msg === msg)) throw e;
    return text;
  }
}

/** A draft with an edited message put back: after what is being typed, as the desktop does (session/composer.rs q-edit). */
export function draftWithEdit(draft: string, text: string): string {
  return draft.trim() ? `${draft}\n\n${text}` : text;
}

/** Put an edited queued message's text back into its thread's draft: into the composer if that thread is still on screen,
 *  else into `draftStore` so switching threads while `queue.act` is in flight never drops the message. */
export function restoreQueueEdit(
  thread: string,
  text: string,
  selectedThreadId: string,
  composer: { getDraft(): string; setDraft(text: string): void },
  draftStore: { get(thread: string): string; set(thread: string, text: string): void },
): void {
  if (!text || !thread) return;
  if (thread === selectedThreadId) {
    const next = draftWithEdit(composer.getDraft(), text);
    composer.setDraft(next);
    draftStore.set(thread, next);
  } else {
    draftStore.set(thread, draftWithEdit(draftStore.get(thread), text));
  }
}

/** Per-thread sequence gate so an older `thread.queue` reply never replaces a newer one. */
export class QueueRefreshGate {
  private seq = new Map<string, number>();

  next(thread: string): number {
    const n = (this.seq.get(thread) ?? 0) + 1;
    this.seq.set(thread, n);
    return n;
  }

  current(thread: string, token: number): boolean {
    return this.seq.get(thread) === token;
  }
}

export class QueueStrip {
  private el: HTMLElement;
  private queue: Queue | null = null;
  private thread = "";
  private said = "";

  constructor(container: HTMLElement, private onAct: (thread: string, b: QueueButton) => Promise<void>) {
    this.el = document.createElement("div");
    this.el.className = "bp-queue bp-hidden";
    this.el.setAttribute("data-testid", "queue-strip");
    container.appendChild(this.el);
  }

  set(thread: string, queue: Queue | null): void {
    if (thread !== this.thread) this.said = "";
    this.thread = thread;
    this.queue = queue;
    this.render();
  }

  private render(): void {
    const q = this.queue;
    this.el.replaceChildren();
    this.el.classList.toggle("bp-hidden", !q);
    if (!q) return;
    for (const r of q.rows) {
      const row = document.createElement("div");
      row.className = "bp-queue-row";
      row.setAttribute("data-testid", "queue-row");
      const tag = document.createElement("span");
      tag.className = "bp-queue-tag";
      tag.textContent = trs(r.tag);
      const text = document.createElement("span");
      text.className = "bp-queue-text";
      text.textContent = r.text;
      text.title = r.text;
      row.append(tag, text);
      if (r.buttons.length > 0) {
        const acts = document.createElement("span");
        acts.className = "bp-queue-acts";
        acts.style.display = "inline-flex";
        acts.style.alignItems = "center";
        acts.style.gap = "4px";
        acts.style.flexShrink = "0";
        acts.style.marginLeft = "auto";
        acts.style.whiteSpace = "nowrap";
        for (const b of r.buttons) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "bp-btn bp-btn-ghost bp-queue-act";
          btn.setAttribute("data-testid", `queue-act-${b.action}`);
          btn.textContent = trs(b.label);
          const thread = this.thread;
          btn.addEventListener("click", () => {
            for (const x of Array.from(this.el.querySelectorAll("button"))) (x as HTMLButtonElement).disabled = true;
            this.said = "";
            this.onAct(thread, b).catch((e) => { if (thread === this.thread) { this.said = e instanceof Error && e.message ? trs(e.message) : ""; this.render(); } });
          });
          acts.appendChild(btn);
        }
        row.appendChild(acts);
      }
      this.el.appendChild(row);
      if (r.delivery) {
        const sub = renderDeliveryLadder(r.delivery, undefined, { inline: true });
        if (sub) this.el.appendChild(sub);
      }
    }
    if (q.more) {
      const m = document.createElement("div");
      m.className = "bp-queue-more";
      m.textContent = trs(q.more);
      this.el.appendChild(m);
    }
    if (this.said) {
      const e = document.createElement("div");
      e.className = "bp-queue-error";
      e.setAttribute("role", "alert");
      e.textContent = this.said;
      this.el.appendChild(e);
    }
  }
}
