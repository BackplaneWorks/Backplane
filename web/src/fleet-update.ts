// Fleet "Update all machines & providers" + Silent Background Auto-Updates UI (Web client).

export interface ProviderUpdateItem {
  id: string;
  title: string;
  state: string;
  oldVersion: string;
  newVersion: string;
  note: string;
  retryable: boolean;
  page: string;
}

export interface AppUpdateItem {
  state: string;
  channel: string;
  oldVersion: string;
  newVersion: string;
  note: string;
  activeTurns: number;
  retryable: boolean;
}

export interface MachineUpdateItem {
  id: string;
  name: string;
  isLocal: boolean;
  kind: string;
  os: string;
  online: boolean;
  state: string;
  note: string;
  app: AppUpdateItem;
  providers: ProviderUpdateItem[];
}

export interface SilentLogEntry {
  at: number;
  scope: string;
  machine: string;
  target: string;
  oldVersion: string;
  newVersion: string;
  outcome: string;
  note: string;
}

export interface SilentStatus {
  appEnabled: boolean;
  providersEnabled: boolean;
  peersEnabled: boolean;
  lastCheckedAt: number;
  lastUpdatedAt: number;
  deferredReason: string;
  summaryLine: string;
  history: SilentLogEntry[];
}

export interface FleetUpdateSummary {
  totalMachines: number;
  onlineMachines: number;
  offlineMachines: number;
  updated: number;
  upToDate: number;
  managedElsewhere?: number;
  manual?: number;
  waitingIdle: number;
  failed: number;
  inProgress: number;
  doneItems?: number;
  totalItems?: number;
}

export interface FleetUpdateSnapshot {
  runId: string;
  running: boolean;
  cancelled: boolean;
  startedAt: number;
  finishedAt: number;
  summary: FleetUpdateSummary;
  machines: MachineUpdateItem[];
  silent: SilentStatus;
}

export interface FleetBadge {
  label: string;
  tone: "ok" | "warn" | "bad" | "accent" | "neutral";
}

export function fleetStateBadge(state: string): FleetBadge {
  switch (state) {
    case "updated":
      return { label: "Updated", tone: "ok" };
    case "up_to_date":
    case "done":
      return { label: "Up to date", tone: "ok" };
    case "package":
      return { label: "Package", tone: "neutral" };
    case "off":
      return { label: "Off", tone: "neutral" };
    case "checking":
      return { label: "Checking…", tone: "accent" };
    case "downloading":
      return { label: "Downloading…", tone: "accent" };
    case "updating":
      return { label: "Updating…", tone: "accent" };
    case "waiting_idle":
      return { label: "Waiting for idle", tone: "warn" };
    case "offline":
      return { label: "Offline", tone: "warn" };
    case "manual":
      return { label: "Manual", tone: "neutral" };
    case "skipped":
    case "cancelled":
      return { label: "Skipped", tone: "neutral" };
    case "failed":
      return { label: "Failed", tone: "bad" };
    default:
      return { label: "Pending", tone: "neutral" };
  }
}

function fmtVer(v: string): string {
  const t = v.trim();
  if (!t) return "";
  if (t.startsWith("v") || !/^\d/.test(t)) return t;
  return `v${t}`;
}

export function formatFleetSummary(snap: FleetUpdateSnapshot | null, optimistic: boolean): string {
  if (optimistic || snap?.running) {
    const done = snap?.summary.doneItems ?? 0;
    const total = snap?.summary.totalItems ?? 0;
    const online = snap?.summary.onlineMachines ?? 1;
    const wait = snap?.summary.waitingIdle ?? 0;
    if (total > 0 && (done > 0 || total > online)) {
      return wait > 0 ? `${done} of ${total} done · ${wait} waiting for idle` : `${done} of ${total} done`;
    }
    return "Checking machines & providers…";
  }
  if (!snap || (snap.finishedAt === 0 && snap.machines.length === 0)) {
    return "Update Backplane and all installed AI provider CLIs across this computer and connected paired machines.";
  }
  const s = snap.summary;
  const parts: string[] = [];
  if (snap.finishedAt > 0) {
    const dur = Math.max(0, snap.finishedAt - (snap.startedAt || snap.finishedAt));
    parts.push(`Finished · took ${dur}\u00A0s`);
  }
  if (s.updated > 0) parts.push(`${s.updated}\u00A0updated`);
  if (s.upToDate > 0) parts.push(`${s.upToDate}\u00A0up to date`);
  if (s.waitingIdle > 0) parts.push(`${s.waitingIdle}\u00A0waiting for idle`);
  if (s.offlineMachines > 0) parts.push(`${s.offlineMachines}\u00A0offline`);
  if (s.failed > 0) parts.push(`${s.failed}\u00A0failed`);
  if ((s.managedElsewhere ?? 0) > 0) parts.push(`${s.managedElsewhere}\u00A0managed elsewhere`);
  if ((s.manual ?? 0) > 0) parts.push(`${s.manual}\u00A0manual`);
  return parts.length > 0 ? parts.join(" · ") : "Fleet update finished.";
}

export interface FleetUpdateCallbacks {
  onStart: (machines?: string[], providers?: string[], retryFailed?: boolean) => void;
  onCancel: () => void;
  onOpenMachines?: () => void;
  onSetSilent?: (patch: { app?: boolean; providers?: boolean; peers?: boolean }) => void;
}

function el(tag: string, cls: string, text = ""): HTMLElement {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text) n.textContent = text;
  return n;
}

function pill(text: string, tone: string): HTMLElement {
  return el("span", `bp-status-pill ${tone || "neutral"}`, text);
}

export function renderFleetUpdateCard(
  snap: FleetUpdateSnapshot | null,
  optimistic: boolean,
  cb: FleetUpdateCallbacks,
  compactAbout = false,
): HTMLElement {
  const running = optimistic || Boolean(snap?.running);
  const failedCount = snap?.summary.failed ?? 0;
  const failed = failedCount > 0 && !running;
  const waiting = (snap?.summary.waitingIdle ?? 0) > 0 && !running;
  const updated = (snap?.summary.updated ?? 0) > 0 && !running;

  const card = el(
    "section",
    `bp-fleet-card${running ? " is-running" : ""}`,
  );
  card.setAttribute("data-testid", "fleet-update-card");

  const head = el("div", "bp-fleet-head");
  const info = el("div", "bp-fleet-head-info");
  const titleRow = el("div", "bp-fleet-title-row");
  titleRow.appendChild(el("div", "bp-fleet-title", "Fleet updates"));
  if (!running) {
    if (failed) titleRow.appendChild(pill(`${failedCount} failed`, "bad"));
    else if (waiting) titleRow.appendChild(pill("Waiting for idle", "warn"));
    else if (updated) titleRow.appendChild(pill("Updated", "ok"));
    else if (snap && snap.finishedAt > 0) titleRow.appendChild(pill("Up to date", "ok"));
  }

  const note = el("div", "bp-fleet-note", formatFleetSummary(snap, optimistic));
  info.append(titleRow, note);

  const actions = el("div", "bp-fleet-actions");
  if (failed && !compactAbout) {
    const retryFailedBtn = document.createElement("button");
    retryFailedBtn.type = "button";
    retryFailedBtn.className = "bp-btn primary";
    retryFailedBtn.setAttribute("data-testid", "fleet-retry-failed-btn");
    retryFailedBtn.textContent = `Retry failed (${failedCount})`;
    retryFailedBtn.addEventListener("click", () => cb.onStart(undefined, undefined, true));
    actions.appendChild(retryFailedBtn);
  }
  const primaryBtn = document.createElement("button");
  primaryBtn.type = "button";
  primaryBtn.className = `bp-btn${failed && !compactAbout ? "" : " primary"}`;
  primaryBtn.setAttribute("data-testid", "fleet-update-btn");
  primaryBtn.textContent = running ? "Updating…" : "Update all machines & providers";
  primaryBtn.disabled = running;
  primaryBtn.addEventListener("click", () => cb.onStart());
  actions.appendChild(primaryBtn);

  if (running) {
    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "bp-btn";
    cancelBtn.setAttribute("data-testid", "fleet-update-cancel");
    cancelBtn.textContent = "Cancel";
    cancelBtn.addEventListener("click", () => cb.onCancel());
    actions.appendChild(cancelBtn);
  } else if (compactAbout && cb.onOpenMachines) {
    const linkBtn = document.createElement("button");
    linkBtn.type = "button";
    linkBtn.className = "bp-btn";
    linkBtn.textContent = "Open Machines";
    linkBtn.addEventListener("click", () => cb.onOpenMachines?.());
    actions.appendChild(linkBtn);
  }

  head.append(info, actions);
  card.appendChild(head);

  const machines = compactAbout ? [] : (snap?.machines ?? []);
  if (machines.length > 0) {
    const matrix = el("div", "bp-fleet-matrix");
    matrix.setAttribute("data-testid", "fleet-update-matrix");

    for (const m of machines) {
      const mbox = el("div", `bp-fleet-machine${m.online ? "" : " is-offline"}`);
      const mhead = el("div", "bp-fleet-machine-head");
      const mleft = el("div", "bp-fleet-machine-title");
      mleft.appendChild(el("span", "bp-fleet-machine-name", m.name));
      mleft.appendChild(
        el(
          "span",
          "bp-fleet-kind",
          m.isLocal ? "This computer" : m.kind === "cloud" ? "Cloud VM" : "Computer",
        ),
      );
      if (m.os) mleft.appendChild(el("code", "bp-fleet-os", m.os));
      const mFailed =
        (m.app?.state === "failed" ? 1 : 0) +
        m.providers.filter((pr) => pr.state === "failed").length;
      const mb = !m.online
        ? { label: "Offline", tone: "warn" as const }
        : mFailed > 0
          ? { label: `${mFailed} failed`, tone: "bad" as const }
          : fleetStateBadge(m.state);
      const mright = el("div", "bp-fleet-item-right");
      mright.appendChild(pill(mb.label, mb.tone));
      if (!m.online && !running) {
        const rb = document.createElement("button");
        rb.type = "button";
        rb.className = "bp-btn small";
        rb.textContent = "Retry";
        rb.addEventListener("click", () => cb.onStart([m.id]));
        mright.appendChild(rb);
      }
      mhead.append(mleft, mright);
      mbox.appendChild(mhead);

      if (!m.online) {
        mbox.appendChild(el("div", "bp-fleet-offline-note", m.note || "Machine is offline — skipped"));
      } else {
        const list = el("div", "bp-fleet-items");
        if (m.app && m.app.state) {
          const ab = fleetStateBadge(m.app.state);
          const arow = el("div", "bp-fleet-item");
          const aleft = el("div", "bp-fleet-item-left");
          aleft.appendChild(el("span", "bp-fleet-item-name", "Backplane"));
          if (m.app.channel) aleft.appendChild(el("span", "bp-fleet-item-meta", m.app.channel));
          if (m.app.note) {
            const cls =
              ab.tone === "bad"
                ? "bp-fleet-item-note is-bad"
                : ab.tone === "warn"
                  ? "bp-fleet-item-note is-warn"
                  : m.app.state === "updated"
                    ? "bp-fleet-item-note is-ok"
                    : "bp-fleet-item-note";
            aleft.appendChild(el("span", cls, m.app.note));
          }
          const aright = el("div", "bp-fleet-item-right");
          aright.appendChild(pill(ab.label, ab.tone));
          if (m.app.retryable && !running) {
            const rb = document.createElement("button");
            rb.type = "button";
            rb.className = "bp-btn small";
            rb.textContent = "Retry";
            rb.addEventListener("click", () => cb.onStart([m.id]));
            aright.appendChild(rb);
          }
          arow.append(aleft, aright);
          list.appendChild(arow);
        }

        for (const p of m.providers) {
          const pb = fleetStateBadge(p.state);
          const prow = el("div", "bp-fleet-item");
          const pleft = el("div", "bp-fleet-item-left");
          pleft.appendChild(el("span", "bp-fleet-item-name", p.title));
          if (p.note) {
            const cls =
              pb.tone === "bad"
                ? "bp-fleet-item-note is-bad"
                : pb.tone === "warn"
                  ? "bp-fleet-item-note is-warn"
                  : p.state === "updated"
                    ? "bp-fleet-item-note is-ok"
                    : "bp-fleet-item-note";
            const noteEl = el("span", cls, p.note);
            noteEl.title = p.note;
            pleft.appendChild(noteEl);
          }
          const pright = el("div", "bp-fleet-item-right");
          pright.appendChild(pill(pb.label, pb.tone));
          if (p.state === "manual" && p.page) {
            const gl = document.createElement("a");
            gl.className = "bp-btn small";
            gl.href = p.page;
            gl.target = "_blank";
            gl.rel = "noopener noreferrer";
            gl.textContent = "Open guide";
            pright.appendChild(gl);
          } else if (p.retryable && !running) {
            const rb = document.createElement("button");
            rb.type = "button";
            rb.className = "bp-btn small";
            rb.setAttribute("data-testid", `fleet-retry-${m.id}-${p.id}`);
            rb.textContent = "Retry";
            rb.addEventListener("click", () => cb.onStart([m.id], [p.id]));
            pright.appendChild(rb);
          }
          prow.append(pleft, pright);
          list.appendChild(prow);
        }
        mbox.appendChild(list);
      }
      matrix.appendChild(mbox);
    }
    card.appendChild(matrix);
  }

  return card;
}

export function renderSilentAutoUpdateSection(
  silent: SilentStatus | null,
  onSetSilent: (patch: { app?: boolean; providers?: boolean; peers?: boolean }) => void,
): HTMLElement {
  const sec = el("section", "bp-settings-section bp-silent-section");
  sec.setAttribute("data-testid", "settings-silent-updates");
  sec.appendChild(el("div", "bp-settings-subhead", "Silent background auto-updates"));

  const appOn = silent?.appEnabled ?? true;
  const provOn = silent?.providersEnabled ?? false;
  const peersOn = silent?.peersEnabled ?? true;

  const toggleRow = (
    title: string,
    detail: string,
    checked: boolean,
    testId: string,
    onChange: (next: boolean) => void,
  ): HTMLElement => {
    const row = el("div", "bp-settings-row");
    const info = el("div", "bp-settings-row-info");
    info.append(el("div", "bp-settings-row-title", title), el("div", "bp-settings-row-detail", detail));
    const ctrl = el("div", "bp-fleet-seg");
    const offBtn = document.createElement("button");
    offBtn.type = "button";
    offBtn.className = `bp-btn small${!checked ? " primary" : ""}`;
    offBtn.textContent = "Off";
    offBtn.setAttribute("data-testid", `${testId}-off`);
    offBtn.addEventListener("click", () => onChange(false));
    const onBtn = document.createElement("button");
    onBtn.type = "button";
    onBtn.className = `bp-btn small${checked ? " primary" : ""}`;
    onBtn.textContent = "On";
    onBtn.setAttribute("data-testid", `${testId}-on`);
    onBtn.addEventListener("click", () => onChange(true));
    ctrl.append(offBtn, onBtn);
    row.append(info, ctrl);
    return row;
  };

  sec.appendChild(
    toggleRow(
      "Backplane silent auto-update",
      "Download and stage Backplane updates quietly; restart only when idle with 0 active turns.",
      appOn,
      "silent-app",
      (next) => onSetSilent({ app: next }),
    ),
  );
  sec.appendChild(
    toggleRow(
      "Providers silent auto-update",
      "Periodically check and silently update installed AI provider CLIs in the background when idle.",
      provOn,
      "silent-providers",
      (next) => onSetSilent({ providers: next }),
    ),
  );
  if (provOn) {
    sec.appendChild(
      toggleRow(
        "Include paired machines",
        "Also propagate idle-safe silent provider updates to connected paired machines.",
        peersOn,
        "silent-peers",
        (next) => onSetSilent({ peers: next }),
      ),
    );
  }

  const logRow = el("div", "bp-settings-row bp-silent-log-row");
  const logInfo = el("div", "bp-settings-row-info");
  logInfo.append(
    el("div", "bp-settings-row-title", "Silent update log"),
    el(
      "div",
      "bp-settings-row-detail",
      silent?.summaryLine || (appOn || provOn ? "Enabled · waiting for first idle check." : "Silent background auto-updates are off."),
    ),
  );
  if (silent && silent.history.length > 0) {
    const hist = el("div", "bp-silent-history");
    for (const h of silent.history.slice(0, 5)) {
      const ov = fmtVer(h.oldVersion);
      const nv = fmtVer(h.newVersion);
      const delta = ov && nv && ov !== nv ? ` ${ov} → ${nv}` : "";
      const where = h.machine ? ` · ${h.machine}` : "";
      const outcomeLabel =
        h.outcome === "updated" ? "Updated"
        : h.outcome === "deferred" ? "Deferred"
        : h.outcome === "failed" ? "Failed"
        : "Checked";
      const outcomeTone =
        h.outcome === "updated" ? "ok"
        : h.outcome === "deferred" ? "warn"
        : h.outcome === "failed" ? "bad"
        : "neutral";
      const extra = h.note && (h.outcome === "failed" || h.outcome === "deferred") ? ` — ${h.note}` : "";
      const line = el("div", "bp-silent-history-item");
      line.append(
        pill(outcomeLabel, outcomeTone),
        el("span", "", `${h.target}${delta}${where}${extra}`),
      );
      hist.appendChild(line);
    }
    logInfo.appendChild(hist);
  }
  logRow.appendChild(logInfo);
  sec.appendChild(logRow);

  return sec;
}
