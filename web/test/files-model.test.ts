import { describe, expect, test } from "bun:test";
import {
  badgeOf, cellValue, compareCells, dragPayload, fuzzy, fuzzyFilter, handoffOf, iconOf, languageOf, menuFor, nameProblem, parseCsv,
  isTextKind, revealLabel, scopeLabel, sepOf, sortedOrder, viewModes, viewerOf,
} from "../src/viewers/files-model";

describe("files-model: which viewer a file opens in", () => {
  test("design files hand off, documents get their viewer, the rest is code", () => {
    expect(viewerOf("boards/main/main.kicad_pcb")).toBe("board");
    expect(viewerOf("main.kicad_sch")).toBe("schematic");
    for (const n of ["mech/case.sc", "a.STEP", "b.glb", "c.stl"]) expect(viewerOf(n)).toBe("mech");
    expect(viewerOf("README.md")).toBe("markdown");
    expect(viewerOf("bom.csv")).toBe("csv");
    expect(viewerOf("pos.TSV")).toBe("csv");
    expect(viewerOf("render.webp")).toBe("image");
    expect(viewerOf("icon.svg")).toBe("image");
    expect(viewerOf("datasheet.pdf")).toBe("pdf");
    expect(viewerOf("turntable.mp4")).toBe("video");
    expect(viewerOf("fw.bin")).toBe("binary");
    expect(viewerOf("src/main.rs")).toBe("code");
    expect(viewerOf("Makefile")).toBe("code");
    expect(handoffOf("x.circuit.tsx")).toEqual({ kind: "board", label: "Open in Electronics" });
    expect(handoffOf("mech/case.sc")?.kind).toBe("mech");
    expect(handoffOf("notes.md")).toBeNull();
  });
  test("media, data, archives, fonts and plain bytes each get their viewer", () => {
    for (const n of ["a.mkv", "b.MOV", "c.webm", "d.m4v"]) expect(viewerOf(n)).toBe("video");
    for (const n of ["a.wav", "b.mp3", "c.ogg", "d.flac", "e.m4a", "f.aac", "g.opus"]) expect(viewerOf(n)).toBe("audio");
    for (const n of ["a.tiff", "b.avif", "c.ico", "d.bmp", "e.gif"]) expect(viewerOf(n)).toBe("image");
    for (const n of ["a.zip", "b.tar", "c.tar.gz", "d.tgz", "e.docx", "f.gz"]) expect(viewerOf(n)).toBe("archive");
    for (const n of ["a.ttf", "b.otf", "c.woff2"]) expect(viewerOf(n)).toBe("font");
    for (const n of ["a.json", "b.jsonl", "c.geojson"]) expect(viewerOf(n)).toBe("json");
    expect(viewerOf("index.html")).toBe("html");
    for (const n of ["a.7z", "b.exe", "c.so", "d.wasm", "e.sqlite"]) expect(viewerOf(n)).toBe("binary");
    // project settings stay text: they are edited, not browsed
    expect(viewerOf("main.kicad_pro")).toBe("code");
    expect(viewerOf("case.3mf")).toBe("mech");
    expect(viewModes("markdown")?.view).toBe("Preview");
    expect(viewModes("json")?.view).toBe("Tree");
    expect(viewModes("image", "logo.svg")?.view).toBe("Picture");
    expect(viewModes("image", "logo.png")).toBeNull();
    expect(viewModes("video")).toBeNull();
    expect([isTextKind("json"), isTextKind("csv"), isTextKind("html"), isTextKind("archive")]).toEqual([true, true, false, false]);
    expect(iconOf("a.mp3", false).glyph).toBe("♪");
  });
  test("languages, KiCad and SolidCraft text as s-expressions", () => {
    expect(languageOf("a.rs")).toBe("rust");
    expect(languageOf("a.tsx")).toBe("typescript");
    expect(languageOf("a.py")).toBe("python");
    expect(languageOf("Cargo.toml")).toBe("toml");
    expect(languageOf("x.kicad_sch")).toBe("sexpr");
    expect(languageOf("fp.kicad_mod")).toBe("sexpr");
    expect(languageOf("x.kicad_pro")).toBe("json");
    expect(languageOf("build.sh")).toBe("shell");
    expect(languageOf("fw/main.c")).toBe("cpp");
    expect(languageOf("notes.txt")).toBe("plain");
    expect(iconOf("src", true, true).glyph).toBe("▾");
    expect(iconOf("main.kicad_pcb", false).tone).toBe("pcb");
    expect(iconOf("lib.rs", false).tone).toBe("code-rust");
  });
});

describe("files-model: fuzzy filter", () => {
  test("letters in order match; the file's own name and word starts rank first", () => {
    expect(fuzzy("mkp", "boards/main/main.kicad_pcb")).not.toBeNull();
    expect(fuzzy("xyz", "boards/main/main.kicad_pcb")).toBeNull();
    const r = fuzzyFilter("main", ["docs/domain-notes.md", "boards/main/main.kicad_pcb", "src/main.rs", "maintenance/x.txt"]);
    expect(r[0].path).toBe("src/main.rs");
    expect(r.map((x) => x.path)).toContain("boards/main/main.kicad_pcb");
    const hits = fuzzy("bom", "mfg/bom.csv")!.hits;
    expect(hits).toEqual([4, 5, 6]);
    expect(fuzzyFilter("", ["a", "b"]).length).toBe(2);
  });
});

describe("files-model: CSV", () => {
  test("RFC 4180 quoting, CRLF, BOM and the separator a file uses", () => {
    const { rows } = parseCsv('﻿Ref,Value,"Note, with comma"\r\nR1,10k,"say ""hi"""\r\nC2,4.7uF,"two\nlines"\r\n');
    expect(rows).toEqual([["Ref", "Value", "Note, with comma"], ["R1", "10k", 'say "hi"'], ["C2", "4.7uF", "two\nlines"]]);
    expect(sepOf("a.tsv", "x")).toBe("\t");
    expect(sepOf("a.csv", "a;b;c\n1;2;3")).toBe(";");
    expect(sepOf("a.csv", "a,b,c")).toBe(",");
    expect(parseCsv("a\nb\nc\n", ",", 2)).toEqual({ rows: [["a"], ["b"]], truncated: true });
  });
  test("BOM values sort by value, designators naturally", () => {
    expect(cellValue("4.7uF")).toBeCloseTo(4.7e-6);
    expect(cellValue("10k")).toBe(10000);
    expect(cellValue("100nF")).toBeCloseTo(1e-7);
    expect(cellValue("R10")).toBeNull();
    expect(compareCells("R2", "R10")).toBeLessThan(0);
    expect(compareCells("1k", "220")).toBeGreaterThan(0);
    const rows = [["R10", "1k"], ["R2", "220"], ["R1", "10k"]];
    expect(sortedOrder(rows, 0, false)).toEqual([2, 1, 0]);
    expect(sortedOrder(rows, 1, false)).toEqual([1, 0, 2]);
    expect(sortedOrder(rows, 1, true)).toEqual([2, 0, 1]);
    expect(sortedOrder(rows, -1, false)).toEqual([0, 1, 2]);
  });
});

describe("files-model: explorer actions", () => {
  test("drag-out carries DownloadURL, a uri-list and the path; a folder goes as its zip", () => {
    const f = dragPayload("http://127.0.0.1:7777", "t1", "mfg/bom.csv", false);
    expect(f.DownloadURL).toBe("application/octet-stream:bom.csv:http://127.0.0.1:7777/files/get?thread=t1&path=mfg%2Fbom.csv");
    expect(f["text/uri-list"]).toBe("http://127.0.0.1:7777/files/get?thread=t1&path=mfg%2Fbom.csv");
    expect(f["text/plain"]).toBe("mfg/bom.csv");
    const d = dragPayload("http://h", "p~t", "mech", true);
    expect(d.DownloadURL.startsWith("application/zip:mech.zip:http://h/files/zip?thread=p~t&path=mech")).toBe(true);
  });
  test("the menu: reveal and default app disabled for a linked machine's file; trash and rename never on the root", () => {
    const local = menuFor("mfg/bom.csv", false, false);
    const ids = local.filter((i) => !i.sep).map((i) => i.id);
    expect(ids).toEqual(["open", "edit", "reveal", "open-default", "download", "copy-path", "copy-rel", "new-file", "new-folder", "rename", "duplicate", "trash"]);
    expect(local.find((i) => i.id === "trash")?.danger).toBe(true);
    const remote = menuFor("mfg/bom.csv", false, true);
    expect(remote.find((i) => i.id === "reveal")?.disabled).toBe(true);
    expect(remote.find((i) => i.id === "open-default")?.disabled).toBe(true);
    expect(remote.find((i) => i.id === "download")?.disabled).toBeFalsy();
    expect(remote.map((i) => i.id)).not.toContain("copy-path"); // that machine's absolute path is of no use here
    expect(remote.map((i) => i.id)).toContain("copy-rel");
    const root = menuFor("", true, false).map((i) => i.id);
    expect(root).not.toContain("trash");
    expect(root).not.toContain("rename");
    expect(menuFor("boards/main/main.kicad_pcb", false, false).map((i) => i.id)).toContain("handoff");
    expect(revealLabel("MacIntel")).toBe("Reveal in Finder");
    expect(revealLabel("Win32")).toBe("Reveal in File Explorer");
    expect(revealLabel("Linux x86_64")).toBe("Open in Folder");
  });
  test("names the host accepts, git badges as letters", () => {
    expect(nameProblem("bom.csv")).toBe("");
    expect(nameProblem("")).not.toBe("");
    expect(nameProblem(".env")).not.toBe("");
    expect(nameProblem("a/b")).not.toBe("");
    expect(badgeOf({ "a.rs": "M" }, "a.rs")?.letter).toBe("M");
    expect(badgeOf({ "a.rs": "?" }, "a.rs")?.title).toBe("Untracked");
    expect(badgeOf({ src: "•" }, "src")?.letter).toBe("•");
    expect(badgeOf({}, "x")).toBeNull();
  });
});

describe("files-model: what the listed folder is called", () => {
  test("the project's folder and a nameless copy are translated; a thread's name never is", () => {
    const tr = (e: string) => ({ "Project": "Proyecto", "This thread's copy": "La copia de este hilo" } as Record<string, string>)[e] ?? e;
    expect(scopeLabel({ label: "Project" }, tr)).toBe("Proyecto");
    expect(scopeLabel({ label: "This thread's copy" }, tr)).toBe("La copia de este hilo");
    expect(scopeLabel({ label: "Project", literal: true }, tr)).toBe("Project");
    expect(scopeLabel({ label: "Amp layout", literal: true }, tr)).toBe("Amp layout");
    expect(scopeLabel(undefined, tr)).toBe("");
  });
});
