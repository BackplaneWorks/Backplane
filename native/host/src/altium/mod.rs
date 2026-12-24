//! Altium Designer files, read in-process: the same items the KiCad readers make, so every viewer, cross-probe, diff and
//! phone draws an Altium design with no client change.
//!
//! An Altium binary document (.SchDoc, .PcbDoc, .SchLib, .PcbLib) is an OLE compound file (MS-CFB): a small file system of
//! storages and streams. A schematic keeps its objects in one stream, `FileHeader`, as length-prefixed `|KEY=VALUE|` text
//! records; a board keeps one storage per object kind (`Tracks6`, `Pads6`, ...) whose `Data` stream holds that kind's
//! records, as text (board, nets, components, rules) or as binary (tracks, arcs, vias, pads, fills, texts, regions).
//! The project (.PrjPcb) is an INI file listing the documents.
//!
//! Format references: KiCad's import notes (https://dev-docs.kicad.org/en/import-formats/altium) and python-altium's
//! format.md (https://github.com/vadmium/python-altium/blob/master/format.md).
pub mod live;
pub mod prj;
pub mod sch;
pub mod pcb;
pub mod board3d;
pub mod write;

use std::collections::HashMap;
use std::io::{Cursor, Read};

/// A sheet symbol's file as it is on disk: Altium writes the name with or without `.SchDoc`, in any case, relative to the parent.
/// `path` is the joined path; the existing file it means, else `path` as given.
pub fn sheet_file(path: &str) -> String {
    let p = std::path::Path::new(path);
    if p.is_file() { return path.to_string() }
    let (Some(dir), Some(name)) = (p.parent(), p.file_name().map(|n| n.to_string_lossy().to_lowercase())) else { return path.to_string() };
    let want = [name.clone(), format!("{name}.schdoc")];
    std::fs::read_dir(dir).ok().and_then(|rd| rd.flatten().find(|e| want.contains(&e.file_name().to_string_lossy().to_lowercase())))
        .map(|e| { let n = e.file_name().to_string_lossy().into_owned(); let sep = if path.contains('/') { '/' } else { '\\' }; format!("{}{sep}{n}", path[..path.len() - p.file_name().map_or(0, |x| x.len())].trim_end_matches(['/', '\\'])) })
        .unwrap_or_else(|| path.to_string())
}

/// The first eight bytes of every compound file.
pub const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
pub fn is_cfb(b: &[u8]) -> bool { b.len() >= 8 && b[..8] == MAGIC }

/// What kind of Altium file a path names, by its extension (Altium writes them in any case).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Project, Schematic, Board, SchLib, PcbLib }
pub fn kind(path: &str) -> Option<Kind> {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    Some(match ext.as_str() {
        "prjpcb" => Kind::Project, "schdoc" => Kind::Schematic, "pcbdoc" => Kind::Board, "schlib" => Kind::SchLib, "pcblib" => Kind::PcbLib,
        _ => return None,
    })
}
pub fn is_altium(path: &str) -> bool { kind(path).is_some() }

/// An opened compound file: its streams by path ("FileHeader", "Tracks6/Data").
pub struct Doc { cf: cfb::CompoundFile<Cursor<Vec<u8>>> }
impl Doc {
    pub fn open(bytes: Vec<u8>) -> Option<Doc> {
        if !is_cfb(&bytes) { return None }
        cfb::CompoundFile::open(Cursor::new(bytes)).ok().map(|cf| Doc { cf })
    }
    pub fn read(path: &str) -> Option<Doc> { std::fs::read(path).ok().and_then(Doc::open) }
    /// A stream's bytes; None when the file has no such stream.
    pub fn stream(&mut self, path: &str) -> Option<Vec<u8>> {
        let p = format!("/{path}");
        if !self.cf.is_stream(&p) { return None }
        let mut s = self.cf.open_stream(&p).ok()?;
        let mut v = Vec::new();
        s.read_to_end(&mut v).ok()?;
        Some(v)
    }
    /// Every stream's path, storages walked (for diagnostics and tests).
    pub fn streams(&self) -> Vec<String> {
        self.cf.walk().filter(|e| e.is_stream()).map(|e| write::entry_path(e.path())).collect()
    }
}

/// The bytes a `cp1252` string was read from (it maps every byte to a character of its own)
fn cp1252_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| match c as u32 { u @ (0..=0x7F | 0xA0..=0xFF | 0x81 | 0x8D | 0x8F | 0x90 | 0x9D) => u as u8, _ => cp_hi(c) }).collect()
}
fn cp_hi(c: char) -> u8 {
    const HI: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";
    HI.chars().position(|h| h == c).map_or(b'?', |i| 0x80 + i as u8)
}
/// Characters Chinese text in a GBK document has: CJK ideographs, punctuation and full-width forms, kana, bopomofo, and the
/// Greek, Cyrillic, pinyin, numbered, box-drawing and other symbols of GB 2312's first rows
fn gbk_char(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x3000..=0x303F | 0xFF00..=0xFFEF | 0x3041..=0x30FF | 0x3105..=0x3129
        | 0x0391..=0x03C9 | 0x0401..=0x0451 | 0x2010..=0x203B | 0x2100..=0x2199 | 0x2200..=0x2312 | 0x2460..=0x24FF | 0x2500..=0x2642
        | 0xA4 | 0xA7 | 0xA8 | 0xB0 | 0xB1 | 0xB7 | 0xD7 | 0xE0..=0xFC | 0x101..=0x1DC | 0x251 | 0x261 | 0x2C7..=0x2D9 | 0xE000..=0xE765)
}
/// `b` as GBK when it reads as Chinese: every byte above ASCII starts a two-byte character whose second byte is above ASCII
/// too (so Western "10µF", "25°C", "±5%", "Résistance" never do), it decodes without error, and to characters Chinese text uses.
pub fn gbk(b: &[u8]) -> Option<String> {
    let mut i = 0;
    while i < b.len() {
        if b[i] < 0x80 { i += 1; continue }
        if !(0x81..=0xFE).contains(&b[i]) || !b.get(i + 1).is_some_and(|t| (0x80..=0xFE).contains(t)) { return None }
        i += 2;
    }
    let s = encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(b)?;
    s.chars().all(|c| c.is_ascii() || gbk_char(c)).then(|| s.into_owned())
}
/// 8-bit text in a document's code page
pub fn text8(b: &[u8], cp: Cp) -> String {
    if cp == Cp::Gbk && !b.is_ascii() { encoding_rs::GBK.decode_without_bom_handling(b).0.into_owned() } else { cp1252(b) }
}
/// Whether `b` (read as GBK, `gbk` said so) has one of GB 2312's 3,755 common hanzi (its level 1: first byte B0..D7, second A1..FE)
fn common_hanzi(b: &[u8]) -> bool {
    let mut i = 0;
    while i < b.len() {
        if b[i] < 0x80 { i += 1; continue }
        if (0xB0..=0xD7).contains(&b[i]) && b.get(i + 1).is_some_and(|t| (0xA1..=0xFE).contains(t)) { return true }
        i += 2;
    }
    false
}
/// The code page of a document's records: what their `%UTF8%` twins say, and with none, GBK when every 8-bit value with bytes
/// above ASCII reads as Chinese (`gbk`) and one at least has a common hanzi. A Western document's "µF", "°C" or "é" never reads
/// as Chinese, and its accented pairs ("Größe": F6 DF) are never common hanzi. A GBK character whose second byte is ASCII (the
/// extension's 镕, E9 46) keeps a document without twins Western: allowing those would let "Über" read as Chinese.
pub fn code_page<'a>(rs: impl IntoIterator<Item = &'a Props>) -> Cp {
    let (mut vote, mut common, mut all) = (0, false, true);
    for r in rs {
        vote += r.1.vote;
        for k in &r.1.keys { if let Some(v) = r.0.get(k) { let b = cp1252_bytes(v); all = all && gbk(&b).is_some(); common = common || common_hanzi(&b) } }
    }
    if vote > 0 || vote == 0 && common && all { Cp::Gbk } else { Cp::Western }
}
/// The records' 8-bit values (those without a `%UTF8%` twin) in the code page `cp`, once: the records forget which they were
pub fn recode(rs: &mut [Props], cp: Cp) {
    for r in rs {
        if cp != Cp::Western { for k in &r.1.keys { if let Some(v) = r.0.get_mut(k) { *v = text8(&cp1252_bytes(v), cp) } } }
        r.1.keys.clear();
    }
}
/// A document's records with their 8-bit values in its code page (`code_page`), and that code page
pub fn decode(rs: &mut [Props]) -> Cp { let cp = code_page(rs.iter()); recode(rs, cp); cp }

/// Windows-1252 text as a String (Altium's 8-bit strings; a `%UTF8%KEY` property carries the UTF-8 form when it differs).
pub fn cp1252(b: &[u8]) -> String {
    const HI: [char; 32] = ['€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ'];
    b.iter().map(|&c| if (0x80..0xA0).contains(&c) { HI[(c - 0x80) as usize] } else { c as char }).collect()
}

/// The code page of a document's 8-bit strings: Altium writes them in Windows' ANSI code page, Windows-1252 on a Western
/// Windows and GBK (936) on a Chinese one, and adds a `%UTF8%KEY` only for some properties (issue #1380).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cp { #[default] Western, Gbk }
/// What one record's 8-bit values say about their code page: the keys whose value has bytes above ASCII and no `%UTF8%` twin
/// (read as Windows-1252 for now, see `recode`), and +1 for each `%UTF8%` twin whose 8-bit value is its GBK form, -1 for each
/// that is its Windows-1252 form.
#[derive(Clone, Debug, Default)]
pub struct Ansi { keys: Vec<String>, vote: i32 }

/// One record's properties: keys upper-cased; a `%UTF8%KEY` value replaces KEY's 8-bit one. 8-bit values read as Windows-1252
/// until the document's code page is known (`decode`).
#[derive(Clone, Debug, Default)]
pub struct Props(pub HashMap<String, String>, pub Ansi);
impl Props {
    /// `|KEY=VALUE|KEY=VALUE...` (a trailing NUL and empty fields are ignored)
    pub fn parse(b: &[u8]) -> Props {
        let b = match b.iter().position(|&c| c == 0) { Some(i) => &b[..i], None => b };
        let mut m = HashMap::new();
        let mut utf8 = Vec::new();
        let mut eight: Vec<(String, &[u8])> = Vec::new();
        for field in b.split(|&c| c == b'|') {
            let Some(eq) = field.iter().position(|&c| c == b'=') else { continue };
            let (k, v) = (&field[..eq], &field[eq + 1..]);
            let key = cp1252(k).trim().to_ascii_uppercase();
            if key.is_empty() { continue }
            if let Some(rest) = key.strip_prefix("%UTF8%") {
                utf8.push((rest.to_string(), String::from_utf8_lossy(v).into_owned()));
            } else {
                // a key given again: its last value is the one kept, and only that one counts
                eight.retain(|(k, _)| *k != key);
                if !v.is_ascii() { eight.push((key.clone(), v)) }
                m.insert(key, cp1252(v));
            }
        }
        let mut vote = 0;
        for (k, v) in utf8 {
            if let Some(i) = eight.iter().position(|(e, _)| *e == k) {
                let b = eight.remove(i).1;
                if encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(b).is_some_and(|g| g == v) { vote += 1 } else if cp1252(b) == v { vote -= 1 }
            }
            m.insert(k, v);
        }
        Props(m, Ansi { keys: eight.into_iter().map(|(k, _)| k).collect(), vote })
    }
    pub fn get(&self, k: &str) -> &str { self.0.get(k).map(|s| s.as_str()).unwrap_or("") }
    pub fn has(&self, k: &str) -> bool { self.0.contains_key(k) }
    pub fn int(&self, k: &str) -> i64 { self.get(k).trim().parse().unwrap_or(0) }
    pub fn num(&self, k: &str) -> f64 { parse_num(self.get(k)) }
    pub fn bool(&self, k: &str) -> bool { matches!(self.get(k).trim(), "T" | "TRUE" | "True" | "true" | "1") }
}

/// Altium's numbers: "12.5", "12.5mil", "0.3mm" (mm turned into mils), "1e+002". Unknown text is 0.
pub fn parse_num(s: &str) -> f64 {
    let s = s.trim();
    let (n, scale) = if let Some(v) = s.strip_suffix("mil") { (v, 1.0) } else if let Some(v) = s.strip_suffix("mm") { (v, 1.0 / 0.0254) } else { (s, 1.0) };
    n.trim().parse::<f64>().map(|v| v * scale).unwrap_or(0.0)
}

/// A schematic stream (`FileHeader`, `Additional`) as records: each is a little-endian u32 whose low 24 bits are the
/// payload's length and whose high byte is its type (0 text properties, 1 binary).
pub enum SchRec { Text(Props), Bin(Vec<u8>) }
pub fn sch_records(b: &[u8]) -> Vec<SchRec> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= b.len() {
        let h = u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let (len, ty) = ((h & 0x00FF_FFFF) as usize, h >> 24);
        i += 4;
        if i + len > b.len() { break }
        let body = &b[i..i + len];
        out.push(if ty == 0 { SchRec::Text(Props::parse(body)) } else { SchRec::Bin(body.to_vec()) });
        i += len;
    }
    out
}

/// A board text stream (`Board6/Data`, `Nets6/Data`, `Components6/Data`, ...): each record is a little-endian u32
/// length then that many bytes of `|KEY=VALUE|` text.
pub fn pcb_text_records(b: &[u8]) -> Vec<Props> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= b.len() {
        let len = u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
        i += 4;
        if i + len > b.len() { break }
        out.push(Props::parse(&b[i..i + len]));
        i += len;
    }
    out
}

/// A little-endian cursor over a binary record; reads past the end give zeros (a short record is drawn, not fatal).
pub struct Bin<'a> { pub b: &'a [u8], pub i: usize }
impl<'a> Bin<'a> {
    pub fn new(b: &'a [u8]) -> Bin<'a> { Bin { b, i: 0 } }
    pub fn left(&self) -> usize { self.b.len().saturating_sub(self.i) }
    pub fn skip(&mut self, n: usize) { self.i += n }
    pub fn bytes(&mut self, n: usize) -> &'a [u8] {
        let s = self.i.min(self.b.len());
        let e = (self.i + n).min(self.b.len());
        self.i += n;
        &self.b[s..e]
    }
    fn arr<const N: usize>(&mut self) -> [u8; N] { let mut a = [0u8; N]; let s = self.bytes(N); a[..s.len()].copy_from_slice(s); a }
    pub fn u8(&mut self) -> u8 { self.arr::<1>()[0] }
    pub fn u16(&mut self) -> u16 { u16::from_le_bytes(self.arr()) }
    pub fn u32(&mut self) -> u32 { u32::from_le_bytes(self.arr()) }
    pub fn i32(&mut self) -> i32 { i32::from_le_bytes(self.arr()) }
    pub fn f64(&mut self) -> f64 { f64::from_le_bytes(self.arr()) }
    /// a sub-record: u32 length then its bytes
    pub fn sub(&mut self) -> &'a [u8] { let n = self.u32() as usize; self.bytes(n) }
}

/// Test aid: items as an SVG (layer colours from plotgen::look; dark ground) to eyeball a reader against Altium.
/// `rsvg-convert -w 2000 x.svg > x.png` turns it into a picture.
#[cfg(test)]
pub fn debug_svg(items: &[crate::files::kicad::board::Item], kind: u32, path: &str) {
    use crate::files::kicad::board::{Prim, Pt};
    use std::fmt::Write;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut grow = |p: &Pt| { x0 = x0.min(p.x); y0 = y0.min(p.y); x1 = x1.max(p.x); y1 = y1.max(p.y); };
    for it in items {
        match &it.prim {
            Prim::Seg { a, b, .. } => { grow(a); grow(b) }
            Prim::Line { ps, .. } | Prim::Poly { ps, .. } | Prim::Tint { ps, .. } => ps.iter().for_each(&mut grow),
            Prim::Circ { c, r, .. } => { grow(&Pt { x: c.x - r, y: c.y - r }); grow(&Pt { x: c.x + r, y: c.y + r }) }
        }
    }
    if x0 > x1 { (x0, y0, x1, y1) = (0.0, 0.0, 1.0, 1.0) }
    let m = ((x1 - x0).max(y1 - y0) * 0.02).max(0.5);
    let mut o = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='{} {} {} {}'><rect x='{}' y='{}' width='{}' height='{}' fill='#1a1d22'/>",
        x0 - m, y0 - m, x1 - x0 + 2.0 * m, y1 - y0 + 2.0 * m, x0 - m, y0 - m, x1 - x0 + 2.0 * m, y1 - y0 + 2.0 * m);
    let mut sorted: Vec<&crate::files::kicad::board::Item> = items.iter().collect();
    sorted.sort_by_key(|i| i.layer);
    for it in sorted {
        let (c, a) = crate::files::kicad::plotgen::look(kind, it.layer);
        let col = format!("#{:06x}", c & 0xFFFFFF);
        let op = a as f32 / 255.0;
        let pts = |ps: &[Pt]| ps.iter().map(|p| format!("{},{}", p.x, p.y)).collect::<Vec<_>>().join(" ");
        match &it.prim {
            Prim::Seg { a, b, w } => { let _ = write!(o, "<line x1='{}' y1='{}' x2='{}' y2='{}' stroke='{col}' stroke-opacity='{op}' stroke-width='{}' stroke-linecap='round'/>", a.x, a.y, b.x, b.y, w.max(0.02)); }
            Prim::Line { ps, w } => { let _ = write!(o, "<polyline points='{}' fill='none' stroke='{col}' stroke-opacity='{op}' stroke-width='{}' stroke-linecap='round' stroke-linejoin='round'/>", pts(ps), w.max(0.02)); }
            Prim::Circ { c: ce, r, w, fill } => { if *fill { let _ = write!(o, "<circle cx='{}' cy='{}' r='{}' fill='{col}' fill-opacity='{op}'/>", ce.x, ce.y, r + w / 2.0); } else { let _ = write!(o, "<circle cx='{}' cy='{}' r='{}' fill='none' stroke='{col}' stroke-opacity='{op}' stroke-width='{}'/>", ce.x, ce.y, r, w.max(0.02)); } }
            Prim::Poly { ps, w, fill } => { if *fill { let _ = write!(o, "<polygon points='{}' fill='{col}' fill-opacity='{op}' stroke='{col}' stroke-opacity='{op}' stroke-width='{}'/>", pts(ps), w); } else { let _ = write!(o, "<polygon points='{}' fill='none' stroke='{col}' stroke-opacity='{op}' stroke-width='{}'/>", pts(ps), w.max(0.02)); } }
            Prim::Tint { ps, color, alpha } => { let _ = write!(o, "<polygon points='{}' fill='#{:06x}' fill-opacity='{}'/>", pts(ps), color & 0xFFFFFF, *alpha as f32 / 255.0); }
        }
    }
    o.push_str("</svg>");
    let _ = std::fs::write(path, o);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn code_pages() {
        let g = |s: &str| encoding_rs::GBK.encode(s).0.into_owned();
        let rec = |k: &str, v: &[u8]| { let mut b = format!("|RECORD=1|{k}=").into_bytes(); b.extend_from_slice(v); Props::parse(&b) };
        // GBK without %UTF8% twins: decided from the strings themselves
        let mut rs = vec![rec("TEXT", &g("贴片电阻")), rec("COMMENT", &g("0402 47KΩ (4702) 1%")), rec("LIB", &g("光耦.PcbLib")), rec("NAME", b"R1")];
        assert_eq!(rs[0].get("TEXT"), "\u{cc}\u{f9}\u{c6}\u{ac}\u{b5}\u{e7}\u{d7}\u{e8}", "Windows-1252 until the document is decided");
        assert_eq!(decode(&mut rs), Cp::Gbk);
        assert_eq!((rs[0].get("TEXT"), rs[1].get("COMMENT"), rs[2].get("LIB"), rs[3].get("NAME")), ("贴片电阻", "0402 47KΩ (4702) 1%", "光耦.PcbLib", "R1"));
        // Western strings never read as GBK: a lone high byte, or one followed by ASCII
        for w in [&b"10\xb5F"[..], b"25\xb0C", b"\xb15%", b"R\xe9sistance", b"\x80 5"] {
            assert_eq!(gbk(w), None, "{w:?}");
            let mut rs = vec![rec("TEXT", w), rec("COMMENT", &g("贴片电阻"))];
            assert_eq!(decode(&mut rs), Cp::Western, "{w:?}: one Western string keeps the document Western");
            assert_eq!(rs[0].get("TEXT"), cp1252(w));
        }
        // %UTF8% twins decide it: their 8-bit form is the GBK one, so a string that alone would not read as GBK still does
        let mut b = b"|RECORD=4|TEXT=".to_vec(); b.extend(g("中文")); b.extend_from_slice("|%UTF8%TEXT=中文".as_bytes());
        let mut rs = vec![Props::parse(&b), rec("NAME", &g("Ω"))];
        assert_eq!(decode(&mut rs), Cp::Gbk);
        assert_eq!((rs[0].get("TEXT"), rs[1].get("NAME")), ("中文", "Ω"));
        // ... and a Western twin keeps a document Western, whatever its other strings look like
        let mut rs = vec![Props::parse(b"|TEXT=R\xe9s|%UTF8%TEXT=R\xc3\xa9s"), rec("NAME", &g("贴片"))];
        assert_eq!(decode(&mut rs), Cp::Western);
        assert_eq!(rs[0].get("TEXT"), "Rés");
        // accented lowercase pairs read as GBK characters, but never common hanzi: a Western document (two capitals, "ÄÖ", would)
        let mut rs = vec![rec("TEXT", b"Gr\xf6\xdfe"), rec("NAME", b"\xe4\xf6")];
        assert_eq!(decode(&mut rs), Cp::Western);
        assert_eq!(rs[0].get("TEXT"), "Größe");
        // recoding twice changes nothing; a key given again counts by its last value
        let mut rs = vec![rec("TEXT", &g("电阻"))];
        assert_eq!(decode(&mut rs), Cp::Gbk);
        recode(&mut rs, Cp::Gbk);
        assert_eq!(rs[0].get("TEXT"), "电阻");
        let mut b = b"|TEXT=".to_vec(); b.extend(g("电阻")); b.extend_from_slice(b"|TEXT=R1|NAME=x");
        let mut rs = vec![Props::parse(&b), rec("NOTE", b"Gr\xf6\xdfe")];
        assert_eq!(decode(&mut rs), Cp::Western);
        assert_eq!(rs[0].get("TEXT"), "R1");
        // the bytes come back from the Windows-1252 reading exactly
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(cp1252_bytes(&cp1252(&all)), all);
        assert_eq!(text8(&g("电阻"), Cp::Gbk), "电阻");
        assert_eq!(text8(b"\xb5", Cp::Western), "µ");
    }
    #[test] fn sch_and_pcb_framing() {
        let mut s = Vec::new();
        for (ty, body) in [(0u32, &b"|RECORD=31|\0"[..]), (1, &[1, 2, 3][..])] {
            s.extend_from_slice(&((body.len() as u32) | (ty << 24)).to_le_bytes()); s.extend_from_slice(body);
        }
        let r = sch_records(&s);
        assert!(matches!(&r[0], SchRec::Text(p) if p.get("RECORD") == "31"));
        assert!(matches!(&r[1], SchRec::Bin(b) if b == &[1, 2, 3]));
        let mut p = Vec::new();
        p.extend_from_slice(&7u32.to_le_bytes()); p.extend_from_slice(b"|NAME=A");
        assert_eq!(pcb_text_records(&p)[0].get("NAME"), "A");
    }
}
