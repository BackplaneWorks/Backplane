import { describe, expect, mock, test } from "bun:test";
import fs from "node:fs";
import path from "node:path";

function parseCatalog(file: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const raw of fs.readFileSync(file, "utf8").split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const idx = line.indexOf("=");
    if (idx < 0) continue;
    out[line.slice(0, idx).trim()] = line.slice(idx + 1).trim();
  }
  return out;
}

const i18nDir = path.resolve(import.meta.dir, "../../i18n");
mock.module("virtual:i18n", () => ({
  CATALOGS: {
    en: parseCatalog(path.join(i18nDir, "en.msg")),
    ja: parseCatalog(path.join(i18nDir, "ja.msg")),
    es: parseCatalog(path.join(i18nDir, "es.msg")),
  },
}));

const { setLocale } = await import("../src/i18n");
const { deliveryLadderState, formatMoneyCents } = await import("../src/delivery-ladder");
const { memoryConflictState } = await import("../src/memory-conflicts");
const { secondMachinePromptState, botToolsRefusalState } = await import("../src/second-machine");
const { cloudCostCardState } = await import("../src/cloud-cost-card");

describe("Milestone 7 web projections (en + ja)", () => {
  test("delivery ladder covers all 6 states and suppresses unknown keys", () => {
    setLocale("en");
    const q = deliveryLadderState({
      message_id: "m1",
      state: "queued_on_device",
      label_key: "delivery.queued.computer",
      args: [{ k: "bot", v: "Bub" }],
      tone: "neutral",
      allowed_actions: [
        { id: "edit", label_key: "delivery.action.edit" },
        { id: "remove", label_key: "delivery.action.remove" },
      ],
    });
    expect(q?.text).toBe("Queued on this computer · not sent to Bub yet");
    expect(q?.buttons.map((b) => b.label)).toEqual(["Edit", "Remove"]);

    const asleep = deliveryLadderState({
      message_id: "m2",
      state: "home_asleep",
      label_key: "delivery.home.asleep",
      args: [{ k: "bot", v: "Bub" }, { k: "machine", v: "Desktop" }],
      tone: "neutral",
      allowed_actions: [
        { id: "wait", label_key: "delivery.action.wait" },
        { id: "cancel", label_key: "delivery.action.cancel" },
      ],
    });
    expect(asleep?.text).toBe("Waiting for Desktop · Bub gets this when it answers");
    expect(asleep?.buttons.map((b) => b.id)).toEqual(["cancel"]);

    const targetAlt = deliveryLadderState({
      message_id: "m3",
      state: "target_asleep",
      label_key: "delivery.target.asleep",
      args: [{ k: "machine", v: "Lab Bench" }],
      tone: "neutral",
      allowed_actions: [
        { id: "wait", label_key: "delivery.action.wait" },
        { id: "cancel", label_key: "delivery.action.cancel" },
        { id: "choose_machine", label_key: "delivery.action.choose.machine" },
      ],
    });
    expect(targetAlt?.buttons.map((b) => b.id)).toContain("choose_machine");

    const failed = deliveryLadderState({
      message_id: "m4",
      state: "failed_to_send",
      label_key: "delivery.failed.not.allowed",
      args: [{ k: "bot", v: "Bub" }],
      tone: "attention",
      allowed_actions: [{ id: "remove", label_key: "delivery.action.remove" }],
    });
    expect(failed?.attention).toBe(true);
    expect(failed?.text).toContain("Check its pairing in Settings, Machines.");

    const seen = deliveryLadderState({
      message_id: "m5",
      state: "received_by_bot",
      label_key: "delivery.seen",
      args: [{ k: "bot", v: "Bub" }, { k: "at", v: 1700000000000, as: "time" }],
      tone: "neutral",
      allowed_actions: [],
    });
    expect(seen?.text).toMatch(/^Seen by Bub at \d\d:\d\d$/);

    expect(deliveryLadderState({ state: "x", label_key: "delivery.future.unknown", args: [] })).toBeNull();

    setLocale("ja");
    const jaSeen = deliveryLadderState({
      message_id: "m5",
      state: "received_by_bot",
      label_key: "delivery.seen",
      args: [{ k: "bot", v: "Bub" }, { k: "at", v: 1700000000000, as: "time" }],
    });
    expect(jaSeen?.text).toContain("Bub が確認");
    setLocale("en");
  });

  test("memory conflict card renders read-only on browser with where-to-decide hint", () => {
    setLocale("en");
    const st = memoryConflictState(
      {
        key: "pcb",
        label_key: "memory.conflict.prompt",
        args: [
          { k: "key", v: "pcb" },
          { k: "first", v: "Desktop" },
          { k: "second", v: "Laptop" },
        ],
        versions: [
          { rn: "m1.2", machine: { mid: "m1", name: "Desktop" }, at: 1700000000, value: "rev B desk" },
          { rn: "m2.1", machine: { mid: "m2", name: "Laptop" }, at: 1700000120, value: "rev B lap" },
        ],
        allowed_actions: [
          { id: "keep_version", rn: "m1.2", label_key: "memory.conflict.keep", args: [{ k: "machine", v: "Desktop" }] },
        ],
      },
      true,
    );
    expect(st?.prompt).toBe('"pcb" was edited on Desktop and on Laptop. Keep which?');
    expect(st?.readOnly).toBe(true);
    expect(st?.versions[0].keepLabel).toBeNull();
    expect(st?.readOnlyHint).toContain("computer or phone");
  });

  test("second-machine prompt + bot.tools refusal render cleanly in en and ja", () => {
    setLocale("en");
    const sm = secondMachinePromptState(
      {
        label_key: "prompt.second.machine",
        settings_hint_key: "prompt.second.machine.settings.hint",
        args: [
          { k: "bot", v: "Bub" },
          { k: "home", v: "Cloud VM" },
          { k: "machine", v: "Mac mini" },
        ],
        target_mid: "link-mac",
        allowed_actions: [
          { id: "allow_tools", label_key: "prompt.second.machine.allow" },
          { id: "not_now", label_key: "prompt.second.machine.skip" },
        ],
      },
      true,
    );
    expect(sm?.text).toContain("Mac mini");
    expect(sm?.text).not.toContain("link-mac");
    expect(sm?.buttons).toEqual([]);
    expect(sm?.readOnlyHint).toContain("computer or phone");

    const ref = botToolsRefusalState({
      reason_code: "bot.tools.not_allowed_on_machine",
      label_key: "bot.tools.not.allowed.on.machine",
      args: [{ k: "machine", v: "Mac mini" }],
    });
    expect(ref).toBe("Not run: this bot may not use tools on Mac mini yet. Allow it in Settings, Machines.");
  });

  test("cloud VM cost card preserves sub-cent $0.018 and works with unknown provider", () => {
    setLocale("en");
    expect(formatMoneyCents(1.8, "USD", "en")).toBe("$0.018");
    expect(formatMoneyCents(1314, "USD", "en")).toBe("$13.14");

    const cc = cloudCostCardState({
      plan_id: "small",
      plan_name: "Small",
      label_key: "onboard.cloud.cost.summary",
      args: [
        { k: "plan", v: "Small" },
        { k: "hourly", v: 1.8, as: "money", currency: "USD" },
        { k: "monthly", v: 1314, as: "money", currency: "USD" },
        { k: "cpu", v: "2" },
        { k: "memory", v: "4" },
      ],
      hourly_cents: 1.8,
      monthly_estimate_cents: 1314,
      currency: "USD",
      requires_confirm: true,
      allowed_actions: [
        { id: "confirm_create", label_key: "onboard.cloud.cost.confirm" },
        { id: "cancel", label_key: "onboard.cloud.cost.cancel" },
      ],
    });
    expect(cc?.priceLine).toContain("$0.018");
    expect(cc?.priceLine).toContain("$13.14");
    expect(cc?.priceLine).toContain("4 GB");
    expect(cc?.billingLine).toContain("Billed by");
    expect(cc?.summary.toLowerCase()).not.toContain("boat");
    expect(cc?.buttons.map((b) => b.label)).toEqual(["Create it at this price", "Not now"]);
  });
});
