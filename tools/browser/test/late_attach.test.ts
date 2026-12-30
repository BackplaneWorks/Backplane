import { expect, test } from "bun:test";
import { LateAttach } from "../src/bunws.ts";
const info = (method: string, targetId: string, type: string, more = {}) => JSON.stringify({ method, params: { targetInfo: { targetId, type }, ...more } });
test("pages are attached by target, a popup once it is a page, and no browser-wide auto-attach goes out", () => {
  const out: any[] = [], back: string[] = []; const l = new LateAttach((m) => out.push(m), (s) => back.push(s));
  expect(l.sent('{"id":2,"method":"Target.setAutoAttach","params":{"autoAttach":true,"waitForDebuggerOnStart":true,"flatten":true}}')).toBe(false);
  expect(out.map((m) => m.method)).toEqual(["Target.setDiscoverTargets"]);
  l.keep(info("Target.targetCreated", "A", "page")); // the page that is there
  expect(out[1]).toMatchObject({ method: "Target.attachToTarget", params: { targetId: "A", flatten: true } });
  expect(l.keep(JSON.stringify({ id: out[0].id, result: {} }))).toBe(false); expect(back).toEqual([]);
  expect(l.keep(info("Target.attachedToTarget", "A", "page", { sessionId: "s" }))).toBe(true);
  expect(l.keep(JSON.stringify({ id: out[1].id, result: { sessionId: "s" } }))).toBe(false);
  expect(back).toEqual(['{"id":2,"result":{}}']); // answered after the attach, as the engine would
  l.keep(info("Target.targetCreated", "B", "other")); expect(out.length).toBe(2);
  l.keep(info("Target.targetInfoChanged", "B", "page")); l.keep(info("Target.targetInfoChanged", "B", "page"));
  expect(out.slice(2).map((m) => m.params.targetId)).toEqual(["B"]); expect(back.length).toBe(1);
});
test("a page's own auto-attach and answers pass as they are", () => {
  const l = new LateAttach(() => {}, () => {});
  expect(l.sent('{"id":9,"method":"Target.setAutoAttach","params":{"autoAttach":true},"sessionId":"x"}')).toBe(true); expect(l.keep('{"id":9,"result":{}}')).toBe(true);
});
