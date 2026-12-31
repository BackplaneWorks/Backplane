import { expect, mock, test } from "bun:test";
import { BoxUndo } from "../src/box-undo";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { ComposerView } = await import("../src/composer");

// Exercise the real lookup and pick methods with controlled reply order. Only the
// textarea, pill painter and popup painter are replaced by in-memory equivalents.
test("picking, dismissing an in-flight lookup, and opening a later sigil", async () => {
  const replies: Array<(items: unknown[]) => void> = [];
  let prefix: string | undefined;
  const field = { value: "", selectionStart: 0, selectionEnd: 0, focus() {} };
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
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
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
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

test("a command's rows stay up, unpickable, until the next answer replaces them", async () => {
  const field = { value: "", selectionStart: 0, selectionEnd: 0, focus() {} };
  const replies: Array<(r: unknown) => void> = [];
  let hidden = 0;
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
    textarea: field, mentionItems: [], mentionReqSeq: 0, popupIdx: 0,
    popupEl: { classList: { add() { hidden++; } }, replaceChildren() {} },
    cb: { onComplete: () => new Promise(resolve => replies.push(resolve)) }, autoGrow() {}, renderPopup() {},
  });
  const type = (text: string) => { field.value = text; field.selectionStart = field.selectionEnd = text.length; view.updatePopups(); };
  const reply = async (words: string[]) => {
    replies.shift()!({ start: 7, end: field.value.length, items: words.map(word => ({ word, insert: word + " " })) });
    await Promise.resolve();
  };
  type("/spawn ");
  await reply(["alpha", "beta"]);
  view.popupIdx = 1;
  type("/spawn b");
  expect(view.mentionItems).toHaveLength(2);
  view.applyPopupChoice(0);
  expect(field.value).toBe("/spawn b");
  await reply(["beta"]);
  expect(view.popupIdx).toBe(0);
  view.applyPopupChoice(0);
  expect(field.value).toBe("/spawn beta ");
  expect(view.mentionItems).toHaveLength(1);
  expect(hidden).toBe(0);
  await reply([]);
  expect(view.mentionItems).toHaveLength(0);
  type("/spawn beta x");
  type("");
  await reply(["late"]);
  expect(view.mentionItems).toHaveLength(0);
});

test("registered commands with missing or pasted arguments never use the chat send path", () => {
  const sent: string[] = [];
  const field = { value: "" };
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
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

test("/spawn takes what is attached along, on a hub that knows it; other commands do not", () => {
  const image = { name: "a.png", mime: "image/png", data: "eA==", previewUrl: "" };
  const video = { name: "b.mp4", mime: "video/mp4", data: "", previewUrl: "", file: new File(["x"], "b.mp4") };
  const sent: unknown[][] = [], errors: string[] = [];
  let knows = true;
  const field = { value: "" };
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
    enabled: true, textarea: field, attachments: [image, video], closePopup() {}, clearError() {}, autoGrow() {}, renderAttachments() {},
    showError: (e: string) => errors.push(e),
    cb: { onRunCommand: (...a: unknown[]) => sent.push(a), commandTakesFiles: (w: string) => knows && w === "/spawn" },
  });
  view.setCommands([{word: "/spawn"}, {word: "/give"}]);
  for (const [draft, feature] of [["/give >x", true], ["/spawn p opus look", false]] as const) {
    knows = feature;
    field.value = draft;
    view.submit();
    expect(field.value).toBe(draft);
    expect(view.attachments).toHaveLength(2);
  }
  expect([sent.length, errors.length]).toEqual([0, 2]);
  knows = true;
  view.submit();
  expect(sent[0][0]).toBe("/spawn p opus look");
  expect(sent[0][1]).toEqual([image]);
  expect((sent[0][2] as Array<{ name: string }>).map((v) => v.name)).toEqual(["b.mp4"]);
  expect([field.value, view.attachments.length]).toEqual(["", 0]);
});

test("adding or removing a picture releases Enter despite a late slash answer", async () => {
  const field = { value: "/spawn demo opus check", selectionStart: 22, selectionEnd: 22, focus() {} };
  const replies: Array<(answer: unknown) => void> = [];
  let sent = 0;
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
    textarea: field, mentionReqSeq: 0, popupIdx: 0, attachments: [],
    popupEl: { classList: { add() {} }, replaceChildren() {} },
    cb: { onComplete: () => new Promise(resolve => replies.push(resolve)) },
    autoGrow() {}, renderPopup() {}, renderAttachments() {}, enabled: true, clearError() {}, prepareImage() {}, submit() { sent++; },
  });
  for (const add of [true, false]) {
    view.mentionItems = [{ word: "opus" }];
    view.updatePopups();
    if (add) view.addFiles([new File(["x"], "x.png", { type: "image/png" })]);
    else view.removeImages(new Set([1]));
    replies.shift()!({ items: [{ word: "stale", insert: "stale " }] });
    await Promise.resolve();
    view.onKey({ key: "Enter", ctrlKey: true, preventDefault() {} });
    expect(sent).toBe(add ? 1 : 2);
  }
});
