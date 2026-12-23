import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
import { deflateRawSync } from "node:zlib";
import { dosTime, findZipDirectory, parseTar, parseZipDirectory, sniffMagic, zipDataOffset } from "../src/viewers/archive-model";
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
