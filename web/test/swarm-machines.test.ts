// A swarm across linked machines on the web board: a member elsewhere carries its machine's badge on its chip, posts and claims, a member here
// none; the strip says where it runs and what is wrong; Add member offers the linked machines and shows the hub's refusal as worded.
import { describe, expect, mock, test } from "bun:test";
import "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

const { parseSwarmBoard, mergeSwarmBoard, swarmMachineChoices, SwarmView } = await import("../src/swarm");

const LONG = "backplane-mac01s-Mac-mini.local";
const BOARD = {
  room: {
    id: "r1", name: "Boost", kind: "swarm", project: "p1", goal: "", state: "paused", reason: "idle", by: "",
    sync: { role: "home", state: "offline", pending: 0, tone: "warn", title: `Runs here · 1 member on ${LONG} (offline)`, say: `${LONG} is offline (since 5m ago). Its members hear the board again when it is back; a file one of them claimed is let go after 15 minutes.` },
    places: [{ label: "This machine", value: "", note: "", ok: true }, { label: LONG, value: "l1", note: "offline", ok: false }, { label: "Desk", value: "l2", note: "", ok: true }],
  },
  members: [
    { member: "thread:t1", thread: "t1", name: "builder", color: "#3b82f6", role: "builder", provider: "claude", model: "", state: "idle", title: "", machine: "", label: "builder" },
    { member: "thread:l1~t9", thread: "l1~t9", name: "critic", color: "#22c55e", role: "critic", provider: "codex", model: "", state: "offline", title: "", machine: LONG, label: `critic@${LONG}`, link: "l1", reach: "offline", reachSay: "offline since 5m ago", about: `critic@${LONG} runs on ${LONG}. Link: offline since 5m ago. Last heard 6m ago.` },
  ],
  posts: [
    { id: "p1", from: "builder", thread: "t1", color: "#3b82f6", text: "mine", tags: ["claim"], files: ["src/a.rs"], guard: false, held: "", at: 1700000000, machine: "", label: "builder" },
    { id: "p2", from: "critic", thread: "l1~t9", color: "#22c55e", text: "theirs", tags: ["claim"], files: ["src/b.rs"], guard: false, held: "", at: 1700000001, machine: LONG, label: `critic@${LONG}` },
  ],
  claims: [
    { post: "p1", thread: "t1", files: ["src/a.rs"], state: "held", label: "builder", line: "held by builder" },
    { post: "p2", thread: "l1~t9", files: ["src/b.rs"], state: "held", label: `critic@${LONG}`, say: `${LONG} has been out of reach for 5 minutes`, line: `held by critic@${LONG} · ${LONG} has been out of reach for 5 minutes` },
  ],
};

function view(board: unknown, onAdd?: (room: string, m: { provider: string; role: string; machine: string }) => Promise<void>) {
  const host = document.createElement("div");
  const v = new SwarmView(host, { onLoad: async () => parseSwarmBoard(board), onPost: async () => {}, onAct: async () => {}, onAdd, onOpenThread: () => {}, onLoadImage: async () => null });
  return { host, v };
}

describe("a swarm across machines", () => {
  test("a member elsewhere is badged with its machine on its chip, its posts and its claims; a member here is not", async () => {
    const { host, v } = view(BOARD);
    v.open("r1");
    await new Promise((r) => setTimeout(r, 10));
    const chips = [...host.querySelectorAll(".bp-swarm-chip")] as HTMLElement[];
    expect(chips.length).toBe(2);
    expect(chips[0].querySelector(".bp-swarm-machine")).toBeNull();
    expect(chips[1].querySelector(".bp-swarm-machine")?.textContent).toBe(`@${LONG}`);
    expect(chips[1].querySelector(".bp-swarm-machine")?.classList.contains("off")).toBe(true);
    expect(chips[1].querySelector(".bp-swarm-chip-reach")?.textContent).toBe("offline since 5m ago");
    expect(chips[1].title).toContain("Last heard 6m ago.");
    const [mine, theirs] = [host.querySelector('[data-testid="swarm-post-p1"]')!, host.querySelector('[data-testid="swarm-post-p2"]')!];
    expect(mine.querySelector(".bp-swarm-machine")).toBeNull();
    expect(theirs.querySelector(".bp-swarm-machine")?.textContent).toBe(`@${LONG}`);
    expect(mine.querySelector('[data-testid="swarm-claim-line"]')?.textContent).toBe("held by builder");
    const line = theirs.querySelector('[data-testid="swarm-claim-line"]')!;
    expect(line.textContent).toContain(`held by critic@${LONG}`);
    expect(line.classList.contains("off")).toBe(true);
    const strip = host.querySelector('[data-testid="swarm-sync"]') as HTMLElement;
    expect(strip.classList.contains("bp-hidden")).toBe(false);
    expect(strip.classList.contains("warn")).toBe(true);
    expect(strip.textContent).toContain("is offline (since 5m ago)");
    v.hide();
  });
  test("a swarm on one machine shows no strip, no badge and the plain waiting chip", async () => {
    const plain = { room: { id: "r2", state: "active" }, members: [{ member: "thread:t1", thread: "t1", name: "a", state: "idle" }],
      posts: [{ id: "p1", from: "a", thread: "t1", text: "x", tags: ["claim"], files: ["f"], at: 1 }], claims: [{ post: "p1", thread: "t1", files: ["f"], state: "waiting" }] };
    const { host, v } = view(plain);
    v.open("r2");
    await new Promise((r) => setTimeout(r, 10));
    expect((host.querySelector('[data-testid="swarm-sync"]') as HTMLElement).classList.contains("bp-hidden")).toBe(true);
    expect(host.querySelector(".bp-swarm-machine")).toBeNull();
    expect(host.querySelector(".bp-swarm-wait")).not.toBeNull();
    expect(host.querySelector('[data-testid="swarm-claim-line"]')).toBeNull();
    v.hide();
  });
  test("Add member offers this machine and the linked ones, and not one that is offline", async () => {
    expect(swarmMachineChoices([])).toEqual([]);
    expect(swarmMachineChoices(parseSwarmBoard(BOARD).room.places)).toEqual([
      { value: "", label: "This machine", ok: true }, { value: "l1", label: `${LONG} · offline`, ok: false }, { value: "l2", label: "Desk", ok: true }]);
    // (the test DOM has no events: the picker is opened in a real browser by test/e2e/swarm_xmachine_web_shot.mjs)
    const { host, v } = view({ ...BOARD, room: { ...BOARD.room, state: "active" } }, async () => {});
    v.open("r1");
    await new Promise((r) => setTimeout(r, 10));
    expect(host.querySelector('[data-testid="swarm-add-open"]')).not.toBeNull();
    v.hide();
    const none = view({ ...BOARD, room: { ...BOARD.room, state: "active" } });
    none.v.open("r1");
    await new Promise((r) => setTimeout(r, 10));
    expect(none.host.querySelector('[data-testid="swarm-add-open"]')).toBeNull();
    none.v.hide();
  });
  test("a post that waits for the swarm's home is shown waiting, once, and leaves when the home has it", () => {
    const wait = { id: "m1", from: "you", thread: "", text: "later", tags: [], files: [], at: 5, pending: true, pendingSay: "Waiting for Bench" };
    const a = parseSwarmBoard({ ...BOARD, posts: [...BOARD.posts, wait] });
    expect(a.posts[2].pending).toBe(true);
    const again = mergeSwarmBoard(a, parseSwarmBoard({ ...BOARD, posts: [wait] }), "p2");
    expect(again.posts.map((p) => p.id)).toEqual(["p1", "p2", "m1"]);
    const sent = mergeSwarmBoard(again, parseSwarmBoard({ ...BOARD, posts: [{ ...wait, id: "pl1.m1", pending: false, pendingSay: "" }] }), "p2");
    expect(sent.posts.map((p) => p.id)).toEqual(["p1", "p2", "pl1.m1"]);
  });
});
