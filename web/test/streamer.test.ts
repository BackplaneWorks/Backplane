import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { Masker, emptyIds, idsFromHub, mergeIds, folderBasename, EMAIL, HOME, IP, TAILNET, HIDDEN, MACHINE, USER } = await import("../src/streamer");
const { buildPaletteItems } = await import("../src/palette-model");

const hub = idsFromHub({
  emails: ["alex.smith@example.com"],
  names: ["boat-hub", "desktop", "Alex Smith"],
  users: ["alexs"],
  homes: ["/home/alexs"],
  labels: ["Work", "claude", "alex.smith@example.com"],
  projects: [{ title: "Rocket Lander", folder: "rocket-lander" }, { title: "web", folder: "" }],
  groups: ["Skunkworks", "Work"],
});
const m = new Masker(hub);

describe("streamer masker (parity with native/gpui/src/streamer.rs)", () => {
  test("patterns: email, home path, tailnet, IPs, keys, link secrets, codes", () => {
    expect(m.mask("mail bob@corp.io now")).toBe(`mail ${EMAIL} now`);
    expect(m.mask("git@github.com:x/y")).toBe("git@github.com:x/y");
    expect(m.mask("open /home/someone/x.txt")).toBe(`open ${HOME}/x.txt`);
    expect(m.mask("C:\\Users\\bob\\file")).toBe(`${HOME}\\file`);
    expect(m.mask("https://box.tail123.ts.net:8444/")).toBe(`https://${TAILNET}:8444/`);
    expect(m.mask("at 10.1.2.3:22 and 127.0.0.1")).toBe(`at ${IP} and 127.0.0.1`);
    expect(m.mask("fe80::1ff:fe23:4567:890a")).toBe(IP);
    expect(m.mask("at 12:30:45")).toBe("at 12:30:45");
    expect(m.mask("key sk-abcdefghijklmnop1234")).toBe(`key ${HIDDEN}`);
    expect(m.mask("x?token=abc123&y=1")).toBe(`x?token=${HIDDEN}&y=1`);
    expect(m.mask("Short code K7QP2MXA")).toBe(`Short code ${HIDDEN}`);
    expect(m.mask("call +1 555 123 4567")).toBe(`call ${HIDDEN}`);
    expect(m.mask("sha 0123456789abcdef0123456789abcdef01234567")).toContain("0123456789abcdef0123456789abcdef01234567");
    expect(m.mask("tok 0123456789abcdef0123456789abcdef")).toBe(`tok ${HIDDEN}`);
  });

  test("the person's identifiers: machine, home, login, name, account labels", () => {
    expect(m.mask("running on boat-hub")).toBe(`running on ${MACHINE}`);
    expect(m.mask("my desktop is fine")).toBe("my desktop is fine");
    expect(m.mask("/home/alexs/proj")).toBe(`${HOME}/proj`);
    expect(m.mask("signed as alexs@box")).toBe(`signed as ${USER}@box`);
    expect(m.mask("hi Alex Smith")).toBe(`hi ${HIDDEN}`);
    expect(m.mask("account Work selected")).toBe("account account 1 selected");
    expect(m.mask("claude account")).toBe("claude account");
    expect(m.mask("alex.smith is here")).toBe("account 3 is here");
  });

  test("projects and groups: prose masks non-generic names, labels mask even generic ones", () => {
    expect(m.mask("Thread in Rocket Lander today")).toBe("Thread in Project 1 today");
    expect(m.mask("cd rocket-lander")).toBe("cd Project 1");
    expect(m.mask("Rocket%20Lander and Rocket_Lander")).toBe("Project 1 and Project 1");
    expect(m.mask("the web app")).toBe("the web app");
    expect(m.maskLabel("web")).toBe("Project 2");
    expect(m.maskLabel("  Work ")).toBe("  Group 2 ");
    expect(m.mask("for Skunkworks only")).toBe("for Group 1 only");
    expect(m.maskProject("Rocket Lander")).toBe("Project 1");
    expect(m.maskGroup("skunkworks")).toBe("Group 1");
  });

  test("overlaps merge; short strings and nothing to hide stay as they are", () => {
    expect(m.mask("x")).toBe("x");
    expect(m.mask("nothing here")).toBe("nothing here");
    expect(m.mask("alex.smith@example.com")).toBe(EMAIL);
  });

  test("ids: merge dedups case-insensitively, sentinel project names drop, folders fill in", () => {
    const page = emptyIds();
    page.projects.push({ title: "rocket lander", folder: "" }, { title: "Scratch", folder: "" }, { title: "New One", folder: "" });
    page.groups.push("skunkworks", "Lab");
    const ids = mergeIds(hub, page);
    expect(ids.projects.map((p) => p.title)).toEqual(["New One", "Rocket Lander", "web"]);
    expect(ids.groups).toEqual(["Lab", "Skunkworks", "Work"]);
    expect(folderBasename("/a/b/my-proj/")).toBe("my-proj");
    expect(folderBasename("C:\\")).toBe("");
  });

  test("palette offers streamer mode on and off", () => {
    const base = { selectedThreadId: "", threads: [], projects: [], bots: [], railItems: [], commands: [] };
    const on = buildPaletteItems({ ...base, streamerOn: false }).find((i) => i.action.type === "streamer");
    const off = buildPaletteItems({ ...base, streamerOn: true }).find((i) => i.action.type === "streamer");
    expect(on?.label).toContain("hide emails");
    expect(off?.label).toContain("turn off");
  });
});

test("credentials, short IPv6 and versions in context", () => {
  for (const raw of ["Authorization: Bearer tinyFixture", "bearer  tinyFixture", "API_KEY=tinyFixture", "https://sam:tinyFixture@server/path",
                     "fd12::4", "c:\\users\\tinyFixture\\file", "github_pat_tinyFixture"]) {
    expect(m.mask(raw)).not.toMatch(/tinyFixture|fd12/);
  }
  expect(m.mask("KiCad 10.99.0.1 and version 1.2.3.4")).toBe("KiCad 10.99.0.1 and version 1.2.3.4");
  expect(m.mask("connect 10.99.0.1")).toBe("connect " + IP);
});

test("same project name in different folders", () => {
  const ids = emptyIds();
  ids.projects.push({ title: "Demo", folder: "lab-east" }, { title: "Demo", folder: "lab-west" });
  expect(new Masker(ids).mask("lab-east lab-west")).not.toContain("lab-");
});

test("draft hides only sensitive spans and preserves line breaks", () => {
  const draft = "Follow up with bob@corp.io\nKiCad 10.99.0.1";
  expect(m.maskDraft(draft)).toBe("Follow up with •••••••••••\nKiCad 10.99.0.1");
});

import sharedCases from "../../test/streamer-parity.json";
for (const [input, expected] of sharedCases) {
  test("shared streamer example " + input, () => {
    expect(new Masker(emptyIds()).mask(input!)).toBe(expected!);
  });
}
