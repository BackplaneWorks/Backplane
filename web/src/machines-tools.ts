// Settings › Machines: whether the bot may run builds and tools on a machine, as the hub's read-only mirror says it (net/machinespage.rs
// `mirror`: each machine's optional `tools`, the sentence alone, in the hub's English). A browser only shows it: the answer is changed on
// the computer or the phone. The sentence is drawn in the person's language through the same two catalog messages the phones use.
import { t } from "./i18n";

/** The two sentences the hub writes, as the catalog has them in English: `{bot}` is the bot's name, `{name}` the machine's. */
const SENTENCES: Array<{ en: string; say: (vars: Record<string, string>, english: string) => string }> = [
  { en: "{bot} cannot run builds and tools on {name}", say: (v, e) => t("android.hub.tools.cannot.run.builds.and.tools", e, v) },
  { en: "{bot} can run builds and tools on {name}", say: (v, e) => t("android.hub.tools.can.run.builds.and.tools", e, v) },
];
const PATTERNS = SENTENCES.map((s) => ({
  // the English with its two names taken out again: "{bot} can run builds and tools on {name}" -> /^(.+?) can run builds and tools on (.+)$/
  re: new RegExp("^" + s.en.replace(/[.*+?^$()|[\]\\]/g, "\\$&").replace("{bot}", "(?<bot>.+?)").replace("{name}", "(?<name>.+)") + "$"),
  say: s.say,
}));

/** The hub's sentence in the language in force; a sentence that is neither of the two comes back as the hub wrote it. */
export function toolsSentence(english: string): string {
  const text = english.trim();
  for (const p of PATTERNS) {
    const m = p.re.exec(text);
    if (m?.groups) return p.say({ bot: m.groups.bot, name: m.groups.name }, text);
  }
  return text;
}

/** The sentence under each machine of the page's list, in the list's order ("" where the hub says none): `machines` is the home object's
 * own array, and a row without a name is no machine of the list (settings-model.ts `machinesView` drops it the same way). */
export function machineToolsLines(machines: unknown): string[] {
  if (!Array.isArray(machines)) return [];
  const out: string[] = [];
  for (const m of machines) {
    if (!m || typeof m !== "object") continue;
    const o = m as Record<string, unknown>;
    if (typeof o.name !== "string" || !o.name.trim()) continue;
    out.push(typeof o.tools === "string" ? toolsSentence(o.tools) : "");
  }
  return out;
}

/** The line under a machine's note: words alone, in the note's own quiet style; nothing in it to press or type in. */
export function machineToolsLine(text: string): HTMLElement {
  const n = document.createElement("div");
  n.className = "bp-settings-row-detail bp-machines-note";
  n.setAttribute("data-testid", "machines-machine-tools");
  n.textContent = text;
  return n;
}
