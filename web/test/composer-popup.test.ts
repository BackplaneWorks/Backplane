import { expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { ComposerView, chipResetTime } = await import("../src/composer");

test("model chip rounds up to minutes and drops missing or passed resets", () => {
  expect(chipResetTime(8140, 100)).toBe("in 2h 14m");
  expect(chipResetTime(8140, 160)).toBe("in 2h 13m");
  expect(chipResetTime(100 + 51 * 3600, 100)).toBe("in 2d 3h");
  expect(chipResetTime(101, 100)).toBe("in 1m");
  for (const at of [0, 99, 100, NaN]) expect(chipResetTime(at, 100)).toBe("");
});

// Exercise the real lookup and pick methods with controlled reply order. Only the
// textarea, pill painter and popup painter are replaced by in-memory equivalents.
test("picking, dismissing an in-flight lookup, and opening a later sigil", async () => {
  const replies: Array<(items: unknown[]) => void> = [];
  let prefix: string | undefined;
  const field = { value: "", selectionStart: 0, selectionEnd: 0, focus() {} };
  const view = Object.assign(Object.create(ComposerView.prototype), {
    textarea: field, mentionItems: [], mentionReqSeq: 0, popupIdx: 0,
    popupEl: { classList: { add() {} }, replaceChildren() {} },
    cb: { onQueryMentions: (_q: string, _s: string, before?: string) => {
      prefix = before;
      return new Promise(resolve => replies.push(resolve));
    } },
    pills: { know() {} }, autoGrow() {}, renderPopup() {},
  });
  function type(text: string) {
    field.value = text;
    field.selectionStart = field.selectionEnd = text.length;
    view.updatePopups();
  }
  async function reply(sigil: string, name: string) {
    replies.shift()!([{ sigil, id: name, label: name, word: sigil + name }]);
    await Promise.resolve();
  }
  type("$");
  await reply("$", "first");
  type("$f");
  expect(view.mentionItems.length).toBeGreaterThan(0);
  await reply("$", "first");
  view.applyPopupChoice(0);
  expect(field.value).toBe("$first ");
  type(field.value + "%");
  view.dismissPopup();
  await reply("%", "project");
  expect(view.mentionItems).toHaveLength(0);
  type(field.value + "\n~");
  await reply("~", "workstation");
  expect(view.mentionItems.length).toBeGreaterThan(0);
  expect(view.mentionItems[0].word).toBe("~workstation");
  view.applyPopupChoice(0);
  const head = field.value;
  expect(head.endsWith("~workstation ")).toBe(true);
  type(head + "%");
  expect(prefix).toBe(head);
  await reply("%", "demo");
  view.applyPopupChoice(0);
  expect(field.value).toBe(head + "%demo ");
});

test("positional picks quote a project, advance slots and leave the prompt literal", async () => {
  const field = { value: "/sp", selectionStart: 3, selectionEnd: 3, focus() {} };
  const requests: string[] = [];
  const view = Object.assign(Object.create(ComposerView.prototype), {
    textarea: field, mentionItems: [], mentionReqSeq: 0, popupIdx: 0,
    popupEl: { classList: { add() {} }, replaceChildren() {} },
    cb: { onComplete: async (text: string) => {
      if (text === "/sp") return { start: 0, end: 3, items: [{word: "/spawn", insert: "/spawn "}] };
      requests.push(text);
      const insert = ['"Open 3D Scanner" ', "claude/opus "][requests.length-1];
      return {start:text.length,end:text.length,items:insert?[{word:insert,insert}]:[]};
    } }, autoGrow() {}, renderPopup() {},
  });
  view.updatePopups();
  await Promise.resolve();
  for (let i = 0; i < 3; i++) {
    expect(view.mentionItems.length).toBeGreaterThan(0);
    view.applyPopupChoice(0);
    await Promise.resolve();
  }
  expect(requests).toEqual(['/spawn ', '/spawn "Open 3D Scanner" ', '/spawn "Open 3D Scanner" claude/opus ']);
  expect(field.value).toBe(requests[2]);
  expect(view.mentionItems).toHaveLength(0);
});

test("registered commands with missing or pasted arguments never use the chat send path", () => {
  const sent: string[] = [];
  const field = { value: "" };
  const view = Object.assign(Object.create(ComposerView.prototype), {
    enabled: true, textarea: field, attachments: [],
    cb: { onRunCommand: (text: string) => sent.push(text), onSend: () => { throw new Error("sent as chat"); } },
    closePopup() {}, clearError() {}, autoGrow() {},
  });
  view.setCommands([{word: "/spawn"}, {word: "give"}]);
  for (const draft of ["/spawn", "/spawn\tdevice opus check  the\ncase", "/give >other note"]) {
    field.value = draft;
    view.submit();
    expect(sent.pop()).toBe(draft);
  }
});
