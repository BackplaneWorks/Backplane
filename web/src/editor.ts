import type { HubClient } from "./ws";

const targets = ["vscode", "vscode-insiders", "cursor", "zed", "windsurf"];
export function editorTarget(): string {
  try {
    const value = localStorage.getItem("bp.editor") ?? "";
    if (targets.includes(value)) return value;
  } catch { /* storage disabled */ }
  return "host";
}

type Location = { path: string; line: number; col: number; folder: boolean };

export function editorUri(target: string, location: Location): string {
  const { path, line, col, folder } = location;
  if (!targets.includes(target) || /[\x00-\x1f]/.test(path) ||
      ![line, col].every(n => Number.isSafeInteger(n) && n > 0))
    throw new Error("Invalid editor location");
  const normalized = path.replace(/^\\\\\?\\/, "").replaceAll("\\", "/");
  const drive = /^[a-z]:\//i.test(normalized);
  if (!drive && !normalized.startsWith("/")) throw new Error("Expected an absolute file path");
  const encoded = normalized.split("/").map((part, i) =>
    drive && i === 0 ? part : encodeURIComponent(part)).join("/");
  return target + "://file" + (drive ? "/" : "") + encoded + (folder ? "" : ":" + line + ":" + col);
}

let opened = -Infinity;
/** Another program's link was just opened: the browser asks as if the page were left (`beforeunload`), but it stays, so there is nothing to ask. */
export const opensProgram = (now = performance.now()): boolean => now - opened < 1_000;
function openLocal(uri: string): void {
  opened = performance.now();
  window.location.assign(uri);
}

/** User gestures only. Paths and coordinates stay data all the way to the host. */
export async function openEditor(hub: Pick<HubClient, "rpc">, thread: string, path: string, line?: number, col = 1): Promise<void> {
  const notice = document.createElement("div");
  notice.className = "bp-editor-notice";
  notice.setAttribute("role", "status");
  const target = editorTarget();
  const name = (path.split(/[\\/]/).pop() || "project") + (path && line !== undefined ? ":" + line : "");
  notice.textContent = target === "host" ? "Opening on host desktop…" : "Resolving project file…";
  document.querySelector(".bp-editor-notice")?.remove();
  document.body.append(notice);
  try {
    if (target !== "host") {
      const location = await hub.rpc<Location>("files.reveal", {
        thread, path, how: line === undefined ? "editor-uri-link" : "editor-uri", line, col,
      });
      openLocal(editorUri(target, location));
      notice.textContent = "Sent to local editor";
    } else {
      const result = await hub.rpc<{editor?:string}>("files.reveal", { thread, path, how: line === undefined ? "editor-link" : "editor", line, col });
      notice.textContent = `Opened ${name} in ${result?.editor || "the editor"} on host desktop`;
    }
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    notice.textContent = why.startsWith(name + ":") ? why : `${name} · ${why}`;
    notice.classList.add("is-error");
    const choose = document.createElement("button");
    choose.type = "button";
    choose.textContent = "Choose editor";
    choose.onclick = () => {
      notice.remove();
      document.querySelector<HTMLButtonElement>('[data-testid="settings-btn"]')?.click();
    };
    notice.append(choose);
  }
  setTimeout(() => notice.remove(), notice.classList.contains("is-error") ? 6000 : 3000);
}

export function editorButton(run: () => void, compact = false): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "bp-open-editor";
  b.title = editorTarget() === "host" ? "Open in Editor on Host Desktop" : "Open in local editor";
  b.setAttribute("aria-label", b.title);
  b.textContent = compact ? "↗" : "Open in Editor ↗";
  b.onclick = e => { e.stopPropagation(); run(); };
  return b;
}
