//! Rich file inspectors for GPUI's right-side Files viewer:
//! - CSV / TSV table grid (RFC 4180 quoted fields)
//! - JSON collapsible tree inspector
//! - Archive contents inspector (`.zip`, `.tar`, `.tar.gz`, `.tgz`) using pure parsers + `flate2`
//! - Hex / ASCII binary inspector fallback for unknown binary files

use super::super::viewer;
use crate::{i18n::trs, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;

pub const HEX_PREVIEW_LIMIT: usize = 16 << 10; // 16 KiB = 1,024 hex rows
const ARCHIVE_FETCH_LIMIT: usize = 16 << 20; // 16 MiB download cap
const TAR_GUNZIP_LIMIT: u64 = 32 << 20; // 32 MiB gunzip cap (zip-bomb guard)
const MAX_TABLE_ROWS: usize = 400;
const MAX_TABLE_COLS: usize = 32;
const MAX_ARCHIVE_ENTRIES: usize = 1000;

pub fn is_csv(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".csv") || l.ends_with(".tsv")
}

pub fn is_tsv(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".tsv")
}

pub fn is_json(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".json") || l.ends_with(".fab.json")
}

pub fn is_archive(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".zip") || l.ends_with(".tar") || l.ends_with(".tar.gz") || l.ends_with(".tgz")
}

pub fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", n as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

// ============================================================================
// 1. CSV / TSV Table Parser
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total_rows: usize,
    pub truncated: bool,
}

fn parse_delimited_row(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' && cur.is_empty() {
            in_quotes = true;
        } else if ch == sep {
            out.push(std::mem::take(&mut cur));
            if out.len() >= MAX_TABLE_COLS {
                break;
            }
        } else {
            cur.push(ch);
        }
    }
    if out.len() < MAX_TABLE_COLS {
        out.push(cur);
    }
    out
}

pub fn parse_table(text: &str, tsv: bool) -> Table {
    let sep = if tsv { '\t' } else { ',' };
    let mut iter = text.lines().filter(|l| !l.trim().is_empty());
    let headers = match iter.next() {
        Some(h) => parse_delimited_row(h, sep),
        None => Vec::new(),
    };
    let mut rows = Vec::new();
    let mut total_rows = 0usize;
    let mut truncated = false;
    for line in iter {
        total_rows += 1;
        if rows.len() < MAX_TABLE_ROWS {
            rows.push(parse_delimited_row(line, sep));
        } else {
            truncated = true;
        }
    }
    Table { headers, rows, total_rows, truncated }
}

// ============================================================================
// 2. JSON Collapsible Tree
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub enum JsonKind {
    Object(usize),
    Array(usize),
    Str,
    Num,
    Bool,
    Null,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JsonRow {
    pub path: String,
    pub depth: usize,
    pub key: String,
    pub kind: JsonKind,
    pub value: String,
    pub collapsed: bool,
}

fn push_json(
    v: &Value,
    path: String,
    depth: usize,
    key: String,
    collapsed_set: &HashSet<String>,
    out: &mut Vec<JsonRow>,
) {
    if out.len() >= 1500 {
        return;
    }
    match v {
        Value::Object(map) => {
            let is_collapsed = collapsed_set.contains(&path);
            out.push(JsonRow {
                path: path.clone(),
                depth,
                key,
                kind: JsonKind::Object(map.len()),
                value: format!("{{{} keys}}", map.len()), // i18n-ok: JSON structural summary
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                for (k, child) in map {
                    let next_path = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    push_json(child, next_path, depth + 1, k.clone(), collapsed_set, out);
                }
            }
        }
        Value::Array(arr) => {
            let is_collapsed = collapsed_set.contains(&path);
            out.push(JsonRow {
                path: path.clone(),
                depth,
                key,
                kind: JsonKind::Array(arr.len()),
                value: format!("[{} items]", arr.len()), // i18n-ok: JSON structural summary
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                for (i, child) in arr.iter().enumerate() {
                    let next_path = if path.is_empty() { format!("[{i}]") } else { format!("{path}[{i}]") };
                    push_json(child, next_path, depth + 1, format!("[{i}]"), collapsed_set, out);
                }
            }
        }
        Value::String(s) => {
            let preview = if s.chars().count() > 120 {
                format!("\"{}…\"", s.chars().take(120).collect::<String>())
            } else {
                format!("\"{s}\"")
            };
            out.push(JsonRow { path, depth, key, kind: JsonKind::Str, value: preview, collapsed: false });
        }
        Value::Number(n) => {
            out.push(JsonRow { path, depth, key, kind: JsonKind::Num, value: n.to_string(), collapsed: false });
        }
        Value::Bool(b) => {
            out.push(JsonRow { path, depth, key, kind: JsonKind::Bool, value: b.to_string(), collapsed: false });
        }
        Value::Null => {
            out.push(JsonRow { path, depth, key, kind: JsonKind::Null, value: "null".into(), collapsed: false });
        }
    }
}

pub fn parse_json_tree(text: &str, collapsed: &HashSet<String>) -> Result<Vec<JsonRow>, String> {
    let val: Value = serde_json::from_str(text).map_err(|e| format!("Invalid JSON: {e}"))?; // i18n-ok: parser error
    let mut rows = Vec::new();
    push_json(&val, "root".into(), 0, "root".into(), collapsed, &mut rows);
    Ok(rows)
}

// ============================================================================
// 3. Archive Inspector (.zip, .tar, .tar.gz, .tgz)
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct ArchiveEntry {
    pub path: String,
    pub size: u64,
    pub compressed: Option<u64>,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArchiveSummary {
    pub format: String,
    pub entries: Vec<ArchiveEntry>,
    pub total_uncompressed: u64,
    pub file_count: usize,
    pub dir_count: usize,
    pub truncated: bool,
}

fn le16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(o)?, *b.get(o + 1)?]))
}
fn le32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*b.get(o)?, *b.get(o + 1)?, *b.get(o + 2)?, *b.get(o + 3)?]))
}

pub fn parse_zip(bytes: &[u8]) -> Result<ArchiveSummary, String> {
    if bytes.len() < 22 {
        return Err("Archive is too small to be a ZIP file".into()); // i18n-ok: parser error
    }
    // Locate End of Central Directory record (PK\x05\x06) within the last 65,557 bytes.
    let search_start = bytes.len().saturating_sub(65_557);
    let mut eocd = None;
    for i in (search_start..=bytes.len() - 22).rev() {
        if &bytes[i..i + 4] == b"PK\x05\x06" { // i18n-ok: ZIP EOCD signature
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.ok_or_else(|| "Not a valid ZIP archive (missing central directory)".to_string())?; // i18n-ok: parser error
    let cd_size = le32(bytes, eocd + 12).ok_or("Truncated ZIP header")? as usize; // i18n-ok: parser error
    let cd_off = le32(bytes, eocd + 16).ok_or("Truncated ZIP header")? as usize; // i18n-ok: parser error
    if cd_off.checked_add(cd_size).map_or(true, |end| end > bytes.len()) {
        return Err("ZIP central directory out of bounds".into()); // i18n-ok: parser error
    }

    let mut entries = Vec::new();
    let mut total_uncompressed = 0u64;
    let mut file_count = 0usize;
    let mut dir_count = 0usize;
    let mut truncated = false;
    let mut pos = cd_off;
    let cd_end = cd_off + cd_size;

    while pos + 46 <= cd_end {
        if &bytes[pos..pos + 4] != b"PK\x01\x02" { // i18n-ok: ZIP central directory signature
            break;
        }
        let comp = le32(bytes, pos + 20).unwrap_or(0) as u64;
        let uncomp = le32(bytes, pos + 24).unwrap_or(0) as u64;
        let name_len = le16(bytes, pos + 28).unwrap_or(0) as usize;
        let extra_len = le16(bytes, pos + 30).unwrap_or(0) as usize;
        let comment_len = le16(bytes, pos + 32).unwrap_or(0) as usize;
        let name_start = pos + 46;
        let next = name_start + name_len + extra_len + comment_len;
        if next > cd_end {
            break;
        }
        let path = String::from_utf8_lossy(&bytes[name_start..name_start + name_len]).into_owned();
        let is_dir = path.ends_with('/');
        if is_dir {
            dir_count += 1;
        } else {
            file_count += 1;
            total_uncompressed = total_uncompressed.saturating_add(uncomp);
        }
        if entries.len() < MAX_ARCHIVE_ENTRIES {
            entries.push(ArchiveEntry { path, size: uncomp, compressed: Some(comp), is_dir });
        } else {
            truncated = true;
        }
        pos = next;
    }

    Ok(ArchiveSummary {
        format: "ZIP".into(), // i18n-ok: format code
        entries,
        total_uncompressed,
        file_count,
        dir_count,
        truncated,
    })
}

fn parse_tar_octal(field: &[u8]) -> u64 {
    let s = std::str::from_utf8(field).unwrap_or("").trim_matches(['\0', ' ']);
    u64::from_str_radix(s, 8).unwrap_or(0)
}

fn cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

pub fn parse_tar(bytes: &[u8], format: &str) -> Result<ArchiveSummary, String> {
    let mut entries = Vec::new();
    let mut total_uncompressed = 0u64;
    let mut file_count = 0usize;
    let mut dir_count = 0usize;
    let mut truncated = false;
    let mut pos = 0usize;

    while pos + 512 <= bytes.len() {
        let hdr = &bytes[pos..pos + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let name = cstr(&hdr[0..100]);
        let size = parse_tar_octal(&hdr[124..136]);
        let typeflag = hdr[156];
        let prefix = if &hdr[257..262] == b"ustar" { cstr(&hdr[345..500]) } else { String::new() };
        let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let is_dir = typeflag == b'5' || path.ends_with('/');
        if !path.is_empty() && typeflag != b'x' && typeflag != b'g' {
            if is_dir {
                dir_count += 1;
            } else {
                file_count += 1;
                total_uncompressed = total_uncompressed.saturating_add(size);
            }
            if entries.len() < MAX_ARCHIVE_ENTRIES {
                entries.push(ArchiveEntry { path, size, compressed: None, is_dir });
            } else {
                truncated = true;
            }
        }
        let blocks = (size as usize).div_ceil(512);
        pos = pos.saturating_add(512 + blocks.saturating_mul(512));
    }

    Ok(ArchiveSummary {
        format: format.into(),
        entries,
        total_uncompressed,
        file_count,
        dir_count,
        truncated,
    })
}

pub fn parse_archive(name: &str, bytes: &[u8]) -> Result<ArchiveSummary, String> {
    let l = name.to_ascii_lowercase();
    if l.ends_with(".zip") {
        parse_zip(bytes)
    } else if l.ends_with(".tar.gz") || l.ends_with(".tgz") {
        let mut dec = flate2::read::GzDecoder::new(bytes).take(TAR_GUNZIP_LIMIT);
        let mut out = Vec::new();
        dec.read_to_end(&mut out).map_err(|e| format!("Failed to decompress gzip archive: {e}"))?; // i18n-ok: parser error
        parse_tar(&out, "TAR.GZ") // i18n-ok: format code
    } else if l.ends_with(".tar") {
        parse_tar(bytes, "TAR") // i18n-ok: format code
    } else {
        Err("Unsupported archive format".into()) // i18n-ok: parser error
    }
}

// ============================================================================
// 4. Hex / ASCII Inspector
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct HexRow {
    pub offset: u32,
    pub hex: String,
    pub ascii: String,
}

pub fn hex_rows(bytes: &[u8], limit: usize) -> Vec<HexRow> {
    let slice = &bytes[..bytes.len().min(limit)];
    let mut rows = Vec::with_capacity(slice.len().div_ceil(16));
    for (idx, chunk) in slice.chunks(16).enumerate() {
        let mut hex = String::with_capacity(50);
        let mut ascii = String::with_capacity(16);
        for (i, &b) in chunk.iter().enumerate() {
            if i == 8 {
                hex.push(' ');
            }
            if i > 0 {
                hex.push(' ');
            }
            hex.push_str(&format!("{b:02x}"));
            ascii.push(if (0x20..=0x7e).contains(&b) { b as char } else { '.' });
        }
        rows.push(HexRow { offset: (idx * 16) as u32, hex, ascii });
    }
    rows
}

// ============================================================================
// 5. GPUI State & Renderers
// ============================================================================

#[derive(Clone, Debug)]
pub enum BinaryKind {
    Loading,
    Archive(ArchiveSummary),
    Hex { shown: usize, total: Option<u64>, rows: Vec<HexRow> },
    Error(String),
}

#[derive(Clone, Debug)]
pub struct BinaryDoc {
    pub rel: String,
    pub name: String,
    pub kind: BinaryKind,
}

pub struct InspectState {
    pub binary: Option<BinaryDoc>,
    /// True = structured view (Table for CSV/TSV, Tree for JSON); False = raw code editor.
    pub structured: bool,
    pub collapsed: HashSet<String>,
    pub scroll: ScrollHandle,
}

impl Default for InspectState {
    fn default() -> Self {
        Self {
            binary: None,
            structured: true,
            collapsed: HashSet::new(),
            scroll: ScrollHandle::new(),
        }
    }
}

pub fn close_binary(this: &mut Backplane, cx: &mut Context<Backplane>) {
    this.screens.files.inspect.binary = None;
    cx.notify();
}

pub fn open_binary(
    this: &mut Backplane,
    rel: &str,
    name: &str,
    down_url: &str,
    cx: &mut Context<Backplane>,
) {
    let Some(target) = this.screens.attacher.target.clone() else { return };
    if down_url.is_empty() {
        return;
    }
    let rel_s = rel.to_string();
    let name_s = name.to_string();
    let want_archive = is_archive(name);
    this.screens.files.inspect.binary = Some(BinaryDoc {
        rel: rel_s.clone(),
        name: name_s.clone(),
        kind: BinaryKind::Loading,
    });
    cx.notify();

    let url = format!("{}{down_url}", target.base());
    let token = target.token.clone();
    cx.spawn(async move |weak, cx| {
        let res = cx.background_executor().spawn(async move {
            let mut req = ureq::get(&url).timeout(std::time::Duration::from_secs(15));
            if !token.is_empty() {
                req = req.set("Authorization", &format!("Bearer {token}")); // i18n-ok: HTTP auth header
            }
            if !want_archive {
                req = req.set("Range", &format!("bytes=0-{}", HEX_PREVIEW_LIMIT - 1));
            }
            let resp = req.call().map_err(|e| format!("Could not read file: {e}"))?; // i18n-ok: network error
            let total = resp
                .header("content-range")
                .and_then(|h| h.rsplit('/').next())
                .and_then(|n| n.parse::<u64>().ok())
                .or_else(|| resp.header("content-length").and_then(|n| n.parse::<u64>().ok()));
            let cap = if want_archive { ARCHIVE_FETCH_LIMIT } else { HEX_PREVIEW_LIMIT };
            let mut buf = Vec::new();
            resp.into_reader()
                .take(cap as u64)
                .read_to_end(&mut buf)
                .map_err(|e| format!("Read failed: {e}"))?; // i18n-ok: io error
            if want_archive {
                match parse_archive(&name_s, &buf) {
                    Ok(summary) => Ok(BinaryKind::Archive(summary)),
                    Err(_) => Ok(BinaryKind::Hex {
                        shown: buf.len().min(HEX_PREVIEW_LIMIT),
                        total,
                        rows: hex_rows(&buf, HEX_PREVIEW_LIMIT),
                    }),
                }
            } else {
                Ok(BinaryKind::Hex {
                    shown: buf.len(),
                    total,
                    rows: hex_rows(&buf, HEX_PREVIEW_LIMIT),
                })
            }
        }).await;

        let _ = weak.update(cx, |this, cx| {
            let Some(doc) = this.screens.files.inspect.binary.as_mut() else { return };
            if doc.rel != rel_s {
                return;
            }
            doc.kind = match res {
                Ok(k) => k,
                Err(e) => BinaryKind::Error(e),
            };
            cx.notify();
        });
    })
    .detach();
}

/// Full-pane renderer for binary (Hex/ASCII) and archive (`.zip`/`.tar`/`.tar.gz`) files.
pub fn binary_page(
    cx: &mut Context<Backplane>,
    light: bool,
    doc: &BinaryDoc,
    scroll: &ScrollHandle,
    actions: AnyElement,
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let badge = match &doc.kind {
        BinaryKind::Archive(a) => format!("{} · {} · {}", a.format, a.file_count, fmt_bytes(a.total_uncompressed)), // i18n-ok: technical summary
        BinaryKind::Hex { shown, total, .. } => match total {
            Some(t) if *t > *shown as u64 => format!("HEX · {} / {}", fmt_bytes(*shown as u64), fmt_bytes(*t)), // i18n-ok: technical summary
            _ => format!("HEX · {}", fmt_bytes(*shown as u64)), // i18n-ok: technical summary
        },
        BinaryKind::Loading => trs("Loading…"),
        BinaryKind::Error(_) => String::new(),
    };

    let bar = viewer::bar_wrap(light)
        .child(
            viewer::tall(div().id("inspect-back"))
                .gap_1()
                .px_2()
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .cursor_pointer()
                .hover(|s| s.bg(c("raise")).text_color(c("text")))
                .child(crate::art::icon("chevron-left", 13., c("dim")))
                .child(trs("Files"))
                .on_click(cx.listener(|this, _, _, cx| close_binary(this, cx))),
        )
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(12.)).child(doc.name.clone()))
        .child(div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("dim")).font_family("monospace").child(badge))
        .child(actions);

    let body: AnyElement = match &doc.kind {
        BinaryKind::Loading => div().p_4().text_color(c("dim")).child(trs("Loading…")).into_any_element(),
        BinaryKind::Error(e) => div().p_4().text_color(c("bad")).child(e.clone()).into_any_element(),
        BinaryKind::Archive(a) => {
            let mut list = div().id("archive-list").size_full().overflow_y_scroll().track_scroll(scroll).p_3().flex().flex_col().gap(px(2.));
            for (idx, entry) in a.entries.iter().enumerate() {
                let row = div()
                    .id(("arc-row", idx))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(3.))
                    .bg(if idx % 2 == 1 { c("raise") } else { c("panel") })
                    .text_size(crate::scale::tpx(12.))
                    .child(crate::art::icon(if entry.is_dir { "folder" } else { "file" }, 12., c("dim")))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font(crate::art::mono_font()).text_color(c("text")).child(entry.path.clone()))
                    .child(div().flex_none().font(crate::art::mono_font()).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(if entry.is_dir { String::new() } else { fmt_bytes(entry.size) }));
                list = list.child(row);
            }
            if a.truncated {
                list = list.child(div().pt_2().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(format!("{} / {}", MAX_ARCHIVE_ENTRIES, a.file_count + a.dir_count))); // i18n-ok: numeric count
            }
            list.into_any_element()
        }
        BinaryKind::Hex { rows, .. } => {
            let mut list = div().id("hex-list").size_full().overflow_scroll().track_scroll(scroll).p_3().flex().flex_col().font(crate::art::mono_font()).text_size(crate::scale::tpx(11.));
            for (idx, r) in rows.iter().enumerate() {
                list = list.child(
                    div()
                        .id(("hex-row", idx))
                        // as wide as its three columns: a narrower pane scrolls sideways to the letters
                        .min_w(crate::scale::tpx(540.) + px(48.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_4()
                        .px_2()
                        .py(px(1.))
                        .bg(if idx % 2 == 1 { c("raise") } else { c("panel") })
                        .child(div().w(crate::scale::tpx(68.)).flex_none().text_color(c("dim")).child(format!("{:08x}", r.offset)))
                        .child(div().w(crate::scale::tpx(360.)).flex_none().text_color(c("text")).whitespace_nowrap().child(r.hex.clone()))
                        .child(div().flex_1().text_color(c("accent")).whitespace_nowrap().child(r.ascii.clone())),
                );
            }
            list.into_any_element()
        }
    };

    div().size_full().flex().flex_col().child(bar).child(div().flex_1().min_h_0().child(body)).into_any_element()
}

/// Structured CSV/TSV table renderer for `preview_page`.
pub fn csv_view(light: bool, text: &str, tsv: bool, scroll: &ScrollHandle) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let tbl = parse_table(text, tsv);
    let mut wrap = div().id("csv-table").size_full().overflow_y_scroll().track_scroll(scroll).p_3().flex().flex_col().gap(px(1.)).font(crate::art::mono_font()).text_size(crate::scale::tpx(11.));
    if !tbl.headers.is_empty() {
        let mut hrow = div().flex().border_b_1().border_color(c("line")).bg(c("raise")).py_1();
        for h in &tbl.headers {
            hrow = hrow.child(div().flex_1().min_w(px(90.)).px_2().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::BOLD).text_color(c("text")).child(h.clone()));
        }
        wrap = wrap.child(hrow);
    }
    for (r_idx, row) in tbl.rows.iter().enumerate() {
        let mut el = div().id(("csv-r", r_idx)).flex().py(px(3.)).bg(if r_idx % 2 == 1 { c("raise") } else { c("panel") });
        for cell in row {
            el = el.child(div().flex_1().min_w(px(90.)).px_2().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("text")).child(cell.clone()));
        }
        wrap = wrap.child(el);
    }
    if tbl.truncated {
        wrap = wrap.child(div().pt_2().text_color(c("dim")).child(format!("{} / {}", MAX_TABLE_ROWS, tbl.total_rows))); // i18n-ok: numeric count
    }
    wrap.into_any_element()
}

/// Interactive collapsible JSON tree renderer for `preview_page`.
pub fn json_view(
    cx: &mut Context<Backplane>,
    light: bool,
    text: &str,
    collapsed: &HashSet<String>,
    scroll: &ScrollHandle,
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let rows = match parse_json_tree(text, collapsed) {
        Ok(r) => r,
        Err(e) => return div().p_3().text_color(c("bad")).child(e).into_any_element(),
    };
    let mut wrap = div().id("json-tree").size_full().overflow_y_scroll().track_scroll(scroll).p_3().flex().flex_col().gap(px(2.)).font(crate::art::mono_font()).text_size(crate::scale::tpx(12.));
    for (idx, row) in rows.into_iter().enumerate() {
        let expandable = matches!(row.kind, JsonKind::Object(_) | JsonKind::Array(_));
        let val_color = match row.kind {
            JsonKind::Str => c("ok"),
            JsonKind::Num => c("accent"),
            JsonKind::Bool => c("warn"),
            JsonKind::Null | JsonKind::Object(_) | JsonKind::Array(_) => c("dim"),
        };
        let p = row.path.clone();
        let mut line = div()
            .id(("json-r", idx))
            .pl(px(row.depth as f32 * 14.))
            .py(px(1.))
            .flex()
            .items_center()
            .gap_1()
            .when(expandable, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    let set = &mut this.screens.files.inspect.collapsed;
                    if !set.remove(&p) {
                        set.insert(p.clone());
                    }
                    cx.notify();
                }))
            });
        let caret = if expandable { if row.collapsed { "▸" } else { "▾" } } else { " " };
        line = line
            .child(div().w(crate::scale::tpx(12.)).text_color(c("dim")).child(caret))
            .child(div().text_color(c("text")).child(format!("{}:", row.key)))
            .child(div().text_color(val_color).child(row.value));
        wrap = wrap.child(line);
    }
    wrap.into_any_element()
}

/// Toggle pill (Preview vs Edit) for structured text files in `preview_page`.
pub fn mode_toggle(cx: &mut Context<Backplane>, light: bool, active: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    viewer::tall(div().id("inspect-mode"))
        .flex_none()
        .px_2()
        .text_size(crate::scale::tpx(11.5))
        .cursor_pointer()
        .border_1()
        .when(active, |d| d.bg(viewer::active_tint_bg(light)).border_color(viewer::active_tint_border(light)).text_color(c("accent")).font_weight(FontWeight::MEDIUM))
        .when(!active, |d| d.border_color(gpui::transparent_black()).text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text"))))
        .child(if active { trs("Preview") } else { trs("Edit") })
        .on_click(cx.listener(|this, _, _, cx| {
            this.screens.files.inspect.structured = !this.screens.files.inspect.structured;
            cx.notify();
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use std::io::Write;

    #[test]
    fn csv_and_tsv_parse_quoted_fields() {
        let t = parse_table("name,desc,qty\n\"R1, main\",\"10k \"\"1%\"\"\",4\nC1,100nF,2\n", false);
        assert_eq!(t.headers, vec!["name", "desc", "qty"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[0], vec!["R1, main", "10k \"1%\"", "4"]);
        assert_eq!(t.rows[1], vec!["C1", "100nF", "2"]);

        let tsv = parse_table("a\tb\n1\t2\n", true);
        assert_eq!(tsv.headers, vec!["a", "b"]);
        assert_eq!(tsv.rows[0], vec!["1", "2"]);
    }

    #[test]
    fn json_tree_collapses_and_expands_branches() {
        let src = r#"{"a": [1, 2], "b": {"c": "hi"}}"#;
        let mut collapsed = HashSet::new();
        let full = parse_json_tree(src, &collapsed).unwrap();
        assert!(full.iter().any(|r| r.key == "c" && r.value == "\"hi\""));

        collapsed.insert("root.b".into());
        let folded = parse_json_tree(src, &collapsed).unwrap();
        assert!(!folded.iter().any(|r| r.key == "c"));
        assert!(folded.iter().any(|r| r.path == "root.b" && r.collapsed));
    }

    #[test]
    fn hex_rows_format_offsets_and_ascii() {
        let data = b"Hello, Backplane!\x00\x01\xff";
        let rows = hex_rows(data, 64);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].offset, 0);
        assert_eq!(rows[0].ascii, "Hello, Backplane");
        assert_eq!(rows[1].offset, 16);
        assert_eq!(rows[1].ascii, "!...");
    }

    #[test]
    fn tar_and_tgz_archives_parse_entries() {
        let mut tar = vec![0u8; 512 * 3];
        let name = b"docs/readme.txt";
        tar[..name.len()].copy_from_slice(name);
        let size_oct = b"00000000005\0";
        tar[124..124 + size_oct.len()].copy_from_slice(size_oct);
        tar[156] = b'0';
        tar[257..262].copy_from_slice(b"ustar");
        tar[512..517].copy_from_slice(b"hello");

        let s = parse_archive("bundle.tar", &tar).unwrap();
        assert_eq!(s.format, "TAR");
        assert_eq!(s.file_count, 1);
        assert_eq!(s.total_uncompressed, 5);
        assert_eq!(s.entries[0].path, "docs/readme.txt");

        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&tar).unwrap();
        let gz = enc.finish().unwrap();
        let s2 = parse_archive("bundle.tgz", &gz).unwrap();
        assert_eq!(s2.format, "TAR.GZ");
        assert_eq!(s2.file_count, 1);
        assert_eq!(s2.entries[0].path, "docs/readme.txt");
    }

    #[test]
    fn zip_archive_parses_central_directory() {
        // Minimal valid stored ZIP with one file "a.txt" ("hi", 2 bytes)
        let name = b"a.txt";
        let data = b"hi";
        let mut z = Vec::new();
        // Local file header (30 + name + data)
        z.extend_from_slice(b"PK\x03\x04");
        z.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&[0, 0, 0, 0]); // crc
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(name);
        z.extend_from_slice(data);
        let cd_off = z.len() as u32;
        // Central directory header (46 + name)
        z.extend_from_slice(b"PK\x01\x02");
        z.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&[0, 0, 0, 0]);
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0; 12]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        let cd_len = (z.len() as u32) - cd_off;
        // EOCD (22 bytes)
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&cd_len.to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());

        let s = parse_archive("test.zip", &z).unwrap();
        assert_eq!(s.format, "ZIP");
        assert_eq!(s.file_count, 1);
        assert_eq!(s.total_uncompressed, 2);
        assert_eq!(s.entries[0].path, "a.txt");
    }
}
