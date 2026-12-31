import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { isAltGr, matchesKey } = await import("../src/keybinds");
const { mapKeyToBrowserOp } = await import("../src/viewers/browser-input");
const { shortcutToAction } = await import("../src/viewers/kicad-editor");

function kbd(init: {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  altGraph?: boolean;
}): KeyboardEvent {
  return {
    key: init.key,
    code: init.code ?? "",
    ctrlKey: Boolean(init.ctrlKey),
    metaKey: Boolean(init.metaKey),
    altKey: Boolean(init.altKey),
    shiftKey: Boolean(init.shiftKey),
    getModifierState: (m: string) => (m === "AltGraph" ? Boolean(init.altGraph) : false),
  } as unknown as KeyboardEvent;
}

describe("Web shortcuts on non-US layouts & AltGr (r124)", () => {
  test("Cyrillic and Greek Ctrl+letter shortcuts match via e.code without breaking QWERTZ/AZERTY/Dvorak punctuation", () => {
    // Russian: Ctrl+K emits key "л" with code "KeyK"
    expect(matchesKey(kbd({ key: "л", code: "KeyK", ctrlKey: true }), "palette", "ctrl-k")).toBe(true);
    // Greek: Ctrl+K emits key "κ" with code "KeyK"
    expect(matchesKey(kbd({ key: "κ", code: "KeyK", ctrlKey: true }), "palette", "ctrl-k")).toBe(true);
    // German QWERTZ: Ctrl+Z has key "z", code "KeyY" -> must still match ctrl-z, NOT ctrl-y
    expect(matchesKey(kbd({ key: "z", code: "KeyY", ctrlKey: true }), "undo", "ctrl-z")).toBe(true);
    expect(matchesKey(kbd({ key: "z", code: "KeyY", ctrlKey: true }), "redo", "ctrl-y")).toBe(false);
    // French AZERTY: "," sits on KeyM -> Ctrl+, must NOT become Ctrl+M, and plain "," in KiCad must NOT become move
    expect(matchesKey(kbd({ key: ",", code: "KeyM", ctrlKey: true }), "models", "ctrl-m")).toBe(false);
    expect(shortcutToAction({ key: ",", code: "KeyM" }, "pcb")).toBeNull();
    // Dvorak: ";" sits on KeyZ -> Ctrl+; must NOT become Ctrl+Z (undo)
    expect(matchesKey(kbd({ key: ";", code: "KeyZ", ctrlKey: true }), "undo", "ctrl-z")).toBe(false);
    expect(shortcutToAction({ key: ";", code: "KeyZ", ctrlKey: true }, "pcb")).toBeNull();
  });

  test("digit row accepts both typed symbol (US ctrl-shift-!, AZERTY ctrl--) and digit (AZERTY ctrl-1..9)", () => {
    // US recorded ctrl-shift-! (Shift+1) still matches as typed
    expect(matchesKey(kbd({ key: "!", code: "Digit1", ctrlKey: true, shiftKey: true }), "custom-bang", "ctrl-shift-!")).toBe(true);
    // French AZERTY unshifted Digit6 emits "-": matches both ctrl-- (typed) and ctrl-6 (digit)
    expect(matchesKey(kbd({ key: "-", code: "Digit6", ctrlKey: true }), "zoom-out", "ctrl--")).toBe(true);
    expect(matchesKey(kbd({ key: "-", code: "Digit6", ctrlKey: true }), "thread-6", "ctrl-6")).toBe(true);
    // French AZERTY unshifted Digit1 ("&") and Digit2 ("é")
    expect(matchesKey(kbd({ key: "&", code: "Digit1", ctrlKey: true }), "thread-1", "ctrl-1")).toBe(true);
    expect(matchesKey(kbd({ key: "é", code: "Digit2", altKey: true }), "proj-2", "alt-2")).toBe(true);
  });

  test("AltGr never triggers Ctrl+Alt shortcuts, while Dvorak/AZERTY Ctrl+Alt+letter and macOS Ctrl+Option still work", () => {
    // Windows/Linux AltGr+P emits ctrlKey+altKey + AltGraph
    expect(matchesKey(kbd({ key: "þ", code: "KeyP", ctrlKey: true, altKey: true, altGraph: true }), "new-project", "ctrl-alt-p")).toBe(false);
    // AltGr+3 ("#" on AZERTY / "³" on German) with ctrlKey+altKey even without getModifierState("AltGraph")
    expect(matchesKey(kbd({ key: "#", code: "Digit3", ctrlKey: true, altKey: true }), "studio-open", "ctrl-alt-3")).toBe(false);
    // Dvorak Ctrl+Alt+P (key "p", code "KeyR") and AZERTY Ctrl+Alt+A (key "a", code "KeyQ") are NOT AltGr
    expect(isAltGr(kbd({ key: "p", code: "KeyR", ctrlKey: true, altKey: true }), false)).toBe(false);
    expect(matchesKey(kbd({ key: "p", code: "KeyR", ctrlKey: true, altKey: true }), "new-project", "ctrl-alt-p")).toBe(true);
    expect(isAltGr(kbd({ key: "a", code: "KeyQ", ctrlKey: true, altKey: true }), false)).toBe(false);
    // macOS Ctrl+Option is never AltGr unless getModifierState("AltGraph") says so
    expect(isAltGr(kbd({ key: "#", code: "Digit3", ctrlKey: true, altKey: true }), true)).toBe(false);
    expect(isAltGr(kbd({ key: "#", code: "Digit3", ctrlKey: true, altKey: true, altGraph: true }), true)).toBe(true);
  });

  test("Browser viewer types AltGr, macOS Option, and emoji, and maps Cyrillic Ctrl+C", () => {
    expect(mapKeyToBrowserOp(kbd({ key: "@", code: "KeyQ", ctrlKey: true, altKey: true, altGraph: true }))).toEqual({ op: "type", text: "@" });
    expect(mapKeyToBrowserOp(kbd({ key: "{", code: "Digit7", ctrlKey: true, altKey: true }))).toEqual({ op: "type", text: "{" });
    expect(mapKeyToBrowserOp(kbd({ key: "€", code: "KeyE", altKey: true }), true)).toEqual({ op: "type", text: "€" });
    // Alt+F opens a menu on Windows and Linux, Ctrl+Alt+T a terminal: neither types a letter into the page
    expect(mapKeyToBrowserOp(kbd({ key: "f", code: "KeyF", altKey: true }), false)).toBeNull();
    expect(mapKeyToBrowserOp(kbd({ key: "t", code: "KeyT", ctrlKey: true, altKey: true }), false)).toBeNull();
    expect(mapKeyToBrowserOp(kbd({ key: "🚀" }))).toEqual({ op: "type", text: "🚀" });
    expect(mapKeyToBrowserOp(kbd({ key: "с", code: "KeyC", ctrlKey: true }))).toEqual({ op: "press", key: "ControlOrMeta+c" });
  });

  test("KiCad editor shortcuts work on Cyrillic and ignore AltGr", () => {
    expect(shortcutToAction({ key: "я", code: "KeyZ", ctrlKey: true }, "pcb")).toEqual({ type: "undo" });
    expect(shortcutToAction({ key: "ь", code: "KeyM" }, "pcb")).toEqual({ type: "tool", tool: "move" });
    expect(shortcutToAction({ key: "s", code: "KeyS", ctrlKey: true, altKey: true }, "pcb")).toBeNull();
  });
});
