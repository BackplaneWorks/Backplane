// A long page's outline, cut to what an agent can read.
export const MAX_OUTLINE = 60_000;
const MAX_CONTROLS = 20_000;

// what a page is worked with first, then the links; each needs a ref to be clicked by
const CONTROL = /^\s*- (button|textbox|searchbox|combobox|listbox|checkbox|radio|switch|slider|spinbutton|tab|menuitem\w*|option)\b.*\[ref=/;
const LINK = /^\s*- link\b.*\[ref=/;

export interface CutOutline { outline: string; outlineCut?: string; outlineControls?: string }

/** The lines of `full` from line `from` (1 is the first) up to `max` characters. When it does not end there, `outlineCut` says so
 *  and how to go on, and on the first part `outlineControls` lists the controls further down, then the links, so few refs are lost. */
export function cutOutline(full: string, from = 1, max = MAX_OUTLINE): CutOutline {
  if (from <= 1 && full.length <= max) return { outline: full };
  const lines = full.split("\n");
  const start = Math.min(Math.max(0, Math.floor(from) - 1), lines.length);
  const room = start === 0 ? max - Math.min(MAX_CONTROLS, max / 3) : max;
  let end = start, used = 0;
  while (end < lines.length && used + lines[end].length + 1 <= room) used += lines[end++].length + 1;
  // one line longer than the whole room: its beginning, never nothing
  const outline = end === start && end < lines.length ? lines[end++].slice(0, room) : lines.slice(start, end).join("\n");
  if (end >= lines.length) return { outline, ...(start > 0 ? { outlineCut: `outline lines ${Math.min(start + 1, lines.length)} to ${lines.length} of ${lines.length}, the last part` } : {}) };
  const next = `for the rest call the snapshot again with outlineFrom ${end + 1}`;
  if (start > 0) return { outline, outlineCut: `outline cut at line ${end} of ${lines.length}: ${next}` };
  const rest = lines.slice(end), controls = rest.filter((l) => CONTROL.test(l)), links = rest.filter((l) => LINK.test(l));
  let left = max - used, shown = 0; const kept: string[] = [];
  for (const l of [...controls, ...links]) {
    const t = l.trim().replace(/:$/, "");
    if (t.length + 1 > left) break;
    kept.push(t); left -= t.length + 1; shown++;
  }
  return {
    outline,
    outlineCut: `outline cut at line ${end} of ${lines.length}: ${next}. outlineControls has ${shown} of the ${controls.length + links.length} controls and links further down; their refs work too`,
    outlineControls: kept.join("\n"),
  };
}
