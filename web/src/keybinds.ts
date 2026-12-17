export interface Binding {
  id: string;
  title: string;
  detail: string;
  keywords?: string;
  key: string;
  scope: string;
  category: string;
  conflict?: string;
  editor?: boolean;
  fixed?: boolean;
  modified: boolean;
}
interface Snapshot {
  rows: Binding[];
  status: Record<string, string>;
}
type Rpc = (method: string, params: object) => Promise<unknown>;
let rpc: Rpc;
let state: Snapshot = { rows: [], status: {} };
const mac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);
const display = (s: string) =>
  s
    .replace(/--$/, "-−")
    .replace("secondary", mac ? "⌘" : "Ctrl")
    .replace("super", "⌘")
    .split("-")
    .map((k) =>
      k.length === 1
        ? k.toUpperCase()
        : k.slice(0, 1).toUpperCase() + k.slice(1),
    )
    .join("+");
function chord(s: string) {
  return s
    .replace("secondary", mac ? "super" : "ctrl")
    .split("-")
    .sort()
    .join("-");
}
function pressed(e: KeyboardEvent) {
  const key = e.key.toLowerCase().replace("arrow", "").replace(" ", "space");
  return [
    e.metaKey && "super",
    e.ctrlKey && "ctrl",
    e.altKey && "alt",
    e.shiftKey && "shift",
    key,
  ]
    .filter(Boolean)
    .join("-");
}
export function matchesKey(e: KeyboardEvent, id: string, fallback: string) {
  return (
    chord(pressed(e)) ===
    chord(state.rows.find((r) => r.id === id)?.key ?? fallback)
  );
}
export function shortcut(id: string, fallback?: string) {
  const row = state.rows.find((r) => r.id === id);
  return row ? display(row.key) : fallback;
}
export function matchQuery(row: Binding, q: string) {
  const text = [
    row.title,
    row.detail,
    row.category,
    row.scope,
    row.id,
    row.key,
    row.key.replace("secondary", "cmd").replaceAll("-", "+"),
    display(row.key),
    row.keywords,
  ]
    .join(" ")
    .toLowerCase();
  return q
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .every((t) => text.includes(t));
}
let refreshView = () => {};
let version = 0;
async function refresh() {
  const n = ++version;
  const data = (await rpc("keybinds.list", { mac })) as Snapshot;
  if (
    n === version &&
    JSON.stringify([data.rows, data.status]) !==
      JSON.stringify([state.rows, state.status])
  ) {
    if (
      data.status.SolidCraft &&
      data.rows.some((r) => r.scope === "SolidCraft")
    ) {
      try {
        syncSolidCraft(window.localStorage, data.rows);
      } catch {
        data.status.SolidCraft = "Browser preferences unavailable";
      }
    }
    state = data;
    refreshView();
  }
}
export function connectKeys(call: Rpc) {
  rpc = call;
  const update = () => {
    if (!document.hidden) void refresh().catch(() => {});
  };
  window.addEventListener("focus", update);
  window.setInterval(update, 3000);
  update();
}
function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  text = "",
  cls = "",
) {
  const node = document.createElement(tag);
  node.textContent = text;
  node.className = cls;
  return node;
}
function button(name: string, action: () => void, on = false) {
  const b = el("button", name, on ? "active" : "");
  b.type = "button";
  b.onclick = action;
  return b;
}
export function keybindPage() {
  const root = el("div", "", "kb"),
    tools = el("div", "", "kb-tools"),
    tabs = el("div", "", "kb-tools"),
    search = el("input"),
    info = el("div", "", "kb-info"),
    list = el("div");
  const scopes = [
    "All",
    "Global",
    "Chat",
    "Viewer",
    "Files & Terminal",
    "KiCad",
    "SolidCraft",
  ];
  let scope = "All",
    modified = false,
    conflicts = false,
    rec: Binding | undefined;
  search.type = "search";
  search.placeholder =
    "Search actions or keys   ·   rotate, new thread, Ctrl+K";
  search.setAttribute("aria-label", "Search shortcuts");
  const mod = button("Modified", () => {
    modified = !modified;
    draw();
  });
  const conflictFilter = button("Conflicts", () => {
    conflicts = !conflicts;
    draw();
  });
  const reset = button("Reset all", () => {
    if (confirm("Restore default shortcuts for " + scope + "?"))
      void save({ reset: scope });
  });
  tools.append(search, mod, reset);
  const head = el("div", "", "kb-head");
  head.append(tools, tabs, info);
  root.append(head, list);
  info.setAttribute("role", "status");
  async function save(params: object) {
    try {
      await rpc("keybinds.set", { ...params, mac });
      rec = undefined;
      await refresh();
      draw();
    } catch (err) {
      info.textContent = String(err);
    }
  }
  function draw() {
    reset.textContent = scope === "All" ? "Reset all" : "Reset scope";
    mod.classList.toggle("active", modified);
    tabs.replaceChildren(
      ...scopes.map((s) =>
        button(
          s,
          () => {
            scope = s;
            rec = undefined;
            draw();
          },
          scope === s,
        ),
      ),
    );
    if (conflicts || state.rows.some((r) => r.conflict)) {
      tabs.append(conflictFilter);
      conflictFilter.classList.toggle("active", conflicts);
    }
    const rank = (r: Binding) =>
      scopes.indexOf(r.scope) * 10 +
      (r.id === "new" ? 0 : r.id === "palette" ? 1 : 2);
    const rows = state.rows
      .filter(
        (r) =>
          (!conflicts || r.conflict) &&
          (scope === "All" || scope === r.scope) &&
          (!modified || r.modified) &&
          matchQuery(r, search.value),
      )
      .sort((a, b) => rank(a) - rank(b));
    info.textContent = rec
      ? "Press keys…   ·   Esc to cancel   ·   Backspace to clear"
      : scope in state.status
        ? scope +
          "   ·   " +
          state.status[scope] +
          "   ·   Reopen the editor to apply changes"
        : rows.length + " actions   ·   Click a shortcut to change it";
    list.replaceChildren();
    if (!rows.length) list.append(el("p", "No matching shortcuts"));
    for (const r of rows) {
      const row = el(
        "div",
        "",
        "kb-row" + (rec?.id === r.id ? " recording" : ""),
      );
      const label = el("div");
      label.append(
        el("strong", (r.modified ? "•  " : "") + r.title),
        el("small", r.conflict ? "Also used in " + r.conflict : r.detail),
      );
      const keys = button("", () => {
        rec = r;
        draw();
      });
      keys.disabled = !!r.fixed;
      keys.className = "kb-keys";
      keys.setAttribute("aria-label", "Change " + r.title);
      const caps =
        rec?.id === r.id
          ? ["Press keys…"]
          : r.key
            ? display(r.key).split("+")
            : ["Add key"];
      keys.append(...caps.map((k) => el("kbd", k)));
      row.append(
        label,
        el("small", r.editor ? r.category : r.scope),
        keys,
        r.modified
          ? button("Reset", () => void save({ id: r.id }))
          : el("small", r.fixed ? "Fixed" : ""),
      );
      list.append(row);
    }
    search.oninput = () => {
      rec = undefined;
      draw();
    };
    search.onkeydown = (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        rec = rows.find((r) => !r.fixed);
        draw();
      }
    };
  }
  const controller = new AbortController();
  window.addEventListener(
    "keydown",
    (e) => {
      if (!rec || !root.isConnected) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === "Escape") {
        rec = undefined;
        draw();
        return;
      }
      if (["Meta", "Control", "Alt", "Shift"].includes(e.key)) {
        info.textContent =
          display(pressed(e).split("-").slice(0, -1).join("-")) + " + …";
        return;
      }
      const key = e.key === "Backspace" ? "" : pressed(e);
      if (e.repeat) return;
      const other = state.rows.find(
        (r) =>
          rec &&
          r.id !== rec.id &&
          key &&
          chord(r.key) === chord(key) &&
          ((!r.editor && !rec.editor) ||
            (r.scope === rec.scope &&
              (r.category === rec.category ||
                r.category === "KiCad" ||
                rec.category === "KiCad"))),
      );
      if (other) {
        info.textContent =
          display(key) + " is already used by " + other.title + "  ";
        info.append(
          button(
            "Show action",
            () => {
              rec = undefined;
              scope = "All";
              modified = false;
              conflicts = false;
              search.value = other.title;
              draw();
            },
            true,
          ),
        );
        return;
      }
      void save({ id: rec.id, key });
    },
    { capture: true, signal: controller.signal },
  );
  const observer = new MutationObserver(() => {
    if (!root.isConnected) {
      controller.abort();
      observer.disconnect();
      if (refreshView === draw) refreshView = () => {};
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });
  refreshView = draw;
  draw();
  void refresh().catch((err) => {
    info.textContent = String(err);
  });
  return root;
}

// The self-hosted WASM editor and parent share origin and solidcraft.prefs.
// Remember the exact overrides we applied so resetting one never deletes
// unrelated shortcuts or an edit made in the editor in the meantime.
export function syncSolidCraft(
  storage: Pick<Storage, "getItem" | "setItem">,
  rows: Binding[],
) {
  const key = "solidcraft.prefs",
    managed = "backplane.solidcraft.shortcuts";
  const was = JSON.parse(storage.getItem(managed) ?? "{}") as Record<
    string,
    string
  >;
  const next = Object.fromEntries(
    rows
      .filter((r) => r.scope === "SolidCraft" && r.modified)
      .map((r) => [r.id, display(r.key)]),
  );
  if (!Object.keys(was).length && !Object.keys(next).length) return;
  const prefs = JSON.parse(storage.getItem(key) ?? "{}");
  if (!prefs || typeof prefs !== "object" || Array.isArray(prefs))
    throw Error("Unexpected SolidCraft preferences");
  const shortcuts = { ...prefs.shortcuts };
  for (const [id, value] of Object.entries(was)) {
    if (!Object.hasOwn(next, id) && shortcuts[id] === value)
      delete shortcuts[id];
  }
  storage.setItem(
    key,
    JSON.stringify({ ...prefs, shortcuts: { ...shortcuts, ...next } }),
  );
  storage.setItem(managed, JSON.stringify(next));
}
