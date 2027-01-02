import { describe, expect, test } from "bun:test";
import cases from "../../test/mobile/model_deck_cases.json";
import { ModelDeck, keyOf, type DeckPick } from "../src/model-deck";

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
});
