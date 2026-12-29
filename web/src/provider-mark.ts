// A provider by its mark and colour: the model button of the composer and the lines of the usage charts.
// @ts-ignore virtual module injected by web/build.ts
import { PROVIDER_MARKS } from "virtual:provider-marks";

const TOOL_LOGOS = ["kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad"];

/** A design tool's own logo (assets/tools, served as /assets/tool-<id>.svg), or null for a tool without one here. */
export function makeToolLogo(id: string): HTMLImageElement | null {
  if (!TOOL_LOGOS.includes(id)) return null;
  const img = document.createElement("img");
  img.src = `/assets/tool-${id}.svg`;
  img.alt = "";
  img.className = "bp-tool-logo";
  img.setAttribute("data-logo", id);
  return img;
}

const SVG_NS = "http://www.w3.org/2000/svg";

export function providerBadge(provider?: string): { mark?: string; glyph: string; color: string; title: string } {
  const p = (provider || "").toLowerCase();
  if (p.includes("claude") || p.includes("anthropic")) return { mark: "claude", glyph: "A", color: "#d97757", title: "Claude" };
  if (p.includes("codex") || p.includes("openai")) return { mark: "codex", glyph: "O", color: "#10a37f", title: "Codex" };
  if (p.includes("gemini") || p.includes("antigravity") || p === "agy") return { mark: "antigravity", glyph: "G", color: "#4285f4", title: "Antigravity" };
  if (p.includes("grok")) return { mark: "grok", glyph: "X", color: "#6b7280", title: "Grok" };
  if (p.includes("muse")) return { mark: "muse", glyph: "M", color: "#8b5cf6", title: "Muse" };
  if (p.includes("opencode")) return { mark: "opencode", glyph: "C", color: "#2563eb", title: "OpenCode" };
  if (p.includes("deepseek")) return { mark: "deepseek", glyph: "D", color: "#4d6bfe", title: "DeepSeek" };
  if (p.includes("omp") || p.includes("oh-my-pi")) return { mark: "omp", glyph: "Ω", color: "#c026d3", title: "Oh My Pi" };
  if (p === "pi" || p.startsWith("pi/") || p.startsWith("@pi")) return { mark: "pi", glyph: "π", color: "#db2777", title: "Pi" };
  return { glyph: "●", color: "var(--accent)", title: provider || "Model" };
}

export function makeProviderMarkSvg(mark: string): SVGSVGElement | null {
  const info = PROVIDER_MARKS[mark];
  if (!info || !info.d) return null;
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", info.viewBox || "0 0 24 24");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("fill", "currentColor");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(SVG_NS, "path");
  path.setAttribute("d", info.d);
  svg.appendChild(path);
  return svg;
}
