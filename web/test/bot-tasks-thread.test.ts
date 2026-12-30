import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: { "task.cancel": "Cancel", "task.running": "Running" } } }));

const { ChatView } = await import("../src/chat");

function setupDom(): HTMLElement {
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  document.createElement = ((tag: string) => {
    const el = origCreate(tag) as any;
    if (!el.dataset) el.dataset = {};
    if (!("children" in el)) {
      Object.defineProperty(el, "children", {
        get() { return (this.childNodes ?? []).filter((n: any) => n.nodeType === 1); },
      });
    }
    if (!("innerHTML" in el)) {
      Object.defineProperty(el, "innerHTML", {
        get() { return this._innerHTML ?? ""; },
        set(v: string) { this._innerHTML = v; if (v === "") this.childNodes = []; },
      });
    }
    if (!el.scrollIntoView) el.scrollIntoView = () => {};
    return el;
  }) as any;
  return document.createElement("div");
}

function findButtons(n: any): any[] {
  const out: any[] = [];
  const walk = (x: any) => {
    if (!x) return;
    if (x.tagName === "BUTTON") out.push(x);
    for (const c of x.childNodes ?? []) walk(c);
  };
  walk(n);
  return out;
}

const sampleTask: any = {
  bot_id: "bot-1",
  action_id: "act-1",
  state: "running",
  label_key: "task.running",
  allowed_actions: [{ id: "cancel", label_key: "task.cancel" }],
};

describe("ChatView bot task buttons busy state", () => {
  test("disables task button while in flight, prevents double-click, and re-enables on refusal", async () => {
    const container = setupDom();
    let rejectAct!: (e: Error) => void;
    let calls = 0;

    const chat = new ChatView(container, {
      onAnswerAsk: () => {},
      onLoadImage: async () => null,
      onBotTaskAction: async () => {
        calls++;
        await new Promise<void>((_, rej) => { rejectAct = rej; });
      },
    } as any);

    chat.setThread({ id: "t1", title: "Bot 1", project: "p", provider: "claude", state: "waiting" } as any, []);
    chat.setBotTasks([sampleTask]);

    const taskBtns = () => findButtons(container).filter((b) => b.className?.includes("bp-btn"));
    expect(taskBtns().length).toBe(1);
    expect(taskBtns()[0].disabled).toBe(false);

    // Click once -> starts RPC, button disables immediately
    taskBtns()[0].dispatchEvent({ type: "click" });
    expect(calls).toBe(1);
    expect(taskBtns()[0].disabled).toBe(true);

    // Second click while in flight is ignored
    taskBtns()[0].dispatchEvent({ type: "click" });
    expect(calls).toBe(1);

    // Hub refuses -> button re-enables cleanly (no unhandled rejection)
    rejectAct(new Error("hub refused task cancel"));
    await new Promise((r) => setTimeout(r, 0));
    expect(taskBtns()[0].disabled).toBe(false);
  });
});
