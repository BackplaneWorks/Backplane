import { expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { KicadWebEditor } = await import("../src/viewers/kicad-editor");

// Exercise the editor's real async methods without constructing the DOM.
function fixture(doc = { root: "/project", file: "top.kicad_sch" }, paints: string[] = []) {
  const calls: string[] = [], messages: string[] = [];
  const pending: Array<ReturnType<typeof Promise.withResolvers<unknown>>> = [];
  const editor = Object.assign(Object.create(KicadWebEditor.prototype), {
    loadSeq: 0, dirty: false, sceneFailed: false,
    cb: {
      getPath: () => doc.file, getRoot: () => doc.root, getDocKind: () => "schematic",
      hub: { rpc(method: string) {
        calls.push(method);
        const reply = Promise.withResolvers<unknown>();
        pending.push(reply);
        return reply.promise;
      } },
      onSceneReloaded: (_scene: unknown, reply: { label: string }) => paints.push(reply.label),
    },
    root: { remove() {} }, renderAll() {}, renderTopBar() {}, renderPanel() {},
    setReviewFocus() { paints.push("focus"); },
    setStatus(msg: string) { messages.push(msg); },
  });
  function destroy() {
    const saved = Object.getOwnPropertyDescriptor(globalThis, "window");
    // Another test file of the same run may have left a window of its own without this method.
    Object.defineProperty(globalThis, "window", { configurable: true, value: { removeEventListener() {} } });
    try { editor.destroy(); } finally { if (saved) Object.defineProperty(globalThis, "window", saved); else Reflect.deleteProperty(globalThis, "window"); }
  }
  return { editor, doc, calls, paints, messages, pending, destroy };
}

test("parent → child → parent cannot revive the first parent editor", async () => {
  const { editor, doc, pending, paints, destroy } = fixture();
  const first = editor.loadScene();
  destroy();
  doc.file = "child.kicad_sch";
  const child = fixture(doc, paints);
  const middle = child.editor.loadScene();
  child.pending[0].resolve({ label: "child" });
  await middle;
  child.destroy();
  doc.file = "top.kicad_sch";
  const parent = fixture(doc, paints);
  const last = parent.editor.loadScene();
  parent.pending[0].resolve({ label: "new parent" });
  await last;
  pending[0].resolve({ label: "old parent" });
  expect(await first).toBeNull();
  expect(paints).toEqual(["child", "new parent"]);
});

for (const field of ["root", "file"] as const) {
  test("thread switches " + field + " while a scene is in flight", async () => {
    const { editor, doc, pending, calls } = fixture();
    const first = editor.loadScene();
    doc[field] = "other";
    pending[0].resolve({});
    expect(await first).toBeNull();
    expect(calls).toEqual(["kicad.blood.scene"]);
  });
}

for (const lateError of [false, true]) {
  test(lateError ? "late error leaves the current scene intact" : "newest reload wins on the same sheet", async () => {
    const { editor, pending, paints, messages } = fixture();
    const first = editor.loadScene(), second = editor.loadScene();
    pending[1].resolve({ label: "new" });
    const scene = await second;
    expect(scene).toBeTruthy();
    if (lateError) pending[0].reject(new Error("old"));
    else pending[0].resolve({ label: "old" });
    expect(await first).toBeNull();
    expect(editor.scene).toBe(scene);
    expect(editor.sceneFailed).toBe(false);
    expect(paints).toEqual(["new"]);
    expect(messages).toEqual([]);
  });
}

test("only the latest reload can hydrate review focus", async () => {
  const { editor, pending, paints, doc } = fixture();
  const first = editor.loadScene();
  pending[0].resolve({ label: "first" });
  await first;
  const second = editor.loadScene();
  const focus = { active: true, path: doc.file };
  pending[1].resolve(focus);
  pending[2].resolve({ label: "second" });
  await second;
  expect(paints).toEqual(["first", "second"]);
  pending[3].resolve(focus);
  await Promise.resolve();
  expect(paints).toEqual(["first", "second", "focus"]);
});

for (const failed of [false, true]) {
  test("old undo " + (failed ? "error" : "reply") + " cannot mark or reload a child", async () => {
    const { editor, doc, pending, calls, messages } = fixture();
    const undo = editor.dispatchEdit([{ undo: true }], "Undo");
    doc.file = "child.kicad_sch";
    if (failed) pending[0].reject(new Error("old"));
    else pending[0].resolve({});
    await Promise.resolve();
    expect(calls).toEqual(["kicad.blood.edit"]);
    expect(await undo).toBeNull();
    expect(editor.dirty).toBe(false);
    expect(messages).toEqual(["Undo…"]);
  });
}
