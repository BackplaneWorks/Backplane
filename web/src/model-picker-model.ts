export interface PickerModelChoice {
  value: string;
  label: string;
  note: string;
  on: boolean;
  ok: boolean;
  why: string;
}

export interface PickerEffortChoice {
  value: string;
  label: string;
  on: boolean;
  ok: boolean;
  why: string;
  note: string;
}

export type PermissionMode = "approval-required" | "auto-accept-edits" | "auto" | "full-access";

export const PERMISSION_MODES: readonly PermissionMode[] = [
  "approval-required",
  "auto-accept-edits",
  "auto",
  "full-access",
];

export const PERMISSION_MODE_STORAGE_KEY = "bp.permission.mode";

export interface PickerPermissionChoice {
  value: string;
  label: string;
  on: boolean;
  ok: boolean;
  why: string;
  note: string;
}

export interface PickerProviderGroup {
  provider: string;
  label: string;
  ok: boolean;
  why: string;
  models: PickerModelChoice[];
}

export interface PickerFavoriteItem {
  key: string;
  provider: string;
  model: string;
  label: string;
  note: string;
  on: boolean;
  ok: boolean;
  why: string;
}

export interface PickerSnapshot {
  chip: string;
  provider: string;
  model: string;
  effort: string;
  runtime: string;
  efforts: PickerEffortChoice[];
  permissions: PickerPermissionChoice[];
  providers: PickerProviderGroup[];
  favoriteKeys: string[];
  favorites: PickerFavoriteItem[];
}

export interface PickerViewModelRow extends PickerModelChoice {
  provider: string;
  starred: boolean;
  starrable: boolean;
}

export interface PickerViewModelGroup {
  provider: string;
  label: string;
  ok: boolean;
  why: string;
  models: PickerViewModelRow[];
}

export interface PickerViewModel {
  favorites: PickerFavoriteItem[];
  groups: PickerViewModelGroup[];
  efforts: PickerEffortChoice[];
  permissions: PickerPermissionChoice[];
}

const PROVIDER_TITLES: Record<string, string> = {
  claude: "Claude Code",
  codex: "Codex CLI",
  grok: "Grok CLI",
  muse: "Muse Code",
  antigravity: "Google Antigravity",
  opencode: "OpenCode",
  pi: "Pi",
  omp: "Oh My Pi",
};

export const MAX_FAVORITES = 64;
export const MAX_FAV_LEN = 200;
const CTRL_RE = /[\x00-\x1f\x7f]/;
const WS_RE = /\s/;

export function parsePermissionMode(raw: unknown): PermissionMode | "" {
  if (typeof raw !== "string") return "";
  const trimmed = raw.trim();
  return (PERMISSION_MODES as readonly string[]).includes(trimmed) ? (trimmed as PermissionMode) : "";
}

/**
 * Normalize a hub wire `ThreadItem.runtime` value into a `PermissionMode`.
 * The hub's state fold omits the default mode (`"full-access"`), sending `runtime: ""` on the wire.
 * Missing (`undefined`/`null`) or unrecognized values return `null` so partial payloads never overwrite state.
 */
export function threadRuntimeMode(raw: unknown): PermissionMode | null {
  if (raw === "") return "full-access";
  const valid = parsePermissionMode(raw);
  return valid || null;
}

export function loadRememberedPermissionMode(
  storage: Pick<Storage, "getItem"> | null | undefined,
): PermissionMode | "" {
  try {
    return parsePermissionMode(storage?.getItem(PERMISSION_MODE_STORAGE_KEY));
  } catch {
    return "";
  }
}

export function saveRememberedPermissionMode(
  storage: Pick<Storage, "setItem"> | null | undefined,
  mode: unknown,
): PermissionMode | "" {
  const valid = parsePermissionMode(mode);
  if (!valid) return "";
  try {
    storage?.setItem(PERMISSION_MODE_STORAGE_KEY, valid);
  } catch {
    /* quota / private mode */
  }
  return valid;
}

export function clearRememberedPermissionMode(
  storage: Pick<Storage, "removeItem"> | null | undefined,
): void {
  try {
    storage?.removeItem(PERMISSION_MODE_STORAGE_KEY);
  } catch {
    /* private mode */
  }
}

export function newThreadCreateParams(
  projectId: string,
  rememberedRuntime?: string | null,
): { project: string; runtime?: PermissionMode } {
  const runtime = parsePermissionMode(rememberedRuntime);
  return runtime ? { project: projectId, runtime } : { project: projectId };
}

export function permissionPickParams(
  threadId: string,
  runtime: string,
): { thread: string; action: "runtime"; value: PermissionMode } | null {
  const valid = parsePermissionMode(runtime);
  if (!threadId || !valid) return null;
  return { thread: threadId, action: "runtime", value: valid };
}

export interface PermissionPickRpcResult<
  TThread extends { id: string; runtime?: string } = { id: string; runtime?: string },
> {
  thread?: TThread;
}

export const MIRROR_PENDING_TTL_MS = 3000;

export class PermissionChangeFailedError extends Error {
  public readonly causeError: unknown;
  constructor(cause: unknown) {
    const detail = cause instanceof Error && cause.message ? cause.message : "";
    super(detail ? `Could not update permissions (${detail}); message not sent.` : "Could not update permissions; message not sent.");
    this.name = "PermissionChangeFailedError";
    this.causeError = cause;
  }
}

export interface PermissionModeControllerOptions {
  now?: () => number;
  mirrorTtlMs?: number;
}

/**
 * Coordinates permission-mode selections, persistence, new-thread defaults, send serialization,
 * and bounded linked-machine mirror lag reconciliation.
 * - Per-thread serialization orders rapid permission picks and lets message sends wait for pending picks.
 * - Failed permission picks reject waiting sends with `PermissionChangeFailedError` so a message never
 *   runs under a previous looser permission mode without explicit user retry.
 * - Monotonic sequence numbering prevents delayed replies across threads/logout from overwriting newer choices.
 * - `newThreadParams` awaits any in-flight permission pick before reading the remembered default.
 * - Linked-machine threads (`<link>~<id>`) persist the hub-acknowledged selection and reconcile lagging mirror reads
 *   until caught up or until `mirrorTtlMs` elapses, whichever comes first.
 */
export class PermissionModeController {
  private seq = 0;
  private inFlight = new Set<Promise<void>>();
  private threadTail = new Map<string, { promise: Promise<void>; error: () => PermissionChangeFailedError | null }>();
  private threadSettledSeq = new Map<string, number>();
  private threadFailed = new Map<string, { seq: number; error: PermissionChangeFailedError }>();
  private mirrorPending = new Map<string, { from: PermissionMode; to: PermissionMode; at: number }>();
  private readonly now: () => number;
  private readonly mirrorTtlMs: number;

  constructor(
    private readonly storage: Pick<Storage, "getItem" | "setItem" | "removeItem"> | null | undefined,
    opts?: PermissionModeControllerOptions,
  ) {
    this.now = opts?.now ?? (() => Date.now());
    this.mirrorTtlMs = opts?.mirrorTtlMs ?? MIRROR_PENDING_TTL_MS;
  }

  public remembered(): PermissionMode | "" {
    return loadRememberedPermissionMode(this.storage);
  }

  public clearRemembered(): void {
    this.seq++;
    this.threadFailed.clear();
    this.mirrorPending.clear();
    clearRememberedPermissionMode(this.storage);
  }

  public hasPendingMirror(threadId: string): boolean {
    const pending = this.mirrorPending.get(threadId);
    if (!pending) return false;
    if (this.now() - pending.at >= this.mirrorTtlMs) {
      this.mirrorPending.delete(threadId);
      return false;
    }
    return true;
  }

  /**
   * Capture a per-thread guard token when a send, upload, slash command, or explicit retry begins.
   * Any permission pick already in flight or started afterwards that fails will have `seq > guard`,
   * blocking the send even if the rejection settles before the upload/queue completes.
   */
  public captureSendGuard(threadId: string): number {
    return this.threadSettledSeq.get(threadId) ?? 0;
  }

  /** A permission change for the thread is on its way. */
  public changing(threadId: string): boolean {
    return this.threadTail.has(threadId);
  }

  /**
   * Wait for any in-flight permission changes on `threadId` before sending a message or command on that thread.
   * Throws `PermissionChangeFailedError` if the latest awaited permission change on `threadId` failed, or if
   * a permission change failed after `sinceSeq` (e.g. during an attachment upload, re-upload, or queued wait).
   */
  public async awaitPendingForThread(threadId: string, sinceSeq?: number): Promise<void> {
    if (!threadId) return;
    let lastTailError: PermissionChangeFailedError | null = null;
    while (true) {
      const tail = this.threadTail.get(threadId);
      if (!tail) break;
      await tail.promise;
      if (this.threadTail.get(threadId) === tail || !this.threadTail.has(threadId)) {
        lastTailError = tail.error();
        break;
      }
    }
    if (sinceSeq !== undefined) {
      const failed = this.threadFailed.get(threadId);
      if (failed && failed.seq > sinceSeq) throw failed.error;
      return;
    }
    if (lastTailError) throw lastTailError;
  }

  public async newThreadParams(projectId: string): Promise<{ project: string; runtime?: PermissionMode }> {
    while (this.inFlight.size > 0) {
      await Promise.all([...this.inFlight]);
    }
    return newThreadCreateParams(projectId, this.remembered());
  }

  /**
   * Reconcile an incoming hub/mirror `ThreadItem.runtime` value for `threadId`.
   * Returns `null` when the field is absent/unrecognized and no active reconciliation applies.
   */
  public reconcileRuntime(threadId: string, rawRuntime: unknown): PermissionMode | null {
    const mode = threadRuntimeMode(rawRuntime);
    const pending = this.mirrorPending.get(threadId);
    if (!pending) return mode;
    if (this.now() - pending.at >= this.mirrorTtlMs) {
      this.mirrorPending.delete(threadId);
      return mode;
    }
    if (mode === null) return pending.to;
    if (mode === pending.to || mode !== pending.from) {
      this.mirrorPending.delete(threadId);
      return mode;
    }
    return pending.to;
  }

  /** Reconcile a loaded `thread.picker` snapshot against any active linked-machine permission ACK. */
  public reconcilePickerSnapshot(threadId: string, snap: PickerSnapshot): PickerSnapshot {
    const pending = this.mirrorPending.get(threadId);
    if (!pending) return snap;
    if (this.now() - pending.at >= this.mirrorTtlMs) {
      this.mirrorPending.delete(threadId);
      return snap;
    }
    const mode = parsePermissionMode(snap.runtime);
    const effective = this.reconcileRuntime(threadId, mode || undefined);
    return effective ? applyRuntimeToSnapshot(snap, effective) : snap;
  }

  public async select<TThread extends { id: string; runtime?: string }>(opts: {
    threadId: string;
    runtime: string;
    previousRuntime?: unknown;
    rpc: (params: { thread: string; action: "runtime"; value: PermissionMode }) => Promise<PermissionPickRpcResult<TThread>>;
    isCurrent: () => boolean;
    onApplied: (thread: TThread | undefined, applied: PermissionMode) => void;
    onError: (err: unknown) => void;
  }): Promise<void> {
    const params = permissionPickParams(opts.threadId, opts.runtime);
    if (!params) return;
    const pickSeq = ++this.seq;
    const prevMode = threadRuntimeMode(opts.previousRuntime);
    let failedError: PermissionChangeFailedError | null = null;
    const prevTail = this.threadTail.get(opts.threadId)?.promise ?? Promise.resolve();

    const task = prevTail.then(async () => {
      try {
        const res = await opts.rpc(params);
        this.threadSettledSeq.set(opts.threadId, Math.max(this.threadSettledSeq.get(opts.threadId) ?? 0, pickSeq));
        this.threadFailed.delete(opts.threadId);
        if (pickSeq !== this.seq) return;
        const acknowledged = params.value;
        saveRememberedPermissionMode(this.storage, acknowledged);

        let thread = res.thread;
        const returnedMode = thread ? threadRuntimeMode(thread.runtime) : null;
        if (opts.threadId.includes("~") && returnedMode && returnedMode !== acknowledged) {
          this.mirrorPending.set(opts.threadId, { from: returnedMode, to: acknowledged, at: this.now() });
          thread = { ...thread!, runtime: acknowledged };
        } else if (opts.threadId.includes("~") && !thread && prevMode && prevMode !== acknowledged) {
          this.mirrorPending.set(opts.threadId, { from: prevMode, to: acknowledged, at: this.now() });
        } else {
          this.mirrorPending.delete(opts.threadId);
        }

        if (!opts.isCurrent()) return;
        opts.onApplied(thread, acknowledged);
      } catch (err) {
        failedError = new PermissionChangeFailedError(err);
        this.threadSettledSeq.set(opts.threadId, Math.max(this.threadSettledSeq.get(opts.threadId) ?? 0, pickSeq));
        this.threadFailed.set(opts.threadId, { seq: pickSeq, error: failedError });
        if (pickSeq !== this.seq || !opts.isCurrent()) return;
        opts.onError(err);
      }
    });

    const entry = { promise: task, error: () => failedError };
    this.threadTail.set(opts.threadId, entry);
    this.inFlight.add(task);
    try {
      await task;
    } finally {
      this.inFlight.delete(task);
      if (this.threadTail.get(opts.threadId) === entry) {
        this.threadTail.delete(opts.threadId);
      }
    }
  }
}

export function normalizeFavProvider(provider: string): string {
  return provider.trim().replace(/^@+/, "").toLowerCase();
}

export function normalizeFavKey(provider: string, model: string): string {
  if (CTRL_RE.test(provider) || CTRL_RE.test(model)) return "";
  const p = normalizeFavProvider(provider);
  const m = model.trim();
  if (!p || !m || p.includes("/") || WS_RE.test(p)) return "";
  if (p.length + 1 + m.length > MAX_FAV_LEN) return "";
  return `${p}/${m}`;
}

export function parseFavKey(key: string): { provider: string; model: string } | null {
  const idx = key.indexOf("/");
  if (idx <= 0) return null;
  const rawProvider = key.slice(0, idx);
  const rawModel = key.slice(idx + 1);
  if (!normalizeFavKey(rawProvider, rawModel)) return null;
  return { provider: normalizeFavProvider(rawProvider), model: rawModel.trim() };
}

export function normalizeFavKeys(keys: unknown): string[] {
  if (!Array.isArray(keys)) return [];
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of keys) {
    if (typeof item !== "string") continue;
    const parsed = parseFavKey(item);
    if (!parsed) continue;
    const nk = `${parsed.provider}/${parsed.model}`;
    if (!seen.has(nk)) {
      seen.add(nk);
      out.push(nk);
      if (out.length >= MAX_FAVORITES) break;
    }
  }
  return out;
}

export function toggleFavoriteKey(
  keys: string[],
  provider: string,
  model: string,
  on?: boolean,
): { keys: string[]; starred: boolean } {
  const nk = normalizeFavKey(provider, model);
  const current = normalizeFavKeys(keys);
  if (!nk) return { keys: current, starred: false };
  const idx = current.indexOf(nk);
  const want = on !== undefined ? on : idx < 0;
  if (want && idx < 0) {
    if (current.length >= MAX_FAVORITES) {
      return { keys: current, starred: false };
    }
    current.push(nk);
  } else if (!want && idx >= 0) {
    current.splice(idx, 1);
  }
  return { keys: current, starred: want };
}

function asObj(v: unknown): Record<string, unknown> | null {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}

function asArr(v: unknown): unknown[] {
  return Array.isArray(v) ? v : [];
}

function asStr(v: unknown): string {
  return typeof v === "string" ? v : "";
}

function providerLabel(id: string): string {
  return PROVIDER_TITLES[id] ?? id;
}

function buildFavoriteItems(
  providers: PickerProviderGroup[],
  favoriteKeys: string[],
  curProvider: string,
  curModel: string,
): PickerFavoriteItem[] {
  const byProvider = new Map<string, PickerProviderGroup>();
  for (const g of providers) byProvider.set(g.provider, g);
  const out: PickerFavoriteItem[] = [];
  for (const key of normalizeFavKeys(favoriteKeys)) {
    const parsed = parseFavKey(key);
    if (!parsed) continue;
    const grp = byProvider.get(parsed.provider);
    const hasCatalog = Boolean(grp && grp.models.some((m) => m.value !== ""));
    const hit = grp?.models.find((m) => m.value === parsed.model);
    let ok = hit ? hit.ok && (grp?.ok ?? true) : (grp?.ok ?? true);
    let why = hit?.why || grp?.why || "";
    if (ok && hasCatalog && !hit) {
      ok = false;
      why = "not available on this machine";
    }
    out.push({
      key,
      provider: parsed.provider,
      model: parsed.model,
      label: hit?.label || parsed.model,
      note: hit?.note || "",
      on: parsed.provider === curProvider && parsed.model === curModel,
      ok,
      why,
    });
  }
  return out;
}

export function parsePickerResponse(raw: unknown, fallbackFavKeys: string[] = []): PickerSnapshot {
  const root = asObj(raw);
  const picker = asObj(root?.picker) ?? root ?? {};
  const sections = asArr(picker.sections).map(asObj).filter((s): s is Record<string, unknown> => Boolean(s));

  const sectionByAction = (action: string) => sections.find((s) => asStr(s.action) === action);
  const provSec = sectionByAction("provider");
  const modelSec = sectionByAction("model");
  const effortSec = sectionByAction("effort");
  const permSec = sectionByAction("runtime");

  const provChoices = asArr(provSec?.choices).map(asObj).filter((c): c is Record<string, unknown> => Boolean(c));
  const modelChoicesRaw = asArr(modelSec?.choices).map(asObj).filter((c): c is Record<string, unknown> => Boolean(c));
  const effortChoicesRaw = asArr(effortSec?.choices).map(asObj).filter((c): c is Record<string, unknown> => Boolean(c));
  const permChoicesSrc = permSec ? permSec.choices : asObj(picker.permissions)?.choices;
  const permChoicesRaw = asArr(permChoicesSrc).map(asObj).filter((c): c is Record<string, unknown> => Boolean(c));

  const chip = asStr(picker.chip);
  const curProviderRaw =
    asStr(provChoices.find((c) => c.on === true)?.value) ||
    chip.split("/")[0]?.trim() ||
    "claude";
  const curProvider = normalizeFavProvider(curProviderRaw) || "claude";
  const curModel = asStr(modelChoicesRaw.find((c) => c.on === true)?.value);
  const curEffort = asStr(effortChoicesRaw.find((c) => c.on === true)?.value);

  const efforts: PickerEffortChoice[] = effortChoicesRaw.map((e) => ({
    value: asStr(e.value),
    label: asStr(e.label) || "auto",
    on: e.on === true,
    ok: e.ok !== false,
    why: asStr(e.why),
    note: asStr(e.note),
  }));

  const permissions: PickerPermissionChoice[] = permChoicesRaw
    .map((c) => ({
      value: asStr(c.value),
      label: asStr(c.label) || asStr(c.value),
      on: c.on === true,
      ok: c.ok !== false,
      why: asStr(c.why),
      note: asStr(c.note),
    }))
    .filter((c) => c.value !== "");
  const curRuntime = asStr(permissions.find((c) => c.on)?.value);

  const agentsObj = asObj(picker.agents);
  const providerIds: string[] = [];
  const seenProv = new Set<string>();
  const addProv = (id: string) => {
    const n = normalizeFavProvider(id);
    if (n && !seenProv.has(n)) {
      seenProv.add(n);
      providerIds.push(n);
    }
  };
  for (const c of provChoices) addProv(asStr(c.value) || asStr(c.label));
  if (agentsObj) {
    for (const k of Object.keys(agentsObj)) addProv(k);
  }
  addProv(curProvider);

  const providers: PickerProviderGroup[] = providerIds.map((pid) => {
    const pChoice = provChoices.find((c) => normalizeFavProvider(asStr(c.value) || asStr(c.label)) === pid);
    const agentInfo = asObj(agentsObj?.[pid]);
    const ok = agentInfo ? agentInfo.ok !== false : (pChoice ? pChoice.ok !== false : true);
    const why = asStr(agentInfo?.why) || asStr(pChoice?.why);
    const agentModels = asArr(agentInfo?.models).map(asObj).filter((m): m is Record<string, unknown> => Boolean(m));

    let models: PickerModelChoice[];
    if (agentModels.length > 0) {
      models = agentModels.map((m) => {
        const value = asStr(m.value);
        const label = asStr(m.label) || (value === "" ? "default" : value);
        const note = asStr(m.note);
        return {
          value,
          label,
          note,
          on: pid === curProvider && value === curModel,
          ok: m.ok !== false && ok,
          why: asStr(m.why) || why,
        };
      });
    } else if (pid === curProvider && modelChoicesRaw.length > 0) {
      models = modelChoicesRaw.map((m) => {
        const value = asStr(m.value);
        const rawLabel = asStr(m.label);
        const rawNote = asStr(m.note);
        return {
          value,
          label: value === "" ? "default" : value,
          note: rawNote || (rawLabel && rawLabel !== value && !(value === "" && rawLabel === "default") ? rawLabel : ""),
          on: m.on === true,
          ok: m.ok !== false && ok,
          why: asStr(m.why) || why,
        };
      });
    } else if (ok) {
      models = [
        {
          value: "",
          label: "default",
          note: "",
          on: pid === curProvider && curModel === "",
          ok: true,
          why: "",
        },
      ];
    } else {
      models = [];
    }

    if (pid === curProvider && curModel && !models.some((m) => m.value === curModel)) {
      const fromSec = modelChoicesRaw.find((m) => asStr(m.value) === curModel);
      const rawLabel = asStr(fromSec?.label);
      models.push({
        value: curModel,
        label: curModel,
        note: rawLabel && rawLabel !== curModel ? rawLabel : "",
        on: true,
        ok: true,
        why: "",
      });
    }

    return {
      provider: pid,
      label: providerLabel(pid),
      ok,
      why,
      models,
    };
  });

  const hasHubFavKeys = Array.isArray(picker.favoriteKeys);
  const rawFavRows = asArr(picker.favorites).map(asObj).filter((f): f is Record<string, unknown> => Boolean(f));
  const favoriteKeys = hasHubFavKeys
    ? normalizeFavKeys(picker.favoriteKeys)
    : rawFavRows.length > 0
      ? normalizeFavKeys(rawFavRows.map((f) => asStr(f.key) || normalizeFavKey(asStr(f.provider), asStr(f.model))))
      : normalizeFavKeys(fallbackFavKeys);

  const favorites: PickerFavoriteItem[] =
    rawFavRows.length > 0
      ? rawFavRows
          .map((f) => {
            const p = normalizeFavProvider(asStr(f.provider));
            const m = asStr(f.model).trim();
            const key = normalizeFavKey(p, m);
            if (!key) return null;
            return {
              key,
              provider: p,
              model: m,
              label: asStr(f.label) || m,
              note: asStr(f.note),
              on: f.on === true || (p === curProvider && m === curModel),
              ok: f.ok !== false,
              why: asStr(f.why),
            };
          })
          .filter((x): x is PickerFavoriteItem => Boolean(x))
      : buildFavoriteItems(providers, favoriteKeys, curProvider, curModel);

  return {
    chip,
    provider: curProvider,
    model: curModel,
    effort: curEffort,
    runtime: curRuntime,
    efforts,
    permissions,
    providers,
    favoriteKeys,
    favorites,
  };
}

export function applyRuntimeToSnapshot(snap: PickerSnapshot, runtime: unknown): PickerSnapshot {
  const valid = threadRuntimeMode(runtime);
  if (!valid || !snap.permissions.some((p) => p.value === valid)) return snap;
  if (snap.runtime === valid && snap.permissions.every((p) => p.on === (p.value === valid))) return snap;
  return {
    ...snap,
    runtime: valid,
    permissions: snap.permissions.map((p) => ({ ...p, on: p.value === valid })),
  };
}

export function applyFavoriteKeysToSnapshot(snap: PickerSnapshot, keys: string[]): PickerSnapshot {
  const favoriteKeys = normalizeFavKeys(keys);
  return {
    ...snap,
    favoriteKeys,
    favorites: buildFavoriteItems(snap.providers, favoriteKeys, snap.provider, snap.model),
  };
}

/** Normalize short hyphenated version numbers (`5-6`, `4-5-1`) to dotted form (`5.6`, `4.5.1`) without touching dates (`-20251001`, `2025-08-07`). */
export function normalizeVersions(s: string): string {
  const low = s.toLowerCase();
  let out = "";
  let i = 0;
  while (i < low.length) {
    const ch = low[i];
    if (ch === "-" && i > 0 && i + 1 < low.length && isAsciiDigit(low.charCodeAt(i - 1)) && isAsciiDigit(low.charCodeAt(i + 1))) {
      let l = i;
      while (l > 0 && isAsciiDigit(low.charCodeAt(l - 1))) l--;
      let r = i + 1;
      while (r < low.length && isAsciiDigit(low.charCodeAt(r))) r++;
      const llen = i - l;
      const rlen = r - (i + 1);
      let afterYear = false;
      if (l >= 2 && low[l - 1] === "-") {
        let y = l - 1;
        while (y > 0 && isAsciiDigit(low.charCodeAt(y - 1))) y--;
        afterYear = l - 1 - y >= 4;
      }
      if (llen >= 1 && llen <= 3 && rlen >= 1 && rlen <= 3 && !afterYear) {
        out += ".";
        i++;
        continue;
      }
    }
    out += ch;
    i++;
  }
  return out;
}

function isAsciiDigit(code: number): boolean {
  return code >= 48 && code <= 57;
}

function containsModelWord(hay: string, w: string): boolean {
  if (!w.includes(".")) return hay.includes(w);
  const lb = isAsciiDigit(w.charCodeAt(0));
  const rb = isAsciiDigit(w.charCodeAt(w.length - 1));
  let from = 0;
  while (from <= hay.length - w.length) {
    const start = hay.indexOf(w, from);
    if (start < 0) return false;
    const end = start + w.length;
    const okL = !lb || start === 0 || !isAsciiDigit(hay.charCodeAt(start - 1));
    const okR = !rb || end === hay.length || !isAsciiDigit(hay.charCodeAt(end));
    if (okL && okR) return true;
    from = start + 1;
  }
  return false;
}

/** Visible chip label for compact model buttons (e.g. swarm add): surfaces `"Opus 5.6"` / `"Claude Opus 5.6"` from `"Opus 5.6 · claude-opus-5-6"` when `label` is a bare family alias, preserving `[1m]`-style window tags when absent from the display name. */
export function compactModelLabel(value: string, label: string, note: string): string {
  if (!value || label === "default") return label || "default";
  const head = (note.split(" · ")[0] ?? "").trim();
  const base = label.split("[")[0].toLowerCase();
  const headLow = head.toLowerCase();
  const cmp = headLow.startsWith("claude ") ? headLow.slice(7) : headLow;
  if (base && cmp.startsWith(`${base} `)) {
    const src = value.includes("[") ? value : label;
    const br = src.indexOf("[");
    if (br >= 0) {
      const tag = src.slice(br).replace(/^\[+|\]+$/g, "").toUpperCase();
      if (tag && !headLow.includes(tag.toLowerCase())) {
        return `${head} (${tag})`;
      }
    }
    return head;
  }
  return label;
}

export function matchesModelQuery(query: string, hay: string): boolean {
  const words = normalizeVersions(query).trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return true;
  const norm = normalizeVersions(hay);
  return words.every((w) => containsModelWord(norm, w));
}

export function buildPickerViewModel(snap: PickerSnapshot, query: string): PickerViewModel {
  const hasQuery = query.trim().length > 0;

  const favSet = new Set(snap.favoriteKeys);
  const favorites = snap.favorites.filter((f) => matchesModelQuery(query, `${f.provider} ${f.model} ${f.label} ${f.note}`));

  const groups: PickerViewModelGroup[] = [];
  for (const g of snap.providers) {
    const models: PickerViewModelRow[] = g.models
      .filter((m) => matchesModelQuery(query, `${g.provider} ${g.label} ${m.value} ${m.label} ${m.note}`))
      .map((m) => {
        const key = m.value ? normalizeFavKey(g.provider, m.value) : "";
        return {
          ...m,
          provider: g.provider,
          starrable: m.value !== "",
          starred: Boolean(key && favSet.has(key)),
        };
      });
    if (models.length > 0 || (!hasQuery && !g.ok && g.why)) {
      groups.push({
        provider: g.provider,
        label: g.label,
        ok: g.ok,
        why: g.why,
        models,
      });
    }
  }

  return {
    favorites,
    groups,
    efforts: snap.efforts,
    permissions: snap.permissions,
  };
}
