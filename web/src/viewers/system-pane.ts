// The System page on the web: a project's multi-board systems as a list (host kicad/system.rs, `viewer.files`' `systems`). The hub decides what
// is missing, what lies outside the project's folder and what can be opened; the schematic and the 3D assembly are drawn by the desktop app.
import { t, trs } from "../i18n";
import type { PaneHandle } from "./panes";

export interface SystemBoard {
  title: string;
  path: string;
  /** Its path from the project's folder; "" when it cannot be opened from here. */
  rel?: string;
  placed?: number;
  missing?: boolean;
  outside?: boolean;
}
export interface BoardSystem {
  title: string;
  sch: string;
  asm: string;
  asm_missing?: boolean;
  unread?: { file: string; why: string }[];
  boards?: SystemBoard[];
}

/** What is wrong with a system, a line each: files that cannot be read, an assembly that is not there. The boards say it in their own rows. */
export function systemTroubles(s: BoardSystem): string[] {
  const out = (s.unread || []).map((u) => {
    const why = u.why === "cut" ? t("gpui.c.system.cut", "the file is not complete")
      : u.why === "other" ? t("gpui.c.system.other", "it is not a multi-board file KiCad can read")
      : t("gpui.c.system.closed", "it cannot be opened");
    return t("gpui.c.system.unread", "{file} could not be read: {why}", { file: u.file, why });
  });
  if (s.asm_missing) out.push(t("gpui.c.system.asm.missing", "The 3D assembly is missing: {file}", { file: s.asm }));
  return out;
}

/** What a board's row says at its end, and whether a press opens it. */
export function boardState(b: SystemBoard): { text: string; opens: boolean } {
  if (b.missing) return { text: t("gpui.c.system.missing", "Missing"), opens: false };
  if (b.outside) return { text: t("gpui.c.system.outside", "Outside this project's folder"), opens: false };
  return { text: "", opens: !!b.rel };
}

const line = (cls: string, text: string): HTMLElement => {
  const el = document.createElement("div");
  el.className = cls;
  el.textContent = text;
  return el;
};

export function mountSystemPane(stage: HTMLElement, load: () => Promise<BoardSystem[]>, openBoard: (rel: string) => void): PaneHandle {
  const root = document.createElement("div");
  root.className = "bp-system";
  root.setAttribute("data-testid", "viewer-system");
  root.append(line("bp-system-note", trs("Loading…")));
  stage.append(root);
  let gone = false;
  load().then((all) => {
    if (gone) return;
    root.replaceChildren();
    if (!all.length) {
      root.append(line("bp-system-note", t("hub.view.system.none", "No multi-board system in this project")));
      return;
    }
    root.append(line("bp-system-note", t("gpui.c.system.desktop", "The schematic and the 3D assembly open in the Backplane desktop app.")));
    for (const s of all) {
      const box = document.createElement("section");
      box.append(line("bp-system-title", s.title), line("bp-system-path", [s.sch, s.asm].filter(Boolean).join(" · ")));
      for (const w of systemTroubles(s)) box.append(line("bp-system-warn", w));
      if (!(s.boards || []).length && !(s.unread || []).length) box.append(line("bp-system-note", t("gpui.c.system.no.boards", "This system has no boards yet")));
      for (const b of s.boards || []) {
        const state = boardState(b);
        const row = document.createElement("button");
        row.type = "button";
        row.className = "bp-system-board" + (b.missing ? " is-missing" : "");
        row.disabled = !state.opens;
        const name = document.createElement("span");
        name.className = "bp-system-name";
        name.append(line("", (b.placed || 0) > 1 ? `${b.title} ×${b.placed}` : b.title), line("bp-system-path", b.path));
        row.append(name, line("bp-system-state", state.text));
        if (state.opens) row.addEventListener("click", () => openBoard(b.rel!));
        box.append(row);
      }
      root.append(box);
    }
  }, (err: unknown) => {
    if (!gone) root.replaceChildren(line("bp-system-warn", err instanceof Error ? err.message : String(err)));
  });
  return { destroy() { gone = true; root.remove(); } };
}
