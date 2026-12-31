import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { exactCopyText, renderMarkdown } = await import("../src/md");
const { linkedText } = await import("../src/ref-links");
const { makeRefPill } = await import("../src/skill-pill-view");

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

/** All the words in an element (the fake DOM keeps an element's own text and its children apart). */
function said(n: any): string { return (n.textContent ?? "") + (n.children ?? []).map(said).join(""); }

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
    getSelection: () => ({ toString: () => selection, removeAllRanges: () => { selection = ""; } }),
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

  test("exactCopyText strips trailing line breaks only", () => {
    expect(exactCopyText("git status\n\r\n")).toBe("git status");
    expect(exactCopyText("  keep spaces  ")).toBe("  keep spaces  ");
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

  test("does not treat bare domains as hub file links", () => {
    makeFakeDom();
    const frag = renderMarkdown("Visit [site](example.com) for details");
    expect(findAll(frag, (el) => el.classList.contains("bp-md-file")).length).toBe(0);
    const codes = findAll(frag, (el) => el.classList.contains("bp-code-inline"));
    expect(codes.map((c) => c.textContent)).toEqual(["site"]);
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

  test("a reference shows the hub's name for it, and never its id", () => {
    makeFakeDom();
    const T = "t1798070661-6620107";
    const uri = `backplane://thread/${T}`;
    const links = [
      { ref: uri, kind: "thread", id: T, title: "KiCad Parity W3", project: "Backplane", text: "%Backplane · KiCad Parity W3", state: "ok" },
      { ref: "backplane://thread/lab~t1798070661-1", kind: "thread", text: "Thread on another machine", state: "missing" },
      { ref: "backplane://project/p1700000000-1", kind: "project", project: "Rover", title: "Rover", text: "%Rover", state: "ok", open: "backplane://project/L~p1700000000-1" },
    ];
    const opened: string[] = [];
    const draw = (md: string) => findAll(renderMarkdown(md, { links, onOpenLink: (h) => opened.push(h) }), (el) => el.tagName === "A");
    for (const md of [T, `\`${T}\``, uri, `[${T}](${uri})`, `**${T}**`, `[](${uri})`]) {
      const [a] = draw(`see ${md} now`);
      expect(said(a)).toBe("%Backplane · KiCad Parity W3");
      expect(a.classList.contains("bp-ref-pill")).toBe(true);
    }
    // the author's words, under the project's name once
    expect(said(draw(`[the parity run](${uri}#m2)`)[0])).toBe("%Backplane · the parity run");
    expect(said(draw(`[Backplane parity](${uri})`)[0])).toBe("Backplane parity");
    const [gone] = draw("lab~t1798070661-1");
    expect(said(gone)).toBe("Thread on another machine");
    expect(gone.classList.contains("is-missing")).toBe(true);
    const [far] = draw("[here](backplane://project/p1700000000-1)");
    far.click();
    expect(opened).toEqual(["backplane://project/L~p1700000000-1"]);
  });

  test("a picture named by its path is words here, and a mail link takes no attachment", () => {
    makeFakeDom();
    const opened: string[] = [];
    const draw = (md: string) => findAll(renderMarkdown(md, { onOpenLink: (h) => opened.push(h) }), (el) => el.tagName === "A");
    expect(said(draw("![pending: the top side](/home/user/out/top.png)")[0])).toBe("the top side");
    expect(said(draw("![pending](/home/user/out/top.png)")[0])).toBe("top.png");
    expect((draw("[Sam](mailto:sam@example.com?subject=Hi)")[0] as any).href).toBe("mailto:sam@example.com?subject=Hi");
    expect(draw("[Sam](mailto:sam@example.com?attach=/etc/passwd)")).toHaveLength(0);
  });

  test("plain web and mail addresses are links, without the sentence's punctuation", () => {
    makeFakeDom();
    const hrefs = (md: string) => findAll(renderMarkdown(md, {}), (el) => el.tagName === "A").map((a: any) => [a.href, said(a)]);
    expect(hrefs("See https://example.com/a_b_c?x=*1* and (https://example.com/w_(x)), or person@example.com.")).toEqual([
      ["https://example.com/a_b_c?x=*1", "https://example.com/a_b_c?x=*1"], ["https://example.com/w_(x)", "https://example.com/w_(x)"], ["mailto:person@example.com", "person@example.com"]]);
    expect(hrefs("**https://example.com/** and - https://example.com/b")).toHaveLength(2);
    for (const no of ["pkg left-pad@1.2.3", "git@example.com:o/r.git", "@types/node", "https://good.example@evil.example/x", "https://", "`person@example.com`"]) expect(hrefs(no)).toEqual([]);
    expect(findAll(linkedText("write person@example.com, see https://example.com") as any, (el) => el.tagName === "A")).toHaveLength(2);
  });

  test("a press on a link opens it though it selects the link's words; a drag over the text around it opens nothing", () => {
    const dom = makeFakeDom();
    const opened: string[] = [];
    const frag = renderMarkdown("See [%motor](backplane://project/p1) and [Open](backplane://thread/t1796871676-94).", { onOpenLink: (href) => opened.push(href) });
    const links = findAll(frag, (el) => el.tagName === "A");
    // as the browser says it: the sigil and the word stand in lines of their own
    for (const [i, words] of ["%\nmotor", "Open"].entries()) {
      dom.setSelection(words);
      links[i].click();
      expect([opened.pop(), window.getSelection()!.toString()]).toEqual([["backplane://project/p1", "backplane://thread/t1796871676-94"][i], ""]);
      dom.setSelection(`See ${words}`);
      links[i].click();
      expect([opened, window.getSelection()!.toString()]).toEqual([[], `See ${words}`]);
    }
  });

  test("a press on a pill leaves its word unselected; a selection of the text around it stays", () => {
    const dom = makeFakeDom();
    Object.assign(document, { addEventListener() {}, body: { appendChild() {} } });
    Object.assign(window, { addEventListener() {}, innerWidth: 800, innerHeight: 600 });
    const pill = makeRefPill("@Scout", { kind: "bot", id: "b1", label: "Scout" } as any) as any;
    Object.assign(pill, { getBoundingClientRect: () => ({ left: 0, top: 0, bottom: 0 }), removeAttribute() {} });
    Object.defineProperty(document, "createElement", { value: ((make) => (tag: string) => Object.assign(make(tag), { style: {}, remove() {} }))(document.createElement.bind(document)) });
    // as the browser says it: the sigil and the word stand in lines of their own
    dom.setSelection("@\nScout\n");
    pill.click();
    expect(window.getSelection()!.toString()).toBe("");
    dom.setSelection("Ask @\nScout\n today");
    pill.click();
    expect(window.getSelection()!.toString()).toBe("Ask @\nScout\n today");
  });

  test("the end of a tag is no file; a path in angle brackets is", () => {
    makeFakeDom();
    const paths = (text: string) => findAll(renderMarkdown(text, { onOpenLink: () => {}, onEditor: () => {} }), (el) => el.className === "bp-md-path").map((el) => el.textContent);
    expect(paths("One <summary>More</summary> and <b>two</b></details>.")).toEqual([]);
    expect(paths("See </home/user/a.md>, (/details) and </var/log>.")).toEqual(["/home/user/a.md", "/details", "/var/log"]);
  });

  test("a link opens the file it names: a space in <…>, letters past ASCII, escapes", () => {
    makeFakeDom();
    const opened = (md: string) => { const a = findAll(renderMarkdown(md, { onOpenLink: () => {} }), (el) => el.tagName === "A"); return a.map((x) => x.getAttribute("data-bp-link")); };
    for (const [dest, want] of [
      ["</p/a b.txt>", "/p/a b.txt"], ["</p/a b.txt#L12>", "/p/a b.txt#L12"], ["</p/a) b.txt>", "/p/a) b.txt"], ["<src/a b.rs:7>", "src/a b.rs:7"],
      ["src/größe.rs", "src/größe.rs"], ["src/gro\u0308\u00dfe.rs:3", "src/gro\u0308\u00dfe.rs:3"], ["회로도.pdf", "회로도.pdf"], ["src/a%20b.rs", "src/a b.rs"],
      ["src/a.rs", "src/a.rs"], ["/p/a.txt \"title\"", "/p/a.txt"],
    ]) expect([dest, ...opened(`[x](${dest})`)]).toEqual([dest, want]);
    for (const no of ["two words", "<two words>", "größe", "<javascript:alert(1)>", "<a//b c>"]) expect([no, ...opened(`[x](${no})`)]).toEqual([no]);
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
    // no id is shown: a reference the hub has not named is its kind, the author's words stay
    expect(links.map(said)).toEqual(["thread", "room", "thread", "room", "Open", "room"]);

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
});
