import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { parseQueue, pressQueue, QueueRefreshGate, restoreQueueEdit } = await import("../src/queue-strip");

describe("queue-strip edit restore and per-thread refresh ordering", () => {
  test("restoreQueueEdit saves edited text into thread A's draftStore when user switched to thread B", () => {
    let composerText = "typing in thread B";
    const drafts = new Map<string, string>([["thread-A", "existing A draft"]]);
    const composer = {
      getDraft: () => composerText,
      setDraft: (t: string) => { composerText = t; },
    };
    const draftStore = {
      get: (th: string) => drafts.get(th) ?? "",
      set: (th: string, t: string) => { drafts.set(th, t); },
    };

    // Thread A's q-edit resolves after user switched to thread B
    restoreQueueEdit("thread-A", "edited queued message", "thread-B", composer, draftStore);

    // Thread B's composer is untouched; Thread A's draft has both joined via draftWithEdit
    expect(composerText).toBe("typing in thread B");
    expect(drafts.get("thread-A")).toBe("existing A draft\n\nedited queued message");
  });

  test("restoreQueueEdit puts edited text into composer and draftStore when still on the same thread", () => {
    let composerText = "";
    const drafts = new Map<string, string>();
    const composer = {
      getDraft: () => composerText,
      setDraft: (t: string) => { composerText = t; },
    };
    const draftStore = {
      get: (th: string) => drafts.get(th) ?? "",
      set: (th: string, t: string) => { drafts.set(th, t); },
    };

    restoreQueueEdit("thread-A", "edited queued message", "thread-A", composer, draftStore);
    expect(composerText).toBe("edited queued message");
    expect(drafts.get("thread-A")).toBe("edited queued message");
  });

  test("QueueRefreshGate drops an older thread.queue reply per thread while keeping newer ones and other threads", async () => {
    const gate = new QueueRefreshGate();
    let shown: ReturnType<typeof parseQueue> = null;
    let resolve1!: (v: any) => void;
    let resolve2!: (v: any) => void;
    let resolveOther!: (v: any) => void;

    const refresh = async (thread: string, wait: Promise<any>) => {
      const token = gate.next(thread);
      const raw = await wait;
      if (!gate.current(thread, token)) return;
      if (thread === "thread-A") shown = parseQueue(raw);
    };

    const p1 = refresh("thread-A", new Promise((r) => { resolve1 = r; }));
    const p2 = refresh("thread-A", new Promise((r) => { resolve2 = r; }));
    const pOther = refresh("thread-B", new Promise((r) => { resolveOther = r; }));

    // Newer empty queue for thread-A arrives first
    resolve2({ rows: [] });
    await p2;
    expect(shown).toBeNull();

    // Thread-B reply does not affect thread-A's gate
    resolveOther({ rows: [{ msg: "b1", tag: "Queued", text: "B", buttons: [] }] });
    await pOther;
    expect(gate.current("thread-A", 2)).toBe(true);

    // Stale pre-remove reply for thread-A arrives second -> must be ignored
    resolve1({ rows: [{ msg: "m1", tag: "Queued", text: "already removed", buttons: [] }] });
    await p1;
    expect(shown).toBeNull();
  });
});

test("an Edit whose answer was lost with the line gives the words back once the message has left the queue", async () => {
  const edit = { label: "Edit", action: "q-edit", value: "m1\x1ffirst\nsecond \x1f third" };
  const line = new Error("the line"), refused = new Error("refused");
  const rows = (...msgs: string[]) => async () => ({ rows: msgs.map((msg) => ({ msg })), more: "" });
  const press = (e: Error) => async () => { throw e; };
  const cut = (e: unknown) => e === line;
  expect(await pressQueue(edit, async () => ({ text: "answered" }), cut, rows())).toBe("answered");
  expect(await pressQueue(edit, press(line), cut, rows("m2"))).toBe("first\nsecond \x1f third");
  expect(await pressQueue({ ...edit, action: "o-edit" }, press(line), cut, rows())).toBe("first\nsecond \x1f third");
  await expect(pressQueue(edit, press(line), cut, rows("m1"))).rejects.toBe(line); // it still waits there
  await expect(pressQueue(edit, press(refused), cut, rows())).rejects.toBe(refused);
  await expect(pressQueue({ ...edit, action: "q-remove" }, press(line), cut, rows())).rejects.toBe(line);
});
