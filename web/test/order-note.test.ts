import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { interpolate, orderNote } from "../src/i18n-format";

// the real catalogs: the hub writes these lines in English (native/host/src/settings/order.rs, order_files.rs), the page says them in its language
const root = join(import.meta.dir, "..", "..");
function catalog(lang: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of readFileSync(join(root, "i18n", `${lang}.msg`), "utf8").split("\n")) {
    const at = line.indexOf(" = ");
    if (at > 0 && !line.startsWith("#")) out[line.slice(0, at)] = line.slice(at + 3);
  }
  return out;
}
const CATALOGS = { en: catalog("en"), es: catalog("es"), ja: catalog("ja") };
/** trs() in src/i18n.ts for these lines: a fixed text by its key, one with values read back. */
function said(l: "en" | "es" | "ja", english: string): string {
  const note = orderNote(CATALOGS.en, english);
  const key = note?.key ?? Object.keys(CATALOGS.en).find((k) => k.startsWith("order.note.") && CATALOGS.en[k] === english);
  return key ? interpolate(CATALOGS[l][key], note?.vars) : english;
}

const LINES: [string, string, Record<string, string>][] = [
  ["changed", "Not sent: in mfg/1 these files are no longer as you approved them: b/bom.csv, b/a.drl.", { dir: "mfg/1", files: "b/bom.csv, b/a.drl" }],
  ["changed.more", "Not sent: in mfg/1 these files are no longer as you approved them: 1.drl, 2.drl, 3.drl, 4.drl, 5.drl and 2 more.", { dir: "mfg/1", files: "1.drl, 2.drl, 3.drl, 4.drl, 5.drl", n: "2" }],
  ["space", "Not sent: there is not enough space on the disk for a private copy of the files (65 MB needed, 3 MB free).", { need: "65", free: "3" }],
  ["copy", "Not sent: a file could not be copied for sending: a.drl could not be read (Permission denied (os error 13)).", { why: "a.drl could not be read (Permission denied (os error 13))" }],
  ["check", "Not sent: the last check of the files found a problem: b: a ? (x) $& {why} [y].", { why: "b: a ? (x) $& {why} [y]" }],
  ["refused", "Not sent for a quote: the order server did not take the files: unknown file type.", { why: "unknown file type" }],
  ["old", "", {}], ["stopped", "", {}], ["lost", "", {}], ["unreached", "", {}], ["unclear", "", {}],
];
test("what became of an order's files is said in the page's language, with the names and reasons in it", () => {
  for (const [key, line, vars] of LINES) for (const l of ["en", "es", "ja"] as const) {
    const en = line || CATALOGS.en[`order.note.${key}`];
    const want = CATALOGS[l][`order.note.${key}`].replace(/\{(\w+)\}/g, (_, k: string) => vars[k]);
    expect(said(l, en)).toBe(want);
  }
});
test("another line that only starts the same stays as it came", () => {
  for (const x of ["Not sent: ", "Not sent: something else.", "He said: Not sent for a quote: the order server did not take the files: x."]) expect(said("ja", x)).toBe(x);
});
