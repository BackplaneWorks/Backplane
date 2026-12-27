// Pure literal placeholder interpolation + minimal ICU plural support for i18n messages.
// Single-pass regex + function replacer guarantees:
// 1. Replacement values containing `$&`, `$$`, `` $` ``, or `$'` are inserted verbatim.
// 2. A placeholder token inside one variable's value is never substituted by another variable.
function resolvePlurals(template: string, vars: Record<string, string | number>): string {
  let out = "";
  let i = 0;
  while (i < template.length) {
    const start = template.indexOf("{", i);
    if (start < 0) { out += template.slice(i); break; }
    out += template.slice(i, start);
    const m = /^\{([a-zA-Z0-9_.-]+),\s*plural,\s*/.exec(template.slice(start));
    if (!m) { out += "{"; i = start + 1; continue; }
    const varName = m[1];
    let p = start + m[0].length;
    const branches: Record<string, string> = {};
    while (p < template.length && template[p] !== "}") {
      while (p < template.length && /\s/.test(template[p])) p++;
      if (template[p] === "}") break;
      const selStart = p;
      while (p < template.length && !/[\s{}]/.test(template[p])) p++;
      const sel = template.slice(selStart, p);
      while (p < template.length && /\s/.test(template[p])) p++;
      if (template[p] !== "{") break;
      p++;
      let depth = 1;
      const bodyStart = p;
      while (p < template.length && depth > 0) {
        if (template[p] === "{") depth++;
        else if (template[p] === "}") depth--;
        if (depth > 0) p++;
      }
      branches[sel] = template.slice(bodyStart, p);
      if (template[p] === "}") p++;
    }
    if (template[p] === "}") p++;
    const rawVal = vars[varName];
    const num = typeof rawVal === "number" ? rawVal : Number(rawVal ?? 0);
    const chosen = branches[`=${num}`] ?? (num === 1 ? branches.one : undefined) ?? branches.other ?? "";
    out += chosen.replace(/#/g, String(num));
    i = p;
  }
  return out;
}

export function interpolate(template: string, vars?: Record<string, string | number>): string {
  if (!vars) return template;
  const expanded = template.includes(", plural,") ? resolvePlurals(template, vars) : template;
  return expanded.replace(/\{([a-zA-Z0-9_.-]+)\}/g, (match, key: string) =>
    Object.prototype.hasOwnProperty.call(vars, key) ? String(vars[key]) : match,
  );
}

/** The folder named by the hub's words for a project's folder that does not answer (native/host/src/files/reach.rs), null for any other text. */
export function silentFolder(english: string): string | null {
  return /^This project's folder does not answer: (.+)\. Is its drive connected\?$/s.exec(english)?.[1] ?? null;
}
