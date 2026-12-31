import { describe, expect, test } from "bun:test";
import { isImportOnlyStep, badgeOf, cellValue, compareCells, dragPayload, fuzzyFilter, handoffOf, loadIfChanged, nameProblem, pageAsset, parseCsv, sepOf, sortedOrder, viewerOf, withHits } from "../src/viewers/files-model";

describe("files-model: which viewer a file opens in", () => {
  test("packed and XML STEP sources cannot be overwritten by a plain export", () => {
    for (const p of ["a.stpx", "a.STPZ", "a.stepz", "a.step.gz", "a.stp.gz"]) expect(isImportOnlyStep(p)).toBe(true);
    for (const p of ["a.step", "a.stp", "a.stpxz", "a.gz"]) expect(isImportOnlyStep(p)).toBe(false);
    expect(viewerOf("a.stpxz")).not.toBe("mech");
  });
  test("design files hand off, documents get their viewer, the rest is code", () => {
    expect(viewerOf("boards/main/main.kicad_pcb")).toBe("board");
    expect(viewerOf("main.kicad_sch")).toBe("schematic");
    for (const n of ["mech/case.sc", "a.STEP", "a.STPX", "a.stpZ", "a.StepZ", "a.step.gz", "a.STP.GZ", "a.osd", "b.glb", "c.stl"]) expect(viewerOf(n)).toBe("mech");
    expect(viewerOf("data.gz")).toBe("archive");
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
  test("a column sorts by value in every spelling of a number", () => {
    const asc = (...cells: string[]) => sortedOrder(cells.map((c) => [c]), 0, false).map((i) => cells[i]);
    // what SPICE and instruments export
    expect(asc("1.0e-3", "2.0e-6", "0.5", "5.0E-9", "1e+0")).toEqual(["5.0E-9", "2.0e-6", "1.0e-3", "0.5", "1e+0"]);
    expect(asc("-1.0e-3", "-2.0e-6", "-0", "0", "+1.0e-6", "1.0e-3")).toEqual(["-1.0e-3", "-2.0e-6", "-0", "0", "+1.0e-6", "1.0e-3"]);
    expect(asc("2", ".5", "0.1", "5.")).toEqual(["0.1", ".5", "2", "5."]);
    // micro is U+00B5 or U+03BC, ohm U+03A9 or U+2126
    expect(asc("1mF", "10\u03bcF", "1\u00b5F", "100nF")).toEqual(["100nF", "1\u00b5F", "10\u03bcF", "1mF"]);
    expect(asc("10 k\u2126", "4.7k\u03a9", "100 \u2126")).toEqual(["100 \u2126", "4.7k\u03a9", "10 k\u2126"]);
    // extreme finite values sort without subtraction overflow
    expect(asc("1e308", "-1e308", "0")).toEqual(["-1e308", "0", "1e308"]);
    expect(compareCells("-0", "0")).toBe(0);
  });
  test("an exponent needs its digits, and a value that fits no number is text", () => {
    expect(cellValue("2.5e-3A")).toBe(0.0025);
    expect(cellValue("2.5e-3 mA")).toBeCloseTo(2.5e-6, 12);
    expect(cellValue(".5e-3")).toBe(0.0005);
    expect(cellValue("5.e2")).toBe(500);
    expect(cellValue("5E")).toBe(5);
    expect(cellValue("5eV")).toBe(5);
    expect(cellValue("-0")).toBe(0);
    expect(cellValue("10\u03bc")).toBeCloseTo(10e-6, 12);
    expect(cellValue("10 k \u03a9")).toBe(10000);
    for (const s of ["1e999", "1e308k", "12E4567", "1e-", "1e+", "1e-V", "1N4148", "e5", ".", "+inf", "-inf", "10 V A", "10 k \u03a9 A", "10V\u00b5", "10\u03c0", "9".repeat(400)]) {
      expect(cellValue(s)).toBeNull();
    }
  });
  test("sortedOrder matches compareCells index for index across edge cases and parses each row once", () => {
    const rows: string[][] = [
      ["R10", "10k"],
      ["R2", ""],
      ["C1", "4.7uF"],
      ["R1", "10 k\u2126"],
      ["R3", "-10k"],
      ["R4", "-0"],
      ["R5", "0"],
      ["C2", "4.7\u00b5F"],
      ["U1", "DNP"],
      ["U2", "dnp"],
      ["R6", "100nF"],
      ["R7", "-1.0e-3"],
      ["R8", "1M"],
      ["R9", "22pF"],
      ["SHORT"], // missing column 1
      ["EMPTY", ""],
      ["EQ1", "100"],
      ["EQ2", "100"],
    ];
    const refSort = (rs: string[][], col: number, desc: boolean) =>
      rs.map((_, i) => i).sort((i, j) => {
        const c = compareCells(rs[i][col] ?? "", rs[j][col] ?? "");
        return (desc ? -c : c) || i - j;
      });
    for (const col of [0, 1]) {
      for (const desc of [false, true]) {
        expect(sortedOrder(rows, col, desc)).toEqual(refSort(rows, col, desc));
      }
    }
    // Count cell reads: must read each row's column exactly once (O(N)), not O(N log N)
    const units = ["10k", "4.7uF", "100nF", "1M", "22pF", "-330", "0", "", "DNP", "R2"];
    let reads = 0;
    const tracked: string[][] = Array.from({ length: 1000 }, (_, i) => {
      const val = units[i % units.length];
      return new Proxy([`R${i}`, val], {
        get(target, prop) {
          if (prop === "1") reads++;
          return target[prop as unknown as number];
        },
      });
    });
    const out = sortedOrder(tracked, 1, false);
    expect(out.length).toBe(1000);
    expect(reads).toBe(1000);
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

describe("files-model: a page's pictures", () => {
  test("an address is read as the file it names, once", () => {
    expect(pageAsset("doc/index.html", "a%20b%C3%A4.png?v=1#x")).toBe("doc/a bä.png");
    expect(pageAsset("index.html", "img/a%2520b.png")).toBe("img/a%20b.png");
    expect(pageAsset("index.html", "100%.png")).toBe("100%.png");
  });
});

describe("files-model: names in another spelling", () => {
  test("a name is found in either spelling, given as it is, with the marks on its own letters", () => {
    for (const nfc of ["d/Größe.txt", "d/한글.md", "d/é.md"]) {
      const nfd = nfc.normalize("NFD");
      const first = nfc[2];
      for (const path of [nfc, nfd]) for (const q of [first, first.normalize("NFD")]) {
        const got = fuzzyFilter(q, ["x.rs", path]);
        expect(got.map((m) => m.path)).toEqual([path]);
        expect(got[0].hits.map((i) => path[i]).join("").normalize("NFC")).toBe(first);
      }
    }
    const nfd = "Größe.txt".normalize("NFD");
    expect(fuzzyFilter("öße", [nfd])[0].hits.map((i) => nfd[i]).join("").normalize("NFC")).toBe("öße");
    expect(fuzzyFilter("🔧", ["a🔧.md"])[0].hits).toEqual([1, 2]);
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

describe("files-model: an open file asked for again", () => {
  const file = (text: string, sha: string) => ({ text, sha, size: text.length, binary: false, truncated: false });
  test("sends the version it holds; unchanged is null, from a hub that leaves the text out and from an older one", async () => {
    const asked: unknown[] = [];
    const now = file("x".repeat(100_000), "a1");
    const { text: _, ...bare } = now;
    const hub = async (p: { path: string; have: string }) => { asked.push(p); return (p.have === now.sha ? { ...bare, same: true } : now) as typeof now; };
    const older = async () => now;
    expect(await loadIfChanged(hub, "a.ts", "a1")).toBeNull();
    expect(asked).toEqual([{ path: "a.ts", have: "a1" }]);
    expect(await loadIfChanged(older, "a.ts", "a1")).toBeNull();
    // changed on disk: the whole file, from either
    expect(await loadIfChanged(hub, "a.ts", "b2")).toEqual(now);
    expect(await loadIfChanged(older, "a.ts", "b2")).toEqual(now);
  });
});
