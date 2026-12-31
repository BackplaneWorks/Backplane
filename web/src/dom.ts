const SVG_NS = "http://www.w3.org/2000/svg";

export function pathIcon(paths: string[], size: number, stroke = 1.8): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", String(stroke));
  svg.setAttribute("aria-hidden", "true");
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.appendChild(p);
  }
  return svg;
}

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** True while an input method (Japanese/Chinese/Korean, dead key, press-and-hold) owns this keydown.
 *  Checks keyCode === 229 for Safari, which fires the Enter that ends a composition after compositionend. */
export function isImeEvent(e: KeyboardEvent): boolean {
  return Boolean(e.isComposing || e.keyCode === 229);
}

/** Normalized lowercase shortcut key: falls back to physical e.code (KeyA..KeyZ) ONLY when e.key is a single
 *  non-ASCII character (Cyrillic, Greek, Arabic, Hebrew, Thai, or macOS Cmd+Option) — never for ASCII punctuation
 *  such as AZERTY "," on KeyM or Dvorak ";" on KeyZ. */
export function shortcutKey(e: {
  key: string;
  code?: string;
  metaKey?: boolean;
  altKey?: boolean;
}): string {
  const code = e.code ?? "";
  if (e.metaKey && e.altKey && /^Key[A-Z]$/.test(code)) return code.slice(3).toLowerCase();
  if (/^Key[A-Z]$/.test(code) && e.key.length > 0 && Array.from(e.key).length === 1 && e.key.charCodeAt(0) > 127) {
    return code.slice(3).toLowerCase();
  }
  return e.key.toLowerCase().replace("arrow", "").replace(" ", "space");
}

export const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);
/** True when Windows/Linux AltGr is active. On macOS only getModifierState("AltGraph") counts; off macOS an
 *  ASCII letter (a-z) is never AltGr (so Dvorak Ctrl+Alt+P / AZERTY Ctrl+Alt+A keep working) unless AltGraph is set. */
export function isAltGr(e: {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  getModifierState?: (k: string) => boolean;
}, onMac = isMac): boolean {
  if (e.getModifierState?.("AltGraph")) return true;
  if (onMac) return false;
  if (e.ctrlKey && e.altKey && !e.metaKey && e.key.length > 0 && Array.from(e.key).length === 1 && !/^[a-zA-Z]$/.test(e.key)) {
    const code = e.code ?? "";
    if (/^Digit[0-9]$/.test(code) && e.key === code.slice(5)) return false;
    return true;
  }
  return false;
}

/** Slice at most `max` UTF-16 code units without splitting a surrogate pair (never leaves a lone high surrogate). */
export function safeSlice(s: string, max: number): string {
  if (s.length <= max) return s;
  const end = max > 0 && s.charCodeAt(max - 1) >= 0xd800 && s.charCodeAt(max - 1) <= 0xdbff ? max - 1 : max;
  return s.slice(0, end);
}
