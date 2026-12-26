import { describe, expect, test } from "bun:test";
import { badgeOf, dragPayload, fuzzyFilter, handoffOf, nameProblem, parseCsv, sepOf, viewerOf, withHits } from "../src/viewers/files-model";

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

describe("files-model: the hub's matches in a project with more files than the list here", () => {
  test("a file the list does not hold is found, one both hold shows once", () => {
    const paths = ["a/motor.rs", "a/x.rs"];
    expect(fuzzyFilter("last", withHits(paths, []))).toEqual([]);
    expect(fuzzyFilter("last", withHits(paths, ["zz/last.rs"])).map((m) => m.path)).toEqual(["zz/last.rs"]);
    expect(withHits(paths, ["a/x.rs", "zz/last.rs"])).toEqual(["a/motor.rs", "a/x.rs", "zz/last.rs"]);
  });
});
