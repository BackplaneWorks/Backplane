import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
import { deflateRawSync } from "node:zlib";
import {
  archiveFormat, archiveRows, archiveTotals, dosTime, findZipDirectory, hexRow, jsonChildren, jsonKind, jsonPath, jsonSummary, looksText,
  parseJsonDoc, parseTar, parseZipDirectory, sniffMagic, zipDataOffset,
} from "../src/viewers/archive-model";
const { inertCss, preparseHtml } = await import("../src/viewers/rich-views");

const enc = new TextEncoder();
function le(n: number, bytes: number): number[] { const o: number[] = []; for (let i = 0; i < bytes; i++) o.push((n >>> (8 * i)) & 255); return o; }

/** A small zip, written by hand: stored and deflated entries, a folder, UTF-8 names. */
function makeZip(files: { name: string; data: Uint8Array; deflate?: boolean }[]): Uint8Array {
  const local: number[] = [], central: number[] = [];
  for (const f of files) {
    const name = enc.encode(f.name);
    const packed = f.deflate ? new Uint8Array(deflateRawSync(f.data)) : f.data;
    const off = local.length;
    const method = f.deflate ? 8 : 0;
    local.push(...le(0x04034b50, 4), ...le(20, 2), ...le(0x800, 2), ...le(method, 2), ...le(0x6000, 2), ...le(0x5a21, 2), ...le(0, 4), ...le(packed.length, 4), ...le(f.data.length, 4), ...le(name.length, 2), ...le(0, 2), ...name, ...packed);
    central.push(...le(0x02014b50, 4), ...le(20, 2), ...le(20, 2), ...le(0x800, 2), ...le(method, 2), ...le(0x6000, 2), ...le(0x5a21, 2), ...le(0, 4), ...le(packed.length, 4), ...le(f.data.length, 4), ...le(name.length, 2), ...le(0, 2), ...le(0, 2), ...le(0, 2), ...le(0, 2), ...le(0, 4), ...le(off, 4), ...name);
  }
  const end = [...le(0x06054b50, 4), ...le(0, 2), ...le(0, 2), ...le(files.length, 2), ...le(files.length, 2), ...le(central.length, 4), ...le(local.length, 4), ...le(0, 2)];
  return new Uint8Array([...local, ...central, ...end]);
}

function tarHeader(name: string, size: number, type = "0", prefix = ""): Uint8Array {
  const h = new Uint8Array(512);
  h.set(enc.encode(name), 0);
  h.set(enc.encode("0000644\0"), 100);
  h.set(enc.encode(size.toString(8).padStart(11, "0") + "\0"), 124);
  h.set(enc.encode((1700000000).toString(8).padStart(11, "0") + "\0"), 136);
  h[156] = type.charCodeAt(0);
  h.set(enc.encode("ustar\0" + "00"), 257);
  h.set(enc.encode(prefix), 345);
  return h;
}
function tarFile(name: string, data: Uint8Array, type = "0", prefix = ""): Uint8Array {
  const body = new Uint8Array(Math.ceil(data.length / 512) * 512);
  body.set(data);
  return new Uint8Array([...tarHeader(name, data.length, type, prefix), ...body]);
}

describe("archive-model: zip", () => {
  const hello = enc.encode("hello hello hello hello");
  const zip = makeZip([
    { name: "docs/", data: new Uint8Array(0) },
    { name: "docs/readme.txt", data: hello, deflate: true },
    { name: "docs/日本語.txt", data: enc.encode("x") },
    { name: "a.bin", data: new Uint8Array([1, 2, 3]) },
  ]);
  test("the directory is found from the tail and lists every entry", () => {
    const tailStart = zip.length - 60;
    expect(findZipDirectory(zip.subarray(0, 10), 0)).toBeNull();
    const dir = findZipDirectory(zip.subarray(tailStart), tailStart)!;
    expect(dir.count).toBe(4);
    const entries = parseZipDirectory(zip.subarray(dir.offset, dir.offset + dir.size));
    expect(entries.map((e) => [e.path, e.dir, e.size, e.method])).toEqual([["docs", true, 0, 0], ["docs/readme.txt", false, hello.length, 8], ["docs/日本語.txt", false, 1, 0], ["a.bin", false, 3, 0]]);
    expect(entries[1].packed).toBeLessThan(hello.length);
    expect(entries[1].mtime).toBe(dosTime(0x5a21, 0x6000));
    // an entry's bytes begin after its local header, name and extra
    const e = entries[3];
    const at = zipDataOffset(zip.subarray(e.offset, e.offset + 30), e.offset)!;
    expect([...zip.subarray(at, at + 3)]).toEqual([1, 2, 3]);
    expect(zipDataOffset(new Uint8Array(30), 0)).toBeNull();
  });
  test("a cut-off directory gives what it has; names are only shown, with one kind of slash and no leading one", () => {
    const dir = findZipDirectory(zip, 0)!;
    expect(parseZipDirectory(zip.subarray(dir.offset, dir.offset + dir.size - 20)).length).toBe(3);
    const evil = makeZip([{ name: "../../etc/passwd", data: enc.encode("x") }, { name: "/abs\\win.txt", data: enc.encode("y") }]);
    const d2 = findZipDirectory(evil, 0)!;
    expect(parseZipDirectory(evil.subarray(d2.offset, d2.offset + d2.size)).map((e) => e.path)).toEqual(["../../etc/passwd", "abs/win.txt"]);
  });
  test("dos time", () => {
    expect(dosTime(0, 0)).toBe(0);
    expect(new Date(dosTime((2025 - 1980) << 9 | 3 << 5 | 14, 13 << 11 | 30 << 5 | 5) * 1000).toISOString()).toBe("2025-03-14T13:30:10.000Z");
  });
});

describe("archive-model: tar", () => {
  test("ustar entries, folders, prefixes, long names and the end blocks", () => {
    const long = "deep/" + "n".repeat(120) + ".txt";
    const tar = new Uint8Array([
      ...tarHeader("src/", 0, "5"),
      ...tarFile("main.rs", enc.encode("fn main() {}"), "0", "src"),
      ...tarFile("././@LongLink", enc.encode(long + "\0"), "L"),
      ...tarFile("short", enc.encode("abc")),
      ...tarFile("link", new Uint8Array(0), "2"),
      ...new Uint8Array(1024),
    ]);
    const { entries, truncated } = parseTar(tar);
    expect(truncated).toBe(false);
    expect(entries.map((e) => [e.path, e.dir, e.size])).toEqual([["src", true, 0], ["src/main.rs", false, 12], [long, false, 3]]);
    expect(new TextDecoder().decode(tar.subarray(entries[1].offset, entries[1].offset + entries[1].size))).toBe("fn main() {}");
    expect(entries[1].mtime).toBe(1700000000);
    expect(parseTar(tar.subarray(0, 512 * 2 + 100)).truncated).toBe(true);
    expect(sniffMagic(tar)).toBe("tar archive");
  });
});

describe("archive-model: the tree", () => {
  const e = (path: string, size: number, dir = false) => ({ path, dir, size, packed: size, offset: 0, method: 0, encrypted: false, mtime: 0 });
  const entries = [e("b.txt", 5), e("src/z.rs", 10), e("src/a/deep.rs", 7), e("src/a10.rs", 1), e("src/a2.rs", 1), e("empty", 0, true)];
  test("folders first, natural names, folders made for paths that only imply them, sizes summed", () => {
    const rows = archiveRows(entries);
    expect(rows.map((r) => `${" ".repeat(r.depth)}${r.name}${r.dir ? "/" : ""}`)).toEqual(["empty/", "src/", " a/", "  deep.rs", " a2.rs", " a10.rs", " z.rs", "b.txt"]);
    const src = rows.find((r) => r.path === "src")!;
    expect([src.size, src.count, src.entry]).toEqual([19, 4, null]);
    expect(archiveRows(entries, new Set(["src"])).map((r) => r.path)).toEqual(["empty", "src", "b.txt"]);
    expect(archiveTotals(entries)).toEqual({ files: 5, size: 24, packed: 24 });
  });
  test("formats by name", () => {
    expect(archiveFormat("a.ZIP")).toBe("zip");
    expect(archiveFormat("report.docx")).toBe("zip");
    expect(archiveFormat("x.tar.gz")).toBe("tar.gz");
    expect(archiveFormat("x.tgz")).toBe("tar.gz");
    expect(archiveFormat("x.tar")).toBe("tar");
    expect(archiveFormat("log.gz")).toBe("gz");
    expect(archiveFormat("x.7z")).toBe("7z");
    expect(archiveFormat("x.rar")).toBe("other");
  });
});

describe("archive-model: hex and magic", () => {
  test("a row: offset, two groups of eight, printable ASCII", () => {
    const b = new Uint8Array(20).map((_, i) => 0x41 + i);
    b[2] = 0; b[3] = 0xff;
    expect(hexRow(b, 0)).toEqual({ off: "00000000", hex: "41 42 00 ff 45 46 47 48  49 4a 4b 4c 4d 4e 4f 50", ascii: "AB··EFGHIJKLMNOP" });
    expect(hexRow(b, 16, 0x1000)).toEqual({ off: "00001010", hex: "51 52 53 54", ascii: "QRST" });
  });
  test("what the first bytes say", () => {
    expect(sniffMagic(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 0]))).toBe("PNG image");
    expect(sniffMagic(new Uint8Array([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0]))).toBe("ELF 64-bit shared object");
    expect(sniffMagic(new Uint8Array([0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]))).toBe("7-Zip archive");
    expect(sniffMagic(enc.encode("%PDF-1.7"))).toBe("PDF document");
    expect(sniffMagic(enc.encode("plain words"))).toBe("");
    expect(looksText(enc.encode("plain words\n\tand more — ünïcode"))).toBe(true);
    expect(looksText(new Uint8Array([0x50, 0x4b, 3, 4, 0, 0, 0, 8]))).toBe(false);
    expect(looksText(new Uint8Array(0))).toBe(true);
  });
});

describe("archive-model: JSON", () => {
  test("kinds, summaries, children and paths", () => {
    expect(jsonKind([])).toBe("array");
    expect(jsonKind({})).toBe("object");
    expect(jsonKind(null)).toBe("null");
    expect(jsonKind(1.5)).toBe("number");
    expect(jsonSummary([1, 2])).toBe("[ 2 items ]");
    expect(jsonSummary({ a: 1 })).toBe("{ 1 key }");
    expect(jsonSummary({})).toBe("{}");
    expect(jsonSummary("x")).toBe('"x"');
    expect(jsonChildren({ a: 1, b: [2] })).toEqual([["a", 1], ["b", [2]]]);
    expect(jsonChildren(["x"])).toEqual([["0", "x"]]);
    expect(jsonPath(["parts", 3, "mpn"])).toBe("$.parts[3].mpn");
    expect(jsonPath(["odd key", "ok_1"])).toBe('$["odd key"].ok_1');
  });
  test("a document, JSON Lines, and where a parse failed", () => {
    expect(parseJsonDoc('{"a":1}')).toEqual({ value: { a: 1 }, lines: false, error: "" });
    expect(parseJsonDoc('{"a":1}\n\n{"a":2}\n', "log.jsonl")).toEqual({ value: [{ a: 1 }, { a: 2 }], lines: true, error: "" });
    expect(parseJsonDoc('{"a":1}\n{"a":2}', "events.json").lines).toBe(true);
    expect(parseJsonDoc('{"a":1}\n{oops}', "x.ndjson").error).toStartWith("Line 2:");
    expect(parseJsonDoc("{oops").error).not.toBe("");
  });
});

describe("rich-views: a page made ready for an inert parse", () => {
  test("style attributes and blocks become data; text that only mentions style is left alone", () => {
    expect(preparseHtml('<p style="color:red" class=a>x</p>')).toBe('<p data-bp-style="color:red" class=a>x</p>');
    expect(preparseHtml('<P\n STYLE = "a">x</P>')).toBe('<P\n data-bp-style = "a">x</P>');
    expect(preparseHtml("<style media=all>p{}</style>")).toBe('<script type="text/bp-css">p{}</script>');
    expect(preparseHtml("<p>set style=bold in the config</p>")).toBe("<p>set style=bold in the config</p>");
    expect(preparseHtml('<p data-style="x">')).toBe('<p data-style="x">');
    expect(preparseHtml('<a onclick="go()" ONLOAD=x>')).toBe('<a data-bp-on-click="go()" data-bp-on-LOAD=x>');
  });
});

describe("rich-views: CSS that fetches nothing", () => {
  test("outside addresses and imports are taken out, data: pictures stay", () => {
    expect(inertCss("@import url(a.css); p { color: red }")).toBe(" p { color: red }");
    expect(inertCss("a { background: url(/files/zip?thread=t) }")).toBe("a { background: url(data:,) }");
    expect(inertCss("a { background: URL( 'https://example.com/x.png' ) }")).toBe("a { background: url(data:,) }");
    expect(inertCss("a { background: url(data:image/png;base64,AAAA) }")).toBe("a { background: url(data:image/png;base64,AAAA) }");
  });
});
