import { expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { ComposerView } = await import("../src/composer");

// Exercise the real lookup and pick methods with controlled reply order. Only the
// textarea, pill painter and popup painter are replaced by in-memory equivalents.
test("picking, dismissing an in-flight lookup, and opening a later sigil", async () => {
  const replies: Array<(items: unknown[]) => void> = [];
  const field = { value: "", selectionStart: 0, selectionEnd: 0, focus() {} };
  const view = Object.assign(Object.create(ComposerView.prototype), {
    textarea: field, popupMode: "none", mentionReqSeq: 0, popupIdx: 0,
    popupEl: { classList: { add() {} }, replaceChildren() {} },
    cb: { onQueryMentions: () => new Promise(resolve => replies.push(resolve)) },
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
  expect(view.popupMode).toBe("mention");
  await reply("$", "first");
  view.applyPopupChoice(0);
  expect(field.value).toBe("$first ");
  type(field.value + "%");
  view.dismissPopup();
  await reply("%", "project");
  expect(view.popupMode).toBe("none");
  type(field.value + "\n~");
  await reply("~", "workstation");
  expect(view.popupMode).toBe("mention");
  expect(view.mentionItems[0].word).toBe("~workstation");
});
