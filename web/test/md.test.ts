import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { exactCopyText, renderMarkdown } = await import("../src/md");

interface FakeEl {
  tagName: string;
  className: string;
  textContent: string;
  attrs: Map<string, string>;
  children: Array<FakeEl | FakeText>;
  listeners: Map<string, Array<(e?: any) => void>>;
  classList: {
    add: (c: string) => void;
    remove: (c: string) => void;
    contains: (c: string) => boolean;
  };
  setAttribute: (k: string, v: string) => void;
  getAttribute: (k: string) => string | null;
  append: (...nodes: Array<FakeEl | FakeText>) => void;
  appendChild: (node: FakeEl | FakeText) => FakeEl | FakeText;
  replaceChildren: (...nodes: Array<FakeEl | FakeText>) => void;
  addEventListener: (ev: string, fn: (e?: any) => void) => void;
  click: () => void;
  title: string;
  type?: string;
  href?: string;
  target?: string;
  rel?: string;
}
interface FakeText {
  nodeType: 3;
  textContent: string;
}

function makeFakeDom() {
  const mkEl = (tag: string): FakeEl => {
    const classes = new Set<string>();
    const el: FakeEl = {
      tagName: tag.toUpperCase(),
      get className() {
        return Array.from(classes).join(" ");
      },
      set className(v: string) {
        classes.clear();
        for (const c of v.split(/\s+/).filter(Boolean)) classes.add(c);
      },
      textContent: "",
      attrs: new Map(),
      children: [],
      listeners: new Map(),
      title: "",
      classList: {
        add: (c) => classes.add(c),
        remove: (c) => classes.delete(c),
        contains: (c) => classes.has(c),
      },
      setAttribute(k, v) {
        this.attrs.set(k, v);
      },
      getAttribute(k) {
        return this.attrs.get(k) ?? null;
      },
      append(...nodes) {
        this.children.push(...nodes);
      },
      appendChild(n) {
        this.children.push(n);
        return n;
      },
      replaceChildren(...nodes) {
        this.children = [...nodes];
      },
      addEventListener(ev, fn) {
        const list = this.listeners.get(ev) ?? [];
        list.push(fn);
        this.listeners.set(ev, list);
      },
      click() {
        for (const fn of this.listeners.get("click") ?? []) {
          fn({ stopPropagation() {}, preventDefault() {} });
        }
      },
    };
    return el;
  };
  const mkFrag = () => ({
    children: [] as Array<FakeEl | FakeText>,
    appendChild(n: FakeEl | FakeText) {
      this.children.push(n);
      return n;
    },
  });
  (globalThis as any).document = {
    createElement: (tag: string) => mkEl(tag),
    createElementNS: (_ns: string, tag: string) => mkEl(tag),
    createTextNode: (t: string): FakeText => ({ nodeType: 3, textContent: t }),
    createDocumentFragment: () => mkFrag(),
  };
  let copied = "";
  let selection = "";
  const timers = new Map<number, () => void>();
  let nextTimer = 1;
  (globalThis as any).window = {
    location: { origin: "https://example.com" },
    setTimeout: (fn: () => void) => {
      const id = nextTimer++;
      timers.set(id, fn);
      return id;
    },
    clearTimeout: (id: number) => {
      timers.delete(id);
    },
    getSelection: () => ({ toString: () => selection }),
  };
  (globalThis as any).navigator = {
    clipboard: {
      writeText: (t: string) => {
        copied = t;
        return Promise.resolve();
      },
    },
  };
  return {
    getCopied: () => copied,
    resetCopied: () => { copied = ""; },
    setSelection: (s: string) => { selection = s; },
    flushTimers: () => {
      const pending = Array.from(timers.values());
      timers.clear();
      for (const fn of pending) fn();
    },
  };
}

function findAll(node: any, pred: (el: FakeEl) => boolean, out: FakeEl[] = []): FakeEl[] {
  if (!node || !Array.isArray(node.children)) return out;
  for (const c of node.children) {
    if (c && c.tagName) {
      if (pred(c)) out.push(c);
      findAll(c, pred, out);
    }
  }
  return out;
}

describe("web md in-place copy", () => {
  test("a bold run with a code span or a link inside it is bold whole, its marks never left as text", () => {
    makeFakeDom();
    const frag = renderMarkdown("iOS build **Backplane 0.16.5 (`202612041559`)** is up, **see [#2014](https://github.com/o/r/pull/2014) now** and **plain bold** too, 2 ** 3 ** 4.");
    const strong = findAll(frag, (el) => el.tagName === "STRONG");
    expect(strong.length).toBe(3);
    // the code span and the link stand inside their bold run
    expect(findAll(strong[0], (el) => el.classList.contains("bp-code-inline")).map((c) => c.textContent)).toEqual(["202612041559"]);
    expect(findAll(strong[1], (el) => el.tagName === "A").length).toBe(1);
  });

  test("exactCopyText strips trailing line breaks only", () => {
    expect(exactCopyText("git status\n\r\n")).toBe("git status");
    expect(exactCopyText("  keep spaces  ")).toBe("  keep spaces  ");
  });

  test("renders inline code with in-place copy button and click-to-copy without trailing chips", async () => {
    const dom = makeFakeDom();
    const frag = renderMarkdown("Use `EPC2306` and `docs/architecture.md` with `LM5113QDPRRQ1`.");
    const wraps = findAll(frag, (el) => el.classList.contains("bp-code-wrap"));
    expect(wraps.length).toBe(3);

    const codes = findAll(frag, (el) => el.classList.contains("bp-code-inline"));
    expect(codes.map((c) => c.textContent)).toEqual(["EPC2306", "docs/architecture.md", "LM5113QDPRRQ1"]);

    const btns = findAll(frag, (el) => el.classList.contains("bp-inline-copy"));
    expect(btns.length).toBe(3);
    expect(btns.every((b) => b.getAttribute("data-bp-no-copy") === "1")).toBe(true);

    // Collapsed click on inline code copies it in place after double-click window
    codes[0].click();
    dom.flushTimers();
    await Promise.resolve();
    expect(dom.getCopied()).toBe("EPC2306");
    expect(wraps[0].classList.contains("is-copied")).toBe(true);

    // Double-click cancels delayed click-to-copy
    dom.resetCopied();
    codes[0].click();
    for (const fn of codes[0].listeners.get("dblclick") ?? []) fn({});
    dom.flushTimers();
    await Promise.resolve();
    expect(dom.getCopied()).toBe("");

    // Active drag selection does NOT trigger click-to-copy
    dom.resetCopied();
    dom.setSelection("EPC2306");
    codes[1].click();
    dom.flushTimers();
    await Promise.resolve();
    expect(dom.getCopied()).toBe("");

    // Clicking the explicit hover copy button still works immediately
    dom.setSelection("");
    btns[2].click();
    await Promise.resolve();
    expect(dom.getCopied()).toBe("LM5113QDPRRQ1");
  });

  test("renders bare file paths with in-place copy affordance and rejects non-path ratios/dates", async () => {
    const dom = makeFakeDom();
    const frag = renderMarkdown("See docs/architecture.md and /etc/hosts (not 1/2.5, and/or., w/o.x, 11/25.2026):\n```bash\necho ok\n\n```");
    const paths = findAll(frag, (el) => el.classList.contains("bp-md-path"));
    expect(paths.map((p) => p.textContent)).toEqual(["docs/architecture.md", "/etc/hosts"]);

    const copyBtn = findAll(frag, (el) => el.classList.contains("bp-code-copy"))[0];
    expect(copyBtn.getAttribute("data-bp-no-copy")).toBe("1");
    copyBtn.click();
    await Promise.resolve();
    expect(dom.getCopied()).toBe("echo ok");
  });

  test("renders file://, /s/ share, and backplane://file links with preserved label and target project", () => {
    makeFakeDom();
    const opened: Array<{ href: string; project?: string }> = [];
    const tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
    const wtPath = "/home/user/projects/alpha/.backplane/worktrees/power-test/docs/POWER_TEST.md";
    const files = [
      { path: wtPath, name: "POWER_TEST.md", size: 42, open: "view", project: "proj-a", absPath: wtPath },
    ];
    const md = [
      `See [POWER_TEST.md](file://${wtPath})`,
      `and [My Doc](file:///home/user/projects/alpha/docs/My%20Doc%20(Final).pdf)`,
      `and [POWER_TEST.md](/s/${tok}/POWER_TEST.md)`,
      `and [Ref](backplane://file/proj-a/docs/POWER_TEST.md)`,
      `and [bad](javascript:alert(1)).`,
    ].join(" ");
    const frag = renderMarkdown(md, {
      files,
      onOpenLink: (href, project) => opened.push({ href, project }),
    });

    const fileLinks = findAll(frag, (el) => el.classList.contains("bp-md-file"));
    expect(fileLinks.length).toBe(3);
    expect(fileLinks[0].getAttribute("data-bp-link")).toBe(wtPath);
    expect(fileLinks[0].getAttribute("data-bp-project")).toBe("proj-a");
    expect((fileLinks[0].children[0] as FakeText).textContent).toBe("POWER_TEST.md");
    expect(fileLinks[1].getAttribute("data-bp-link")).toBe("/home/user/projects/alpha/docs/My Doc (Final).pdf");
    expect(fileLinks[2].getAttribute("data-bp-link")).toBe("backplane://file/proj-a/docs/POWER_TEST.md");

    const shareLinks = findAll(frag, (el) => el.classList.contains("bp-md-share"));
    expect(shareLinks.length).toBe(1);
    expect(shareLinks[0].getAttribute("data-bp-share")).toBe(`/s/${tok}/POWER_TEST.md`);
    expect(shareLinks[0].href).toBe(`/s/${tok}/POWER_TEST.md`);

    const badCodes = findAll(frag, (el) => el.classList.contains("bp-code-inline"));
    expect(badCodes.map((c) => c.textContent)).toEqual(["bad"]);

    fileLinks[0].click();
    shareLinks[0].click();
    expect(opened).toEqual([
      { href: wtPath, project: "proj-a" },
      { href: `/s/${tok}/POWER_TEST.md`, project: undefined },
    ]);
  });

  test("preserves line anchors when matched files provide absPath", () => {
    makeFakeDom();
    const clicked: Array<{ href: string; project?: string }> = [];
    const frag = renderMarkdown(
      "Inspect [main](file:///p/proj-b/src/a.rs#L42) and bare file:///p/proj-b/src/a.rs:19",
      {
        files: [{ path: "src/a.rs", absPath: "/p/proj-b/src/a.rs", project: "proj-b" }],
        onOpenLink: (href, project) => clicked.push({ href, project }),
      }
    );
    const links = findAll(frag, (el) => el.classList.contains("bp-md-file"));
    expect(links.length).toBe(1);
    links[0].click();
    const bares = findAll(frag, (el) => el.classList.contains("bp-md-path"));
    expect(bares.length).toBe(1);
    bares[0].click();
    expect(clicked).toEqual([
      { href: "/p/proj-b/src/a.rs#L42", project: "proj-b" },
      { href: "/p/proj-b/src/a.rs:19", project: "proj-b" },
    ]);
  });

  test("does not treat bare domains as hub file links", () => {
    makeFakeDom();
    const frag = renderMarkdown("Visit [site](example.com) for details");
    expect(findAll(frag, (el) => el.classList.contains("bp-md-file")).length).toBe(0);
    const codes = findAll(frag, (el) => el.classList.contains("bp-code-inline"));
    expect(codes.map((c) => c.textContent)).toEqual(["site"]);
  });

  test("does not linkify bare relative paths or relative markdown links when allowRelativePaths is false", () => {
    makeFakeDom();
    const opened: Array<{ href: string; project?: string }> = [];
    const tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
    const absPath = "/home/user/proj/mech/case_top.stl";
    const md = [
      "Print mech/case_top.stl and `docs/PLACEMENT_GUIDE.md`",
      "and [Guide](docs/PLACEMENT_GUIDE.md)",
      `vs ${absPath}`,
      "and ~/proj/docs/GUIDE.md",
      `and [Draft](file:///home/user/proj/dist/EMAIL_DRAFT.md)`,
      `and [Share](/s/${tok}/bundle.zip)`,
      "and [Ref](backplane://file/p1/docs/GUIDE.md).",
    ].join(" ");
    const frag = renderMarkdown(md, {
      allowRelativePaths: false,
      files: [{ path: absPath, absPath, project: "p1" }],
      onOpenLink: (href, project) => opened.push({ href, project }),
    });

    const plainPaths = findAll(frag, (el) => el.classList.contains("bp-md-path"));
    expect(plainPaths.map((p) => p.textContent)).toEqual([absPath, "~/proj/docs/GUIDE.md"]);
    expect(plainPaths[0].getAttribute("data-bp-project")).toBe("p1");

    const fileLinks = findAll(frag, (el) => el.classList.contains("bp-md-file"));
    expect(fileLinks.map((a) => a.getAttribute("data-bp-link"))).toEqual([
      "/home/user/proj/dist/EMAIL_DRAFT.md",
      "backplane://file/p1/docs/GUIDE.md",
    ]);

    const shareLinks = findAll(frag, (el) => el.classList.contains("bp-md-share"));
    expect(shareLinks.length).toBe(1);

    plainPaths[0].click();
    expect(opened).toEqual([{ href: absPath, project: "p1" }]);
  });

  test("document pictures keep their links, dimensions and order alongside text", () => {
    makeFakeDom();
    const src = [
      '<p align="left">',
      '  <a href="README.jp.md"><img src="media/a.svg" alt="A" width="92" height="28"></a>',
      "  <a href='README.es.md'><img src='media/b.svg' width=92 height=28 /></a>",
      '</p>', '',
      '<p align="center"><img src="../banner.png" alt="A &amp; B" width="100%" onerror="bad()"></p>',
      '', 'After ![local](./shots/one%20two.png "photo") then [![CI](https://example.org/b.svg)](https://example.org/ci).',
    ].join("\n");
    const frag = renderMarkdown(src, { document: { thread: "t&1", path: "docs/README.md" } });
    const pictures = findAll(frag, el => el.tagName === "IMG");
    expect(pictures.map(el => (el as any).src)).toEqual([
      "/files/get?thread=t%261&path=docs%2Fmedia%2Fa.svg&inline=1",
      "/files/get?thread=t%261&path=docs%2Fmedia%2Fb.svg&inline=1",
      "/files/get?thread=t%261&path=banner.png&inline=1",
      "/files/get?thread=t%261&path=docs%2Fshots%2Fone%20two.png&inline=1",
      "/webimg?url=https%3A%2F%2Fexample.org%2Fb.svg",
    ]);
    expect(pictures[0].getAttribute("width")).toBe("92");
    expect(pictures[1].getAttribute("height")).toBe("28");
    expect(pictures[2].getAttribute("onerror")).toBeNull();
    expect((pictures[2] as any).alt).toBe("A & B");
    const links = findAll(frag, el => el.tagName === "A");
    expect(links[0].getAttribute("data-bp-link")).toBe("docs/README.jp.md");
    expect(links[1].children[0]).toBe(pictures[1]);
    expect(links[2].href).toBe("https://example.org/ci");
    const paragraphs = findAll(frag, el => el.tagName === "P");
    expect(paragraphs[1].getAttribute("align")).toBe("center");
    expect(findAll(paragraphs[0], el => el.tagName === "BR")).toHaveLength(0);
  });

  test("loaded pictures fit the intrinsic ratio inside both requested dimensions", () => {
    makeFakeDom();
    const doc = renderMarkdown('<img src="a.png" width="50%" height="90"> <img src="b.svg" height="24px">',
      { document: { thread: "t", path: "README.md" } });
    const widths = findAll(doc, el => el.tagName === "IMG").map(el => {
      const img = Object.assign(el, { naturalWidth: 400, naturalHeight: 200, style: { width: "" } });
      img.listeners.get("load")?.forEach(listener => listener());
      return img.style.width;
    });
    expect(widths).toEqual(["min(50%, 180px)", "48px"]);
  });

  test("document image paths stay in the project and chat keeps its image allowlist", () => {
    makeFakeDom();
    const bad = '![a](../../outside.png) <img src="%2e%2e/%2e%2e/outside.png"> <img src="//host/x"> <img src="javascript:alert(1)"> `<img src="literal.png">`';
    const doc = renderMarkdown(bad, { document: { thread: "t", path: "docs/page.md" } });
    expect(findAll(doc, el => el.tagName === "IMG")).toHaveLength(0);
    const chat = renderMarkdown('<img src="https://example.org/track"> ![local](image.png) <img src="/blob/pic.png">');
    expect(findAll(chat, el => el.tagName === "IMG").map(el => (el as any).src)).toEqual(["/blob/pic.png"]);
  });

  test("renders /s/ share inline images and invokes onOpenLink on click while rejecting unsafe image sources", () => {
    makeFakeDom();
    const opened: Array<{ href: string; project?: string }> = [];
    const tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
    const share = `/s/${tok}/chart.png`;
    const frag = renderMarkdown(
      `![chart](${share}?inline=1) ![bad-short](/s/short/a.png) ![ext](https://evil.example/leak.png) ![bad](javascript:alert(1))`,
      { onOpenLink: (href, project) => opened.push({ href, project }) }
    );
    const imgs = findAll(frag, (el) => el.tagName === "IMG");
    expect(imgs.length).toBe(1);
    expect(imgs[0].classList.contains("bp-md-img")).toBe(true);
    expect(imgs[0].classList.contains("bp-md-img-share")).toBe(true);
    expect((imgs[0] as any).src).toBe(share);
    expect((imgs[0] as any).alt).toBe("chart");
    expect(imgs[0].getAttribute("data-bp-share")).toBe(share);

    const badCodes = findAll(frag, (el) => el.classList.contains("bp-code-inline"));
    expect(badCodes.length).toBe(3);

    imgs[0].click();
    expect(opened).toEqual([{ href: share, project: undefined }]);
  });

  test("auto-links bare and inline-code thread/room IDs while leaving fenced code and non-IDs untouched", () => {
    makeFakeDom();
    const opened: Array<{ href: string; project?: string }> = [];
    const md = [
      "See t1796871676-94 and (r1796852300-4217245), inline `t1796871676-94` and `r1796852300-4217245`,",
      "explicit [Open](backplane://thread/t1796871676-94) and [`r1796852300-4217245`](backplane://room/r1796852300-4217245),",
      "not git-123, `git-123`, t123-4, r1-2, or foo-t1796871676-94.",
      "",
      "```",
      "t1796871676-94",
      "r1796852300-4217245",
      "```",
    ].join("\n");
    const frag = renderMarkdown(md, {
      allowRelativePaths: false,
      onOpenLink: (href, project) => opened.push({ href, project }),
    });

    const links = findAll(frag, (el) => el.tagName === "A");
    expect(links.map((a) => a.getAttribute("data-bp-link"))).toEqual([
      "backplane://thread/t1796871676-94",
      "backplane://room/r1796852300-4217245",
      "backplane://thread/t1796871676-94",
      "backplane://room/r1796852300-4217245",
      "backplane://thread/t1796871676-94",
      "backplane://room/r1796852300-4217245",
    ]);
    // No nested <a> inside explicit links
    for (const a of links) {
      expect(findAll(a, (el) => el.tagName === "A").length).toBe(0);
    }
    // Inline-code IDs still keep their <code> inside the <a>
    expect(findAll(links[2], (el) => el.tagName === "CODE").map((c) => c.textContent)).toEqual(["t1796871676-94"]);
    expect(findAll(links[3], (el) => el.tagName === "CODE").map((c) => c.textContent)).toEqual(["r1796852300-4217245"]);

    // Fenced code block stays untouched
    const pres = findAll(frag, (el) => el.tagName === "PRE");
    expect(pres.length).toBe(1);
    expect(findAll(pres[0], (el) => el.tagName === "A").length).toBe(0);

    links[0].click();
    links[1].click();
    links[2].click();
    links[3].click();
    expect(opened).toEqual([
      { href: "backplane://thread/t1796871676-94", project: undefined },
      { href: "backplane://room/r1796852300-4217245", project: undefined },
      { href: "backplane://thread/t1796871676-94", project: undefined },
      { href: "backplane://room/r1796852300-4217245", project: undefined },
    ]);
  });

  test("auto-links inline-code web/IP URLs and backplane:// URIs while preserving copy buttons", () => {
    const dom = makeFakeDom();
    const opened: Array<{ href: string; project?: string }> = [];
    const md = [
      "Live at `http://100.64.0.10:8765` and `https://example.ts.net:8451/ui` and `backplane://thread/t1796871676-94`.",
      "Not `http://`, `curl http://100.64.0.10:8765`, or `http://a b`.",
    ].join("\n\n");
    const frag = renderMarkdown(md, {
      allowRelativePaths: false,
      onOpenLink: (href, project) => opened.push({ href, project }),
    });

    const links = findAll(frag, (el) => el.tagName === "A");
    expect(links.length).toBe(3);
    expect(links[0].href).toBe("http://100.64.0.10:8765/");
    expect(findAll(links[0], (el) => el.tagName === "CODE").map((c) => c.textContent)).toEqual(["http://100.64.0.10:8765"]);
    expect(links[1].href).toBe("https://example.ts.net:8451/ui");
    expect(links[2].getAttribute("data-bp-link")).toBe("backplane://thread/t1796871676-94");

    links[2].click();
    expect(opened).toEqual([{ href: "backplane://thread/t1796871676-94", project: undefined }]);

    const btns = findAll(frag, (el) => el.classList.contains("bp-inline-copy"));
    expect(btns.length).toBeGreaterThanOrEqual(3);
    btns[0].click();
    expect(dom.getCopied()).toBe("http://100.64.0.10:8765");
  });
});
