import { el } from "./dom";
import { editorButton } from "./editor";
// Project Home: the page a project's name opens (the desktop's project page, native/gpui/src/screens/projects.rs): the project and
// its folder, New thread, its threads, the goal and notes, the mechanical parts, what there is to order (with the last estimate's
// lead time and warnings) and its boards. Everything shown is the hub's (`project.home`, `threads.list`); nothing is priced or bought here.
import { t } from "./i18n";
import { intentIsEmpty, intentLines, sizeText, type ProjectHomeData } from "./project-home-model";

export interface HomeThreadRow {
  id: string;
  title: string;
  /** The dot's class (`bp-dot-work`, `bp-dot-need`, …), as the top bar draws the thread's state. */
  dot: string;
  /** The state's word, for the dot's tooltip. */
  status: string;
  age: string;
  settled?: boolean;
}

export interface ProjectHomeCallbacks {
  onEditor?: (project: string) => void;
  onNewThread: (projectId: string) => void;
  onOpenThread: (threadId: string) => void;
  /** A board or model row: opens its viewer pane right alongside Project Home. */
  onOpenViewer: (kind: "board" | "mech") => void;
  onMove?: (project: string) => void;
  onRetry: (projectId: string) => void;
}

/** Shorten a project's folder path for display (home -> ~, long paths -> …/parent/name). */
export function shortenProjectPath(raw: string): string {
  const s = raw.trim();
  if (!s) return "";
  const homeMatch = s.match(/^\/(?:home|Users)\/[^/]+(\/.*)?$/);
  const tilde = homeMatch ? `~${homeMatch[1] || ""}` : s;
  if (tilde.length <= 44) return tilde;
  const parts = tilde.split("/").filter(Boolean);
  if (parts.length <= 2) return tilde;
  return `…/${parts.slice(-2).join("/")}`;
}

function threadChipInfo(row: HomeThreadRow): { text: string; cls: string } | null {
  if (row.settled) return { text: t("gpui.done", "Done"), cls: "bp-home-chip is-done" };
  const st = (row.status || "").toLowerCase();
  if (st === "running" || st === "active" || st === "working") {
    return { text: t("gpui.working", "Working"), cls: "bp-home-chip is-work" };
  }
  if (st === "needs_you" || st === "need" || st === "waiting" || st === "blocked") {
    return { text: t("gpui.needs.you", "Needs you"), cls: "bp-home-chip is-need" };
  }
  if (st === "failed" || st === "error") {
    return { text: t("gpui.failed", "Failed"), cls: "bp-home-chip is-bad" };
  }
  return null;
}

export class ProjectHomeView {
  private root: HTMLElement;
  private topPathEl: HTMLElement;
  private topKindEl: HTMLElement;
  private titleEl: HTMLElement;
  private newBtn: HTMLButtonElement;
  private warning = "";
  private moveBtn: HTMLButtonElement;
  private newLbl: HTMLElement;
  private threadsEl: HTMLElement;
  private bodyEl: HTMLElement;
  private cb: ProjectHomeCallbacks;

  private projectId = "";
  private data: ProjectHomeData | null = null;
  private threads: HomeThreadRow[] | null = null;
  private doneExpanded = false;
  private error = "";

  constructor(container: HTMLElement, cb: ProjectHomeCallbacks) {
    this.cb = cb;
    this.root = el("section", "bp-project-home bp-hidden");
    this.root.setAttribute("data-testid", "project-home");

    const topbar = el("div", "bp-home-topbar");
    topbar.setAttribute("data-testid", "project-home-topbar");
    const topbarInner = el("div", "bp-home-topbar-inner");
    this.topPathEl = el("span", "bp-home-top-path");
    this.topKindEl = el("span", "bp-home-top-kind");
    topbarInner.append(this.topPathEl, this.topKindEl);
    topbar.appendChild(topbarInner);

    const scroll = el("div", "bp-home-scroll");
    const inner = el("div", "bp-home-inner");
    const head = el("header", "bp-home-head");
    const titleRow = el("div", "bp-home-title-row");
    this.titleEl = el("h1", "bp-home-title");
    this.titleEl.setAttribute("data-testid", "project-home-title");
    this.newBtn = el("button", "primary bp-home-new");
    this.newBtn.type = "button";
    this.newBtn.setAttribute("data-testid", "project-home-new-thread");
    const plus = el("span", "bp-home-new-plus", "+");
    plus.setAttribute("aria-hidden", "true");
    this.newLbl = el("span", "", t("thread.new", "New thread"));
    this.newBtn.append(plus, this.newLbl);
    this.newBtn.addEventListener("click", () => {
      if (this.projectId) this.cb.onNewThread(this.projectId);
    });
    titleRow.append(this.titleEl);
    if (this.cb.onEditor) titleRow.append(editorButton(() => this.cb.onEditor?.(this.projectId)));
    this.moveBtn = el("button", "bp-btn-ghost", t("web.clone.change.folder", "Change folder"));
    this.moveBtn.type = "button";
    this.moveBtn.onclick = () => this.cb.onMove?.(this.projectId);
    titleRow.append(this.moveBtn, this.newBtn);
    head.append(titleRow);

    this.threadsEl = el("div", "bp-home-threads");
    this.bodyEl = el("div", "bp-home-body");
    inner.append(head, this.threadsEl, this.bodyEl);
    scroll.appendChild(inner);
    this.root.append(topbar, scroll);
    container.appendChild(this.root);
  }

  public isOpen(): boolean {
    return this.projectId !== "";
  }

  /** The page for a project: its name at once, the rest when the hub answers (`setData`, `setThreads`). */
  public show(project: { id: string; title: string }): void {
    if (this.projectId !== project.id) {
      this.data = null;
      this.threads = null;
      this.doneExpanded = false;
      const scroller = this.root.querySelector(".bp-home-scroll");
      if (scroller) scroller.scrollTop = 0;
    }
    this.error = "";
    this.warning = "";
    this.projectId = project.id;
    this.moveBtn.hidden = !this.cb.onMove || !project.id || project.id.includes("~") || ["scratch", "chats"].includes(project.id);
    this.titleEl.textContent = project.title || project.id;
    this.root.classList.remove("bp-hidden");
    this.render();
  }

  public hide(): void {
    this.projectId = "";
    this.root.classList.add("bp-hidden");
  }

  public setTitle(title: string): void {
    if (title) this.titleEl.textContent = title;
  }

  public setData(data: ProjectHomeData): void {
    this.data = data;
    this.error = "";
    this.render();
  }

  public setThreads(rows: HomeThreadRow[]): void {
    this.threads = rows;
    this.render();
  }

  public showWarning(message: string): void {
    this.warning = message;
    this.render();
  }

  public setError(message: string): void {
    this.error = message;
    this.render();
  }

  public refreshLocale(): void {
    this.moveBtn.textContent = t("web.clone.change.folder", "Change folder");
    this.newLbl.textContent = t("thread.new", "New thread");
    if (this.isOpen()) this.render();
  }

  private section(title: string): HTMLElement {
    return el("h2", "bp-home-section", title);
  }

  private render(): void {
    const rawRoot = this.data?.root ?? "";
    this.topPathEl.textContent = shortenProjectPath(rawRoot);
    this.topPathEl.title = rawRoot;
    const isHw = Boolean(this.data && (this.data.boards.length > 0 || this.data.mech.length > 0));
    this.topKindEl.textContent = this.data
      ? isHw
        ? t("gpui.project.kind.hw", "Hardware")
        : t("gpui.project.kind.repo", "Repository")
      : "";
    this.topKindEl.classList.toggle("bp-hidden", !this.data);
    this.renderThreads();
    this.renderBody();
  }

  private renderThreadRow(r: HomeThreadRow): HTMLButtonElement {
    const row = el("button", "bp-home-row bp-home-thread" + (r.settled ? " bp-dim" : ""));
    row.type = "button";
    row.setAttribute("data-testid", `project-home-thread-${r.id}`);
    const dot = el("span", `bp-dot ${r.dot}`);
    if (r.status) dot.title = r.status;
    const title = el("span", "bp-home-row-main", r.title || "Untitled thread");
    row.append(dot, title);
    const chip = threadChipInfo(r);
    if (chip) {
      row.appendChild(el("span", chip.cls, chip.text));
    }
    const age = el("span", "bp-home-row-faint", r.age);
    row.appendChild(age);
    row.addEventListener("click", () => this.cb.onOpenThread(r.id));
    return row;
  }

  private renderThreads(): void {
    const frag = document.createDocumentFragment();
    const rows = this.threads;
    if (rows) {
      const open = rows.filter((r) => !r.settled);
      const done = rows.filter((r) => Boolean(r.settled));
      frag.appendChild(this.section(t("gpui.projects.threads", "THREADS ({n})", { n: open.length })));
      if (open.length === 0 && done.length === 0) {
        frag.appendChild(el("div", "bp-home-empty", t("gpui.no.threads.yet", "No threads yet.")));
      } else if (open.length === 0) {
        frag.appendChild(el("div", "bp-home-empty", t("gpui.no.open.threads", "No active threads.")));
      }
      for (const r of open) {
        frag.appendChild(this.renderThreadRow(r));
      }
      if (done.length > 0) {
        const showDone = this.doneExpanded || open.length === 0;
        const toggle = el("button", "bp-home-done-toggle");
        toggle.type = "button";
        toggle.setAttribute("data-testid", "project-home-done-toggle");
        toggle.setAttribute("aria-expanded", showDone ? "true" : "false");
        const chev = el("span", "bp-home-done-chev", showDone ? "▾" : "▸");
        const lbl = el("span", "", t("gpui.projects.done", "DONE ({n})", { n: done.length }));
        toggle.append(chev, lbl);
        toggle.addEventListener("click", () => {
          this.doneExpanded = !showDone;
          this.renderThreads();
        });
        frag.appendChild(toggle);
        if (showDone) {
          for (const r of done) {
            frag.appendChild(this.renderThreadRow(r));
          }
        }
      }
    }
    this.threadsEl.replaceChildren(frag);
  }

  private renderBody(): void {
    const frag = document.createDocumentFragment();
    const d = this.data;

    if (this.warning) frag.appendChild(el("div", "bp-home-error", this.warning));
    if (this.error) {
      const box = el("div", "bp-home-error");
      box.setAttribute("data-testid", "project-home-error");
      box.appendChild(el("span", "", this.error));
      const retry = el("button", "bp-btn-ghost", t("tools.retry", "Retry"));
      retry.type = "button";
      const pid = this.projectId;
      retry.addEventListener("click", () => this.cb.onRetry(pid));
      box.appendChild(retry);
      frag.appendChild(box);
    }
    if (!d) {
      if (!this.error) frag.appendChild(el("div", "bp-home-empty", t("web.home.loading", "Loading project…")));
      this.bodyEl.replaceChildren(frag);
      return;
    }

    // the goal and notes
    frag.appendChild(this.section(t("gpui.goal.notes", "GOAL & NOTES")));
    const intent = el("div", "bp-home-intent");
    intent.setAttribute("data-testid", "project-home-intent");
    if (intentIsEmpty(d.intent)) {
      frag.appendChild(el(
        "div",
        "bp-home-empty",
        t("gpui.no.goal.short", "No goal yet."),
      ));
    } else {
      for (const l of intentLines(d.intent)) {
        if (l.kind === "h") {
          intent.appendChild(el("div", "bp-home-intent-h", l.text));
        } else if (l.kind === "li") {
          const li = el("div", "bp-home-intent-li");
          const bullet = el("span", "bp-home-bullet", "•");
          bullet.setAttribute("aria-hidden", "true");
          li.append(bullet, el("span", "", l.text));
          intent.appendChild(li);
        } else {
          intent.appendChild(el("div", "", l.text));
        }
      }
      frag.appendChild(intent);
    }

    // the mechanical parts: the assembly (the file with the most in it) first
    if (d.mech.length > 0) {
      frag.appendChild(this.section(t("gpui.projects.mech", "MECHANICAL ({n})", { n: d.mech.length })));
      d.mech.forEach((m, i) => {
        const first = i === 0 && d.mech.length > 1;
        const row = this.fileRow("mech", `project-home-mech-${i}`);
        row.title = m.path;
        row.appendChild(el("span", "bp-home-row-main", m.name || m.path));
        if (first) row.appendChild(el("span", "bp-home-row-accent", t("gpui.assembly", "Assembly")));
        row.appendChild(el("span", "bp-home-row-faint", sizeText(m.size)));
        frag.appendChild(row);
      });
    }

    // what there is to order, and what the last estimate said beyond a price
    if (d.parts.length > 0) {
      frag.appendChild(this.section(t("gpui.projects.to.order", "TO ORDER ({n})", { n: d.parts.length })));
      const card = el("div", "bp-home-order");
      card.setAttribute("data-testid", "project-home-order");
      d.parts.forEach((p, i) => {
        const row = el("div", "bp-home-row");
        row.setAttribute("data-testid", `project-home-part-${i}`);
        row.append(
          el("span", "bp-home-row-main", p.name || p.path),
          el("span", "bp-home-row-dim", p.kind),
          el("span", "bp-home-row-faint", p.path),
        );
        card.appendChild(row);
      });
      if (d.leadDays > 0) {
        const lead = el(
          "div",
          "bp-home-order-note",
          d.leadDays === 1
            ? t("web.home.lead.one", "Lead time: 1 day")
            : t("web.home.lead", "Lead time: {n} days", { n: d.leadDays }),
        );
        lead.setAttribute("data-testid", "project-home-lead");
        card.appendChild(lead);
      }
      for (const w of d.warnings) {
        const warn = el("div", "bp-home-order-note warn", w);
        warn.setAttribute("data-testid", "project-home-warning");
        card.appendChild(warn);
      }
      frag.appendChild(card);
    }

    // the boards: a row opens Board right alongside Project Home
    if (d.boards.length > 0) {
      frag.appendChild(this.section(t("gpui.projects.boards", "BOARDS ({n})", { n: d.boards.length })));
      d.boards.forEach((b, i) => {
        const row = this.fileRow("board", `project-home-board-${i}`);
        row.appendChild(el("span", "bp-home-row-main", b));
        frag.appendChild(row);
      });
    }

    this.bodyEl.replaceChildren(frag);
  }

  /** A file's row: opens its viewer pane right alongside Project Home (works even before any thread exists). */
  private fileRow(kind: "board" | "mech", testId: string): HTMLElement {
    const row = el("button", "bp-home-row bp-home-open");
    row.type = "button";
    row.setAttribute("data-testid", testId);
    row.addEventListener("click", () => this.cb.onOpenViewer(kind));
    return row;
  }
}
