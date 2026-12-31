// What a selection over several blocks copies as text: a line between blocks, a line per table row with a tab between its cells, a reference
// chip as its word, and neither the buttons nor a code block's language. Used by the chat and the swarm board, whose selections hold those.

const LEFT_OUT = "[data-bp-no-copy],.bp-code-lang,.bp-entry-act";
/** With an empty line around them, as a browser copies them. */
const APART = /^(P|H[1-6]|PRE|TABLE|UL|OL|BLOCKQUOTE)$/;
const INLINE = /^(A|ABBR|B|BUTTON|CODE|DEL|EM|I|IMG|INPUT|KBD|LABEL|MARK|S|SMALL|SPAN|STRONG|SUB|SUP|SVG|TIME|U|VAR)$/i;

/** The text of `range`, or null when the browser's own copy says it right: nothing in it has to be left out or put in words. */
export function selectionText(range: Range): string | null {
  const frag = range.cloneContents();
  const chips = frag.querySelectorAll(".bp-ref-chip[data-ref-word]");
  const out = frag.querySelectorAll(LEFT_OUT);
  if (!chips.length && !out.length) return null;
  for (const el of out) el.remove();
  for (const chip of chips) chip.replaceWith(chip.getAttribute("data-ref-word") || chip.textContent || "");
  return blockText(frag);
}

function blockText(top: Node): string {
  let text = "", lines = 0;
  const say = (s: string) => {
    if (!s) return;
    if (text) text += "\n".repeat(lines);
    lines = 0;
    text += s;
  };
  const walk = (node: Node, inList: boolean) => {
    for (const n of node.childNodes) {
      const tag = n.nodeName;
      if (n.nodeType === Node.TEXT_NODE) say(n.nodeValue ?? "");
      else if (tag === "BR") say("\n");
      else if (tag === "TD" || tag === "TH") {
        // the cell stays on its row's line
        const cell = blockText(n).replace(/\s*\n\s*/g, " ");
        say((n.previousSibling ? "\t" : "") + cell);
      } else if (INLINE.test(tag)) walk(n, inList);
      else {
        const list = tag === "UL" || tag === "OL", gap = APART.test(tag) && !(list && inList) ? 2 : 1;
        lines = Math.max(lines, gap);
        walk(n, inList || list);
        lines = Math.max(lines, gap);
      }
    }
  };
  walk(top, false);
  return text;
}
