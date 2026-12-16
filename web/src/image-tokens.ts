// A number indexes pictures only, in wire order. Textarea offsets are UTF-16.
export function imageTokens(text: string, count: number) {
  if (!count) return [];
  return Array.from(text.matchAll(/\[Image ([1-9]\d*)\]/g), (m) => ({
    start: m.index, end: m.index + m[0].length, n: Number(m[1]),
  })).filter(({ n }) => n <= count);
}

export function insertImage(text: string, at: number, n: number) {
  const left = text.slice(0, at), right = text.slice(at);
  const before = left && !/[\s([{]$/.test(left) ? " " : "";
  const after = /^[\s.,!?)\]}]/.test(right) ? "" : " ";
  const value = left + before + `[Image ${n}]` + after;
  return { text: value + right, caret: value.length };
}

export function lostImages(old: string, text: string, count: number): Set<number> {
  const removed = new Set(imageTokens(old, count).map(({ n }) => n));
  for (const { n } of imageTokens(text, count)) removed.delete(n);
  return removed;
}

export function discardImages(text: string, caret: number, count: number, removed: Set<number>) {
  for (const token of imageTokens(text, count).reverse()) {
    const { start, n } = token;
    let end = token.end;
    const next = n - [...removed].filter((k) => k < n).length;
    const replacement = removed.has(n) ? "" : `[Image ${next}]`;
    if (!replacement && (start === 0 || text[start - 1] === " ") && text[end] === " ") end++;
    if (caret >= end) caret += replacement.length - (end - start);
    else if (caret > start) caret = start;
    text = text.slice(0, start) + replacement + text.slice(end);
  }
  if (text[caret] === " " && (caret === 0 || text[caret - 1] === " ")) {
    text = text.slice(0, caret) + text.slice(caret + 1);
  }
  return { text, caret };
}
