// The finished paragraphs of a reply being written (hub feature `paras`): rows apart from the timeline's entries.
import { describe, expect, mock, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { installFakeDom } from "./md-swarm.test";
import type { EntryItem } from "../src/chat";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
installFakeDom();
(globalThis as any).CSS ??= { escape: (s: string) => s };
const El = Object.getPrototypeOf(document.createElement("div"));
const def = (name: string, d: PropertyDescriptor) => { if (!(name in El)) Object.defineProperty(El, name, { configurable: true, ...d }); };
def("addEventListener", { value() {} });
def("remove", { value() { this.parentNode?.removeChild(this); } });
def("children", { get() { return this.childNodes.filter((c: any) => c.nodeType === 1); } });
const { ChatView } = await import("../src/chat");
const { LiveParas, parseIds, parseParas } = await import("../src/live-paras");
const { renderMarkdown } = await import("../src/md");

const said = (id: string, text: string): EntryItem => ({ id, kind: "assistant", text, at: 1700000000000 });
const thread = (id = "t1") => ({ id, project: "p1", title: "T", state: "working", updatedAt: 1 }) as any;
function mount() {
  const box = document.createElement("div") as any;
  const chat = new ChatView(box, { onLoadOlder() {}, onAnswerAsk() {}, onToggleReview() {}, onUnansweredAction() {}, onReplyEntry() {}, onLoadImage: async () => null } as any);
  chat.setThread(thread(), [{ id: "u1", kind: "user", text: "go", at: 1 }], false, null, null);
  const scroll = box.childNodes.find((c: any) => c.className === "bp-timeline-scroll");
  const live = scroll.childNodes.find((c: any) => String(c.className).startsWith("bp-live-paras"));
  const shown = () => live.childNodes.map((c: any) => c.textContent);
  return { chat, box, scroll, live, shown };
}
/** A tree as text: tags, classes and words. */
const tree = (n: any): string => (n.nodeType === 3 ? n.textContent : `<${n.tagName} ${n.className}>${(n.childNodes.length ? n.childNodes.map(tree).join("") : n.textContent ?? "")}</>`);

describe("paragraphs of a reply being written", () => {
  test("they grow, and the message takes their place in the one step that adds it", () => {
    const { chat, live, shown, scroll } = mount();
    expect(live.className).toContain("bp-hidden");
    chat.setParas(parseParas([{ id: "a", text: "One." }, { id: 3 }, null]));
    chat.applyParas({ id: "a", append: "\n\nTwo **bold**." });
    expect(shown()).toEqual(["One.Two bold."]);
    expect(live.className).not.toContain("bp-hidden");
    // under the timeline's rows, over what stands below them
    const order = scroll.childNodes.map((c: any) => c.className.split(" ")[0]);
    expect(order.indexOf("bp-live-paras")).toBe(order.indexOf("bp-timeline-list") + 1);
    expect(order.indexOf("bp-chat-tasks")).toBeGreaterThan(order.indexOf("bp-live-paras"));
    chat.applyParas({ id: "b", text: "Later." });
    chat.upsertEntry(said("m1", "One.\n\nTwo **bold**.\n\nThree."), parseIds(["b"]));
    expect(shown()).toEqual(["Later."]);
    expect(chat.getEntries().map((e) => e.id)).toEqual(["u1", "m1"]);
    chat.upsertEntry(said("m2", "Later.\n\nEnd."), parseIds([]));
    expect(shown()).toEqual([]);
    expect(live.className).toContain("bp-hidden");
  });

  test("a push that takes rows away and brings a new one is one change: nothing is drawn between", () => {
    const { chat, shown } = mount();
    chat.setParas([{ id: "a", text: "Lost." }]);
    chat.applyParas({ id: "b", text: "Again.", ids: ["b"] });
    expect(shown()).toEqual(["Again."]);
    chat.applyParas({ ids: [] });
    expect(shown()).toEqual([]);
  });

  test("more of a row it does not hold shows nothing: not half a reply", () => {
    const { chat, shown } = mount();
    chat.setParas([{ id: "a", text: "One." }]);
    chat.applyParas({ id: "b", append: "\n\nthe middle of it." });
    chat.applyParas({ id: "b", append: "\n\nand more.", ids: ["b"] });
    expect(shown()).toEqual([]);
    chat.applyParas({ id: "b", text: "The whole. And more." });
    expect(shown()).toEqual(["The whole. And more."]);
  });

  test("an entry that says nothing of them leaves them; a hidden one takes its own away", () => {
    const { chat, shown } = mount();
    chat.setParas([{ id: "a", text: "One." }]);
    chat.upsertEntry({ id: "x1", kind: "tool", text: "ls", at: 2 } as EntryItem, parseIds(undefined));
    expect(shown()).toEqual(["One."]);
    chat.upsertEntry({ ...said("m1", "One.\n\nx"), agentOnly: true } as EntryItem, []);
    expect(shown()).toEqual([]);
    expect(chat.getEntries().some((e) => e.id === "m1")).toBe(false);
  });

  test("they are no entries: nothing kept for the thread, no actions, gone with the thread and with the socket", () => {
    const { chat, live, shown } = mount();
    const rows = [{ id: "@paras:t1:1", text: "Said so far." }];
    chat.setParas(rows);
    expect(JSON.stringify(chat.getEntries())).not.toContain("Said so far");
    const all = (n: any): any[] => [n, ...(n.childNodes ?? []).flatMap(all)];
    expect(all(live).some((n) => String(n.className).includes("bp-entry-foot") || n.attrs?.["data-entry-id"] || n.tagName === "BUTTON")).toBe(false);
    chat.setThread(thread(), chat.getEntries(), false, null, null); // the same thread drawn again
    expect(shown()).toEqual(["Said so far."]);
    chat.setParas([]);
    expect(shown()).toEqual([]);
    chat.setParas(rows);
    chat.setThread(thread("t2"), [said("z", "other")], false, null, null);
    expect(shown()).toEqual([]);
    chat.setParas(rows);
    chat.setLoading(thread("t3"));
    expect(shown()).toEqual([]);
    chat.setParas(rows);
    chat.setError(thread("t3"), "no", () => {});
    expect(shown()).toEqual([]);
  });

  test("drawn in pieces it is drawn as the whole, and what stood is not touched", () => {
    const docs = join(import.meta.dir, "../../docs");
    let cuts = 0;
    for (const f of readdirSync(docs).filter((f) => f.endsWith(".md")).slice(0, 60)) {
      // cut as the hub does: before a line that begins at the margin, after a blank line, outside a code block
      const lines = readFileSync(join(docs, f), "utf8").slice(0, 12_000).split("\n");
      const pieces: string[] = [""];
      let code = false, blank = false;
      for (const l of lines) {
        if (blank && !code && /^\S/.test(l)) pieces.push("");
        pieces[pieces.length - 1] += `${l}\n`;
        if (l.trimStart().startsWith("```")) code = !code;
        blank = !l.trim();
      }
      if (code) continue;
      const live = new LiveParas((t) => renderMarkdown(t));
      let text = "", first: any;
      for (const p of pieces) {
        // as sent: a row's text ends without its line breaks, and the next piece begins with them
        const next = (text + (text ? "\n\n" : "") + p).replace(/\n+$/, "");
        if (!text) live.apply({ id: "a", text: next }); else live.apply({ id: "a", append: next.slice(text.length) });
        text = next;
        const body = (live.el as any).childNodes[0].childNodes[0];
        first ??= body.childNodes[0];
        expect(body.childNodes[0]).toBe(first);
        cuts++;
      }
      const whole = document.createElement("div") as any;
      whole.appendChild(renderMarkdown(text));
      expect((live.el as any).childNodes[0].childNodes[0].childNodes.map(tree)).toEqual(whole.childNodes.map(tree));
    }
    expect(cuts).toBeGreaterThan(300);
  });
});
