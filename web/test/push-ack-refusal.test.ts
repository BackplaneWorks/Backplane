import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { ChatView } = await import("../src/chat");

function setupDom(): HTMLElement {
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  document.createElement = ((tag: string) => {
    const el = origCreate(tag) as any;
    if (!("children" in el)) {
      Object.defineProperty(el, "children", {
        get() { return (this.childNodes ?? []).filter((n: any) => n.nodeType === 1); },
      });
    }
    if (!el.scrollIntoView) el.scrollIntoView = () => {};
    return el;
  }) as any;
  if (!(document as any).createElementNS) {
    (document as any).createElementNS = (_ns: string, tag: string) => document.createElement(tag);
  }
  if (!(document as any).createDocumentFragment) {
    (document as any).createDocumentFragment = () => document.createElement("div");
  }
  return document.createElement("div");
}

function findByTestId(n: any, id: string): any {
  if (!n) return null;
  if (n.nodeType === 1 && n.getAttribute?.("data-testid") === id) return n;
  for (const c of n.childNodes ?? []) {
    const hit = findByTestId(c, id);
    if (hit) return hit;
  }
  return null;
}

function pushEntry(id: string, acked: boolean): any {
  return {
    id,
    kind: "assistant",
    at: 1700000000000,
    text: `Push ${id}`,
    push: {
      acked,
      items: [{ badge: "UPDATE", title: `Push ${id}`, body: `Body ${id}` }],
    },
  };
}

describe("ChatView push ack refusals", () => {
  test("single card Mark read reverts to unread when hub refuses", async () => {
    const container = setupDom();
    let rejectAck!: (e: Error) => void;
    const chat = new ChatView(container, {
      onAnswerAsk: () => {},
      onLoadImage: async () => null,
      onAckPush: () => new Promise<void>((_, rej) => { rejectAck = rej; }),
    } as any);

    const e1 = pushEntry("p1", false);
    chat.setThread({ id: "t1", title: "T1", project: "p", provider: "claude", state: "waiting" } as any, [e1]);

    const ackBtn = findByTestId(container, "push-ack-p1");
    expect(ackBtn).not.toBeNull();
    ackBtn.dispatchEvent({ type: "click", stopPropagation() {} });

    // Optimistically collapsed to receipt while in flight
    expect(e1.push.acked).toBe(true);
    expect(findByTestId(container, "push-rcpt-p1")).not.toBeNull();

    // Hub refuses
    rejectAck(new Error("hub refused push.ack"));
    await new Promise((r) => setTimeout(r, 0));

    // Reverted to unread and expanded card is back
    expect(e1.push.acked).toBe(false);
    expect(findByTestId(container, "push-ack-p1")).not.toBeNull();
    expect(findByTestId(container, "push-rcpt-p1")).toBeNull();
  });

  test("Mark all read reverts only previously unread cards when hub refuses", async () => {
    const container = setupDom();
    let rejectAll!: (e: Error) => void;
    const chat = new ChatView(container, {
      onAnswerAsk: () => {},
      onLoadImage: async () => null,
      onAckAllPush: () => new Promise<void>((_, rej) => { rejectAll = rej; }),
    } as any);

    const e1 = pushEntry("p1", true);
    const e2 = pushEntry("p2", false);
    const e3 = pushEntry("p3", false);
    chat.setThread({ id: "t1", title: "T1", project: "p", provider: "claude", state: "waiting" } as any, [e1, e2, e3]);

    const ackAllBtn = findByTestId(container, "push-ack-all");
    expect(ackAllBtn).not.toBeNull();
    ackAllBtn.dispatchEvent({ type: "click", stopPropagation() {} });

    expect(e2.push.acked).toBe(true);
    expect(e3.push.acked).toBe(true);

    rejectAll(new Error("hub refused push.ack_all"));
    await new Promise((r) => setTimeout(r, 0));

    expect(e1.push.acked).toBe(true);
    expect(e2.push.acked).toBe(false);
    expect(e3.push.acked).toBe(false);
    expect(findByTestId(container, "push-ack-p2")).not.toBeNull();
  });
});
