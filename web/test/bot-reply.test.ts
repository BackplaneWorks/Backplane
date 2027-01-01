import { expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { ChatView, answeredBy } = await import("../src/chat");

const all = (n: any, id: string): any[] => [...(n?.nodeType === 1 && n.getAttribute?.("data-testid") === id ? [n] : []), ...(n?.childNodes ?? []).flatMap((c: any) => all(c, id))];

test("a bot's answer and its card say which messages they answer, and a click goes there", () => {
  installFakeDom();
  const create = document.createElement.bind(document);
  document.createElement = ((tag: string) => { const el = create(tag) as any; if (!el.scrollIntoView) el.scrollIntoView = () => {};
    if (!("children" in el)) Object.defineProperty(el, "children", { get() { return (this.childNodes ?? []).filter((n: any) => n.nodeType === 1); } });
    return el; }) as any;
  (document as any).createElementNS ??= (_: string, tag: string) => document.createElement(tag);
  (document as any).createDocumentFragment ??= () => document.createElement("div");
  const went: string[] = [];
  const pane = document.createElement("div");
  const chat = new ChatView(pane, { onGoToEntry: (id: string) => went.push(id) } as any);
  const a = { id: "a1", quote: "find me a stay" }, b = { id: "b1", quote: "and a flight" };
  const push = (acked: boolean) => ({ items: [{ kind: "completed", badge: "DONE", tone: "ok", title: "Ready" }], acked });
  chat.setThread({ id: "t" } as any, [
    { id: "plain", kind: "assistant", at: 1, text: "Hello" },
    { id: "said", kind: "assistant", at: 2, text: "Both are ready.", replyTo: a, replyAlso: [b] },
    { id: "card", kind: "assistant", at: 3, text: "Ready", replyTo: b, push: push(false) },
    { id: "read", kind: "assistant", at: 4, text: "Ready", replyTo: b, push: push(true) },
  ] as any, false, null, null);
  const quotes = all(pane, "entry-reply-quote");
  expect(quotes.map((q) => q.textContent)).toEqual(["find me a stay", "and a flight", "and a flight"].map((q) => `↩ In reply to: ${q}`));
  for (const q of quotes) q.dispatchEvent(new Event("click"));
  expect(went).toEqual(["a1", "b1", "b1"]);
  expect(answeredBy({})).toEqual([]);
});
