import { expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { ChatView } = await import("../src/chat");

/** What the hub sends for a chat terminal (native/host/src/data/term.rs `entry`, docs/PHONE-DATA.md). */
const sent = (thread: string) => ({ id: "x1-2", kind: "term", text: "Login", at: 1, term: { key: `x:${thread}:x1-2`, id: "x1-2", title: "Login", cols: 80, rows: 24, cmd: "bash" } });

function cards(thread: string): string[] {
  installFakeDom();
  const make = document.createElement.bind(document);
  document.createElement = ((tag: string) => {
    const el = make(tag) as any;
    if (!("children" in el)) Object.defineProperty(el, "children", { get() { return this.childNodes.filter((n: any) => n.nodeType === 1); } });
    return el;
  }) as any;
  const box = document.createElement("div") as any;
  const chat = new ChatView(box, { onLoadImage: async () => null, hub: {} } as any);
  chat.setThread({ id: thread, title: "T", project: "p1", provider: "claude", state: "idle" } as any, [sent(thread)] as any);
  const out: string[] = [];
  const walk = (n: any): void => { for (const c of n.childNodes ?? []) { if (c.className === "bp-inline-term-slot") out.push(c.textContent); walk(c); } };
  walk(box);
  return out;
}

test("a chat terminal, as the hub sends it, is a terminal card", () => {
  expect(cards("t1")).toEqual(["Loading terminal Login…"]);
});

test("one in a thread of another machine keeps the row with its title: its screen is not on this hub", () => {
  expect(cards("p1~t1")).toEqual([]);
});
