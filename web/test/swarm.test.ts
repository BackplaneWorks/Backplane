import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

// a test file that ran before this one may have left a page of its own
installFakeDom();

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

const {
  parseSwarmBoard,
  mergeSwarmBoard,
  swarmEnded,
  swarmPostLabels,
  isSwarmUserPost,
  highlightSwarmMentions,
  SwarmView,
} = await import("../src/swarm");

const SAMPLE_BOARD = {
  room: { id: "r1", name: "Boost", kind: "swarm", project: "p1", goal: "12 to 48 V", state: "active", reason: "", by: "t1" },
  members: [
    { member: "thread:t1", thread: "t1", name: "opus", color: "#3b82f6", role: "designer", provider: "claude", model: "opus", state: "working", title: "opus" },
    { member: "thread:t2", thread: "t2", name: "codex", color: "#22c55e", role: "critic", provider: "codex", model: "gpt-5", state: "waiting", title: "codex" },
  ],
  posts: [
    { id: "p1", from: "opus", thread: "t1", color: "#3b82f6", text: "@codex check `foo` and **table**:\n\n| A | B |\n|---|---|\n| 1 | 2 |", tags: ["idea"], reply: "", mentions: ["codex"], files: ["src/a.rs"], images: ["out/plot.png"], guard: false, held: "", at: 1700000000 },
    { id: "p2", from: "hub", thread: "", color: "", text: "Paused for check.", tags: [], reply: "", mentions: [], files: [], images: [], guard: true, held: "", at: 1700000001 },
    { id: "p3", from: "opus", thread: "t1", color: "#3b82f6", text: "Final summary", tags: ["synthesis", "done"], reply: "", mentions: [], files: [], images: [], guard: false, held: "", at: 1700000002 },
  ],
  claims: [{ post: "p1", thread: "t1", files: ["src/a.rs"], state: "waiting" }],
};

describe("Swarm web model and view parity", () => {

  test("mergeSwarmBoard updates changed posts in place and appends newer posts", () => {
    const base = parseSwarmBoard(SAMPLE_BOARD);
    const delta = parseSwarmBoard({
      ...SAMPLE_BOARD,
      posts: [
        { ...SAMPLE_BOARD.posts[0], held: "rate" },
        { id: "p4", from: "codex", thread: "t2", color: "#22c55e", text: "New finding", tags: ["critique"], files: [], images: [], guard: false, held: "", at: 1700000005 },
      ],
    });
    const merged = mergeSwarmBoard(base, delta, "p3");
    expect(merged.posts.map((p) => p.id)).toEqual(["p1", "p2", "p3", "p4"]);
    expect(merged.posts[0].held).toBe("rate");
  });

  test("highlightSwarmMentions bolds member mentions in text nodes without touching code", () => {
    const root = document.createElement("div");
    const p = document.createElement("p");
    p.appendChild(document.createTextNode("Ask @codex about "));
    const code = document.createElement("code");
    code.textContent = "@codex";
    p.appendChild(code);
    root.appendChild(p);
    highlightSwarmMentions(root, ["thread:2"], new Map([["thread:2", "codex"], ["thread:1", "opus"]]));
    const strongs = root.querySelectorAll("strong");
    expect(strongs.length).toBe(1);
    expect(strongs[0].textContent).toBe("@codex");
    expect(code.querySelectorAll("strong").length).toBe(0);
  });

  test("paste, drop and picker post human pictures with or without a caption", async () => {
    const host = document.createElement("div");
    const sent: unknown[] = [];
    const view = new SwarmView(host, {
      onLoad: async () => parseSwarmBoard({ ...SAMPLE_BOARD, posts: [
        { id: "pic", from: "you", text: "", images: ["photo.png"] },
      ] }),
      onPost: async (_, text, images) => { sent.push([text, images]); },
      onAct: async () => {}, onOpenThread: () => {},
      onLoadImage: async () => ({ url: "/blob/test" }),
    });
    const reader = globalThis.FileReader;
    Object.assign(globalThis, { FileReader: class {
      result = "data:image/png;base64,YQ==";
      onloadend = () => {};
      readAsDataURL() { this.onloadend(); }
    } });
    try {
      view.open("r1");
      const tick = () => new Promise(r => setTimeout(r, 5));
      await tick();
      expect((host.querySelector(".bp-reply-img") as HTMLImageElement).src).toBe("/blob/test");
      const input = host.querySelector("textarea") as HTMLTextAreaElement;
      const post = host.querySelector('[data-testid="swarm-post-btn"]') as HTMLButtonElement;
      const pick = host.querySelector('[data-testid="swarm-picker"]') as HTMLInputElement;
      const files = [new File(["a"], "a.png", { type: "image/png" })];
      const image = { name: "a.png", mime: "image/png", data: "YQ==" };
      input.dispatchEvent(Object.assign(new Event("paste"), { clipboardData: { files } }));
      await tick();
      expect(post.disabled).toBe(false);
      post.dispatchEvent(new Event("click"));
      await tick();
      expect(sent).toEqual([["", [image]]]);
      input.value = "caption";
      host.querySelector(".bp-swarm-composer")!.dispatchEvent(Object.assign(new Event("drop"), { dataTransfer: { files } }));
      Object.assign(pick, { files });
      pick.dispatchEvent(new Event("change"));
      await tick();
      expect(host.querySelectorAll(".bp-swarm-picture").length).toBe(2);
      post.dispatchEvent(new Event("click"));
      await tick();
      expect(sent[1]).toEqual(["caption", [image, image]]);
      expect(host.querySelectorAll(".bp-swarm-picture").length).toBe(0);
    } finally { view.hide(); Object.assign(globalThis, { FileReader: reader }); }
  });
  test("an unsent post is there again when its room is, also when it could not be posted meanwhile; a posted one is not", async () => {
    const { DraftStore } = await import("../src/drafts");
    const host = document.createElement("div"), drafts = new DraftStore(null), tick = () => new Promise((r) => setTimeout(r, 5));
    let end: { ok: () => void; fail: (e: Error) => void } | null = null;
    const posted: string[] = [];
    const view = new SwarmView(host, {
      onLoad: async (room) => parseSwarmBoard({ ...SAMPLE_BOARD, room: { ...SAMPLE_BOARD.room, id: room } }),
      onPost: (room, text) => { posted.push(`${room}: ${text}`); return new Promise<void>((ok, fail) => { end = { ok, fail }; }); },
      drafts, onAct: async () => {}, onOpenThread: () => {},
    });
    const box = host.querySelector('[data-testid="swarm-input"]') as HTMLTextAreaElement, button = host.querySelector('[data-testid="swarm-post-btn"]') as HTMLButtonElement;
    const type = (text: string) => { box.value = text; box.dispatchEvent(new Event("input")); };
    const errors = () => host.textContent!.includes("no space left");
    view.open("r1"); await tick();
    type("half a post");
    view.hide(); view.open("r2"); await tick();
    expect(box.value).toBe("");
    type("for the other room");
    view.open("r1"); await tick();
    expect([box.value, button.disabled]).toEqual(["half a post", false]);
    // refused while another room is on show: the words are not lost
    button.dispatchEvent(new Event("click"));
    view.open("r2"); await tick();
    end!.fail(new Error("no space left")); await tick();
    expect([box.value, box.disabled, errors()]).toEqual(["for the other room", false, false]);
    view.open("r1"); await tick();
    expect([box.value, box.disabled]).toEqual(["half a post", false]);
    // back while it is on its way: not twice, and gone once it is posted
    button.dispatchEvent(new Event("click"));
    view.hide(); view.open("r1"); await tick();
    expect([box.value, box.disabled, button.disabled]).toEqual(["half a post", true, true]);
    end!.ok(); await tick();
    expect([box.value, box.disabled]).toEqual(["", false]);
    view.open("r2"); view.open("r1"); await tick();
    expect(box.value).toBe("");
    expect([...drafts.keys()]).toEqual(["@room:r2"]);
    expect(posted).toEqual(["r1: half a post", "r1: half a post"]);
    view.hide();
  });
  test("reopening a swarm refreshes the destination of a post even with the same label", async () => {
    const host = document.createElement("div"), opened: string[] = [];
    const ref = "backplane://thread/t1798640000-1";
    let target = ref;
    const view = new SwarmView(host, {
      onLoad: async () => parseSwarmBoard({ ...SAMPLE_BOARD, posts: [
        { id: "post", from: "you", text: ref, links: [{ ref, text: "Review", kind: "thread", open: target }] },
      ] }),
      onPost: async () => {}, onAct: async () => {}, onOpenThread: () => {},
      onOpenLink: href => opened.push(href),
    });
    try {
      for (target of [ref, "backplane://thread/lab~t1798640000-1"]) {
        view.open("r1");
        await new Promise(r => setTimeout(r, 5));
        host.querySelector(".bp-link-pill")!.dispatchEvent(new Event("click"));
      }
      expect(opened).toEqual([ref, target]);
    } finally { view.hide(); }
  });
  test("reopening a swarm retries an interrupted Add member picker and keeps the role", async () => {
    const host = document.createElement("div"), tick = () => new Promise(r => setTimeout(r, 5));
    let asks = 0;
    const view = new SwarmView(host, {
      onLoad: async () => parseSwarmBoard(SAMPLE_BOARD),
      onPost: async () => {}, onAct: async () => {}, onOpenThread: () => {}, onAdd: async () => {},
      onLoadPicker: async () => {
        if (++asks === 1) throw new Error("offline");
        return { sections: [{ action: "provider", choices: [{ value: "codex", label: "Codex" }] }] };
      },
    });
    try {
      view.open("r1"); await tick();
      host.querySelector('[data-testid="swarm-add-open"]')!.dispatchEvent(new Event("click"));
      const role = host.querySelector<HTMLInputElement>(".bp-swarm-add-role")!;
      role.value = "Reviewer"; role.dispatchEvent(new Event("input"));
      await tick();
      view.open("r1"); await tick();
      expect(asks).toBe(2);
      expect(host.querySelector('[data-testid="swarm-add-provider-codex"]')).toBeTruthy();
      expect(host.querySelector<HTMLInputElement>(".bp-swarm-add-role")!.value).toBe("Reviewer");
    } finally { view.hide(); }
  });
  test("a room picture whose ask failed is asked for again on the next connection", async () => {
    const asked: string[] = [];
    const view = new SwarmView(document.createElement("div"), {
      onLoad: async () => parseSwarmBoard(SAMPLE_BOARD), onPost: async () => {}, onAct: async () => {}, onOpenThread: () => {},
      onLoadImage: async (id, path) => { asked.push(`${id}|${path}`); return null; },
    });
    view.open("r1");
    await new Promise((r) => setTimeout(r, 10));
    expect(asked.length).toBe(1);
    view.connected();
    expect(asked).toEqual(["p1|out/plot.png", "p1|out/plot.png"]);
  });
  test("SwarmView renders posts incrementally and preserves untouched post DOM nodes", async () => {
    const host = document.createElement("div");
    let current = parseSwarmBoard(SAMPLE_BOARD);
    const loadedImgs: string[] = [];
    const view = new SwarmView(host, {
      onLoad: async () => current,
      onPost: async () => {},
      onAct: async () => {},
      onOpenThread: () => {},
      onLoadImage: async (id, path) => {
        loadedImgs.push(`${id}|${path}`);
        return { url: `/blob/${path}` };
      },
    });
    view.open("r1");
    await new Promise((r) => setTimeout(r, 10));
    const p1NodeBefore = host.querySelector('[data-testid="swarm-post-p1"]');
    expect(p1NodeBefore).toBeDefined();
    expect(loadedImgs).toEqual(["p1|out/plot.png"]);
    expect(host.querySelector('[data-testid="swarm-guard"]')).toBeDefined();
    expect(host.querySelector('[data-testid="swarm-synthesis"]')).toBeDefined();

    // Update post p1 in-place (at cursor 0) + append p4 without NotFoundError on subsequent nodes
    current = parseSwarmBoard({
      ...SAMPLE_BOARD,
      posts: [
        { ...SAMPLE_BOARD.posts[0], held: "rate" },
        SAMPLE_BOARD.posts[1],
        SAMPLE_BOARD.posts[2],
        { id: "p4", from: "codex", thread: "t2", color: "#22c55e", text: "Added later", tags: [], files: [], images: [], guard: false, held: "", at: 1700000010 },
      ],
    });
    await view.refresh(false);
    expect(host.querySelector('[data-testid="swarm-post-p1"]')?.textContent).toContain("held: rate");
    expect(host.querySelector('[data-testid="swarm-post-p4"]')).toBeDefined();

    // Subsequent incremental refresh while held clears held without cursor error
    current = parseSwarmBoard(SAMPLE_BOARD);
    await view.refresh(true);
    expect(host.querySelector('[data-testid="swarm-post-p1"]')?.textContent).not.toContain("held: rate");

    const p1Stable = host.querySelector('[data-testid="swarm-post-p1"]');
    current = parseSwarmBoard({
      ...SAMPLE_BOARD,
      posts: [{ id: "p5", from: "codex", thread: "t2", color: "#22c55e", text: "Fifth", tags: [], files: [], images: [], guard: false, held: "", at: 1700000012 }],
    });
    await view.refresh(true);
    expect(host.querySelector('[data-testid="swarm-post-p1"]')).toBe(p1Stable);
    expect(host.querySelector('[data-testid="swarm-post-p5"]')).toBeDefined();
    view.hide();
  });

  test("Add member form survives board poll refreshes and ignores late onAdd replies after room switch", async () => {
    const host = document.createElement("div");
    let resolveAdd!: () => void;
    let addCalls = 0;
    const view = new SwarmView(host, {
      onLoad: async (room) => parseSwarmBoard({ ...SAMPLE_BOARD, room: { ...SAMPLE_BOARD.room, id: room } }),
      onPost: async () => {},
      onAct: async () => {},
      onAdd: async () => { addCalls++; await new Promise<void>((r) => { resolveAdd = r; }); },
      onOpenThread: () => {},
    });
    view.open("r1");
    await new Promise((r) => setTimeout(r, 10));

    (host.querySelector('[data-testid="swarm-add-open"]') as HTMLElement).dispatchEvent(new Event("click"));
    const roleBefore = host.querySelector('[data-testid="swarm-add-role"]') as HTMLInputElement;
    roleBefore.value = "reviewer";
    roleBefore.dispatchEvent(new Event("input"));

    // Board poll refresh must NOT destroy and recreate the Add member input DOM node
    await view.refresh(true);
    const roleAfter = host.querySelector('[data-testid="swarm-add-role"]') as HTMLInputElement;
    expect(roleAfter).toBe(roleBefore);
    expect(roleAfter.value).toBe("reviewer");

    // Click Add -> button stays disabled across a poll refresh (no double-add)
    const goBtn = host.querySelector('[data-testid="swarm-add-go"]') as HTMLButtonElement;
    goBtn.dispatchEvent(new Event("click"));
    expect(goBtn.disabled).toBe(true);
    await view.refresh(true);
    expect((host.querySelector('[data-testid="swarm-add-go"]') as HTMLButtonElement).disabled).toBe(true);
    (host.querySelector('[data-testid="swarm-add-go"]') as HTMLButtonElement).dispatchEvent(new Event("click"));
    expect(addCalls).toBe(1);

    // Switch to r2 and open Add member there; when r1's onAdd resolves late, r2's form stays open
    view.open("r2");
    await new Promise((r) => setTimeout(r, 10));
    (host.querySelector('[data-testid="swarm-add-open"]') as HTMLElement).dispatchEvent(new Event("click"));
    expect(host.querySelector('[data-testid="swarm-add-role"]')).toBeDefined();
    resolveAdd();
    await new Promise((r) => setTimeout(r, 10));
    expect(host.querySelector('[data-testid="swarm-add-role"]')).toBeDefined();
    view.hide();
  });

  test("same-room open() during in-flight onAdd still handles refusal and acceptance", async () => {
    const host = document.createElement("div");
    let resolveAdd!: () => void;
    let rejectAdd!: (err: Error) => void;
    const view = new SwarmView(host, {
      onLoad: async (room) => parseSwarmBoard({ ...SAMPLE_BOARD, room: { ...SAMPLE_BOARD.room, id: room } }),
      onPost: async () => {},
      onAct: async () => {},
      onAdd: () => new Promise<void>((res, rej) => { resolveAdd = res; rejectAdd = rej; }),
      onOpenThread: () => {},
    });
    view.open("r1");
    await new Promise((r) => setTimeout(r, 10));

    (host.querySelector('[data-testid="swarm-add-open"]') as HTMLElement).dispatchEvent(new Event("click"));
    const role = host.querySelector('[data-testid="swarm-add-role"]') as HTMLInputElement;
    role.value = "auditor";
    role.dispatchEvent(new Event("input"));

    // Start Add, then simulate reconnect calling open() with the SAME room -> gen advances
    const go = host.querySelector('[data-testid="swarm-add-go"]') as HTMLButtonElement;
    go.dispatchEvent(new Event("click"));
    expect(go.disabled).toBe(true);
    view.open("r1");
    await new Promise((r) => setTimeout(r, 10));

    // Refused -> button becomes usable again and typed words are preserved
    rejectAdd(new Error("line dropped"));
    await new Promise((r) => setTimeout(r, 10));
    const goAfterRefuse = host.querySelector('[data-testid="swarm-add-go"]') as HTMLButtonElement;
    expect(goAfterRefuse.disabled).toBe(false);
    expect((host.querySelector('[data-testid="swarm-add-role"]') as HTMLInputElement).value).toBe("auditor");

    // Retry, reconnect again (same room), then accepted -> form closes
    goAfterRefuse.dispatchEvent(new Event("click"));
    expect(goAfterRefuse.disabled).toBe(true);
    view.open("r1");
    await new Promise((r) => setTimeout(r, 10));
    resolveAdd();
    await new Promise((r) => setTimeout(r, 10));
    expect(host.querySelector('[data-testid="swarm-add-role"]')).toBeNull();
    view.hide();
  });
});
