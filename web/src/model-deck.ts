// The phone's full model picker, its facts and rules: every agent with its models in one answer of the hub (`thread.picker`), what the thread is on now,
// and the draft a person puts together, which is the sheet's alone until Set sends it whole. test/model-deck.test.ts runs it on
// test/mobile/model_deck_cases.json, which iOS (ModelDeck.swift) and Android (ModelDeck.kt) read too.

export interface DeckOption { value: string; label: string; note: string; cost: string }
export interface DeckModel {
  provider: string;
  value: string;
  /** "Opus 5.5"; "" for the agent's own default. */
  name: string;
  /** What its agent says beside the name: the exact id or a sentence. */
  sub: string;
  ok: boolean;
  why: string;
  /** The levels it takes, "" (auto) first; none when it takes no effort. */
  efforts: DeckOption[];
  /** Normal first; none when it has only that. */
  speeds: DeckOption[];
}
export interface DeckAgent { id: string; ok: boolean; why: string; update: string; models: DeckModel[]; /** false: an older hub lists it when asked for it */ listed: boolean }
export interface DeckPick { provider: string; model: string; effort: string; speed: string; runtime: string; account: string }
export interface DeckRow { label: string; value: string; note: string; why: string; on: boolean; ok: boolean }

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => (v && typeof v === "object" && !Array.isArray(v) ? (v as Obj) : {});
const list = (v: unknown): Obj[] => (Array.isArray(v) ? v.filter((x) => x && typeof x === "object") as Obj[] : []);
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const option = (o: Obj): DeckOption => ({ value: str(o.value), label: str(o.label) || str(o.value), note: str(o.note), cost: str(o.cost) });
export const keyOf = (m: { provider: string; value: string }): string => `${m.provider}/${m.value}`;

/** "Opus 5.5 · claude-opus-5-5" is a name and what goes with it; a model without a name of its own goes by its id. */
function named(value: string, words: string): { name: string; sub: string } {
  if (!value) return { name: "", sub: words === "default" ? "" : words };
  const parts = words.split(" · ").map((s) => s.trim()).filter(Boolean);
  if (!parts.length) return { name: value, sub: "" };
  const rest = parts.length > 1 ? parts.slice(1).join(" · ") : value;
  return { name: parts[0]!, sub: rest === parts[0] ? "" : rest };
}

export class ModelDeck {
  agents: DeckAgent[] = [];
  now: DeckPick;
  /** The starred models in the person's order; null from a hub that keeps none. */
  stars: DeckModel[] | null;
  approvals: DeckRow[];

  constructor(raw: unknown) {
    const p = obj(obj(raw).picker ?? raw);
    const sections = list(p.sections);
    const rows = (a: string): Obj[] => list(sections.find((s) => s.action === a)?.choices);
    const on = (r: Obj[]): string => str(r.find((c) => c.on === true)?.value);
    const providers = rows("provider"), models = rows("model"), efforts = rows("effort"), speeds = rows("speed");
    const others = p.agents && typeof p.agents === "object" ? obj(p.agents) : null;
    this.now = { provider: on(providers), model: on(models), effort: on(efforts), speed: on(speeds), runtime: on(rows("runtime")), account: on(rows("account")) };
    this.approvals = rows("runtime").map((c) => ({ label: str(c.label) || str(c.value), value: str(c.value), note: str(c.note), why: str(c.why), on: c.on === true, ok: c.ok !== false }));
    const ids = providers.map((c) => str(c.value));
    for (const k of Object.keys(others ?? {}).sort()) if (!ids.includes(k)) ids.push(k);
    const all = ids.map((id): DeckAgent => {
      const c = providers.find((x) => str(x.value) === id);
      const a = others && others[id] ? obj(others[id]) : null;
      const ok = (a ?? c)?.ok !== false;
      const base = list(a?.efforts).map(option);
      const levels = (row: Obj | undefined): DeckOption[] =>
        Array.isArray(row?.efforts) ? (row.efforts as unknown[]).map((v) => base.find((b) => b.value === v) ?? { value: str(v), label: str(v), note: "", cost: "" }) : base;
      let listed: DeckModel[] | null = null;
      // the thread's own agent: the list of its own account, as the sections have it; another agent's as `agents` has it
      if (id === this.now.provider && models.length) {
        listed = models.map((m) => {
          const value = str(m.value), label = str(m.label), note = str(m.note);
          const twin = list(a?.models).find((x) => str(x.value) === value);
          const words = !value ? note || str(twin?.note) : label !== value || !note ? label : note;
          return { provider: id, value, ...named(value, words), ok: m.ok !== false && ok, why: str(m.why),
            efforts: m.on === true || !a ? efforts.map(option) : levels(twin), speeds: m.on === true ? speeds.map(option) : list(twin?.speeds).map(option) };
        });
      } else if (a) {
        listed = list(a.models).map((m) => ({ provider: id, value: str(m.value), ...named(str(m.value), str(m.note)), ok: m.ok !== false && ok, why: str(m.why),
          efforts: levels(m), speeds: list(m.speeds).map(option) }));
      }
      return { id, ok, why: a ? str(a.why) : str(c?.why), update: str(a?.update), models: listed ?? [], listed: listed !== null || !ok };
    });
    this.agents = [...all.filter((a) => a.ok), ...all.filter((a) => !a.ok)];
    this.stars = Array.isArray(p.favorites) ? list(p.favorites).map((s) => {
      const known = this.agent(str(s.provider))?.models.find((m) => m.value === str(s.model));
      if (known) return s.ok === false ? { ...known, ok: false, why: str(s.why) } : known;
      return { provider: str(s.provider), value: str(s.model), ...named(str(s.model), str(s.note) || str(s.label)), ok: s.ok !== false, why: str(s.why), efforts: [], speeds: [] };
    }) : null;
  }

  agent(id: string): DeckAgent | undefined { return this.agents.find((a) => a.id === id); }
  model(p: DeckPick): DeckModel | undefined {
    return this.agent(p.provider)?.models.find((m) => m.value === p.model) ?? this.stars?.find((m) => m.provider === p.provider && m.value === p.model);
  }
  starred(m: DeckModel): boolean { return this.stars?.some((s) => keyOf(s) === keyOf(m)) ?? false; }

  /** A draft as it would be set: an effort or a speed its model does not take is the model's own, and the account is the one the thread's agent has.
   *  The draft keeps what was asked, so going through a model without "high" and back loses nothing. */
  settled(p: DeckPick): DeckPick {
    const m = this.model(p);
    return { ...p, effort: m && !m.efforts.some((e) => e.value === p.effort) ? "" : p.effort, speed: m && !m.speeds.some((s) => s.value === p.speed) ? "" : p.speed,
      account: p.provider === this.now.provider ? p.account : "" };
  }
  changed(p: DeckPick): boolean { const a = this.settled(p), b = this.settled(this.now); return (Object.keys(a) as (keyof DeckPick)[]).some((k) => a[k] !== b[k]); }

  /** An older hub's answer for one agent, asked for by name, put into what is listed. */
  add(id: string, other: ModelDeck): void {
    const a = other.agent(id), mine = this.agent(id);
    if (a && mine) { mine.models = a.models; mine.listed = true; }
  }
  /** A star put on or taken off, before the hub's own list is back. */
  star(m: DeckModel, on: boolean): void {
    if (!this.stars) return;
    this.stars = this.stars.filter((s) => keyOf(s) !== keyOf(m));
    if (on) this.stars.push(m);
  }

  /** What the hub is asked for when it takes all of it at once. */
  request(to: DeckPick): Record<string, string> {
    const t = this.settled(to);
    const out: Record<string, string> = { provider: t.provider, model: t.model, effort: t.effort, speed: t.speed };
    if (t.runtime !== this.now.runtime) out.runtime = t.runtime;
    return out;
  }
  /** The same for an older hub, in the order that never leaves the thread on an agent with another one's model: agent and model in one, then the rest. */
  steps(to: DeckPick): [string, string][] {
    const t = this.settled(to), n = this.settled(this.now), moved = t.provider !== n.provider;
    const out: [string, string][] = [];
    if (moved || t.model !== n.model) out.push(["switch", t.model]);
    if (moved || t.effort !== n.effort) out.push(["effort", t.effort]);
    if (moved || t.speed !== n.speed) out.push(["speed", t.speed]);
    if (t.runtime !== n.runtime) out.push(["runtime", t.runtime]);
    return out;
  }
}

export type DeckCall = [method: "thread.model", params: Record<string, string>] | [method: "thread.pick", params: { action: "effort" | "speed" | "runtime"; value: string }];
/**
 * Set, sent: in one request where the hub takes it all (`modelSet`), else agent and model first and the approval level last. `took` hears each answer.
 * It is over only when the last of it is: until then the thread may still be on the approval level from before.
 */
export async function setDeck<T>(
  deck: ModelDeck, to: DeckPick, whole: boolean,
  rpc: (...call: DeckCall) => Promise<{ thread?: T }>, took: (r: { thread?: T }) => void = () => {},
): Promise<{ thread?: T }> {
  const steps = deck.steps(to);
  let r: { thread?: T } = {};
  if (whole && steps.length) took(r = await rpc("thread.model", deck.request(to)));
  else for (const [action, value] of steps) took(r = await (action === "switch" ? rpc("thread.model", { provider: to.provider, model: value }) : rpc("thread.pick", { action: action as "effort" | "speed" | "runtime", value })));
  return r;
}
