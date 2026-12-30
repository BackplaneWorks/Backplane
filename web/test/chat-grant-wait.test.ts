import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { ChatView } = await import("../src/chat");

describe("ChatView approval longer-grant waits for hub confirmation", () => {
  test("does not show Allowed banner before hub confirms, re-enables on failure, and shows banner on confirm", async () => {
    installFakeDom();
    const container = document.createElement("div") as any;
    const origCreate = document.createElement.bind(document);
    document.createElement = ((tag: string) => {
      const el = origCreate(tag) as any;
      if (!("children" in el)) Object.defineProperty(el, "children", { get() { return this.childNodes.filter((n: any) => n.nodeType === 1); } });
      return el;
    }) as any;
    const calls: any[] = [];
    let resolveDecide!: (v: boolean) => void;

    const chat = new ChatView(container, {
      onAnswerAsk: () => {},
      onDecideApproval: async (params) => {
        calls.push(params);
        return await new Promise<boolean>((r) => { resolveDecide = r; });
      },
      onLoadImage: async () => null,
    });

    const approvalEntry: any = {
      id: "e1",
      kind: "ask",
      at: 1,
      ask: {
        id: "ask-1",
        kind: "approval",
        state: "open",
        head: "Allow bash?",
        question: "Run make",
        options: [
          { id: "allow", label: "Allow" },
          { id: "decline", label: "Deny" },
        ],
      },
    };

    chat.setThread({ id: "t1", title: "T1", project: "p1", provider: "claude", state: "waiting" } as any, [approvalEntry]);

    const findBtns = (root: any): any[] => {
      const out: any[] = [];
      const walk = (n: any) => {
        for (const c of n.childNodes ?? []) {
          if (c.className?.includes("bp-ask-longer-menu")) {
            for (const b of c.childNodes ?? []) if (b.tagName === "BUTTON") out.push(b);
          }
          walk(c);
        }
      };
      walk(root);
      return out;
    };
    const allText = (n: any): string => (n.textContent || "") + (n.childNodes ?? []).map(allText).join("");

    const menuBtns = findBtns(container);
    expect(menuBtns.length).toBeGreaterThan(0);

    // 1. Click 24h grant -> while in flight, NO "Allowed all" notice yet and buttons are disabled
    menuBtns[0].dispatchEvent({ type: "click" });
    expect(calls.length).toBe(1);
    expect(menuBtns[0].disabled).toBe(true);
    expect(allText(container)).not.toContain("Allowed all");

    // Double-click while in flight does nothing
    menuBtns[0].dispatchEvent({ type: "click" });
    expect(calls.length).toBe(1);

    // 2. Hub refuses/fails (returns false) -> still NO "Allowed all" notice, and buttons re-enable
    resolveDecide(false);
    await new Promise((r) => setTimeout(r, 0));
    expect(allText(container)).not.toContain("Allowed all");
    expect(menuBtns[0].disabled).toBe(false);

    // 3. Retry succeeds on same thread -> "Allowed all" notice appears
    menuBtns[0].dispatchEvent({ type: "click" });
    expect(calls.length).toBe(2);
    resolveDecide(true);
    await new Promise((r) => setTimeout(r, 0));
    expect(allText(container)).toContain("Allowed all");
  });
});
