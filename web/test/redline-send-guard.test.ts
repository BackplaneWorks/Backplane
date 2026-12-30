import { describe, expect, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";
import { Redline } from "../src/viewers/redline";

function setupEnv() {
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  (document as any).createElement = (tag: string) => {
    const el: any = origCreate(tag);
    if (!el.before) {
      el.before = (node: any) => {
        if (el.parentNode) el.parentNode.insertBefore(node, el);
      };
    }
    if (!el.add) el.add = () => {};
    if (!el.focus) el.focus = () => {};
    if (!el.removeEventListener) el.removeEventListener = () => {};
    if (el.style && !el.style.setProperty) el.style.setProperty = () => {};
    return el;
  };
  if (!(globalThis as any).Option) {
    (globalThis as any).Option = class { constructor(public text = "", public value = "") {} };
  }
}

describe("Redline send() guards across reset() and destroy()", () => {
  test("refusal after switching sheets is shown with sheet name while new sheet's marks and Send stay usable; destroy() never re-attaches bar", async () => {
    setupEnv();
    const wrap = document.createElement("div");
    const canvas = document.createElement("canvas") as HTMLCanvasElement;
    wrap.appendChild(canvas);

    let key = "boards/power/sheet-A.kicad_sch";
    const pending: Array<{ resolve: (v: unknown) => void; reject: (e: Error) => void }> = [];
    const rl = new Redline(
      canvas,
      () => ({ center: [0, 0], scale: 1, size: [100, 100], key, light: false, off: 0, dim: 0, lift: 0 }),
      () => {},
      () => new Promise((resolve, reject) => { pending.push({ resolve, reject }); }),
    );

    // Draw a mark on sheet-A and press Send
    (rl as any).open = true;
    (rl as any).marks = [{ stroke_px: 2, tool: "Arrow", color: 0xff636b, intent: "Issue", points: [[0, 0], [10, 10]] }];
    const sendP1 = (rl as any).send();
    expect(pending.length).toBe(1);
    expect((rl as any).busy).toBe(true);

    // Switch to sheet-B -> reset() immediately clears busy
    key = "boards/power/sheet-B.kicad_sch";
    rl.reset();
    expect((rl as any).busy).toBe(false);

    // Draw sheet-B's own mark
    (rl as any).open = true;
    const markB = { stroke_px: 2, tool: "Box", color: 0xffce54, intent: "Keepout", points: [[5, 5], [20, 20]] };
    (rl as any).marks = [markB];

    // Sheet-A's send() is refused -> refusal IS shown with sheet-A's name, sheet-B's mark and Send stay intact & usable
    pending[0].reject(new Error("hub refused"));
    await sendP1;
    expect(wrap.textContent).toContain("sheet-A.kicad_sch: hub refused");
    expect((rl as any).busy).toBe(false);
    expect((rl as any).marks).toEqual([markB]);

    // Sheet-B can still Send right away
    const sendP2 = (rl as any).send();
    expect(pending.length).toBe(2);

    // Closing the viewer (destroy) while sendP2 is in flight -> bar stays detached after settlement
    rl.destroy();
    expect(wrap.querySelector(".bp-mark")).toBeNull();
    pending[1].resolve({});
    await sendP2;
    expect(wrap.querySelector(".bp-mark")).toBeNull();
  });
});
