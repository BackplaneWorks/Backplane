import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { setLocale } from "../src/i18n";
import { machineChips, switcherShown } from "../src/machine-switch";

const src = (f: string): string => readFileSync(join(import.meta.dir, "../src", f), "utf8");
const chip = (value: string, label: string, on = false, away = false) => ({ value, label, on, away, hint: value });
const fleet = (on = "") =>
  machineChips([
    chip("", "All", on === ""), chip("@here", "desktop", on === "@here"), chip("alex-cloud-hub", "cloud-hub", on === "alex-cloud-hub"),
    chip("alex-cloud-hub-2", "cloud-hub-2", on === "alex-cloud-hub-2", true),
  ]);

describe("machine switcher", () => {
  test("draws the hub's own labels and sends the machine's name", () => {
    expect(fleet().map((m) => m.label)).toEqual(["All", "desktop", "cloud-hub", "cloud-hub-2"]);
    expect(fleet()[3]).toMatchObject({ value: "alex-cloud-hub-2", away: true });
  });

  test("no linked machine, or an older hub: nothing to choose, and the control names the hub", () => {
    setLocale("en");
    expect(machineChips(undefined)).toEqual([]);
    expect(machineChips([chip("", "All", true)])).toEqual([]);
    expect(switcherShown([], "studio")).toEqual({ label: "studio", away: false });
    expect(switcherShown([], "")).toEqual({ label: "This computer", away: false });
  });

  test("closed, it says what the list shows and whether that machine answers", () => {
    setLocale("en");
    expect(switcherShown(fleet(), "desktop")).toEqual({ label: "All machines", away: false });
    expect(switcherShown(fleet("@here"), "desktop")).toEqual({ label: "desktop", away: false });
    expect(switcherShown(fleet("alex-cloud-hub-2"), "desktop")).toEqual({ label: "cloud-hub-2", away: true });
  });

  test("one create control, one switcher, and no fleet banner in the sidebar", () => {
    const [app, sidebar] = [src("app.ts"), src("sidebar.ts")];
    expect(app.split("bp-app-trigger").length - 1).toBe(1);
    for (const gone of ["sidebar-new-chat", "sidebar-new-thread", "sidebar-add-project", "fleet-bar", "fleetBanner"]) expect(sidebar).not.toContain(gone);
    expect(sidebar.split("new MachineSwitch(").length - 1).toBe(1);
    // its versions stay in Settings, Machines
    expect(src("settings.ts")).toContain('"fleet-line"');
  });
});
