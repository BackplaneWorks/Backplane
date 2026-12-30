import { describe, expect, test } from "bun:test";
import {
  parseDeepLinkUrl,
  parseNotifyTarget,
  WebNotifier,
  type BrowserNotificationEnv,
  type BrowserNotificationLike,
  type WebNotifyTarget,
} from "../src/web-notify";

describe("web-notify deep-link parsing", () => {
  test("parses thread, ask, sub, secret, room, account, and settings URLs", () => {
    expect(parseDeepLinkUrl("backplane://thread/t1?ask=a7&sub=call_2")).toEqual({
      thread: "t1",
      ask: "a7",
      sub: "call_2",
    });
    expect(parseDeepLinkUrl("backplane://thread/t2?secret=1")).toEqual({
      thread: "t2",
      secret: true,
    });
    expect(parseDeepLinkUrl("backplane://room/r99")).toEqual({ room: "r99" });
    expect(parseDeepLinkUrl("backplane://account/claude-1")).toEqual({ account: "claude-1" });
    expect(parseDeepLinkUrl("backplane://settings/notifications")).toEqual({ settings: "notifications" });
  });
});

describe("WebNotifier click-to-focus and dismissal", () => {
  function makeMockEnv(focused: boolean) {
    let focusCalls = 0;
    const created: Array<{
      title: string;
      options: NotificationOptions;
      closed: boolean;
      instance: BrowserNotificationLike;
    }> = [];
    const env: BrowserNotificationEnv = {
      permission: "granted",
      isDocumentFocused: () => focused,
      focusWindow: () => { focusCalls += 1; },
      create: (title, options) => {
        const rec = {
          title,
          options,
          closed: false,
          instance: {
            onclick: null,
            onclose: null,
            close() { rec.closed = true; },
          } as BrowserNotificationLike,
        };
        created.push(rec);
        return rec.instance;
      },
    };
    return { env, created, getFocusCalls: () => focusCalls };
  }

  test("clicking notification focuses window, closes toast, and routes to sub-chat & approval", () => {
    const mock = makeMockEnv(false);
    const navigated: WebNotifyTarget[] = [];
    const notifier = new WebNotifier({
      env: mock.env,
      getViewedThread: () => "t-other",
      onNavigate: (t) => navigated.push(t),
    });

    const shown = notifier.onNotify({
      title: "Build",
      body: "Needs you: Approve",
      kind: "ask",
      key: "ask-t1",
      thread: "t1",
      ask: "a7",
      sub: "sub_2",
    });
    expect(shown).toBe(true);
    expect(mock.created.length).toBe(1);
    expect(mock.created[0].options.requireInteraction).toBeFalsy();

    mock.created[0].instance.onclick?.({ preventDefault() {} } as unknown as Event);
    expect(mock.getFocusCalls()).toBe(1);
    expect(mock.created[0].closed).toBe(true);
    expect(navigated.length).toBe(1);
    expect(navigated[0].thread).toBe("t1");
    expect(navigated[0].ask).toBe("a7");
    expect(navigated[0].sub).toBe("sub_2");
  });

  test("suppresses popup when focused on the exact same thread, but still notifies for a sub-chat", () => {
    const mock = makeMockEnv(true);
    const notifier = new WebNotifier({
      env: mock.env,
      getViewedThread: () => "t1",
      onNavigate: () => {},
    });

    expect(notifier.onNotify({ title: "T", body: "Done", thread: "t1", key: "k1" })).toBe(false);
    expect(notifier.onNotify({ title: "T", body: "Sub failed", thread: "t1", sub: "c1", key: "k2" })).toBe(true);
    expect(mock.created.length).toBe(1);
  });

  test("a question never pops up while Backplane is in front, whatever thread is shown", () => {
    const mock = makeMockEnv(true);
    const notifier = new WebNotifier({ env: mock.env, getViewedThread: () => "t-other", onNavigate: () => {} });
    expect(notifier.onNotify({ title: "T", body: "Which part?", kind: "ask", thread: "t1", ask: "a1", key: "ask-t1" })).toBe(false);
    expect(notifier.onNotify({ title: "T", body: "Allow?", kind: "ask", thread: "t1", sub: "c1", key: "ask-t1" })).toBe(false);
    expect(mock.created).toEqual([]);
  });

  test("a subscription number is never a sub-chat and private mode clears and suppresses alerts", () => {
    const wire = { t: "d", k: "notify", sub: 17, thread: "t1", key: "ask-t1" };
    expect(parseNotifyTarget(wire).sub).toBe("");
    expect(parseNotifyTarget({ ...wire, subKey: "call_2" }).sub).toBe("call_2");
    const mock = makeMockEnv(false);
    let privateMode = false;
    const notifier = new WebNotifier({
      env: mock.env, getViewedThread: () => "", suppressed: () => privateMode,
      onNavigate: () => { throw new Error("stale notification"); },
    });
    expect(notifier.onNotify(wire)).toBe(true);
    privateMode = true;
    notifier.clearAll();
    expect(mock.created[0].closed).toBe(true);
    expect(notifier.onNotify(wire)).toBe(false);
    mock.created[0].instance.onclick?.(new Event("click"));
    expect(mock.getFocusCalls()).toBe(0);
  });

  test("notify.clear closes the matching browser notification", () => {
    const mock = makeMockEnv(false);
    const notifier = new WebNotifier({
      env: mock.env,
      getViewedThread: () => "",
      onNavigate: () => {},
    });
    notifier.onNotify({ title: "T", body: "Approve?", thread: "t1", key: "ask-t1", ask: "a1" });
    expect(mock.created[0].closed).toBe(false);
    notifier.onClear("ask-t1");
    expect(mock.created[0].closed).toBe(true);
  });

  test("Mark all as read closes every notification, the ones its frame does not name too", () => {
    const mock = makeMockEnv(false);
    const notifier = new WebNotifier({ env: mock.env, getViewedThread: () => "", onNavigate: () => {} });
    for (const id of ["a", "b", "c"]) notifier.onNotify({ title: "T", body: "Done", thread: id, key: `done-${id}` });
    notifier.onClearFrame({ keys: ["done-a"], badge: 2 });
    expect(mock.created.map((n) => n.closed)).toEqual([true, false, false]);
    notifier.onClearFrame({ keys: [], badge: 0, all: true });
    expect(mock.created.map((n) => n.closed)).toEqual([true, true, true]);
    notifier.onClearFrame({ keys: [], badge: 0, all: true }); // again: nothing to do
  });
});
