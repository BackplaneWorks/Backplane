import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const {
  acceptAnswer,
  declineAnswer,
  MAX_PROPOSAL_ITEMS,
  parseProposal,
  primaryLabel,
  ProposalState,
} = await import("../src/proposal-card");

const makeAsk = (items: unknown, extra?: Record<string, unknown>) => ({
  id: "s1",
  state: "open",
  proposal: {
    reason: "Quieter nights",
    from: "Fix the build",
    expires: 700,
    items,
    ...extra,
  },
});

describe("settings proposal model", () => {
  test("parses valid proposal asks and drops invalid keys/duplicates/excess items", () => {
    const p = parseProposal(
      makeAsk([
        { key: "a,b" },
        { key: "" },
        { label: "No key" },
        { key: "x|y" },
        { key: "ui.theme", label: "Theme", page: "Appearance", current: "Light", proposed: "Dark", reason: "Easier at night", effect: "Changes every client." },
        { key: "ui.theme", label: "Duplicate" },
        { key: "notify.quiet", current: "", proposed: "22:00-07:00" },
      ]),
    )!;
    expect(p).not.toBeNull();
    expect(p.items).toHaveLength(2);
    expect(p.items[0].label).toBe("Theme");
    expect(p.items.map((i) => i.effect)).toEqual(["Changes every client.", ""]);
    expect(p.items[1].label).toBe("notify.quiet");

    const many = Array.from({ length: 40 }, (_, i) => ({ key: `k${i}` }));
    expect(parseProposal(makeAsk(many))!.items).toHaveLength(MAX_PROPOSAL_ITEMS);
    expect(parseProposal({ id: "a1", state: "open" })).toBeNull();
    expect(parseProposal(makeAsk([]))).toBeNull();
  });

  test("everything starts selected, toggling produces subset answers, and stale blocks accept", () => {
    const p = parseProposal(
      makeAsk([
        { key: "ui.theme", label: "Theme", proposed: "dark" },
        { key: "lang", label: "Language", proposed: "ja" },
      ]),
    )!;
    const st = new ProposalState();
    expect(acceptAnswer(p, st)).toBe("accept");
    expect(primaryLabel(p, st)).toBe("Accept all");

    st.toggle("s1", "ui.theme");
    expect(st.isOn("s1", "ui.theme")).toBe(false);
    expect(acceptAnswer(p, st)).toBe("accept:lang");
    expect(primaryLabel(p, st)).toBe("Accept 1");

    st.toggle("s1", "lang");
    expect(acceptAnswer(p, st)).toBeNull();
    expect(declineAnswer()).toBe("decline");

    const single = parseProposal(makeAsk([{ key: "ui.theme", proposed: "dark" }]))!;
    expect(primaryLabel(single, new ProposalState())).toBe("Accept");

    const stale = parseProposal(makeAsk([{ key: "ui.theme", proposed: "dark" }], { stale: true }))!;
    expect(acceptAnswer(stale, new ProposalState())).toBeNull();
  });
});
