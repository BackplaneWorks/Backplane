import { editorButton, openEditor } from "../editor";
// Browser rail panes: Files, Diff, and Review (Checks / BOM / Comments).
// Zero-dependency DOM renderers driven strictly by hub data/1 RPCs and /files/get.
// All dynamic text uses textContent (never innerHTML).

import type { ViewerHostApi } from "../app";

export interface PaneHandle {
  destroy(): void;
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

// 1. Files: files-explorer.ts (the side explorer, its editor and viewers).
export { mountFilesExplorer as mountFilesPane } from "./files-explorer";


// ============================================================================
// 2. Diff Pane
// ============================================================================

export function mountDiffPane(
  stage: HTMLElement,
  api: ViewerHostApi,
  threadId: string
): PaneHandle {
  let alive = true;

  const root = el("div", "bp-pane bp-diff-pane");
  root.setAttribute("data-testid", "pane-diff");

  const bar = el("div", "bp-pane-bar");
  const summaryEl = el("span", "bp-diff-summary", "Loading diff…");
  const refreshBtn = el("button", "bp-v-btn", "Refresh");
  refreshBtn.type = "button";
  refreshBtn.addEventListener("click", () => void load());
  bar.append(summaryEl, refreshBtn);

  const body = el("div", "bp-diff-body");
  body.setAttribute("data-testid", "diff-body");
  root.append(bar, body);
  stage.replaceChildren(root);

  async function load(): Promise<void> {
    bar.hidden = true;
    summaryEl.textContent = "Loading diff…";
    body.replaceChildren();
    try {
      const res = await api.hub.rpc<{ diff?: string; nogit?: boolean }>("viewer.diff", { thread: threadId });
      if (!alive) return;
      if (res?.nogit) {
        bar.hidden = true;
        body.append(el("div", "bp-pane-empty is-centered", "This project is not a git repository."));
        return;
      }
      const raw = typeof res?.diff === "string" ? res.diff : "";
      if (!raw.trim()) {
        bar.hidden = true;
        body.append(el("div", "bp-pane-empty is-centered", "No uncommitted changes."));
        return;
      }
      bar.hidden = false;

      const lines = raw.split("\n");
      let files = 0;
      let added = 0;
      let removed = 0;
      const frag = document.createDocumentFragment();
      let currentBlock = el("div", "bp-diff-file");

      let nextLine = 1;
      let firstChange: { line?: number; button?: HTMLButtonElement } = {};
      const recordChange = () => {
        if (firstChange.line !== undefined) return;
        firstChange.line = nextLine;
        if (firstChange.button) {
          firstChange.button.textContent = `Open in Editor :${nextLine}:1 ↗`;
          firstChange.button.title += ` :${nextLine}:1`;
          firstChange.button.setAttribute("aria-label", firstChange.button.title);
        }
      };
      for (const line of lines) {
        if (line.startsWith("diff --git ")) {
          if (currentBlock.childNodes.length > 0) frag.append(currentBlock);
          currentBlock = el("div", "bp-diff-file");
          files++;
          const m = line.match(/ b\/(.+)$/);
          const header = el("div", "bp-diff-file-head", m ? m[1] : line);
          const where: { line?: number } = {};
          firstChange = where;
          nextLine = 1;
          if (m) {
            const b = editorButton(() => void openEditor(api.hub, threadId, m[1], where.line ?? 1));
            firstChange.button = b;
            header.append(b);
          }
          currentBlock.append(header);
          continue;
        }
        if (line.startsWith("index ") || line.startsWith("--- ") || line.startsWith("+++ ")) {
          currentBlock.append(el("div", "bp-diff-line is-meta", line));
        } else if (line.startsWith("@@")) {
          nextLine = Math.max(1, Number(line.match(/\+(\d+)/)?.[1] || 1));
          currentBlock.append(el("div", "bp-diff-line is-hunk", line));
        } else if (line.startsWith("+")) {
          recordChange();
          nextLine++;
          added++;
          currentBlock.append(el("div", "bp-diff-line is-add", line));
        } else if (line.startsWith("-")) {
          recordChange();
          removed++;
          currentBlock.append(el("div", "bp-diff-line is-del", line));
        } else {
          if (line.startsWith(" ")) nextLine++;
          currentBlock.append(el("div", "bp-diff-line", line));
        }
      }
      if (currentBlock.childNodes.length > 0) frag.append(currentBlock);

      summaryEl.textContent = `${files || 1} file${files === 1 ? "" : "s"} · +${added} -${removed}`;
      body.append(frag);
    } catch (err) {
      if (!alive) return;
      summaryEl.textContent = "Diff unavailable";
      body.append(el("div", "bp-pane-empty", err instanceof Error ? err.message : String(err)));
    }
  }

  void load();
  return {
    destroy() {
      alive = false;
    },
  };
}

// ============================================================================
// 3. Review Pane (Checks / BOM / Comments)
// ============================================================================

interface ReviewTask {
  text?: string;
  label?: string;
  done?: boolean;
  checked?: boolean;
  index?: number;
}

type ReviewTab = "checks" | "bom" | "comments" | "release";

/** A release already made, as `review.page {page: "release"}` gives it: its folder from the thread's, and its manifest. */
export interface ReleaseMade {
  tag?: string;
  rel?: string;
  manifest?: {
    commit?: string;
    date?: string;
    files?: string[];
    drawings?: { kind?: string; title?: string; file?: string }[];
    openFabNotes?: string[];
  } | null;
}

export interface ReleaseRow { title: string; file: string; url: string; drawing: boolean }

/** The rows of a release's page: the drawing package first (in the manifest's order), then every other output; each with where the hub serves it. */
export function releaseRows(threadId: string, made: ReleaseMade): ReleaseRow[] {
  const rel = made.rel || "";
  const m = made.manifest || {};
  const url = (file: string) => `/files/get?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(`${rel}/${file}`)}`;
  const ok = (file: unknown): file is string => typeof file === "string" && file !== "" && !file.startsWith("/") && !file.split(/[\\/]/).includes("..");
  const drawings = (Array.isArray(m.drawings) ? m.drawings : []).filter((d) => ok(d?.file));
  const drawn = new Set(drawings.map((d) => d.file));
  const rows: ReleaseRow[] = drawings.map((d) => ({ title: d.title || d.kind || (d.file as string), file: d.file as string, url: url(d.file as string), drawing: true }));
  for (const f of Array.isArray(m.files) ? m.files : []) {
    if (ok(f) && !drawn.has(f)) rows.push({ title: f, file: f, url: url(f), drawing: false });
  }
  return rows;
}

interface ReviewReport {
  md?: string;
  err?: string;
  gate?: string;
  line?: string;
  tasks?: ReviewTask[];
  release?: ReleaseMade;
}

interface ReviewComment {
  id: string;
  text: string;
  by?: string;
  at?: number;
  resolved?: boolean;
  file?: string;
  layer?: string;
  item?: string;
}

export function mountReviewPane(
  stage: HTMLElement,
  api: ViewerHostApi,
  threadId: string
): PaneHandle {
  let alive = true;
  let tab: ReviewTab = "checks";

  const root = el("div", "bp-pane bp-review-pane");
  root.setAttribute("data-testid", "pane-review");

  const bar = el("div", "bp-pane-bar");
  const tabsEl = el("div", "bp-review-tabs");
  const checksBtn = el("button", "bp-v-btn is-on", "Checks");
  const bomBtn = el("button", "bp-v-btn", "BOM");
  const commentsBtn = el("button", "bp-v-btn", "Comments");
  const releaseBtn = el("button", "bp-v-btn", "Release");
  releaseBtn.setAttribute("data-testid", "review-tab-release");
  checksBtn.type = bomBtn.type = commentsBtn.type = releaseBtn.type = "button";
  tabsEl.append(checksBtn, bomBtn, commentsBtn, releaseBtn);

  const refreshBtn = el("button", "bp-v-btn", "Refresh");
  refreshBtn.type = "button";
  refreshBtn.addEventListener("click", () => void load());
  bar.append(tabsEl, refreshBtn);

  const body = el("div", "bp-review-body");
  body.setAttribute("data-testid", "review-body");
  root.append(bar, body);
  stage.replaceChildren(root);

  // Keep one field per pane. Refreshes and acknowledgements update only the
  // list, leaving the browser's selection, composition and focus intact.
  const form = el("form", "bp-review-form");
  const input = el("input", "bp-review-input");
  input.type = "text";
  input.placeholder = "Add a review note…";
  const submit = el("button", "bp-v-btn is-primary", "Add");
  submit.type = "submit";
  form.append(input, submit);
  const list = el("div");
  list.style.display = "contents";
  input.addEventListener("keydown", (ev) => {
    if (ev.key !== "Escape" || ev.isComposing) return;
    ev.stopPropagation();
    ev.preventDefault();
    input.value = "";
    commentsBtn.focus();
  });
  form.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const draft = input.value;
    const text = draft.trim();
    if (!text || submit.disabled) return;
    submit.disabled = true;
    try {
      await api.hub.rpc("review.comment", { thread: threadId, op: "add", text });
      if (!alive) return;
      if (input.value === draft) input.value = "";
      if (tab === "comments") void load();
    } catch (err) {
      if (alive) list.prepend(el("div", "bp-review-err", err instanceof Error ? err.message : String(err)));
    } finally {
      submit.disabled = false;
    }
  });

  function setTab(next: ReviewTab): void {
    tab = next;
    checksBtn.classList.toggle("is-on", tab === "checks");
    bomBtn.classList.toggle("is-on", tab === "bom");
    commentsBtn.classList.toggle("is-on", tab === "comments");
    releaseBtn.classList.toggle("is-on", tab === "release");
    if (tab === "comments") {
      if (form.parentNode !== body) body.replaceChildren(form, list);
      input.focus();
    }
    void load();
  }
  checksBtn.addEventListener("click", () => setTab("checks"));
  bomBtn.addEventListener("click", () => setTab("bom"));
  commentsBtn.addEventListener("click", () => setTab("comments"));
  releaseBtn.addEventListener("click", () => setTab("release"));

  // A release already made: its drawings to open in a tab or download, the notes the board leaves open, then the other outputs.
  function renderRelease(made: ReleaseMade): HTMLElement {
    const wrap = el("div", "bp-review-md bp-review-release");
    wrap.setAttribute("data-testid", "review-release");
    const m = made.manifest || {};
    wrap.append(el("h2", "bp-review-h", made.tag || "Release"));
    wrap.append(el("p", "bp-review-p", [m.commit ? `Commit ${m.commit.slice(0, 12)}` : "", m.date || ""].filter(Boolean).join(" · ")));
    const rows = releaseRows(threadId, made);
    const section = (title: string, part: ReleaseRow[]): void => {
      if (part.length === 0) return;
      wrap.append(el("h3", "bp-review-h", title));
      const table = el("table", "bp-review-table");
      for (const r of part) {
        const tr = document.createElement("tr");
        const name = el("td", undefined, r.title);
        name.title = r.file;
        const acts = document.createElement("td");
        const dl = el("a", "bp-v-btn", "Download");
        dl.href = r.url;
        dl.download = r.file.split("/").pop() || r.file;
        acts.append(dl);
        tr.append(name, acts);
        table.append(tr);
      }
      wrap.append(table);
    };
    section("Drawings", rows.filter((r) => r.drawing));
    const open = Array.isArray(m.openFabNotes) ? m.openFabNotes : [];
    if (open.length > 0) {
      wrap.append(el("div", "bp-review-gate", `Open fabrication notes, not in the board (agree them with the fabricator): ${open.join(", ")}.`));
    }
    section("Files", rows.filter((r) => !r.drawing));
    if (made.rel) {
      const all = el("a", "bp-v-btn", "Download all (.zip)");
      all.href = `/files/zip?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(made.rel)}`;
      wrap.append(all);
    }
    return wrap;
  }

  function renderMarkdownSafe(md: string): HTMLElement {
    const wrap = el("div", "bp-review-md");
    const lines = md.split("\n");
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      if (line.startsWith("### ")) {
        wrap.append(el("h4", "bp-review-h", line.slice(4)));
        i++;
      } else if (line.startsWith("## ")) {
        wrap.append(el("h3", "bp-review-h", line.slice(3)));
        i++;
      } else if (line.startsWith("# ")) {
        wrap.append(el("h2", "bp-review-h", line.slice(2)));
        i++;
      } else if (line.startsWith("|") && i + 1 < lines.length && lines[i + 1].includes("---")) {
        const table = el("table", "bp-review-table");
        const thead = document.createElement("thead");
        const htr = document.createElement("tr");
        for (const cell of line.split("|").slice(1, -1)) {
          htr.append(el("th", undefined, cell.trim()));
        }
        thead.append(htr);
        table.append(thead);
        const tbody = document.createElement("tbody");
        i += 2;
        while (i < lines.length && lines[i].startsWith("|")) {
          const tr = document.createElement("tr");
          for (const cell of lines[i].split("|").slice(1, -1)) {
            tr.append(el("td", undefined, cell.trim()));
          }
          tbody.append(tr);
          i++;
        }
        table.append(tbody);
        wrap.append(table);
      } else if (line.trim() === "") {
        i++;
      } else {
        wrap.append(el("p", "bp-review-p", line));
        i++;
      }
    }
    return wrap;
  }

  let generation = 0;
  async function load(): Promise<void> {
    const request = ++generation;
    const target = tab === "comments" ? list : body;
    target.replaceChildren(el("div", "bp-pane-empty", "Loading…"));
    try {
      if (tab === "comments") {
        const res = await api.hub.rpc<{ comments?: ReviewComment[] }>("review.list", { thread: threadId });
        if (!alive || request !== generation) return;
        const comments = Array.isArray(res?.comments) ? res.comments : [];
        list.replaceChildren();
        if (comments.length === 0) {
          list.append(el("div", "bp-pane-empty", "No review comments yet."));
          return;
        }
        for (const c of comments) {
          const card = el("div", "bp-review-comment" + (c.resolved ? " is-resolved" : ""));
          const meta = [c.by || "review", c.file, c.layer, c.item].filter(Boolean).join(" · ");
          card.append(el("div", "bp-review-comment-meta", meta), el("div", "bp-review-comment-text", c.text));
          list.append(card);
        }
        return;
      }

      const res = await api.hub.rpc<{ report?: ReviewReport }>("review.page", { thread: threadId, page: tab });
      if (!alive || request !== generation) return;
      const rep = res?.report || {};
      body.replaceChildren();

      if (rep.line || rep.gate) {
        const banner = el("div", "bp-review-gate", [rep.gate, rep.line].filter(Boolean).join(" · "));
        body.append(banner);
      }
      if (rep.err) {
        body.append(el("div", "bp-review-err", rep.err));
      }
      if (Array.isArray(rep.tasks) && rep.tasks.length > 0) {
        const list = el("div", "bp-review-tasks");
        rep.tasks.forEach((task, idx) => {
          const row = el("label", "bp-review-task");
          const chk = document.createElement("input");
          chk.type = "checkbox";
          chk.checked = !!(task.done ?? task.checked);
          const taskIndex = typeof task.index === "number" ? task.index : idx;
          chk.addEventListener("change", () => {
            void api.hub.rpc("review.tick", { thread: threadId, index: taskIndex }).then(() => void load(), () => {});
          });
          row.append(chk, el("span", undefined, task.text || task.label || `Item ${idx + 1}`));
          list.append(row);
        });
        body.append(list);
      }
      if (tab === "release" && rep.release && rep.release.manifest) {
        body.append(renderRelease(rep.release));
      } else if (rep.md && rep.md.trim()) {
        body.append(renderMarkdownSafe(rep.md));
      } else if (!rep.err && (!rep.tasks || rep.tasks.length === 0)) {
        body.append(el("div", "bp-pane-empty", tab === "release"
          ? "No release yet. A release tags this design and makes its fabrication outputs and drawings in .backplane/releases."
          : `No ${tab === "bom" ? "BOM" : "design checks"} report available.`));
      }
    } catch (err) {
      if (!alive || request !== generation) return;
      target.replaceChildren(el("div", "bp-pane-empty", err instanceof Error ? err.message : String(err)));
    }
  }

  void load();
  return {
    destroy() {
      alive = false;
    },
  };
}

