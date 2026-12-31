import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";

// The hub's own snapshots (test/mobile/term_snapshot_cases.json, written by native/host/src/term/tests.rs) in the xterm.js the app ships: the screen, the cursor
// and the older lines, none twice. The other tests put a stand-in in xterm's place, for the whole run: the query asks for the real one.
type Run = [text: string, fg: number, bg: number, style: number];
type Step = { after: string; frames: { b: string; reset?: [number, number] }[]; want: { alt: boolean; size: [number, number]; cursor: [number, number, number]; screen: Run[][]; older: string[]; olderLook?: Run[][] } };
const cases: { name: string; steps: Step[] }[] = JSON.parse(readFileSync(new URL("../../test/mobile/term_snapshot_cases.json", import.meta.url), "utf8"));
const FG = 14277092, BG = 855826; // the hub's names for "no colour set"
const real = "../vendor/xterm/xterm.js?real";
const { Terminal } = await import(real);

type Seen = { ch: string; fg: number | null; bg: number | null; style: number };
/** A row's characters and their look; null is a colour that is the theme's in the web app (the sixteen and the palette) or that xterm works out itself (turned, dim). */
function seen(line: any, cols: number): Seen[] {
  const out: Seen[] = [];
  for (let x = 0; x < cols; x += Math.max(1, line.getCell(x).getWidth())) {
    const c = line.getCell(x), own = c.isInverse() || c.isDim();
    out.push({ ch: c.getChars() || " ", fg: own ? null : c.isFgRGB() ? c.getFgColor() : c.isFgDefault() ? FG : null, bg: own ? null : c.isBgRGB() ? c.getBgColor() : c.isBgDefault() ? BG : null, style: (c.isBold() ? 1 : 0) + (c.isUnderline() ? 2 : 0) });
  }
  return out;
}
const meant = (runs: Run[]): Seen[] => runs.flatMap(([text, fg, bg, style]) => [...text].map((ch) => ({ ch, fg, bg, style })));
/** Where the two differ. Blank cells at the end of a row are left out by the hub. */
function wrong(got: Seen[], want: Seen[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < Math.max(got.length, want.length); i++) {
    const g = got[i], w = want[i];
    if (!w) { if (g.ch !== " " || (g.bg !== null && g.bg !== BG)) out.push(`${i}: ${JSON.stringify(g)} is too much`); }
    else if (!g || g.ch !== w.ch || (g.fg !== null && g.fg !== w.fg) || (g.bg !== null && g.bg !== w.bg) || g.style !== w.style) out.push(`${i}: ${JSON.stringify(g)}, not ${JSON.stringify(w)}`);
  }
  return out;
}

test("every snapshot of the hub gives its screen and its older lines once", async () => {
  expect(cases.length).toBeGreaterThanOrEqual(12);
  // one terminal for every case, as a page that changes from terminal to terminal
  const term = new Terminal({ cols: 80, rows: 24, scrollback: 5000, allowProposedApi: true });
  for (const c of cases) for (const { after, frames, want } of c.steps) {
    for (const f of frames) {
      if (f.reset) { term.resize(...f.reset); term.reset(); }
      await new Promise<void>((done) => term.write(new Uint8Array(Buffer.from(f.b, "base64")), done));
    }
    const name = `${c.name} / ${after}`, b = term.buffer.active;
    const plain = (runs: Run[]) => runs.map((r) => r[0]).join("").trimEnd();
    expect([name, b.type === "alternate", Math.min(b.cursorX, term.cols - 1), b.cursorY, term._core.coreService.isCursorHidden ? 0 : 1]).toEqual([name, want.alt, ...want.cursor]);
    // under a full-screen program the older lines stay in the normal buffer
    const n = term.buffer.normal, older = Array.from({ length: n.baseY }, (_, y) => y);
    // xterm.js counts an emoji as one column where the hub counts two, in the program's own output as well: what follows it is a column off, and a long row
    // breaks a character later. Where one is, the characters are compared in their order without the blanks, and the older ones whatever row they are on.
    const emoji = (r: Run[]) => /\p{Emoji_Presentation}/u.test(plain(r)), tight = (r: Seen[]) => r.filter((c) => c.ch !== " ");
    const cells = (buf: any, y: number) => seen(buf.getLine(y), term.cols);
    if (want.olderLook?.some(emoji)) expect([name, ...wrong(tight(older.flatMap((y) => cells(n, y))), tight(want.olderLook.flatMap(meant)))]).toEqual([name]);
    else {
      expect([name, older.length, ...older.map((y) => n.getLine(y).translateToString(true).trimEnd())]).toEqual([name, want.older.length, ...want.older.map((l) => l.trimEnd())]);
      expect([name, ...(want.olderLook ?? []).flatMap((r, y) => wrong(cells(n, y), meant(r)))]).toEqual([name]);
    }
    want.screen.forEach((r, y) => {
      const got = cells(b, b.baseY + y);
      expect([name, `row ${y}`, ...(emoji(r) ? wrong(tight(got), tight(meant(r))) : wrong(got, meant(r)))]).toEqual([name, `row ${y}`]);
    });
  }
});
