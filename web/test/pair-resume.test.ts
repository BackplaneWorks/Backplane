import { afterEach, expect, mock, test } from "bun:test";
import { pairInfo, resumed, shouldResume, STUCK_MS } from "../src/pair-resume";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const storage = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => { m.set(k, v); }, removeItem: (k: string) => { m.delete(k); } };
};

test("a paired browser that got the pairing page goes on to the app, each time it is restored", () => {
  const s = storage();
  for (let i = 0; i < 3; i++) {
    expect(shouldResume({ paired: true }, () => s)).toBe(true);
    resumed(() => s);
  }
});

test("a load that ends on the pairing page again stays there, however long it took", () => {
  const s = storage();
  expect(shouldResume({ paired: true }, () => s)).toBe(true);
  expect(shouldResume({ paired: true }, () => s)).toBe(false);
  // the person refreshes: one more try
  expect(shouldResume({ paired: true }, () => s)).toBe(true);
  expect(shouldResume({ paired: true }, () => { throw new Error("storage is off"); })).toBe(false);
});

test("an unpaired browser, an older hub and a hub that does not answer show the form", async () => {
  const s = storage();
  for (const info of [null, {}, { paired: false }, { address: "https://hub.example.ts.net" }]) expect(shouldResume(info, () => s)).toBe(false);
  expect(await pairInfo((async () => { throw new TypeError("offline"); }) as unknown as typeof fetch)).toBeNull();
  expect(await pairInfo((async () => new Response("{}", { status: 401 })) as unknown as typeof fetch)).toBeNull();
  expect(await pairInfo((async () => Response.json({ paired: true })) as unknown as typeof fetch)).toEqual({ paired: true });
});

// The pairing page itself (pair.ts), on as much of a document as it touches.
const before = Object.fromEntries(["window", "document", "sessionStorage", "localStorage", "fetch"].map((k) => [k, Object.getOwnPropertyDescriptor(globalThis, k)]));
afterEach(() => {
  for (const [k, d] of Object.entries(before)) {
    if (d) Object.defineProperty(globalThis, k, d);
    else delete (globalThis as Record<string, unknown>)[k];
  }
});
let run = 0;
async function openPage(paired: boolean, session = storage()) {
  const all: Array<{ tag: string; className: string }> = [], went: string[] = [], timers: Array<[() => void, number]> = [];
  const element = (tag: string) => {
    const e = {
      tag, className: "", append() {}, appendChild() {}, setAttribute() {}, addEventListener() {}, replaceChildren() {},
      classList: {
        add: (c: string) => { e.className += " " + c; },
        remove: (c: string) => { e.className = e.className.split(" ").filter((x) => x !== c).join(" "); },
      },
    };
    all.push(e);
    return e;
  };
  const set = (k: string, value: unknown) => Object.defineProperty(globalThis, k, { value, configurable: true, writable: true });
  set("document", { readyState: "complete", getElementById: () => element("root"), createElement: element, documentElement: element("html"), cookie: "" });
  set("window", { location: { replace: (u: string) => { went.push(u); } }, setTimeout: (fn: () => void, ms: number) => { timers.push([fn, ms]); return 1; }, clearTimeout() {}, clearInterval() {} });
  set("sessionStorage", session);
  set("localStorage", storage());
  set("fetch", async () => Response.json({ paired }));
  await import("../src/pair?run=" + ++run);
  await new Promise((done) => setTimeout(done, 20));
  const formShown = () => !all.find((e) => e.tag === "form")!.className.includes("bp-hidden");
  return { went, timers, formShown, session };
}

test("the pairing page opens the app for a paired browser, and the form comes back when that load is stopped", async () => {
  const page = await openPage(true);
  expect(page.went).toEqual(["/"]);
  expect(page.formShown()).toBe(false);
  const [back, ms] = page.timers.find(([, t]) => t === STUCK_MS)!;
  expect(ms).toBe(STUCK_MS);
  back();
  expect(page.formShown()).toBe(true);
  const again = await openPage(true, page.session);
  expect(again.went).toEqual([]);
  expect(again.formShown()).toBe(true);
});

test("the pairing page shows an unpaired browser the form", async () => {
  const page = await openPage(false);
  expect(page.went).toEqual([]);
  expect(page.formShown()).toBe(true);
});
