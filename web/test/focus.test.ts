import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const focusSrc = readFileSync(join(import.meta.dir, "../src/focus.ts"), "utf8");
const appSrc = readFileSync(join(import.meta.dir, "../src/app.ts"), "utf8");
const settingsSrc = readFileSync(join(import.meta.dir, "../src/settings.ts"), "utf8");

describe("Executive Focus Web client", () => {
  test("opt-in default OFF: Focus button is hidden until enabled and never has Boat branding", () => {
    expect(appSrc).toContain('focusBtn.hidden = true');
    expect(appSrc).toContain('focusBtn.hidden = !snap.enabled');
    expect(focusSrc).not.toMatch(/\bBoat\b/);
    expect(settingsSrc).toContain('"focus.enabled"');
    expect(settingsSrc).toContain('"focus.rhythm"');
    expect(settingsSrc).toContain('"focus.solo_calendar"');
  });

  test("renders inline markdown cleanly without raw syntax or innerHTML injection", () => {
    expect(focusSrc).toContain("function appendInlineMd(");
    expect(focusSrc).toContain('document.createElement("strong")');
    expect(focusSrc).toContain('document.createElement("code")');
    expect(focusSrc).toContain('document.createElement("a")');
    expect(focusSrc).not.toContain("innerHTML");
  });

  test("exposes all 1-click decision actions, radar actions, and overnight handoff RPCs", () => {
    expect(focusSrc).toContain('"focus.get"');
    expect(focusSrc).toContain('"focus.decision.act"');
    expect(focusSrc).toContain('"focus.radar.act"');
    expect(focusSrc).toContain('"focus.brief.generate"');
    expect(focusSrc).toContain('"focus.overnight.launch"');
    expect(focusSrc).toContain("stagedPreview");
    expect(focusSrc).toContain("email_draft");
    expect(focusSrc).toContain("calendar_invite");
  });
});
