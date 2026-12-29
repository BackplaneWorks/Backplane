// The three pages of setup as the hub sends them (native/host/src/present/onboard.rs), for the unit tests and the pictures.
import type { OnboardAgent, OnboardExample, OnboardTool, OnboardTour } from "../src/onboard";

const steps = (at: number) => ["Tools and agents", "Create a project", "Meet your bots"].map((title, i) =>
  ({ id: ["setup", "project", "bots"][i], title, state: i < at ? "done" : "todo" }));
const install = (id: string) => [{ label: "Install", action: "ob-install", value: id, on: false }];
const tool = (id: string, name: string, desc: string, got?: { version: string; path: string }): OnboardTool =>
  ({ id, name, desc, state: got ? "ready" : "missing", version: got?.version ?? "", path: got?.path ?? "", note: "", progress: null, buttons: got ? [] : install(id) });
const models = (...names: string[]) => names.map((name) => ({ id: name.toLowerCase(), name }));
const missing = (id: string, name: string): OnboardAgent =>
  ({ id, name, logo: id, installed: false, working: false, setup: false, state: "missing", status: "Not installed", models: [], accounts: [], buttons: install(id) });
const star = (p: string, id: string) => ({ label: "Make this default", action: "ob-star", value: `${p}|${id}|1`, on: false });

const example = (id: string, title: string, electronics: string, simulation: string, mechanics: string): OnboardExample =>
  ({ id, title, on: false, action: "ob-example", value: id, parts: [{ kind: "electronics", text: electronics }, { kind: "simulation", text: simulation }, { kind: "mechanics", text: mechanics }] });

const page = (at: number, more: Partial<OnboardTour>): OnboardTour => ({
  id: ["setup", "project", "bots"][at], step: at, count: 3, counter: `${at + 1} of 3`, title: "", body: "",
  next: "Continue", back: "Back", skip: "", end: "", first: at === 0, gate: { ok: true, text: "" }, steps: steps(at), ...more,
});
const head = {
  title: "Backplane uses your agents to design hardware",
  refresh_action: "ob-check",
  extras: [{ label: "Share anonymous usage", note: "Counts of what is used, never your designs.", buttons: [{ label: "On", action: "ob-usage", value: "off", on: true }] }],
};

export const gated: OnboardTour = page(0, {
  ...head,
  gate: { ok: false, text: "Set up at least one agent to continue." },
  tools: [
    { id: "electronics", title: "Electronics", items: [tool("kicad", "KiCad", "Schematics and boards"), tool("tscircuit", "tscircuit", "Circuits written in TypeScript"), tool("kicad-blood", "KiCad Blood", "Backplane's own faster KiCad")] },
    { id: "mechanical", title: "Mechanical CAD", items: [tool("solidcraft", "SolidCraft", "Parametric 3D parts"), tool("freecad", "FreeCAD", "Open source 3D CAD")] },
  ],
  agents: [
    { id: "claude", name: "Claude Code", logo: "claude", installed: true, working: true, setup: false, state: "signin", status: "Sign in to use it", models: models("Opus 5.6", "Sonnet 5.6", "Haiku 5.5"), accounts: [], buttons: [{ label: "Sign in", action: "ob-connect", value: "claude", on: true }] },
    missing("codex", "Codex"), missing("antigravity", "Antigravity"), missing("grok", "Grok Build"), missing("muse", "Muse Code"), missing("opencode", "OpenCode"), missing("pi", "Pi"), missing("deepseek", "DeepSeek Harness"), missing("omp", "Oh My Pi"),
  ],
});

export const configured: OnboardTour = page(0, {
  ...head,
  tools: [
    { id: "electronics", title: "Electronics", items: [
      tool("kicad", "KiCad", "Schematics and boards", { version: "10.0.1", path: "/usr/bin/kicad" }),
      tool("tscircuit", "tscircuit", "Circuits written in TypeScript"),
      { ...tool("kicad-blood", "KiCad Blood", "Backplane's own faster KiCad"), state: "installing", progress: 0.42, note: "Downloading, 42%", buttons: [] },
    ] },
    { id: "mechanical", title: "Mechanical CAD", items: [
      tool("solidcraft", "SolidCraft", "Parametric 3D parts", { version: "0.9.2", path: "~/.local/share/solidcraft/bin/solidcraft" }),
      tool("freecad", "FreeCAD", "Open source 3D CAD", { version: "1.0.2", path: "/usr/bin/freecad" }),
    ] },
  ],
  agents: [
    { id: "claude", name: "Claude Code", logo: "claude", installed: true, working: true, setup: true, state: "ready", status: "Ready", models: models("Opus 5.6", "Sonnet 5.6", "Haiku 5.5"), buttons: [], accounts: [
      { id: "claude-work", label: "ann@example.com", detail: "Max plan", ready: true, default: true, star: null },
      { id: "claude-2", label: "Claude 2", detail: "Pro plan", ready: true, default: false, star: star("claude", "2") },
    ] },
    { id: "codex", name: "Codex", logo: "codex", installed: true, working: true, setup: true, state: "ready", status: "Ready", models: models("GPT-6.3 Astra", "GPT-6.3"), buttons: [], accounts: [
      { id: "codex-1", label: "ann@example.com", detail: "ChatGPT Plus", ready: true, default: false, star: star("codex", "1") },
    ] },
    { id: "antigravity", name: "Antigravity", logo: "antigravity", installed: true, working: true, setup: false, state: "signin", status: "Sign in to use it", models: models("Gemini 4 Neon"), accounts: [], buttons: [{ label: "Sign in", action: "ob-connect", value: "antigravity", on: true }] },
    missing("grok", "Grok Build"), missing("muse", "Muse Code"), missing("opencode", "OpenCode"),
  ],
});

export const project: OnboardTour = page(1, {
  title: "Create your first project", body: "A project is a folder on this computer. Your designs, files and threads stay in it.", next: "Create project",
  project: {
    fields: [
      { name: "obname", label: "Name", hint: "First board", value: "First board" },
      { name: "obproject", label: "Folder", hint: "Folder", value: "/home/ann/Backplane/first-board" },
    ],
    prompt: { name: "obprompt", label: "What do you want to build?", hint: "Describe the electronics, the simulation and the mechanical parts.", note: "Optional. Leave it blank for an empty project.", value: "", secret: false, lines: 6 },
    examples: [
      example("air", "Air quality sensor", "ESP32-C6, CO2 sensor, USB-C charging", "SPICE on the supply, battery life", "Vented snap-fit case"),
      example("motor", "Brushless motor driver", "STM32G4, gate driver, six MOSFETs", "SPICE switching, MOSFET temperatures", "Finned aluminum case"),
      example("tracker", "LoRa GPS tracker", "LoRa radio, GPS, solar charging", "EM on the antenna, matching network", "Sealed outdoor case"),
    ],
    error: "", existing: null,
  },
});

export const bots: OnboardTour = page(2, {
  title: "Meet your bots", next: "Create bot", skip: "Skip for now", skip_action: "ob-skip-bot",
  bots: [
    { id: "orders", title: "Prepare orders", body: "Quotes boards and parts, checks stock, and asks you before anything is bought." },
    { id: "email", title: "Watch your email", body: "Reads what the fab and suppliers send, and tells you what needs an answer." },
    { id: "followup", title: "Follow up", body: "Comes back to unfinished threads and tasks, so nothing is forgotten." },
    { id: "coordinate", title: "Coordinate the work", body: "Starts threads, hands tasks to agents, and reports when they are done." },
  ],
  name_field: { name: "obubername", label: "Name your first bot", hint: "Assistant", value: "", error: "" },
  cat: {
    kind: "cat", label: "Name", act: "ob-uber", color: "", blank: "Assistant",
    fields: [{ name: "obubername", hint: "Assistant", value: "" }, { name: "obubercustom", hint: "#rrggbb", value: "" }],
    presets: [{ name: "Ginger", color: "#e8954a" }, { name: "Mint", color: "#7fc8a9" }],
    words: { color: "Colour", own: "Its own", custom: "Custom" },
  },
  manage: null,
});
