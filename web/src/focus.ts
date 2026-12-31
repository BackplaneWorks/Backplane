// Executive Focus & Chief-of-Staff modal/view for the Backplane Web client.
// Hidden cleanly when `focus.enabled` is OFF (default). Driven 100% by hub `focus.*` RPCs.
import { closeOutside } from "./backdrop";
import { trapDialog } from "./dom";
import type { Family } from "./methods";
import { trs } from "./i18n";
import { HeldReply } from "./held-reply";
import type { HubClient } from "./ws";

export interface FocusPillar {
  id: string;
  rank: number;
  title: string;
  detail: string;
  projects: string[];
  projectLabels: string[];
  openDecisions: number;
  driftingCount: number;
}

export interface FocusDecision {
  id: string;
  title: string;
  context: string;
  kind: string;
  kindLabel: string;
  deadlineAt: number;
  urgency: string;
  dueLabel: string;
  pillarId: string;
  pillarTitle: string;
  threadId: string;
  projectId: string;
  projectTitle: string;
  stagedAction: Record<string, unknown> | null;
  guardrailNote: string;
  status: string;
  snoozeUntil: number;
}

export interface FocusRadarItem {
  id: string;
  source: string;
  title: string;
  context: string;
  owner: string;
  projectId: string;
  projectTitle: string;
  threadId: string;
  pillarId: string;
  pillarTitle: string;
  dueAt: number;
  idleHours: number;
  urgency: string;
  reason: string;
  status: string;
}

export interface FocusSnapshot {
  enabled: boolean;
  soloCalendar: boolean;
  rhythm: string;
  pendingCount: number;
  pillars?: FocusPillar[];
  decisions?: FocusDecision[];
  radar?: FocusRadarItem[];
  morningBrief?: {
    id: string;
    dayKey: string;
    summary: string;
    topMovers?: Array<{ title?: string; detail?: string; kind?: string }>;
    meetingPrep?: Array<{ title?: string; note?: string }>;
    at?: number;
  } | null;
  eodSweep?: {
    id: string;
    dayKey: string;
    summary: string;
    shipped?: Array<{ title?: string; project?: string }>;
    looseCommitments?: Array<{ title?: string; owner?: string }>;
    overnightProposals?: Array<{
      id: string;
      title: string;
      project?: string;
      prompt?: string;
      launchedThreadId?: string;
    }>;
    at?: number;
  } | null;
}

function appendInlineMd(el: HTMLElement, raw: string): void {
  const re = /\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s),;]+)/g;
  let last = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(raw)) !== null) {
    if (m.index > last) {
      el.appendChild(document.createTextNode(raw.slice(last, m.index)));
    }
    if (m[1] !== undefined) {
      const strong = document.createElement("strong");
      strong.className = "bp-focus-strong";
      strong.textContent = m[1];
      el.appendChild(strong);
    } else if (m[2] !== undefined) {
      const code = document.createElement("code");
      code.className = "bp-focus-code";
      code.textContent = m[2];
      el.appendChild(code);
    } else if (m[3] !== undefined && m[4] !== undefined) {
      const a = document.createElement("a");
      a.className = "bp-focus-link";
      a.href = m[4];
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      a.textContent = m[3];
      el.appendChild(a);
    } else if (m[5] !== undefined) {
      const a = document.createElement("a");
      a.className = "bp-focus-link";
      a.href = m[5];
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      a.textContent = m[5];
      el.appendChild(a);
    }
    last = re.lastIndex;
  }
  if (last < raw.length) {
    el.appendChild(document.createTextNode(raw.slice(last)));
  }
}

function stagedPreview(staged: Record<string, unknown> | null | undefined): string {
  if (!staged || typeof staged !== "object") return "";
  const ty = String(staged.type ?? "");
  if (ty === "email_draft" || ty === "email_send") {
    const to = Array.isArray(staged.to) ? staged.to.map(String).join(", ") : String(staged.to ?? "");
    const subj = String(staged.subject ?? "");
    const body = String(staged.body ?? "").trim();
    const head = to && subj ? `Draft to ${to} · ${subj}` : subj ? `Email draft · ${subj}` : "";
    return head && body ? `${head}\n${body.slice(0, 180)}` : head;
  }
  if (ty === "calendar_invite" || ty === "calendar_create") {
    const sum = String(staged.summary ?? "");
    const when = String(staged.when ?? staged.start ?? "");
    const att = Array.isArray(staged.attendees) ? staged.attendees.map(String) : [];
    if (!sum) return "";
    const head = when ? `Invite: ${sum} · ${when}` : `Invite: ${sum} (${att.length} attendee(s))`;
    return att.length > 0 ? `${head}\nGuests: ${att.join(", ")}` : head;
  }
  if (ty === "fab_release") {
    const oid = String(staged.order_id ?? "");
    const note = String(staged.summary ?? staged.note ?? "");
    return `${oid ? `Release ${oid} · ` : ""}${note}`.trim();
  }
  if (ty === "approve_pr") {
    return String(staged.note ?? staged.url ?? "");
  }
  if (ty === "delegate_thread") {
    return String(staged.prompt ?? "").slice(0, 140);
  }
  return "";
}

/** How often a push may ask for the brief while its panel is shut. */
export const FOCUS_SHUT_MS = 10_000;

export class FocusView {
  private hub: HubClient;
  private readonly held = new HeldReply();
  private soonTimer: ReturnType<typeof setTimeout> | null = null;
  private askedAt = -Infinity;
  private onStateChange: (snap: FocusSnapshot) => void;
  private backdrop: HTMLElement | null = null;
  private releaseTrap: (() => void) | null = null;
  private snap: FocusSnapshot = { enabled: false, soloCalendar: false, rhythm: "adaptive", pendingCount: 0 };
  private briefTab: "morning" | "eod" = "morning";
  private errorText = "";
  /** What the panel shows, as text: the same again is not drawn again. */
  private drawn = "";
  private toast: { text: string; undoDecisionId?: string } | null = null;

  constructor(hub: HubClient, onStateChange: (snap: FocusSnapshot) => void) {
    this.hub = hub;
    this.onStateChange = onStateChange;
  }

  getSnapshot(): FocusSnapshot {
    return this.snap;
  }

  isOpen(): boolean {
    return this.backdrop !== null;
  }

  /** After a push. While the panel is shut only its badge's count shows, so the whole brief is asked for once in FOCUS_SHUT_MS at most;
   * `open` asks at once. */
  refreshSoon(): void {
    if (this.backdrop) { void this.refresh(); return; }
    if (this.soonTimer !== null) return;
    const wait = this.askedAt + FOCUS_SHUT_MS - Date.now();
    if (wait <= 0) void this.refresh();
    else this.soonTimer = setTimeout(() => void this.refresh(), wait);
  }

  async refresh(): Promise<FocusSnapshot> {
    if (this.soonTimer !== null) clearTimeout(this.soonTimer);
    this.soonTimer = null;
    this.askedAt = Date.now();
    try {
      const res = await this.hub.rpcHeld<{ result?: FocusSnapshot } & Partial<FocusSnapshot>>(this.held, "focus.get", {});
      const data = (res && typeof res === "object" && "result" in res && res.result ? res.result : res) as FocusSnapshot;
      this.snap = data && typeof data.enabled === "boolean"
        ? data
        : { enabled: false, soloCalendar: false, rhythm: "adaptive", pendingCount: 0 };
      this.errorText = "";
    } catch (e) {
      this.errorText = e instanceof Error ? e.message : String(e);
    }
    this.onStateChange(this.snap);
    if (!this.snap.enabled && this.backdrop) {
      this.close();
    } else if (this.backdrop) {
      this.render();
    }
    return this.snap;
  }

  async open(tab?: "morning" | "eod"): Promise<void> {
    if (tab) this.briefTab = tab;
    await this.refresh();
    if (!this.snap.enabled) return;
    if (!this.backdrop) {
      const bd = document.createElement("div");
      bd.className = "bp-focus-backdrop";
      bd.setAttribute("data-testid", "focus-modal");
      bd.setAttribute("role", "dialog");
      bd.setAttribute("aria-label", trs("Executive Focus"));
      closeOutside(bd, () => this.close());
      document.body.appendChild(bd);
      this.backdrop = bd;
      this.releaseTrap = trapDialog(bd, { onEscape: () => this.close(), label: trs("Executive Focus") });
    }
    this.render();
  }

  close(): void {
    this.releaseTrap?.();
    this.releaseTrap = null;
    if (this.backdrop) {
      this.backdrop.remove();
      this.backdrop = null;
    }
  }

  private async runRpc(method: Family<"focus">, params: Record<string, unknown>): Promise<void> {
    try {
      const res = await this.hub.rpc<{ result?: FocusSnapshot } & Partial<FocusSnapshot>>(method, params);
      const data = (res && typeof res === "object" && "result" in res && res.result ? res.result : res) as FocusSnapshot;
      if (data && typeof data.enabled === "boolean") {
        this.snap = data;
      }
      this.errorText = "";
    } catch (e) {
      this.errorText = e instanceof Error ? e.message : String(e);
    }
    this.onStateChange(this.snap);
    if (this.backdrop) this.render();
  }

  /** Draws the panel when what it shows has changed. The place in the list and the focused button stay: the button is found by what it does to
   * which item, never by its position. */
  private render(): void {
    if (!this.backdrop) return;
    const now = JSON.stringify([this.snap, this.briefTab, this.errorText, this.toast]);
    if (now === this.drawn && this.backdrop.firstChild) return;
    this.drawn = now;
    const top = this.backdrop.querySelector(".bp-focus-body")?.scrollTop ?? 0;
    const had = document.activeElement;
    const focused = had && this.backdrop.contains(had) ? had.getAttribute("data-testid") : null;
    const card = document.createElement("div");
    card.className = "bp-focus-card";

    // Header
    const head = document.createElement("div");
    head.className = "bp-focus-head";

    const headLeft = document.createElement("div");
    headLeft.className = "bp-focus-head-left";
    const title = document.createElement("h2");
    title.className = "bp-focus-title";
    title.textContent = trs("Executive Focus");
    const rolePill = document.createElement("span");
    rolePill.className = "bp-focus-pill bp-focus-pill-accent";
    rolePill.textContent = trs("Chief of Staff");
    const guardPill = document.createElement("span");
    guardPill.className = "bp-focus-pill";
    guardPill.textContent = this.snap.soloCalendar
      ? trs("Guardrails: emails & external invites staged · solo blocks on")
      : trs("Guardrails: emails & external invites staged");
    headLeft.append(title, rolePill, guardPill);

    const headRight = document.createElement("div");
    headRight.className = "bp-focus-head-actions";

    const mkBtn = (label: string, cls: string, onClick: () => void, testId?: string) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = cls;
      b.textContent = label;
      if (testId) b.setAttribute("data-testid", testId);
      b.addEventListener("click", onClick);
      return b;
    };

    headRight.append(
      mkBtn(trs("Morning Brief"), "bp-focus-btn", () => {
        this.briefTab = "morning";
        void this.runRpc("focus.brief.generate", { kind: "morning" });
      }, "focus-gen-morning"),
      mkBtn(trs("EOD Sweep"), "bp-focus-btn", () => {
        this.briefTab = "eod";
        void this.runRpc("focus.brief.generate", { kind: "eod" });
      }, "focus-gen-eod"),
      mkBtn(trs("Refresh"), "bp-focus-btn bp-focus-btn-quiet", () => {
        void this.refresh();
      }, "focus-refresh"),
      mkBtn(trs("Close"), "bp-focus-btn bp-focus-btn-quiet", () => this.close(), "focus-close"),
    );

    head.append(headLeft, headRight);

    const body = document.createElement("div");
    body.className = "bp-focus-body";

    // Above the list, not in it: seen wherever the list is scrolled to
    const notes: HTMLElement[] = [];
    if (this.errorText) {
      const errEl = document.createElement("div");
      errEl.className = "bp-focus-error";
      errEl.textContent = this.errorText;
      notes.push(errEl);
    }

    if (this.toast) {
      const tEl = document.createElement("div");
      tEl.className = "bp-focus-preview";
      tEl.setAttribute("data-testid", "focus-toast");
      tEl.style.display = "flex";
      tEl.style.alignItems = "center";
      tEl.style.justifyContent = "space-between";
      tEl.style.gap = "12px";
      const txt = document.createElement("span");
      txt.textContent = this.toast.text;
      tEl.appendChild(txt);
      const actRow = document.createElement("div");
      actRow.className = "bp-focus-actions";
      if (this.toast.undoDecisionId) {
        const uid = this.toast.undoDecisionId;
        const undoBtn = document.createElement("button");
        undoBtn.type = "button";
        undoBtn.className = "bp-focus-btn bp-focus-btn-primary";
        undoBtn.textContent = trs("Undo");
        undoBtn.setAttribute("data-testid", "focus-toast-undo");
        undoBtn.addEventListener("click", () => {
          this.toast = null;
          void this.runRpc("focus.decision.act", { id: uid, action: "reopen" });
        });
        actRow.appendChild(undoBtn);
      }
      const dis = document.createElement("button");
      dis.type = "button";
      dis.className = "bp-focus-btn bp-focus-btn-quiet";
      dis.textContent = trs("Close");
      dis.setAttribute("data-testid", "focus-toast-close");
      dis.addEventListener("click", () => { this.toast = null; this.render(); });
      actRow.appendChild(dis);
      tEl.appendChild(actRow);
      notes.push(tEl);
    }

    // Brief & Overnight Handoff Strip
    body.appendChild(this.renderBriefStrip());
    // Zone 1: Pillars
    body.appendChild(this.renderPillarsZone());
    // Zone 2: Decisions
    body.appendChild(this.renderDecisionsZone());
    // Zone 3: Radar
    body.appendChild(this.renderRadarZone());

    card.append(head, ...notes, body);
    this.backdrop.replaceChildren(card);
    body.scrollTop = top;
    if (focused) [...card.querySelectorAll<HTMLElement>("button")].find((b) => b.getAttribute("data-testid") === focused)?.focus({ preventScroll: true });
  }

  private renderBriefStrip(): HTMLElement {
    const sec = document.createElement("section");
    sec.className = "bp-focus-brief";

    const bar = document.createElement("div");
    bar.className = "bp-focus-brief-bar";
    const tabs = document.createElement("div");
    tabs.className = "bp-focus-tabs";

    const tMorning = document.createElement("button");
    tMorning.type = "button";
    tMorning.className = `bp-focus-tab${this.briefTab === "morning" ? " active" : ""}`;
    tMorning.textContent = trs("Morning Brief");
    tMorning.setAttribute("data-testid", "focus-tab-morning");
    tMorning.addEventListener("click", () => { this.briefTab = "morning"; this.render(); });

    const tEod = document.createElement("button");
    tEod.type = "button";
    tEod.className = `bp-focus-tab${this.briefTab === "eod" ? " active" : ""}`;
    tEod.textContent = trs("End-of-Day Sweep & Overnight Handoff");
    tEod.setAttribute("data-testid", "focus-tab-eod");
    tEod.addEventListener("click", () => { this.briefTab = "eod"; this.render(); });

    tabs.append(tMorning, tEod);

    const rhythmTag = document.createElement("span");
    rhythmTag.className = "bp-focus-muted";
    rhythmTag.textContent = this.snap.rhythm === "manual"
      ? trs("Manual rhythm")
      : trs("Activity-driven rhythm · silent during bursts");

    bar.append(tabs, rhythmTag);
    sec.appendChild(bar);

    if (this.briefTab === "morning") {
      const mb = this.snap.morningBrief;
      if (!mb) {
        const empty = document.createElement("div");
        empty.className = "bp-focus-empty";
        empty.textContent = trs("No Morning Brief yet today. Click Morning Brief to synthesize one from live workspace activity.");
        sec.appendChild(empty);
      } else {
        const sum = document.createElement("div");
        sum.className = "bp-focus-summary";
        sum.textContent = mb.summary;
        sec.appendChild(sum);

        if (mb.topMovers && mb.topMovers.length > 0) {
          const grid = document.createElement("div");
          grid.className = "bp-focus-movers";
          mb.topMovers.forEach((m, i) => {
            const tile = document.createElement("div");
            tile.className = "bp-focus-mover";
            const top = document.createElement("div");
            top.className = "bp-focus-mover-meta";
            const num = document.createElement("span");
            num.className = "bp-focus-accent";
            num.textContent = `0${i + 1} · ${m.kind ?? ""}`;
            const det = document.createElement("span");
            det.className = "bp-focus-muted";
            det.textContent = m.detail ?? "";
            top.append(num, det);
            const ttl = document.createElement("div");
            ttl.className = "bp-focus-mover-title";
            ttl.textContent = m.title ?? "";
            tile.append(top, ttl);
            const pt = String((m as Record<string, unknown>).pillarTitle ?? "");
            if (pt) {
              const pEl = document.createElement("div");
              pEl.className = "bp-focus-muted";
              pEl.textContent = pt;
              tile.appendChild(pEl);
            }
            grid.appendChild(tile);
          });
          sec.appendChild(grid);
        }
      }
    } else {
      const eod = this.snap.eodSweep;
      if (!eod) {
        const empty = document.createElement("div");
        empty.className = "bp-focus-empty";
        empty.textContent = trs("No End-of-Day Sweep yet today. Click EOD Sweep to summarize shipped work and stage overnight runs.");
        sec.appendChild(empty);
      } else {
        const sum = document.createElement("div");
        sum.className = "bp-focus-summary";
        sum.textContent = eod.summary;
        sec.appendChild(sum);

        if (eod.shipped && eod.shipped.length > 0) {
          const row = document.createElement("div");
          row.className = "bp-focus-shipped";
          for (const s of eod.shipped) {
            const chip = document.createElement("span");
            chip.className = "bp-focus-shipped-chip";
            chip.textContent = s.project ? `${s.project} · ${s.title ?? ""}` : (s.title ?? "");
            row.appendChild(chip);
          }
          sec.appendChild(row);
        }

        if (eod.overnightProposals && eod.overnightProposals.length > 0) {
          const list = document.createElement("div");
          list.className = "bp-focus-overnight-list";
          for (const pr of eod.overnightProposals) {
            const item = document.createElement("div");
            item.className = "bp-focus-overnight-row";
            const info = document.createElement("div");
            info.className = "bp-focus-overnight-info";
            const ttl = document.createElement("div");
            ttl.className = "bp-focus-item-title";
            ttl.textContent = pr.title;
            const prm = document.createElement("div");
            prm.className = "bp-focus-item-sub";
            prm.textContent = pr.prompt ?? "";
            info.append(ttl, prm);

            if (pr.launchedThreadId) {
              const badge = document.createElement("span");
              badge.className = "bp-focus-pill bp-focus-pill-ok";
              badge.textContent = trs("Running overnight");
              item.append(info, badge);
            } else {
              const btn = document.createElement("button");
              btn.type = "button";
              btn.className = "bp-focus-btn bp-focus-btn-primary";
              btn.textContent = trs("Run overnight");
              btn.setAttribute("data-testid", `focus-overnight-${pr.id}`);
              btn.addEventListener("click", () => {
                void this.runRpc("focus.overnight.launch", { briefId: eod.id, proposalId: pr.id });
              });
              item.append(info, btn);
            }
            list.appendChild(item);
          }
          sec.appendChild(list);
        }
      }
    }

    return sec;
  }

  private renderPillarsZone(): HTMLElement {
    const pillars = this.snap.pillars ?? [];
    const sec = document.createElement("section");
    sec.className = "bp-focus-zone";
    const head = document.createElement("div");
    head.className = "bp-focus-zone-head";
    const h = document.createElement("span");
    h.textContent = trs("NORTH STAR · FOCUS PILLARS");
    const cnt = document.createElement("span");
    cnt.className = "bp-focus-muted";
    cnt.textContent = `${pillars.length}/5`;
    head.append(h, cnt);
    sec.appendChild(head);

    if (pillars.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-focus-empty-card";
      empty.textContent = trs("Ask your Uberbot to set your 3–5 Focus Pillars and map active projects.");
      sec.appendChild(empty);
      return sec;
    }

    const grid = document.createElement("div");
    grid.className = "bp-focus-pillars";
    pillars.forEach((p, idx) => {
      const card = document.createElement("div");
      card.className = "bp-focus-pillar";
      const top = document.createElement("div");
      top.className = "bp-focus-pillar-top";
      const num = document.createElement("span");
      num.className = "bp-focus-accent";
      num.textContent = `0${idx + 1}`;
      const counts = document.createElement("span");
      counts.className = "bp-focus-muted";
      const parts: string[] = [];
      if (p.openDecisions > 0) parts.push(`${p.openDecisions} waiting`);
      if (p.driftingCount > 0) parts.push(`${p.driftingCount} radar`);
      counts.textContent = parts.join(" · ");
      top.append(num, counts);

      const ttl = document.createElement("div");
      ttl.className = "bp-focus-item-title";
      ttl.textContent = p.title;
      const det = document.createElement("div");
      det.className = "bp-focus-item-sub";
      det.textContent = p.detail;

      card.append(top, ttl, det);
      if (p.projectLabels && p.projectLabels.length > 0) {
        const tags = document.createElement("div");
        tags.className = "bp-focus-tags";
        for (const lbl of p.projectLabels) {
          const tag = document.createElement("span");
          tag.className = "bp-focus-tag";
          tag.textContent = lbl;
          tags.appendChild(tag);
        }
        card.appendChild(tags);
      }
      grid.appendChild(card);
    });
    sec.appendChild(grid);
    return sec;
  }

  private renderDecisionsZone(): HTMLElement {
    const decisions = this.snap.decisions ?? [];
    const sec = document.createElement("section");
    sec.className = "bp-focus-zone";
    const head = document.createElement("div");
    head.className = "bp-focus-zone-head";
    const h = document.createElement("span");
    h.textContent = trs("DECISIONS WAITING ON YOU");
    const cnt = document.createElement("span");
    cnt.className = "bp-focus-muted";
    cnt.textContent = String(decisions.length);
    head.append(h, cnt);
    sec.appendChild(head);

    if (decisions.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-focus-empty-card";
      empty.textContent = trs("Clear queue. No decisions waiting on your sign-off.");
      sec.appendChild(empty);
      return sec;
    }

    const list = document.createElement("div");
    list.className = "bp-focus-decisions";
    for (const d of decisions) {
      const card = document.createElement("div");
      card.className = "bp-focus-decision";
      card.setAttribute("data-testid", `focus-decision-${d.id}`);

      const top = document.createElement("div");
      top.className = "bp-focus-decision-top";
      const meta = document.createElement("div");
      meta.className = "bp-focus-decision-meta";
      const kind = document.createElement("span");
      kind.className = "bp-focus-pill bp-focus-pill-accent";
      kind.textContent = d.kindLabel;
      meta.appendChild(kind);
      if (d.pillarTitle) {
        const pil = document.createElement("span");
        pil.className = "bp-focus-muted";
        pil.textContent = d.pillarTitle;
        meta.appendChild(pil);
      }
      const due = document.createElement("span");
      due.className = `bp-focus-due bp-focus-urgency-${d.urgency}`;
      due.textContent = d.dueLabel;
      top.append(meta, due);

      const ttl = document.createElement("div");
      ttl.className = "bp-focus-item-title";
      ttl.textContent = d.title;
      const ctx = document.createElement("div");
      ctx.className = "bp-focus-item-sub";
      appendInlineMd(ctx, d.context);

      card.append(top, ttl, ctx);

      const prev = stagedPreview(d.stagedAction);
      if (prev) {
        const preEl = document.createElement("div");
        preEl.className = "bp-focus-preview";
        appendInlineMd(preEl, prev);
        card.appendChild(preEl);
      }

      const foot = document.createElement("div");
      foot.className = "bp-focus-decision-foot";
      const guard = document.createElement("span");
      guard.className = "bp-focus-guardrail";
      guard.textContent = d.guardrailNote;

      const acts = document.createElement("div");
      acts.className = "bp-focus-actions";
      const addAct = (label: string, action: string, primary = false) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = primary ? "bp-focus-btn bp-focus-btn-primary" : "bp-focus-btn";
        b.textContent = label;
        b.setAttribute("data-testid", `focus-act-${d.id}-${action}`);
        b.addEventListener("click", () => {
          const verb = action === "approve" ? "Approved" : action === "delegate" ? "Delegated" : action === "snooze" ? "Snoozed 4h" : "Dropped";
          this.toast = { text: `${verb} · ${d.title}`, undoDecisionId: d.id };
          void this.runRpc("focus.decision.act", { id: d.id, action });
        });
        acts.appendChild(b);
      };
      addAct(trs("Approve"), "approve", true);
      addAct(trs("Delegate"), "delegate");
      addAct(trs("Snooze"), "snooze");
      addAct(trs("Drop"), "drop");

      foot.append(guard, acts);
      card.appendChild(foot);
      list.appendChild(card);
    }
    sec.appendChild(list);
    return sec;
  }

  private renderRadarZone(): HTMLElement {
    const radar = this.snap.radar ?? [];
    const sec = document.createElement("section");
    sec.className = "bp-focus-zone";
    const head = document.createElement("div");
    head.className = "bp-focus-zone-head";
    const h = document.createElement("span");
    h.textContent = trs("DRIFTING & PENDING RADAR");
    const cnt = document.createElement("span");
    cnt.className = "bp-focus-muted";
    cnt.textContent = String(radar.length);
    head.append(h, cnt);
    sec.appendChild(head);

    if (radar.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-focus-empty-card";
      empty.textContent = trs("Nothing drifting. Commitments and active projects are on track.");
      sec.appendChild(empty);
      return sec;
    }

    const list = document.createElement("div");
    list.className = "bp-focus-radar";
    for (const r of radar) {
      const row = document.createElement("div");
      row.className = "bp-focus-radar-row";
      const info = document.createElement("div");
      info.className = "bp-focus-radar-info";
      const line1 = document.createElement("div");
      line1.className = "bp-focus-radar-line1";
      const ttl = document.createElement("span");
      ttl.className = "bp-focus-item-title";
      ttl.textContent = r.title;
      const badge = document.createElement("span");
      badge.className = `bp-focus-tag bp-focus-urgency-${r.urgency}`;
      badge.textContent = r.reason;
      line1.append(ttl, badge);

      const meta = [r.projectTitle, r.owner].filter(Boolean).join(" · ");
      const sub = document.createElement("div");
      sub.className = "bp-focus-item-sub";
      appendInlineMd(sub, meta ? `${meta} — ${r.context}` : r.context);
      info.append(line1, sub);

      const acts = document.createElement("div");
      acts.className = "bp-focus-actions";
      const primaryAct = r.reason.startsWith("Idle") ? "delegate" : "resume";
      for (const [lbl, act] of [
        [trs("Resume"), "resume"],
        [trs("Delegate"), "delegate"],
        [trs("Park"), "park"],
        [trs("Archive"), "archive"],
      ] as const) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = act === primaryAct ? "bp-focus-btn bp-focus-btn-primary" : "bp-focus-btn bp-focus-btn-quiet";
        b.textContent = lbl;
        b.setAttribute("data-testid", `focus-radar-${r.source}-${r.id}-${act}`);
        b.addEventListener("click", () => {
          void this.runRpc("focus.radar.act", { id: r.id, source: r.source, action: act });
        });
        acts.appendChild(b);
      }

      row.append(info, acts);
      list.appendChild(row);
    }
    sec.appendChild(list);
    return sec;
  }
}
