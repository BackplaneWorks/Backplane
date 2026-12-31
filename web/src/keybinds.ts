import type { Family } from "./methods";
import { isAltGr, isImeEvent, isMac as mac, shortcutKey } from "./dom";
export { isAltGr, shortcutKey };
export interface Binding {
  id: string;
  title: string;
  detail: string;
  keywords?: string;
  key: string;
  scope: string;
  category: string;
  section?: string;
  conflict?: string;
  other?: string;
  editor?: boolean;
  fixed?: boolean;
  modified: boolean;
}
interface Snapshot {
  rows: Binding[];
  status: Record<string, string>;
  sync?: Record<
    string,
    {
      state: string;
      live_blocked: boolean;
      last_synced_ms?: number;
      file_modified_ms?: number;
    }
  >;
  paths?: Record<string, string>;
  at: number;
}
type Rpc = (method: Family<"keybinds">, params: object) => Promise<unknown>;
let rpc: Rpc;
let state: Snapshot = { rows: [], status: {}, at: 0 };
function parts(s: string) {
  if (s === "-") return ["-"];
  return s.endsWith("--") ? [...s.slice(0, -2).split("-"), "-"] : s.split("-");
}
export function editorChord(s: string, onMac = mac) {
  const names: Record<string, string> = {
    secondary: onMac ? "Cmd" : "Ctrl",
    super: "Cmd",
    ctrl: "Ctrl",
    shift: "Shift",
    alt: "Alt",
  };
  return parts(s)
    .map((k) => names[k] ?? k.toUpperCase())
    .join("+");
}
const display = (s: string) =>
  parts(s)
    .map((k) => {
      if (k === "secondary") return mac ? "⌘" : "Ctrl";
      if (k === "super") return "⌘";
      if (k === "escape") return "Esc";
      return k.slice(0, 1).toUpperCase() + k.slice(1);
    })
    .join("+");
function chord(s: string) {
  return parts(s.replace("secondary", mac ? "super" : "ctrl"))
    .sort()
    .join("-");
}
function pressedWithKey(e: KeyboardEvent, key: string) {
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

function pressed(e: KeyboardEvent) {
  return pressedWithKey(e, shortcutKey(e));
}
export function matchesKey(e: KeyboardEvent, id: string, fallback: string) {
  if (isAltGr(e)) return false;
  const target = chord(state.rows.find((r) => r.id === id)?.key ?? fallback);
  if (chord(pressed(e)) === target) return true;
  // Digit row fallback (e.g. French AZERTY unshifted & é " ' ( - è _ ç à): typed key wins first, digit also matches.
  const code = e.code ?? "";
  if (/^Digit[0-9]$/.test(code) && e.key !== code.slice(5)) {
    return chord(pressedWithKey(e, code.slice(5))) === target;
  }
  return false;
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
    editorChord(row.key, true),
    editorChord(row.key, false),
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
async function refresh(manual = false) {
  const n = ++version;
  const data = (await rpc(manual ? "keybinds.sync" : "keybinds.list", {
    mac,
  })) as Snapshot;
  if (n === version) {
    state.at = data.at;
    state.sync = data.sync;
  }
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
    window.dispatchEvent(new Event("bp-keybinds-changed"));
    refreshView();
  }
}
export function refreshKeys() {
  void refresh().catch(() => {});
}
export function connectKeys(call: Rpc) {
  rpc = call;
  const update = () => {
    if (!document.hidden) void refresh().catch(() => {});
  };
  window.addEventListener("focus", update);
  document.addEventListener("visibilitychange", update);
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
export function keybindPage(translate: (label: string) => string) {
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
    confirming = false,
    error = "",
    held = "",
    selected = -1;
  let rec: Binding | undefined,
    taken: { row: Binding; key: string } | undefined;
  const scopeLabel = (s: string) =>
    s === "Chat" ? "Chat & Composer" : s === "Viewer" ? "Viewer & Review" : s;
  search.type = "search";
  search.placeholder =
    "Search actions or keys   ·   rotate, new thread, Ctrl+K";
  search.setAttribute("aria-label", "Search shortcuts");
  function cancel() {
    rec = undefined;
    taken = undefined;
    held = "";
    error = "";
    confirming = false;
  }
  function filter() {
    cancel();
    selected = -1;
    draw();
    root.closest(".bp-settings-pane")?.scrollTo(0, 0);
  }
  const mod = button("Modified", () => {
    modified = !modified;
    filter();
  });
  const conflictFilter = button("Conflicts", () => {
    conflicts = !conflicts;
    filter();
  });
  const reset = button("Reset all", () => {
    cancel();
    confirming = true;
    draw();
  });
  tools.append(search, mod, reset);
  const head = el("div", "", "kb-head");
  head.append(tools, tabs, info);
  root.append(head, list);
  info.setAttribute("role", "status");
  async function save(params: object) {
    try {
      await rpc("keybinds.set", { ...params, mac });
      cancel();
      await refresh();
      draw();
    } catch (err) {
      error = String(err);
      taken = undefined;
      draw();
    }
  }
  function record(r: Binding) {
    if (r.fixed) return;
    cancel();
    rec = r;
    draw();
  }
  function jump(id: string) {
    const target = state.rows.find((r) => r.id === id);
    if (!target) return;
    scope = target.scope;
    search.value = "";
    modified = false;
    conflicts = false;
    filter();
    const item = Array.from(
      list.querySelectorAll<HTMLButtonElement>(".kb-keys"),
    ).find((b) => b.dataset.id === id);
    item?.scrollIntoView({ block: "center" });
    item?.focus({ preventScroll: true });
  }
  function mark(text: string, tag: "strong" | "small" = "strong") {
    const title = el(tag, text);
    const q = search.value.trim().toLowerCase(),
      start = text.toLowerCase().indexOf(q);
    if (q && start >= 0)
      title.replaceChildren(
        text.slice(0, start),
        el("mark", text.slice(start, start + q.length)),
        text.slice(start + q.length),
      );
    return title;
  }
  function draw() {
    reset.textContent = scope === "All" ? "Reset all" : "Reset scope";
    const bindings = state.rows.map(r => ({
      ...r, title: translate(r.title), detail: translate(r.detail),
    }));
    const scoped = bindings.filter(
      (r) =>
        (scope === "All" || r.scope === scope) && matchQuery(r, search.value),
    );
    mod.textContent = "Modified " + scoped.filter((r) => r.modified).length;
    const collisionCount = scoped.filter((r) => r.conflict).length;
    conflictFilter.textContent = "Conflicts " + collisionCount;
    mod.classList.toggle("active", modified);
    tabs.replaceChildren(
      ...scopes.map((s) => {
        const b = button(
          scopeLabel(s),
          () => {
            scope = s;
            filter();
          },
          scope === s,
        );
        b.setAttribute("aria-label", scopeLabel(s));
        b.setAttribute("aria-pressed", String(scope === s));
        b.append(
          el(
            "span",
            String(
              bindings.filter(
                (r) =>
                  (s === "All" || r.scope === s) &&
                  (!modified || r.modified) &&
                  (!conflicts || r.conflict) &&
                  matchQuery(r, search.value),
              ).length,
            ),
            "kb-count",
          ),
        );
        return b;
      }),
    );
    if (conflicts || collisionCount) {
      tools.insertBefore(conflictFilter, reset);
      conflictFilter.classList.toggle("active", conflicts);
    } else conflictFilter.remove();
    const rank = (r: Binding) =>
      scopes.indexOf(r.scope) * 10 +
      (r.id === "new" ? 0 : r.id === "palette" ? 1 : 2);
    const rows = bindings
      .filter(
        (r) =>
          (!conflicts || r.conflict) &&
          (scope === "All" || scope === r.scope) &&
          (!modified || r.modified) &&
          matchQuery(r, search.value),
      )
      .sort((a, b) => rank(a) - rank(b));
    info.replaceChildren();
    if (confirming) {
      info.append(
        el(
          "span",
          "Restore defaults for " +
            (scope === "All" ? "all shortcuts" : scope) +
            "?",
          "kb-warn",
        ),
        button("Restore defaults", () => void save({ reset: scope }), true),
        button("Cancel", () => {
          cancel();
          draw();
        }),
      );
    } else if (error && !rec) info.append(el("span", error, "kb-warn"));
    else if (scope in state.status) {
      const status = state.status[scope],
        receipt = state.sync?.[scope],
        ok =
          !receipt?.live_blocked &&
          (status === "File synced" || status === "Defaults");
      const sync = button("Refresh", () => {
        sync.disabled = true;
        void refresh(true)
          .then(draw)
          .catch((err) => {
            error = String(err);
            draw();
          });
      });
      const local = (ms: number) =>
        new Date(ms).toLocaleTimeString(undefined, {
          hour: "2-digit",
          minute: "2-digit",
        });
      const at = receipt?.last_synced_ms ?? state.at;
      const modifiedAt = receipt?.file_modified_ms;
      info.append(
        el("span", "●  " + status, ok ? "kb-synced" : "kb-warn"),
        el("span", state.paths?.[scope] ?? ""),
        el("span", "Checked " + local(at)),
      );
      if (
        modifiedAt &&
        Math.floor(modifiedAt / 60000) !== Math.floor(at / 60000)
      )
        info.append(el("span", "File changed " + local(modifiedAt)));
      info.append(sync);
      if (ok) info.append(el("small", "Reopen to apply"));
    } else if (rec)
      info.textContent = scopeLabel(rec.scope) + "   /   " + rec.title;
    else
      info.textContent =
        rows.length + " actions   ·   Click a shortcut or use ↑ ↓ and Enter";
    list.replaceChildren();
    if (!rows.length && state.sync?.[scope]?.state !== "error")
      list.append(el("p", "No matching shortcuts"));
    let last = "";
    const focusRow = (index: number) => {
      selected = Math.max(0, Math.min(index, rows.length - 1));
      const target =
        list.querySelectorAll<HTMLButtonElement>(".kb-keys")[selected];
      if (target) {
        target.focus({ preventScroll: true });
        target.scrollIntoView({ block: "center" });
      }
    };
    for (const [index, r] of rows.entries()) {
      const heading =
        scopeLabel(r.scope) + (r.section ? "  /  " + r.section : "");
      if (last !== heading) {
        last = heading;
        list.append(el("div", heading, "kb-group"));
      }
      const active = rec?.id === r.id;
      const row = el(
        "div",
        "",
        "kb-row" +
          (active ? " recording" : "") +
          (r.modified ? " kb-modified" : ""),
      );
      const label = el("div");
      label.append(mark(r.title), mark(r.detail, "small"));
      const q = search.value.trim().toLowerCase();
      if (
        q &&
        r.keywords?.toLowerCase().includes(q) &&
        ![r.title, r.detail].some((t) => t.toLowerCase().includes(q))
      )
        label.append(el("span", "Matches “" + q + "”", "kb-match"));
      const keys = button("", () => record(r));
      keys.dataset.id = r.id;
      keys.className = "kb-keys";
      keys.setAttribute("aria-disabled", String(!!r.fixed));
      keys.setAttribute("aria-label", "Change " + r.title);
      keys.onkeydown = (e) => {
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          focusRow(index + (e.key === "ArrowDown" ? 1 : -1));
        }
      };
      const caps = active
        ? (held || "Press keys…").split("+").map((k) => k.trim())
        : r.key
          ? display(r.key).split("+")
          : ["—  Add key"];
      keys.append(
        ...caps.map((k) => el("kbd", k, r.key || active ? "" : "kb-empty")),
      );
      row.append(
        el("span", r.modified ? "●" : "", "kb-dot"),
        label,
        keys,
        r.modified && !r.fixed
          ? button("Reset", () => void save({ id: r.id }))
          : el("small", r.fixed ? "Fixed" : ""),
      );
      if (active) {
        const note = el("div", "", "kb-note");
        note.setAttribute("role", "status");
        if (taken) {
          const { key, row: other } = taken;
          note.append(
            el("span", display(key) + " is used by " + other.title, "kb-warn"),
          );
          if (!other.fixed) {
            const apply = (swap: boolean) =>
              void save({ id: r.id, key, replace: other.id, swap });
            note.append(button("Replace", () => apply(false), true));
            if (r.key) note.append(button("Swap", () => apply(true)));
          }
          note.append(button("Show action", () => jump(other.id)));
        } else if (error) note.append(el("span", error, "kb-warn"));
        note.append(
          el("small", "Esc to cancel   ·   Backspace to clear", "kb-help"),
        );
        if (taken || error) note.classList.add("kb-alert");
        row.append(note);
      } else if (r.conflict && r.other) {
        const warn = el("div", "", "kb-note kb-warn");
        warn.append(
          "⚠  Also used by " + r.conflict,
          button("Show action", () => jump(r.other!)),
        );
        if (!r.fixed) warn.append(button("Change", () => record(r)));
        row.append(warn);
      }
      list.append(row);
    }
    search.oninput = filter;
    search.onkeydown = (e) => {
      if (isImeEvent(e)) return;
      if (e.key === "ArrowDown" || e.key === "Enter") {
        e.preventDefault();
        focusRow(0);
      }
    };
  }
  const controller = new AbortController();
  root.addEventListener("pointerdown", (e) => {
    if ((e.target as HTMLElement).closest(".kb-note")) return;
    if (rec && (e.target as HTMLElement).closest("input")) {
      cancel();
      draw();
    }
  });
  window.addEventListener(
    "keydown",
    (e) => {
      if (!rec || !root.isConnected || isImeEvent(e)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === "Escape") {
        const id = rec.id;
        cancel();
        draw();
        Array.from(list.querySelectorAll<HTMLButtonElement>(".kb-keys"))
          .find((b) => b.dataset.id === id)
          ?.focus({ preventScroll: true });
        return;
      }
      if (["Meta", "Control", "Alt", "Shift", "AltGraph"].includes(e.key)) {
        taken = undefined;
        error = "";
        held = display(pressed(e).split("-").slice(0, -1).join("-")) + " + …";
        draw();
        return;
      }
      const key = e.key === "Backspace" ? "" : pressed(e);
      if (e.repeat) return;
      held = display(key);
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
        taken = { row: other, key };
        draw();
        return;
      }
      void save({ id: rec.id, key });
    },
    { capture: true, signal: controller.signal },
  );
  window.addEventListener(
    "keyup",
    (e) => {
      if (
        !rec ||
        taken ||
        error ||
        !root.isConnected ||
        !["Meta", "Control", "Alt", "Shift"].includes(e.key)
      )
        return;
      const mods = pressed(e).split("-").slice(0, -1);
      held = mods.length ? display(mods.join("-")) + " + …" : "";
      draw();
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
      .map((r) => [r.id, editorChord(r.key)]),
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
