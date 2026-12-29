import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { Masker, StreamerDom } = await import("../src/streamer");

// Minimal DOM harness supporting connected state, TreeWalker, attributes, and MutationObserver batches.
function createFakeDom() {
  let isConnectedReads = 0;

  class FakeNode {
    nodeType: number;
    parentNode: FakeElement | null = null;
    childNodes: FakeNode[] = [];
    _value = "";
    constructor(nodeType: number, value = "") {
      this.nodeType = nodeType;
      this._value = value;
    }
    get parentElement(): FakeElement | null { return this.parentNode; }
    get nodeValue(): string { return this._value; }
    set nodeValue(v: string) { this._value = v; }
    get data(): string { return this._value; }
    set data(v: string) { this._value = v; }
    get isConnected(): boolean {
      isConnectedReads++;
      let cur: FakeNode | null = this;
      while (cur) {
        if (cur === doc.documentElement) return true;
        cur = cur.parentNode;
      }
      return false;
    }
    contains(other: FakeNode): boolean {
      let cur: FakeNode | null = other;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
    }
  }

  class FakeElement extends FakeNode {
    tagName: string;
    attrs = new Map<string, string>();
    className = "";
    dataset: Record<string, string> = {};
    classList = {
      add: (...cs: string[]) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cs) s.add(c);
        this.className = [...s].join(" ");
      },
      remove: (...cs: string[]) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cs) s.delete(c);
        this.className = [...s].join(" ");
      },
      contains: (c: string) => this.className.split(/\s+/).includes(c),
      toggle: (c: string, force?: boolean) => {
        const has = this.classList.contains(c);
        const on = force === undefined ? !has : force;
        if (on) this.classList.add(c); else this.classList.remove(c);
        return on;
      },
    };
    constructor(tag: string) {
      super(1);
      this.tagName = tag.toUpperCase();
    }
    get childElementCount(): number {
      return this.childNodes.filter((c) => c.nodeType === 1).length;
    }
    get children(): FakeElement[] {
      return this.childNodes.filter((c): c is FakeElement => c.nodeType === 1);
    }
    getAttribute(k: string): string | null { return this.attrs.get(k) ?? null; }
    setAttribute(k: string, v: string): void { this.attrs.set(k, v); }
    removeAttribute(k: string): void { this.attrs.delete(k); }
    matches(sel: string): boolean {
      if (sel.includes("a") && this.tagName === "A") return true;
      return false;
    }
    closest(sel: string): FakeElement | null {
      let cur: FakeElement | null = this;
      while (cur) {
        if (sel.includes("script") && cur.tagName === "SCRIPT") return cur;
        cur = cur.parentNode;
      }
      return null;
    }
    appendChild(n: FakeNode): FakeNode {
      if (n.parentNode) n.parentNode.removeChild(n);
      n.parentNode = this;
      this.childNodes.push(n);
      return n;
    }
    append(...ns: FakeNode[]): void { for (const n of ns) this.appendChild(n); }
    removeChild(n: FakeNode): FakeNode {
      const i = this.childNodes.indexOf(n);
      if (i >= 0) { this.childNodes.splice(i, 1); n.parentNode = null; }
      return n;
    }
    remove(): void { this.parentNode?.removeChild(this); }
    after(n: FakeNode): void {
      if (!this.parentNode) return;
      if (n.parentNode) n.parentNode.removeChild(n);
      const i = this.parentNode.childNodes.indexOf(this);
      n.parentNode = this.parentNode;
      this.parentNode.childNodes.splice(i + 1, 0, n);
    }
    querySelectorAll(): FakeElement[] { return []; }
    querySelector(): FakeElement | null { return null; }
    addEventListener(): void {}
    removeEventListener(): void {}
  }

  let observerCb: ((recs: any[]) => void) | null = null;
  class FakeMutationObserver {
    constructor(cb: (recs: any[]) => void) { observerCb = cb; }
    observe(): void {}
    disconnect(): void { observerCb = null; }
  }

  const doc: any = {
    title: "Backplane — SecretProject",
    documentElement: null as any,
    head: null as any,
    body: null as any,
    createElement: (tag: string) => new FakeElement(tag),
    createTextNode: (t: string) => new FakeNode(3, t),
    createTreeWalker: (root: FakeNode, mask: number, filter?: { acceptNode: (n: FakeNode) => number }) => {
      const list: FakeNode[] = [];
      const visit = (n: FakeNode) => {
        for (const c of n.childNodes) {
          const want = ((mask & 4) && c.nodeType === 3) || ((mask & 1) && c.nodeType === 1);
          if (want) {
            const res = filter ? filter.acceptNode(c) : 1;
            if (res === 2) continue; // FILTER_REJECT
            if (res === 1) list.push(c);
          }
          visit(c);
        }
      };
      visit(root);
      let idx = 0;
      return { nextNode: () => (idx < list.length ? list[idx++] : null) };
    },
  };
  doc.documentElement = new FakeElement("html");
  doc.head = new FakeElement("head");
  doc.body = new FakeElement("body");
  doc.documentElement.append(doc.head, doc.body);

  function snapshot(root: FakeElement): string[] {
    const out: string[] = [];
    const walk = (n: FakeNode) => {
      if (n.nodeType === 3) out.push(`T:${n.nodeValue}`);
      else if (n instanceof FakeElement) {
        const attrs = [...n.attrs.entries()].sort().map(([k, v]) => `${k}=${v}`).join(",");
        out.push(`E:${n.tagName}[${attrs}]`);
        for (const c of n.childNodes) walk(c);
      }
    };
    walk(root);
    return out;
  }

  return {
    doc,
    FakeNode,
    FakeElement,
    FakeMutationObserver,
    deliver: (recs: any[]) => observerCb?.(recs),
    getReads: () => isConnectedReads,
    resetReads: () => { isConnectedReads = 0; },
    snapshot,
  };
}

function withFakeGlobals<T>(dom: ReturnType<typeof createFakeDom>, fn: () => T): T {
  const saved = {
    document: (globalThis as any).document,
    Node: (globalThis as any).Node,
    Element: (globalThis as any).Element,
    HTMLInputElement: (globalThis as any).HTMLInputElement,
    MutationObserver: (globalThis as any).MutationObserver,
    NodeFilter: (globalThis as any).NodeFilter,
    navigator: (globalThis as any).navigator,
  };
  (globalThis as any).document = dom.doc;
  (globalThis as any).Node = { TEXT_NODE: 3, ELEMENT_NODE: 1 };
  (globalThis as any).Element = dom.FakeElement;
  (globalThis as any).HTMLInputElement = class {};
  (globalThis as any).MutationObserver = dom.FakeMutationObserver;
  (globalThis as any).NodeFilter = { SHOW_ELEMENT: 1, SHOW_TEXT: 4, FILTER_ACCEPT: 1, FILTER_REJECT: 2 };
  (globalThis as any).navigator = { platform: "Linux" };
  try {
    return fn();
  } finally {
    Object.assign(globalThis, saved);
  }
}

describe("StreamerDom batched prune", () => {
  const ids = {
    emails: ["alex@example.com"],
    names: ["workstation-9"],
    users: ["alexuser"],
    homes: ["/home/alexuser"],
    labels: ["personal-acct"],
    projects: [{ title: "SecretProject", folder: "secret-folder" }],
    groups: ["PrivateGroup"],
  };

  test("sweeps disconnected nodes once per mutation batch instead of once per removed element", () => {
    const dom = createFakeDom();
    withFakeGlobals(dom, () => {
      const root = dom.doc.createElement("div");
      dom.doc.body.appendChild(root);
      const items: any[] = [];
      for (let i = 0; i < 400; i++) {
        const el = dom.doc.createElement("span");
        el.setAttribute("title", `SecretProject item ${i}`);
        el.appendChild(dom.doc.createTextNode(`Msg ${i} for alex@example.com`));
        root.appendChild(el);
        items.push(el);
      }

      const sd = new StreamerDom(root as any, () => {});
      sd.setMasker(new Masker(ids));

      // Remove 100 elements in one batch
      const removed = items.slice(0, 100);
      for (const el of removed) el.remove();
      dom.resetReads();
      dom.deliver([{ type: "childList", target: root, addedNodes: [], removedNodes: removed }]);
      const reads = dom.getReads();

      // Old O(M*N) did ~100 * 800 = ~80,000+ isConnected reads; batched sweep does 1 pass (~900 reads).
      expect(reads).toBeLessThan(2000);
      // Remaining 300 nodes stay masked and tracked; turning off restores them cleanly
      expect(dom.snapshot(root).join("\n")).not.toContain("alex@example.com");
      expect(dom.snapshot(root).join("\n")).not.toContain("SecretProject");
      sd.setMasker(null);
      expect(dom.snapshot(root).join("\n")).toContain("alex@example.com");
      expect(dom.snapshot(root).join("\n")).toContain("SecretProject");
    });
  });

  test("differential: batched prune matches per-node forget across 80 random add/remove/move/re-add/detached-edit/toggle batches", () => {
    const secrets = ["alex@example.com", "/home/alexuser", "SecretProject", "workstation-9"];
    const samples = [
      "Contact alex@example.com now",
      "Path /home/alexuser/work/file.ts",
      "Opened SecretProject on workstation-9",
      "Plain hardware note 0402 10k",
    ];

    function runScenario(oldPerNodeForget: boolean): string[][] {
      const dom = createFakeDom();
      const history: string[][] = [];
      let seed = 0x5eed1234;
      const rand = () => {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        return seed;
      };

      withFakeGlobals(dom, () => {
        const root = dom.doc.createElement("div");
        const boxA = dom.doc.createElement("div");
        const boxB = dom.doc.createElement("div");
        root.append(boxA, boxB);
        dom.doc.body.appendChild(root);

        const sd = new StreamerDom(root as any, () => {});
        if (oldPerNodeForget) {
          // Reproduce exact pre-change O(M*N) forget behavior for differential oracle
          (sd as any).forget = function (n: any) {
            if (n.isConnected) return false;
            if (n.nodeType === 3) { this.texts.delete(n); return false; }
            if (n.nodeType !== 1 || n.isConnected) return false;
            for (const tn of this.texts.keys()) if (!tn.isConnected) this.texts.delete(tn);
            for (const el of this.attrs.keys()) if (!el.isConnected) this.attrs.delete(el);
            return false;
          };
        }
        const masker = new Masker(ids);
        sd.setMasker(masker);

        const pool: any[] = [];
        const makeEl = (i: number) => {
          const el = dom.doc.createElement("div");
          el.setAttribute("title", samples[i % samples.length]);
          el.appendChild(dom.doc.createTextNode(samples[(i + 1) % samples.length]));
          return el;
        };

        for (let step = 0; step < 80; step++) {
          const recs: any[] = [];
          // 1. Add 2-4 nodes
          const toAdd = 2 + (rand() % 3);
          for (let k = 0; k < toAdd; k++) {
            const el = makeEl(rand());
            const parent = (rand() & 1) ? boxA : boxB;
            parent.appendChild(el);
            pool.push(el);
            recs.push({ type: "childList", target: parent, addedNodes: [el], removedNodes: [] });
          }

          // 2. Remove some nodes; occasionally re-add one in the SAME batch (move / re-add)
          const live = pool.filter((e) => e.isConnected);
          if (live.length > 3) {
            const removed: any[] = [];
            const take = Math.min(4, live.length - 1);
            for (let k = 0; k < take; k++) {
              const victim = live[rand() % live.length];
              if (!victim.isConnected) continue;
              const oldP = victim.parentNode;
              victim.remove();
              removed.push(victim);
              recs.push({ type: "childList", target: oldP, addedNodes: [], removedNodes: [victim] });
            }
            // Re-add first removed node in same batch (must stay masked!)
            if (removed.length > 0 && (rand() & 1)) {
              const readded = removed[0];
              const dest = (rand() & 1) ? boxA : boxB;
              dest.appendChild(readded);
              recs.push({ type: "childList", target: dest, addedNodes: [readded], removedNodes: [] });
            }
          }

          // 3. Edit text while detached, then maybe re-attach in next batch
          const detached = pool.filter((e) => !e.isConnected);
          if (detached.length > 0) {
            const d = detached[rand() % detached.length];
            const tn = d.childNodes[0];
            tn.nodeValue = samples[rand() % samples.length];
            if (rand() % 3 === 0) {
              boxA.appendChild(d);
              recs.push({ type: "childList", target: boxA, addedNodes: [d], removedNodes: [] });
            }
          }

          // 4. Mutate attribute & characterData on connected nodes
          const live2 = pool.filter((e) => e.isConnected);
          if (live2.length > 0) {
            const target = live2[rand() % live2.length];
            target.setAttribute("aria-label", samples[rand() % samples.length]);
            recs.push({ type: "attributes", target, addedNodes: [], removedNodes: [] });
            const tn = target.childNodes[0];
            tn.nodeValue = samples[rand() % samples.length];
            recs.push({ type: "characterData", target: tn, addedNodes: [], removedNodes: [] });
          }

          dom.deliver(recs);

          // Verify zero secrets leak anywhere in connected DOM
          const snap = dom.snapshot(root);
          const joined = snap.join("\n");
          for (const sec of secrets) {
            expect(joined).not.toContain(sec);
          }
          history.push(snap);

          // Periodically toggle streamer off and back on
          if (step === 30 || step === 60) {
            sd.setMasker(null);
            history.push(dom.snapshot(root));
            sd.setMasker(masker);
            const afterOn = dom.snapshot(root);
            for (const sec of secrets) expect(afterOn.join("\n")).not.toContain(sec);
            history.push(afterOn);
          }
        }
      });
      return history;
    }

    const oldHist = runScenario(true);
    const newHist = runScenario(false);
    expect(newHist).toEqual(oldHist);
  });
});
