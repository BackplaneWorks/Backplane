import { expect, mock, test } from "bun:test";
import { BoxUndo } from "../src/box-undo";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { ComposerView } = await import("../src/composer");
const { Suggestion } = await import("../src/suggest");

test("one put away stays away until the hub says another", () => {
  const s = new Suggestion();
  s.set("t1", "run the tests", false);
  expect(s.offer("")).toBe("run the tests");
  expect(s.offer("x")).toBe("");
  s.putAway();
  s.set("t1", "run the tests", false);
  expect(s.offer("")).toBe("");
  s.set("t2", "run the tests", false);
  expect(s.offer("")).toBe("run the tests");
  s.set("t1", "run the tests", false);
  expect(s.offer("")).toBe("");
  s.set("t1", undefined, true); // the next turn began
  expect(s.offer("")).toBe("");
  s.set("t1", "run the tests", false);
  expect(s.offer("")).toBe("run the tests");
});

test("a message sent ends it until its turn has run", () => {
  const s = new Suggestion();
  s.set("t1", undefined, false);
  s.messageSent();
  s.set("t1", "about the turn before", false); // it came after the message was sent
  expect(s.offer("")).toBe("");
  s.set("t1", undefined, true);
  s.set("t1", "commit it", false);
  expect(s.offer("")).toBe("commit it");
  s.set("t1", "commit it", true);
  expect(s.offer("")).toBe("");
});

test("a message whose turn ran unseen does not hide the next one, one that still waits does", () => {
  const s = new Suggestion();
  const now = Date.now;
  try {
    s.set("t1", "commit it", false);
    s.messageSent();
    s.set("t2", undefined, false);
    Date.now = () => now() + 11_000;
    s.set("t1", "commit it", false);
    expect(s.offer("")).toBe("");
    s.set("t1", "run the tests", false);
    expect(s.offer("")).toBe("run the tests");
  } finally { Date.now = now; }
});

// The real key handler and ghost drawing over an in-memory box.
function box() {
  const classes = new Set<string>();
  const classList = { add: (c: string) => classes.add(c), toggle: (c: string, on: boolean) => { if (on) classes.add(c); else classes.delete(c); } };
  const field = { value: "", placeholder: "", selectionStart: 0, selectionEnd: 0, style: {}, scrollHeight: 60, focus() {}, setSelectionRange(a: number, b: number) { this.selectionStart = a; this.selectionEnd = b; } };
  const sent: string[] = [];
  const drafts: string[] = [];
  const view = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
    textarea: field, mentionItems: [], popupEl: { classList, replaceChildren() {} }, suggestion: new Suggestion(), ghostKey: { classList }, enabled: true, planMode: null,
    cb: { onDraftChange: (d: string) => drafts.push(d), onSend: (t: string) => sent.push(t) }, pills: { know() {} },
  });
  const key = (k: string, more: object = {}) => {
    let taken = false;
    view.onKey({ key: k, preventDefault() { taken = true; }, ...more });
    return taken;
  };
  return { view, field, sent, drafts, key };
}

test("Tab takes the suggestion into the box and sends nothing", () => {
  const { view, field, sent, drafts, key } = box();
  expect(key("Tab")).toBe(false); // none: Tab goes to the next control
  view.setSuggestion("t1", "run the tests");
  expect(field.placeholder).toBe("run the tests");
  for (const more of [{ shiftKey: true }, { ctrlKey: true }, { altKey: true }, { metaKey: true }]) expect(key("Tab", more)).toBe(false);
  expect(key("Tab", { isComposing: true })).toBe(false);
  expect(field.value).toBe("");
  expect(key("Tab")).toBe(true);
  expect(field.value).toBe("run the tests");
  expect(field.selectionStart).toBe(13);
  expect(drafts).toEqual(["run the tests"]);
  expect(sent).toEqual([]);
  expect(field.placeholder).not.toBe("run the tests");
  expect(key("Tab")).toBe(false); // a draft: Tab is the page's again
});

test("typing hides it, an empty box brings it back, Escape puts it away", () => {
  const { view, field, key } = box();
  view.setSuggestion("t1", "run the tests");
  field.value = "n"; view.autoGrow();
  expect(field.placeholder).not.toBe("run the tests");
  expect(key("Tab")).toBe(false);
  expect(field.value).toBe("n");
  field.value = ""; view.autoGrow();
  expect(field.placeholder).toBe("run the tests");
  expect(key("Escape")).toBe(true);
  expect(field.placeholder).not.toBe("run the tests");
  expect(key("Escape")).toBe(false);
  view.setSuggestion("t1", "commit it");
  expect(field.placeholder).toBe("commit it");
});

test("an open menu keeps Tab", () => {
  const { view, key } = box();
  view.setSuggestion("t1", "run the tests");
  let picked = 0;
  Object.assign(view, { mentionItems: [{ word: "@bot" }], popupIdx: 0, applyPopupChoice: () => { picked++; } });
  expect(key("Tab")).toBe(true);
  expect(picked).toBe(1);
});
