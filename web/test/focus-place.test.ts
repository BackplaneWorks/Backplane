import { afterEach, beforeEach, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { FocusView } = await import("../src/focus");

/** As much of a page as the panel needs. */
class El {
  textContent = ""; className = ""; type = ""; scrollTop = 0; style = {}; parent: El | null = null;
  children: El[] = [];
  private attrs = new Map<string, string>();
  private clicks: Array<() => void> = [];
  constructor(readonly tag: string) {}
  get firstChild() { return this.children[0] ?? null; }
  setAttribute(k: string, v: string) { this.attrs.set(k, v); }
  getAttribute(k: string) { return this.attrs.get(k) ?? null; }
  addEventListener(kind: string, fn: () => void) { if (kind === "click") this.clicks.push(fn); }
  appendChild(c: El) { c.parent = this; this.children.push(c); return c; }
  append(...cs: El[]) { for (const c of cs) this.appendChild(c); }
  replaceChildren(...cs: El[]) { if (this.children.some((c) => c.contains(doc.activeElement))) doc.activeElement = doc.body; this.children = []; this.append(...cs); }
  remove() { this.parent = null; }
  contains(n: unknown): boolean { return n === this || this.children.some((c) => c.contains(n)); }
  all(): El[] { return this.children.flatMap((c) => [c, ...c.all()]); }
  querySelectorAll(s: string) { return this.all().filter((e) => s.startsWith(".") ? e.className.split(" ").includes(s.slice(1)) : e.tag === s); }
  querySelector(s: string) { return this.querySelectorAll(s)[0] ?? null; }
  focus() { doc.activeElement = this; }
  click() { for (const f of this.clicks) f(); }
}
const doc = { activeElement: null as El | null, body: new El("body"), createElement: (t: string) => new El(t), createTextNode: (t: string) => Object.assign(new El("#text"), { textContent: t }) };
const had = (globalThis as Record<string, unknown>).document;
beforeEach(() => { doc.body = new El("body"); doc.activeElement = doc.body; (globalThis as Record<string, unknown>).document = doc; });
afterEach(() => { (globalThis as Record<string, unknown>).document = had; });

const decision = (id: string) => ({ id, title: `Order ${id}`, context: "", kindLabel: "Fab", urgency: "soon", dueLabel: "today", pillarTitle: "", stagedAction: null, guardrailNote: "" });
const answer = (...ids: string[]) => ({ enabled: true, soloCalendar: false, rhythm: "adaptive", pendingCount: ids.length, decisions: ids.map(decision),
  radar: [{ id: "r1", source: "thread", title: "Idle one", context: "", owner: "", projectTitle: "", urgency: "soon", reason: "Idle 3 d" }] });

async function panel(...ids: string[]) {
  const h = { answer: answer(...ids) as unknown, asked: [] as Array<[string, unknown]> };
  const rpc = async (m: string, p: unknown) => { h.asked.push([m, p]); if (h.answer instanceof Error) throw h.answer; return structuredClone(h.answer); };
  const view = new FocusView({ rpc, rpcHeld: (_: unknown, m: string, p: unknown) => rpc(m, p) } as never, () => {});
  await view.open();
  const root = doc.body.children[0];
  return Object.assign(h, { view, card: () => root.children[0], body: () => root.querySelector(".bp-focus-body")!, button: (id: string) => root.querySelectorAll("button").find((b) => b.getAttribute("data-testid") === id) });
}

test("a push that changes nothing in the panel draws nothing", async () => {
  const p = await panel("a", "b"), card = p.card(), b = p.button("focus-act-b-delegate")!;
  p.body().scrollTop = 280;
  b.focus();
  for (let i = 0; i < 5; i++) await p.view.refresh();
  expect(p.asked).toHaveLength(6);
  expect([p.card() === card, p.body().scrollTop, doc.activeElement === b]).toEqual([true, 280, true]);
});

test("a change is drawn: the place stays, and the focus is on the same action of the same decision", async () => {
  const p = await panel("a", "b", "c"), card = p.card();
  p.body().scrollTop = 280;
  p.button("focus-act-b-drop")!.focus();
  p.answer = answer("new", "b", "c"); // one more above, one gone
  await p.view.refresh();
  expect(p.card()).not.toBe(card);
  expect([p.body().scrollTop, doc.activeElement!.getAttribute("data-testid")]).toEqual([280, "focus-act-b-drop"]);
  doc.activeElement!.click();
  await Promise.resolve();
  expect(p.asked.at(-1)).toEqual(["focus.decision.act", { id: "b", action: "drop" }]);
});

test("the focused decision is gone: no other one's button gets the focus", async () => {
  const p = await panel("a", "b", "c");
  p.button("focus-act-b-approve")!.focus();
  p.answer = answer("a", "c");
  await p.view.refresh();
  expect(doc.activeElement).toBe(doc.body);
});

test("a radar row's button keeps the focus too, and focus outside the panel is left alone", async () => {
  const p = await panel("a");
  p.button("focus-radar-thread-r1-park")!.focus();
  p.answer = answer("a", "b");
  await p.view.refresh();
  expect(doc.activeElement).toBe(p.button("focus-radar-thread-r1-park")!);
  const other = doc.body.appendChild(new El("input"));
  other.focus();
  p.answer = answer("a");
  await p.view.refresh();
  expect(doc.activeElement).toBe(other);
});

test("an error and what was just done are drawn, above the list and not in it; the same answer after the error takes it away", async () => {
  const p = await panel("a", "b");
  p.body().scrollTop = 200;
  const fine = p.answer;
  p.answer = new Error("no line");
  await p.view.refresh();
  expect(p.card().children.map((c) => c.className)).toEqual(["bp-focus-head", "bp-focus-error", "bp-focus-body"]);
  p.answer = fine;
  await p.view.refresh();
  expect(p.card().children.map((c) => c.className)).toEqual(["bp-focus-head", "bp-focus-body"]);
  p.button("focus-act-a-approve")!.click();
  await new Promise((r) => setTimeout(r, 0));
  expect(p.card().children[1].getAttribute("data-testid")).toBe("focus-toast");
  expect(p.body().scrollTop).toBe(200);
  p.button("focus-toast-close")!.click();
  expect(p.card().children).toHaveLength(2);
});

test("shut and opened again it is drawn", async () => {
  const p = await panel("a");
  p.view.close();
  doc.body.children = [];
  await p.view.open();
  expect(doc.body.children[0].children).toHaveLength(1);
});
