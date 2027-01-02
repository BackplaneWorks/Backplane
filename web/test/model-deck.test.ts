import { describe, expect, test } from "bun:test";
import cases from "../../test/mobile/model_deck_cases.json";
import { ModelDeck, keyOf, setDeck, type DeckPick } from "../src/model-deck";
import { PermissionModeController } from "../src/model-picker-model";

// test/mobile/model_deck_cases.json holds this, iOS's ModelDeck.swift and Android's ModelDeck.kt to the same answers.
const deck = (name: string): ModelDeck => new ModelDeck({ picker: (cases.pickers as Record<string, unknown>)[name] });

describe("the phone's full model picker", () => {
  for (const c of cases.decks) test(`lists (${c.picker})`, () => {
    const d = deck(c.picker);
    expect(d.now).toEqual(c.now);
    expect(d.agents.map((a) => [a.id, a.ok, a.why, a.listed])).toEqual(c.agents as never);
    expect(d.agents.flatMap((a) => a.models).map((m) => [m.provider, m.value, m.name, m.sub, m.ok, m.efforts.map((e) => e.value), m.speeds.map((s) => s.value)])).toEqual(c.models as never);
    expect(d.stars?.map(keyOf) ?? null).toEqual(c.stars as never);
  });
  for (const c of cases.drafts) test(c.name, () => {
    const d = deck("now"), p = c.draft as DeckPick;
    expect(d.settled(p)).toEqual(c.settled as DeckPick);
    expect(d.changed(p)).toBe(c.changed);
    expect(d.steps(p)).toEqual(c.steps as [string, string][]);
    if ("request" in c && c.request) expect(d.request(p)).toEqual(c.request as never);
  });
  test("a star moves nothing", () => {
    const d = deck("now"), haiku = d.agent("claude")!.models[2]!, now = { ...d.now };
    d.star(haiku, true);
    expect(d.stars!.map(keyOf)).toEqual(["codex/gpt-6.1-sol", "grok/grok-4.5", "claude/haiku"]);
    expect(d.now).toEqual(now);
    d.star(haiku, false);
    expect(d.starred(haiku)).toBe(false);
  });
  test("an older hub lists an agent when asked for it", () => {
    const old = deck("old");
    expect(old.agent("codex")!.listed).toBe(false);
    old.add("codex", deck("now"));
    expect([old.agent("codex")!.listed, old.agent("codex")!.models.length]).toEqual([true, 3]);
  });

  // Set with another approval level: what is written while it is on its way runs under the new level or not at all, with every hub.
  const strict = (): [ModelDeck, DeckPick] => { const d = deck("now"); return [d, { ...d.now, provider: "codex", model: "gpt-6.1-sol", runtime: "approval-required" }]; };
  const press = (whole: boolean, answer: (method: string, p: Record<string, string>) => Promise<object>) => {
    const ctl = new PermissionModeController(null), [d, to] = strict(), guard = ctl.captureSendGuard("t1"), log: string[] = [];
    const set = ctl.select({
      threadId: "t1", runtime: to.runtime, previousRuntime: d.now.runtime, isCurrent: () => true, onApplied: () => {}, onError: () => {},
      rpc: () => setDeck(d, to, whole, async (m, p) => { log.push(m + ":" + (p.action ?? "model")); const r = await answer(m, p); log.push("ok"); return r; }),
    });
    const sent = ctl.awaitPendingForThread("t1", guard).then(() => { log.push("message"); }, (e: Error) => { log.push("not sent"); void e; });
    return { done: Promise.all([set, sent]), log };
  };
  const slow = () => new Promise<object>((ok) => setTimeout(() => ok({}), 5));
  test("a message written after Set waits for all of it", async () => {
    const one = press(true, slow); await one.done;
    expect(one.log).toEqual(["thread.model:model", "ok", "message"]);
    const old = press(false, slow); await old.done;
    expect(old.log).toEqual(["thread.model:model", "ok", "thread.pick:effort", "ok", "thread.pick:speed", "ok", "thread.pick:runtime", "ok", "message"]);
  });
  test("and is not sent when the level, or the model before it, is refused", async () => {
    for (const no of ["runtime", undefined]) {
      const x = press(false, async (_, p) => { if (p.action === no) throw new Error("no"); return slow(); }); await x.done;
      expect(x.log.at(-1)).toBe("not sent");
    }
  });
});
