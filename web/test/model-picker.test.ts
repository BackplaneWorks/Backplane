import { describe, expect, test } from "bun:test";
import {
  applyFavoriteKeysToSnapshot,
  applyRuntimeToSnapshot,
  buildPickerViewModel,
  clearRememberedPermissionMode,
  compactModelLabel,
  loadRememberedPermissionMode,
  matchesModelQuery,
  MAX_FAVORITES,
  newThreadCreateParams,
  normalizeFavKey,
  parsePermissionMode,
  parsePickerResponse,
  PERMISSION_MODE_STORAGE_KEY,
  permissionPickParams,
  saveRememberedPermissionMode,
  threadRuntimeMode,
  toggleFavoriteKey,
} from "../src/model-picker-model";

const SAMPLE_PICKER = {
  picker: {
    chip: "claude / opus / high",
    favoriteKeys: ["claude/sonnet", "codex/gpt-6.1-sol"],
    favorites: [
      {
        key: "claude/sonnet",
        provider: "claude",
        model: "sonnet",
        label: "sonnet",
        note: "Sonnet 5 · claude-sonnet-5",
        on: false,
        ok: true,
        why: "",
      },
      {
        key: "codex/gpt-6.1-sol",
        provider: "codex",
        model: "gpt-6.1-sol",
        label: "gpt-6.1-sol",
        note: "GPT-6.1-Sol",
        on: false,
        ok: true,
        why: "",
      },
    ],
    agents: {
      claude: {
        ok: true,
        why: "",
        models: [
          { label: "default", value: "", note: "Claude Code's own default" },
          { label: "opus", value: "opus", note: "Opus 5.5 · claude-opus-5-5" },
          { label: "sonnet", value: "sonnet", note: "Sonnet 5 · claude-sonnet-5" },
        ],
      },
      codex: {
        ok: true,
        why: "",
        models: [
          { label: "default", value: "", note: "Codex's configured default" },
          { label: "gpt-6.1-sol", value: "gpt-6.1-sol", note: "GPT-6.1-Sol" },
        ],
      },
      grok: {
        ok: false,
        why: "not installed on this machine",
        models: [],
      },
    },
    sections: [
      {
        title: "Model",
        action: "model",
        choices: [
          { label: "default", value: "", on: false, ok: true, why: "" },
          { label: "Opus 5.5 · claude-opus-5-5", value: "opus", on: true, ok: true, why: "" },
          { label: "Sonnet 5 · claude-sonnet-5", value: "sonnet", on: false, ok: true, why: "" },
        ],
      },
      {
        title: "Effort",
        action: "effort",
        choices: [
          { label: "auto", value: "", on: false, ok: true, why: "" },
          { label: "high", value: "high", on: true, ok: true, why: "" },
        ],
      },
      {
        title: "Provider",
        action: "provider",
        choices: [
          { label: "claude", value: "claude", on: true, ok: true, why: "" },
          { label: "codex", value: "codex", on: false, ok: true, why: "" },
          { label: "grok", value: "grok", on: false, ok: false, why: "not installed on this machine" },
        ],
      },
    ],
  },
};

describe("Web model picker & favorites", () => {

  test("parsePickerResponse and buildPickerViewModel latch favorites at top and mark starrable rows", () => {
    const snap = parsePickerResponse(SAMPLE_PICKER);
    expect(snap.provider).toBe("claude");
    expect(snap.model).toBe("opus");
    expect(snap.effort).toBe("high");
    expect(snap.favoriteKeys).toEqual(["claude/sonnet", "codex/gpt-6.1-sol"]);

    const vm = buildPickerViewModel(snap, "");
    expect(vm.favorites.map((f) => `${f.provider}/${f.model}`)).toEqual(["claude/sonnet", "codex/gpt-6.1-sol"]);
    expect(vm.groups.map((g) => g.provider)).toEqual(["claude", "codex", "grok"]);

    const claudeRows = vm.groups[0].models;
    expect(claudeRows[0].starrable).toBe(false);
    expect(claudeRows[0].starred).toBe(false);
    expect(claudeRows[1].starrable).toBe(true);
    expect(claudeRows[1].on).toBe(true);
    expect(claudeRows[1].starred).toBe(false);
    expect(claudeRows[2].starred).toBe(true);
  });

  test("rejects control chars, provider whitespace, overlong keys, 64-cap overflow, and unavailable models", () => {
    expect(normalizeFavKey("cl aude", "opus")).toBe("");
    expect(normalizeFavKey("claude", "opus\n")).toBe("");
    expect(normalizeFavKey("claude", "m".repeat(194))).toBe("");
    expect(normalizeFavKey("claude", "m".repeat(193)).length).toBe(200);

    const sixtyFour = Array.from({ length: MAX_FAVORITES }, (_, i) => `claude/m${i}`);
    const overflow = toggleFavoriteKey(sixtyFour, "codex", "gpt-6.1-sol", true);
    expect(overflow.starred).toBe(false);
    expect(overflow.keys).toHaveLength(MAX_FAVORITES);
    expect(overflow.keys).not.toContain("codex/gpt-6.1-sol");

    const snap = parsePickerResponse(SAMPLE_PICKER);
    const updated = applyFavoriteKeysToSnapshot(snap, ["claude/opus", "claude/retired"]);
    expect(updated.favorites[0].ok).toBe(true);
    expect(updated.favorites[1].ok).toBe(false);
    expect(updated.favorites[1].why).toBe("not available on this machine");
  });

  test("parsePickerResponse preserves all harness effort levels, CLI notes, and enterprise caps", () => {
    const snap = parsePickerResponse({
      picker: {
        chip: "codex / gpt-6.3-astra / persistent",
        sections: [
          { title: "Provider", action: "provider", choices: [{ label: "codex", value: "codex", on: true, ok: true }] },
          { title: "Model", action: "model", choices: [{ label: "gpt-6.3-astra", value: "gpt-6.3-astra", on: true, ok: true }] },
          {
            title: "Effort",
            action: "effort",
            choices: [
              { label: "auto", value: "", on: false, ok: true },
              { label: "low", value: "low", on: false, ok: true, note: "Fast responses" },
              { label: "persistent", value: "persistent", on: true, ok: true, note: "Keep working on long-running tasks" },
              { label: "ultra", value: "ultra", on: false, ok: false, why: "Capped at high" },
            ],
          },
        ],
      },
    });
    expect(snap.effort).toBe("persistent");
    expect(snap.efforts).toEqual([
      { value: "", label: "auto", on: false, ok: true, why: "", note: "" },
      { value: "low", label: "low", on: false, ok: true, why: "", note: "Fast responses" },
      { value: "persistent", label: "persistent", on: true, ok: true, why: "", note: "Keep working on long-running tasks" },
      { value: "ultra", label: "ultra", on: false, ok: false, why: "Capped at high", note: "" },
    ]);
  });

  test("search matches versioned Claude labels and equates dots and hyphens across default and model rows", () => {
    const snap = parsePickerResponse({
      picker: {
        chip: "claude / opus / high",
        agents: {
          claude: {
            ok: true,
            why: "",
            models: [
              { label: "default", value: "", note: "Default (recommended) · claude-opus-5-6" },
              { label: "opus", value: "opus", note: "Opus 5.6 · claude-opus-5-6" },
              { label: "haiku", value: "haiku", note: "Haiku 4.5 · claude-haiku-4-5-20251001" },
            ],
          },
          codex: {
            ok: true,
            why: "",
            models: [{ label: "gpt-6.1-sol", value: "gpt-6.1-sol", note: "GPT-6.1-Sol" }],
          },
        },
        sections: [
          {
            title: "Model",
            action: "model",
            choices: [
              { label: "default", value: "", note: "Default (recommended) · claude-opus-5-6", on: false, ok: true, why: "" },
              { label: "Opus 5.6 · claude-opus-5-6", value: "opus", on: true, ok: true, why: "" },
            ],
          },
          { title: "Provider", action: "provider", choices: [{ label: "claude", value: "claude", on: true, ok: true, why: "" }] },
        ],
      },
    });
    expect(buildPickerViewModel(snap, "opus 5.6").groups[0]?.models.map((m) => m.value)).toEqual(["", "opus"]);
    expect(buildPickerViewModel(snap, "opus 5-6").groups[0]?.models.map((m) => m.value)).toEqual(["", "opus"]);
    expect(buildPickerViewModel(snap, "haiku 4.5").groups[0]?.models.map((m) => m.value)).toEqual(["haiku"]);
    expect(buildPickerViewModel(snap, "gpt 6-1").groups[0]?.models.map((m) => m.value)).toEqual(["gpt-6.1-sol"]);
    expect(buildPickerViewModel(snap, "opus 5.9").groups).toEqual([]);
    expect(buildPickerViewModel(snap, "haiku 5.2").groups).toEqual([]);
    expect(buildPickerViewModel(snap, "haiku 5-2").groups).toEqual([]);
    expect(matchesModelQuery("opus 5.6", "Default (recommended) · claude-opus-5-6")).toBe(true);
    expect(matchesModelQuery("opus 5.6", "Opus 5.5 · claude-opus-5-5")).toBe(false);
    expect(matchesModelQuery("opus 5.6", "Opus 15.6 · claude-opus-15-6")).toBe(false);
    expect(matchesModelQuery("opus 5.6", "Opus 5.60 · claude-opus-5-60")).toBe(false);
    expect(matchesModelQuery("gpt 8.07", "gpt-5-2025-08-07")).toBe(false);
    expect(compactModelLabel("opus", "opus", "Opus 5.6 · claude-opus-5-6")).toBe("Opus 5.6");
    expect(compactModelLabel("opus[1m]", "opus[1m]", "Opus 5.6 · claude-opus-5-6")).toBe("Opus 5.6 (1M)");
    expect(compactModelLabel("opus[1m]", "opus[1m]", "Opus 5.6 (1M context) · claude-opus-5-6[1m]")).toBe("Opus 5.6 (1M context)");
    expect(compactModelLabel("opus", "opus", "Claude Opus 5.6 · claude-opus-5-6")).toBe("Claude Opus 5.6");
    expect(compactModelLabel("opus[1m]", "opus[1m]", "Claude Opus 5.6 · claude-opus-5-6")).toBe("Claude Opus 5.6 (1M)");
    expect(compactModelLabel("gpt-6.1-sol", "gpt-6.1-sol", "GPT-6.1-Sol · Latest")).toBe("gpt-6.1-sol");
    expect(compactModelLabel("", "default", "Default (recommended) · claude-opus-5-6")).toBe("default");

    // Fallback when `agents` is absent still preserves default row note
    const fallback = parsePickerResponse({
      picker: {
        chip: "claude / default",
        sections: [
          {
            title: "Model",
            action: "model",
            choices: [
              { label: "default", value: "", note: "Default (recommended) · claude-opus-5-6", on: true, ok: true, why: "" },
              { label: "Opus 5.6 · claude-opus-5-6", value: "opus", on: false, ok: true, why: "" },
            ],
          },
          { title: "Provider", action: "provider", choices: [{ label: "claude", value: "claude", on: true, ok: true, why: "" }] },
        ],
      },
    });
    expect(fallback.providers[0]?.models[0]?.note).toBe("Default (recommended) · claude-opus-5-6");
    expect(buildPickerViewModel(fallback, "opus 5.6").groups[0]?.models.map((m) => m.value)).toEqual(["", "opus"]);
  });

  test("parsePickerResponse parses runtime permission choices, applies updates, and validates remembered mode", () => {
    const snap = parsePickerResponse({
      picker: {
        chip: "claude / opus / high",
        sections: [
          { title: "Provider", action: "provider", choices: [{ label: "claude", value: "claude", on: true, ok: true }] },
          { title: "Model", action: "model", choices: [{ label: "opus", value: "opus", on: true, ok: true }] },
          {
            title: "Permissions",
            action: "runtime",
            choices: [
              { label: "Approval required", value: "approval-required", on: true, ok: true, why: "" },
              { label: "Auto-accept edits", value: "auto-accept-edits", on: false, ok: true, why: "" },
              { label: "Auto", value: "auto", on: false, ok: true, why: "" },
              { label: "Full access", value: "full-access", on: false, ok: false, why: "Blocked by policy" },
            ],
          },
        ],
      },
    });
    expect(snap.runtime).toBe("approval-required");
    expect(snap.permissions).toEqual([
      { value: "approval-required", label: "Approval required", on: true, ok: true, why: "", note: "" },
      { value: "auto-accept-edits", label: "Auto-accept edits", on: false, ok: true, why: "", note: "" },
      { value: "auto", label: "Auto", on: false, ok: true, why: "", note: "" },
      { value: "full-access", label: "Full access", on: false, ok: false, why: "Blocked by policy", note: "" },
    ]);

    const vm = buildPickerViewModel(snap, "opus");
    expect(vm.permissions).toEqual(snap.permissions);

    const updated = applyRuntimeToSnapshot(snap, "auto");
    expect(updated.runtime).toBe("auto");
    expect(updated.permissions.find((p) => p.value === "auto")?.on).toBe(true);
    expect(updated.permissions.find((p) => p.value === "approval-required")?.on).toBe(false);
    // Hub wire `runtime: ""` represents Full access (state/mod.rs omits default)
    const fullFromWire = applyRuntimeToSnapshot(updated, "");
    expect(fullFromWire.runtime).toBe("full-access");
    expect(fullFromWire.permissions.find((p) => p.value === "full-access")?.on).toBe(true);
    expect(fullFromWire.permissions.find((p) => p.value === "auto")?.on).toBe(false);
    // Missing or unrecognized runtime is a no-op
    expect(applyRuntimeToSnapshot(updated, undefined)).toBe(updated);
    expect(applyRuntimeToSnapshot(updated, null)).toBe(updated);
    expect(applyRuntimeToSnapshot(updated, "bogus")).toBe(updated);
    expect(threadRuntimeMode("")).toBe("full-access");
    expect(threadRuntimeMode("auto")).toBe("auto");
    expect(threadRuntimeMode(undefined)).toBeNull();
    expect(threadRuntimeMode("bogus")).toBeNull();

    // Fallback: GPUI-style `permissions.choices` when no runtime section exists
    const direct = parsePickerResponse({
      permissions: {
        choices: [
          { label: "Approval required", value: "approval-required", on: false },
          { label: "Auto", value: "auto", on: true },
          { label: "Empty", value: "", on: false },
        ],
      },
    });
    expect(direct.runtime).toBe("auto");
    expect(direct.permissions.map((p) => p.value)).toEqual(["approval-required", "auto"]);

    // Storage helpers & RPC params (strict validation: "" is never persisted)
    const map = new Map<string, string>();
    const storage = {
      getItem: (k: string) => map.get(k) ?? null,
      setItem: (k: string, v: string) => { map.set(k, v); },
      removeItem: (k: string) => { map.delete(k); },
    };
    expect(loadRememberedPermissionMode(storage)).toBe("");
    expect(newThreadCreateParams("p1", loadRememberedPermissionMode(storage))).toEqual({ project: "p1" });

    expect(saveRememberedPermissionMode(storage, "invalid")).toBe("");
    expect(saveRememberedPermissionMode(storage, "")).toBe("");
    expect(map.has(PERMISSION_MODE_STORAGE_KEY)).toBe(false);

    expect(saveRememberedPermissionMode(storage, "auto")).toBe("auto");
    expect(loadRememberedPermissionMode(storage)).toBe("auto");
    expect(newThreadCreateParams("p1", loadRememberedPermissionMode(storage))).toEqual({
      project: "p1",
      runtime: "auto",
    });
    clearRememberedPermissionMode(storage);
    expect(loadRememberedPermissionMode(storage)).toBe("");

    expect(parsePermissionMode("  full-access ")).toBe("full-access");
    expect(parsePermissionMode("")).toBe("");
    expect(permissionPickParams("t1", "auto-accept-edits")).toEqual({
      thread: "t1",
      action: "runtime",
      value: "auto-accept-edits",
    });
    expect(permissionPickParams("", "auto")).toBeNull();
    expect(permissionPickParams("t1", "")).toBeNull();
    expect(permissionPickParams("t1", "unknown")).toBeNull();
  });
});
