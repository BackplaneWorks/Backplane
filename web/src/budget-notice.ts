// Non-destructive pause banner over the composer when a thread reaches its
// optional per-task spend budget (`thread.budget`) or unattended usage-window
// stop threshold (`thread.quota`). Matches native/gpui/src/screens/budget.rs.
import { trs } from "./i18n";

export interface PauseNoticeButton {
  label: string;
  action: string;
  value: string;
  primary: boolean;
}

export interface PauseNotice {
  head: string;
  text: string;
  buttons: PauseNoticeButton[];
}

export function parsePauseNotice(raw: unknown): PauseNotice | null {
  if (!raw || typeof raw !== "object") return null;
  const v = raw as Record<string, unknown>;
  const head = typeof v.head === "string" ? v.head.trim() : "";
  if (!head) return null;
  const text = typeof v.text === "string" ? v.text : "";
  const buttons: PauseNoticeButton[] = [];
  if (Array.isArray(v.buttons)) {
    for (const item of v.buttons) {
      if (!item || typeof item !== "object") continue;
      const b = item as Record<string, unknown>;
      const label = typeof b.label === "string" ? b.label : "";
      const action = typeof b.action === "string" ? b.action : "";
      if (!label || !action) continue;
      buttons.push({
        label,
        action,
        value: typeof b.value === "string" ? b.value : "",
        primary: b.primary === true,
      });
    }
  }
  return { head, text, buttons };
}

export function renderPauseNotice(
  notice: PauseNotice,
  kind: "budget" | "quota",
  onAction: (action: string, value: string) => void,
): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "bp-pause-notice";
  wrap.setAttribute("data-testid", `${kind}-notice`);
  wrap.setAttribute("role", "status");

  const bar = document.createElement("div");
  bar.className = "bp-pause-notice-bar";

  const body = document.createElement("div");
  body.className = "bp-pause-notice-body";

  const top = document.createElement("div");
  top.className = "bp-pause-notice-top";
  const icon = document.createElement("span");
  icon.className = "bp-pause-notice-ic";
  icon.textContent = "⏸";
  icon.setAttribute("aria-hidden", "true");
  const headEl = document.createElement("span");
  headEl.className = "bp-pause-notice-head";
  headEl.textContent = trs(notice.head);
  top.append(icon, headEl);
  body.appendChild(top);

  if (notice.text) {
    const textEl = document.createElement("div");
    textEl.className = "bp-pause-notice-text";
    textEl.textContent = trs(notice.text);
    body.appendChild(textEl);
  }

  if (notice.buttons.length > 0) {
    const acts = document.createElement("div");
    acts.className = "bp-pause-notice-acts";
    for (const b of notice.buttons) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = b.primary ? "bp-pause-btn is-primary" : "bp-pause-btn";
      btn.setAttribute("data-testid", `${kind}-${b.action}`);
      btn.textContent = trs(b.label);
      btn.addEventListener("click", () => onAction(b.action, b.value));
      acts.appendChild(btn);
    }
    body.appendChild(acts);
  }

  wrap.append(bar, body);
  return wrap;
}
