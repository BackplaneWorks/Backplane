export interface LaunchedThread {
  threadId: string;
  title: string;
  projectId?: string;
  projectName?: string;
  machine?: string;
  label?: string;
  url?: string;
  replyTo?: string;
  at?: number;
}

export function launchedThreadLabel(item: LaunchedThread): string {
  const existing = (item.label ?? "").trim();
  if (existing) return existing;
  const proj = (item.projectName ?? "").trim().replace(/^%+/, "");
  const title = (item.title ?? "").trim();
  const tid = (item.threadId ?? "").trim();
  const base = proj && title ? `%${proj} · ${title}` : title || (proj ? `%${proj} · ${tid}` : tid);
  const machine = (item.machine ?? "").trim().replace(/^~+/, "");
  return machine ? `${base} · ~${machine}` : base;
}

export function dedupeLaunchedThreads(
  items: LaunchedThread[] | undefined,
): Array<LaunchedThread & { label: string; url: string }> {
  if (!items || items.length === 0) return [];
  const seen = new Set<string>();
  const out: Array<LaunchedThread & { label: string; url: string }> = [];
  for (const item of items) {
    const tid = (item.threadId ?? "").trim();
    if (!tid || seen.has(tid)) continue;
    seen.add(tid);
    const url = (item.url ?? "").trim() || `backplane://thread/${tid}`;
    out.push({ ...item, threadId: tid, label: launchedThreadLabel(item), url });
  }
  return out;
}
