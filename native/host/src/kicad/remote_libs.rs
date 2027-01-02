//! A company's shared part library as a KiCad library on this computer.
//!
//! The Enterprise server holds the parts; `enterprise/libraries.rs` fetches the released ones. This file makes of them what KiCad, the agents'
//! `lib_search` and every picker already read: one `<nick>.kicad_sym` and one `<nick>.pretty`, and the two rows in the person's global library
//! tables. Real files and not KiCad's HTTP library, because they work offline, never make the symbol chooser wait for a server, and put no token
//! in a file KiCad reads.
//!
//! What a part becomes depends only on what the server sent, never on the order parts arrived here or on an earlier sync: two people with the same
//! library place the same `nick:name`, so a schematic one of them drew opens whole at the other's.
//!
//! - A symbol is named by the part's company part number. That is unique in the organization; the name inside the uploaded file (`R`, an MPN) is not.
//! - A footprint keeps its own name. When two parts bring different footprints of one name, the later part number's gets that number added.
//! - A 3D model goes inside its footprint (`kicad-embed://`), so a board carries it to a computer that never saw this library.
//!
//! No network and no account here: parts in, files and table rows out.
use super::libtables::{self, TableKind, TableRow, UpsertMode};
use super::sexpr::{self, Sx};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The libraries the server's own generated references name: what they point to is in the synced library.
const SERVER_NICK: &str = "Backplane_Enterprise";
/// A model above this is left out of its footprint (and said): every board with the part would carry it.
pub const MAX_EMBEDDED_MODEL: usize = 16 * 1024 * 1024;

/// One released part and its files as the server sent them.
#[derive(Clone, Debug, Default)]
pub struct RemotePart {
    pub part_number: String,
    pub mpn: String,
    pub manufacturer: String,
    pub category: String,
    pub value: String,
    pub description: String,
    pub datasheet: String,
    pub lifecycle: String,
    pub version: u64,
    /// The server's footprint reference, used when the part has no footprint file (`Package_SO:SOIC-8`).
    pub footprint_ref: String,
    pub in_bom: bool,
    pub on_board: bool,
    pub attributes: BTreeMap<String, String>,
    pub symbol: Option<String>,
    pub footprint: Option<String>,
    /// File name and bytes.
    pub model: Option<(String, Vec<u8>)>,
}

/// What one part is called in the library, or why it is not in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    /// `nick:name`, "" when the part has no usable symbol.
    pub symbol: String,
    /// `nick:name`, or another library's footprint, or "".
    pub footprint: String,
    pub model: bool,
    /// What the person should know about this part, "" when all of it arrived.
    pub problem: String,
}

#[derive(Clone, Debug, Default)]
pub struct Built {
    pub symbols: String,
    /// Footprint name -> `.kicad_mod` text.
    pub footprints: BTreeMap<String, String>,
    /// One per part, in the order given.
    pub placed: Vec<Placed>,
}

/// The library's nickname for an organization: `acme` -> `acme-parts`. Its own word, so a library the person already calls `acme` stays theirs.
pub fn nickname(org_slug: &str) -> String { format!("{}-parts", plain_name(org_slug)) }

/// A name that is safe as a KiCad item name and as a file name on every system.
pub fn plain_name(raw: &str) -> String {
    let s: String = raw.trim().chars().take(120).map(|c| if c.is_alphanumeric() || "-_.+".contains(c) { c } else { '_' }).collect();
    let s = s.trim_matches('.').to_string();
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if s.is_empty() || reserved { format!("_{s}") } else { s }
}

// ---- s-expressions out ----

fn quoted(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out.push('"');
}
fn print(x: &Sx, out: &mut String) {
    match x {
        Sx::Atom(s) => out.push_str(s),
        Sx::Str(s) => quoted(s, out),
        Sx::List(v) => {
            out.push('(');
            for (i, c) in v.iter().enumerate() {
                if i > 0 { out.push(' ') }
                print(c, out);
            }
            out.push(')');
        }
        Sx::End => {}
    }
}
/// A list with each child on its own line.
fn print_lines(x: &Sx, pad: &str, out: &mut String) {
    let Sx::List(v) = x else { return print(x, out) };
    out.push('(');
    for (i, c) in v.iter().enumerate() {
        match c {
            Sx::List(_) => { out.push('\n'); out.push_str(pad); out.push('\t'); print(c, out) }
            _ => { if i > 0 { out.push(' ') } print(c, out) }
        }
    }
    out.push('\n'); out.push_str(pad); out.push(')');
}
fn atom(s: &str) -> Sx<'static> { Sx::Atom(Cow::Owned(s.to_string())) }
fn text(s: &str) -> Sx<'static> { Sx::Str(Cow::Owned(s.to_string())) }
fn list(v: Vec<Sx<'_>>) -> Sx<'_> { Sx::List(v) }

/// The whole file as one tree, None when it is unfinished or is not a `head`.
fn whole<'a>(src: &'a str, heads: &[&str]) -> Option<Sx<'a>> {
    sexpr::forms(src.as_bytes())?;
    let x = sexpr::parse(src.as_bytes());
    heads.contains(&x.name()).then_some(x)
}

// ---- symbols ----

fn set_property<'a>(sym: &mut Vec<Sx<'a>>, name: &str, value: &str) {
    for c in sym.iter_mut() {
        if c.name() != "property" || c.arg(0) != name { continue }
        if let Sx::List(v) = c { if v.len() > 2 { v[2] = text(value) } else { v.push(text(value)) } }
        return;
    }
    let hidden = || list(vec![atom("effects"), list(vec![atom("font"), list(vec![atom("size"), atom("1.27"), atom("1.27")])]), list(vec![atom("hide"), atom("yes")])]);
    let p = list(vec![atom("property"), text(name), text(value), list(vec![atom("at"), atom("0"), atom("0"), atom("0")]), hidden()]);
    // the properties stand together, before the units
    let at = sym.iter().rposition(|c| c.name() == "property").map(|i| i + 1).or_else(|| sym.iter().position(|c| c.name() == "symbol")).unwrap_or(sym.len());
    sym.insert(at, p);
}
fn set_flag(sym: &mut Vec<Sx<'_>>, name: &str, on: bool) {
    let v = list(vec![atom(name), atom(if on { "yes" } else { "no" })]);
    match sym.iter().position(|c| c.name() == name) { Some(i) => sym[i] = v, None => sym.insert(2.min(sym.len()), v) }
}

/// The one symbol a part's file is about, whole (an `extends` is filled in from its parent) and named `name`. Also the file's version.
fn own_symbol<'a>(lib: &Sx<'a>, name: &str) -> Result<Vec<Sx<'a>>, String> {
    let all: Vec<&Sx<'a>> = lib.all("symbol").collect();
    let mut own = all.iter().filter(|s| !all.iter().any(|o| o.attr("extends") == s.arg(0) && o.arg(0) != s.arg(0)));
    let (Some(one), None) = (own.next(), own.next()) else {
        return Err(if all.is_empty() { "its symbol file is empty" } else { "its symbol file holds more than one symbol" }.into());
    };
    // child first, then its parents up to the one that is drawn
    let mut chain = vec![*one];
    while !chain[chain.len() - 1].attr("extends").is_empty() {
        let want = chain[chain.len() - 1].attr("extends").to_string();
        let Some(up) = all.iter().find(|s| s.arg(0) == want) else { return Err(format!("its symbol builds on \"{want}\", which is not in the file")) };
        if chain.len() > 8 { return Err("its symbol builds on itself".into()) }
        chain.push(up);
    }
    let base = chain[chain.len() - 1];
    let old = base.arg(0).to_string();
    let Sx::List(mut v) = base.clone() else { return Err("its symbol cannot be read".into()) };
    for c in chain.iter().rev().skip(1) {
        for p in c.args().iter().skip(1) {
            if p.name() == "extends" { continue }
            let same = v.iter().position(|q| q.name() == p.name() && (p.name() != "property" || q.arg(0) == p.arg(0)));
            match same {
                Some(i) => v[i] = p.clone(),
                None => { let at = v.iter().position(|q| q.name() == "symbol").unwrap_or(v.len()); v.insert(at, p.clone()) }
            }
        }
    }
    v[1] = text(name);
    for c in v.iter_mut() {
        if c.name() != "symbol" { continue }
        // a unit is `<symbol>_<unit>_<style>`, and KiCad refuses one whose first part is not its symbol's name
        let unit = c.arg(0).strip_prefix(&old).filter(|s| s.starts_with('_')).map(|s| format!("{name}{s}"));
        let (Some(unit), Sx::List(u)) = (unit, c) else { return Err("the units of its symbol are named for another symbol".into()) };
        u[1] = text(&unit);
    }
    Ok(v)
}

fn number(x: &Sx) -> u64 { x.attr("version").parse().unwrap_or(0) }

// ---- 3D models inside footprints ----

/// A zstd frame that says how long its content is: KiCad refuses one that does not, and the encoder leaves it out.
fn zstd(data: &[u8]) -> Option<Vec<u8>> {
    let c = ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest);
    let size = u32::try_from(data.len()).ok()?;
    // magic (4), descriptor, window. Only the plain shape the encoder writes: no single segment, size or dictionary yet.
    if c.len() < 6 || c[..4] != [0x28, 0xb5, 0x2f, 0xfd] || c[4] & !0x04 != 0 { return None }
    let mut out = Vec::with_capacity(c.len() + 4);
    out.extend_from_slice(&c[..4]);
    out.push(c[4] | 0x80); // the size follows in 4 bytes
    out.push(c[5]);
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&c[6..]);
    Some(out)
}

fn embedded(name: &str, data: &[u8]) -> Option<String> {
    use base64::Engine;
    use sha2::Digest;
    let b64 = base64::engine::general_purpose::STANDARD.encode(zstd(data)?);
    let mut s = String::with_capacity(b64.len() + b64.len() / 70 + 200);
    s.push_str("\t(embedded_files\n\t\t(file\n\t\t\t(name ");
    quoted(name, &mut s);
    s.push_str(")\n\t\t\t(type model)\n\t\t\t(data |");
    for (i, l) in b64.as_bytes().chunks(76).enumerate() {
        if i > 0 { s.push_str("\n\t\t\t\t") }
        s.push_str(std::str::from_utf8(l).unwrap_or(""));
    }
    // KiCad takes a SHA-256 here (its older form) and writes its own kind when it saves
    let sum: String = sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    s.push_str(&format!("|)\n\t\t\t(checksum \"{sum}\")\n\t\t)\n\t)\n"));
    Some(s)
}

/// The footprint without its name: `(head, rest)`, so the name can be chosen once all parts are known.
struct Fp { head: String, rest: String, model: bool, problem: String }
impl Fp { fn named(&self, name: &str) -> String { let mut s = format!("({} ", self.head); quoted(name, &mut s); s.push_str(&self.rest); s } }

fn footprint(src: &str, model: Option<&(String, Vec<u8>)>) -> Result<(String, Fp), String> {
    let x = whole(src, &["footprint", "module"]).ok_or("its footprint file cannot be read")?;
    let own = plain_name(x.arg(0).rsplit(':').next().unwrap_or(""));
    let mut fp = Fp { head: "footprint".into(), rest: String::new(), model: false, problem: String::new() };
    let mut inside = None;
    if let Some((name, data)) = model {
        if data.len() > MAX_EMBEDDED_MODEL {
            fp.problem = format!("its 3D model is {} MB, too large to put in every board", data.len() / 1_048_576);
        } else {
            let name = plain_name(name);
            match embedded(&name, data) { Some(e) => inside = Some((name, e)), None => fp.problem = "its 3D model could not be packed".into() }
        }
    }
    let kept = x.get("model").clone();
    let out = &mut fp.rest;
    out.push('\n');
    for c in x.args().iter().skip(1) {
        // with the part's own model, the paths and files the author's computer had are replaced
        if inside.is_some() && matches!(c.name(), "model" | "embedded_files") { continue }
        out.push('\t'); print(c, out); out.push('\n');
    }
    if let Some((name, e)) = inside {
        out.push_str(&e);
        // where the author put it stays
        let mut m = match kept { Sx::List(v) if v.len() > 1 => v, _ => vec![
            atom("model"), text(""),
            list(vec![atom("offset"), list(vec![atom("xyz"), atom("0"), atom("0"), atom("0")])]),
            list(vec![atom("scale"), list(vec![atom("xyz"), atom("1"), atom("1"), atom("1")])]),
            list(vec![atom("rotate"), list(vec![atom("xyz"), atom("0"), atom("0"), atom("0")])]),
        ] };
        m[1] = text(&format!("kicad-embed://{name}"));
        out.push('\t'); print(&Sx::List(m), out); out.push('\n');
        fp.model = true;
    } else {
        fp.model = !matches!(kept, Sx::End);
    }
    out.push_str(")\n");
    Ok((own, fp))
}

// ---- the library ----

pub fn build(nick: &str, parts: &[RemotePart]) -> Built {
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by(|a, b| parts[*a].part_number.cmp(&parts[*b].part_number).then_with(|| parts[*a].mpn.cmp(&parts[*b].mpn)));
    let mut out = Built { placed: vec![Placed::default(); parts.len()], ..Default::default() };
    // file systems and KiCad on Windows and macOS do not tell case apart
    let (mut taken, mut fps): (HashSet<String>, HashMap<String, String>) = Default::default();
    let (mut body, mut version) = (String::new(), 20231120u64);
    for i in order {
        let p = &parts[i];
        let number_name = plain_name(&p.part_number);
        let mut said: Vec<String> = vec![];
        let mut here = Placed::default();
        match p.footprint.as_deref().map(|t| footprint(t, p.model.as_ref())) {
            Some(Ok((own, fp))) => {
                let mut name = own.clone();
                let mut n = 1;
                loop {
                    let t = fp.named(&own);
                    match fps.get(&name.to_lowercase()) {
                        Some(have) if *have == t => break,
                        None => { fps.insert(name.to_lowercase(), t); out.footprints.insert(name.clone(), fp.named(&name)); break }
                        _ => { name = if n == 1 { format!("{own}_{number_name}") } else { format!("{own}_{number_name}_{n}") }; n += 1 }
                    }
                }
                // a shared footprint keeps the spelling it was written under
                let name = out.footprints.keys().find(|k| k.eq_ignore_ascii_case(&name)).cloned().unwrap_or(name);
                here.footprint = format!("{nick}:{name}");
                here.model = fp.model;
                if !fp.problem.is_empty() { said.push(fp.problem) }
            }
            Some(Err(e)) => said.push(e),
            None => {
                // another library's footprint, one KiCad itself has
                let (lib, item) = p.footprint_ref.split_once(':').unwrap_or(("", ""));
                if !lib.is_empty() && !item.is_empty() && lib != SERVER_NICK { here.footprint = p.footprint_ref.clone() } else { said.push("it has no footprint file".into()) }
            }
        }
        let sym = match p.symbol.as_deref() {
            None => Err("it has no symbol file".to_string()),
            Some(t) => whole(t, &["kicad_symbol_lib"]).ok_or_else(|| "its symbol file cannot be read".to_string()).and_then(|lib| {
                let mut name = number_name.clone();
                let mut n = 2;
                while taken.contains(&name.to_lowercase()) { name = format!("{number_name}_{n}"); n += 1 }
                own_symbol(&lib, &name).map(|v| {
                    let mut v: Vec<Sx<'static>> = v.iter().map(owned).collect();
                    dress(&mut v, p, &here.footprint);
                    (name, v, number(&lib))
                })
            }),
        };
        match sym {
            Ok((name, v, ver)) => {
                taken.insert(name.to_lowercase());
                version = version.max(ver);
                body.push('\t'); print_lines(&Sx::List(v), "\t", &mut body); body.push('\n');
                here.symbol = format!("{nick}:{name}");
            }
            Err(e) => said.insert(0, e),
        }
        here.problem = said.join("; ");
        out.placed[i] = here;
    }
    out.symbols = format!("(kicad_symbol_lib\n\t(version {version})\n\t(generator \"backplane\")\n{body})\n");
    out
}

fn owned(x: &Sx) -> Sx<'static> {
    match x {
        Sx::Atom(s) => Sx::Atom(Cow::Owned(s.to_string())),
        Sx::Str(s) => Sx::Str(Cow::Owned(s.to_string())),
        Sx::List(v) => Sx::List(v.iter().map(owned).collect()),
        Sx::End => Sx::End,
    }
}

/// The company's fields on the symbol: the same names the server's own KiCad answers use, so a board says which part and which version it took.
fn dress(v: &mut Vec<Sx<'static>>, p: &RemotePart, footprint: &str) {
    let or = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
    set_property(v, "Value", &or(&p.value, &p.mpn));
    set_property(v, "Footprint", footprint);
    set_property(v, "Datasheet", &p.datasheet);
    let title = [p.mpn.as_str(), p.description.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    set_property(v, "Description", &title);
    // what KiCad's chooser searches besides the name and the description
    set_property(v, "ki_keywords", &[&p.mpn, &p.manufacturer, &p.category, &p.value].into_iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" "));
    for (k, val) in [("MPN", p.mpn.clone()), ("Manufacturer", p.manufacturer.clone()), ("Internal_PN", p.part_number.clone()), ("Library_Version", p.version.to_string()), ("Lifecycle", p.lifecycle.clone())] {
        if !val.is_empty() && !(k == "Library_Version" && p.version == 0) { set_property(v, k, &val) }
    }
    const OURS: &[&str] = &["Reference", "Value", "Footprint", "Datasheet", "Description", "MPN", "Manufacturer", "Internal_PN", "Library_Version", "Lifecycle"];
    for (k, val) in &p.attributes {
        if k.trim().is_empty() || k.starts_with("ki_") || OURS.iter().any(|o| o.eq_ignore_ascii_case(k)) { continue }
        set_property(v, k, val);
    }
    set_flag(v, "on_board", p.on_board);
    set_flag(v, "in_bom", p.in_bom);
}

// ---- on disk ----

pub fn symbol_file(dir: &Path, nick: &str) -> PathBuf { dir.join(format!("{nick}.kicad_sym")) }
pub fn footprint_dir(dir: &Path, nick: &str) -> PathBuf { dir.join(format!("{nick}.pretty")) }

/// Make the files in `dir` say what `b` says. Only what differs is written, so a running KiCad reloads nothing for a sync that changed nothing.
/// Footprints go first and are removed last: no symbol ever names a footprint that is not there. Returns whether anything changed.
pub fn write(dir: &Path, nick: &str, b: &Built) -> std::io::Result<bool> {
    let pretty = footprint_dir(dir, nick);
    std::fs::create_dir_all(&pretty)?;
    let mut changed = false;
    let mut put = |path: &Path, text: &str| -> std::io::Result<()> {
        if std::fs::read(path).ok().as_deref() != Some(text.as_bytes()) { crate::ckpt::write_atomic(path, &[text.as_bytes()])?; changed = true }
        Ok(())
    };
    for (name, text) in &b.footprints { put(&pretty.join(format!("{name}.kicad_mod")), text)? }
    put(&symbol_file(dir, nick), &b.symbols)?;
    for e in std::fs::read_dir(&pretty)?.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.strip_suffix(".kicad_mod").is_some_and(|n| !b.footprints.contains_key(n)) { std::fs::remove_file(e.path())?; changed = true }
    }
    Ok(changed)
}

fn slashes(p: &Path) -> String { p.to_string_lossy().replace('\\', "/") }
fn uri(kind: TableKind, dir: &Path, nick: &str) -> String {
    slashes(&match kind { TableKind::Symbol => symbol_file(dir, nick), TableKind::Footprint => footprint_dir(dir, nick) })
}

/// Where the library stands in KiCad's two global tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InKicad {
    Yes,
    /// The person took it out of KiCad: it is not put back by itself.
    Removed,
    /// Another library of theirs has this name.
    NameTaken,
    /// No Backplane KiCad has run on this computer yet, so there is no table.
    NoKicad,
}
impl InKicad {
    pub fn as_str(self) -> &'static str { match self { InKicad::Yes => "yes", InKicad::Removed => "removed", InKicad::NameTaken => "name_taken", InKicad::NoKicad => "no_kicad" } }
}

/// The tables of the KiCad this hub runs (`version`), None for stock KiCad: its settings are the person's alone.
pub fn tables_dir(config_root: &Path, version: &str) -> Option<PathBuf> {
    libtables::backplane_version(version).then(|| libtables::settings_version(version)).flatten().map(|v| config_root.join(v))
}

/// See that both tables list the library. `added_before`: it was there once, so a row that is gone was removed by the person (`again` puts it back).
pub fn add_rows(tables: &Path, hub_home: &Path, dir: &Path, nick: &str, descr: &str, added_before: bool, again: bool) -> Result<InKicad, String> {
    let kinds = [TableKind::Footprint, TableKind::Symbol];
    let mut texts = vec![];
    for k in kinds {
        let Ok(t) = std::fs::read_to_string(tables.join(k.filename())) else { return Ok(InKicad::NoKicad) };
        let rows = libtables::parse_rows(&t, k.head()).ok_or_else(|| format!("KiCad's {} cannot be read, so it was left as it is.", k.filename()))?;
        texts.push((k, t, rows));
    }
    let row_of = |rows: &[TableRow]| rows.iter().find(|r| r.name == nick).cloned();
    if texts.iter().any(|(k, _, rows)| row_of(rows).is_some_and(|r| r.uri != uri(*k, dir, nick))) { return Ok(InKicad::NameTaken) }
    let missing: Vec<_> = texts.into_iter().filter(|(_, _, rows)| row_of(rows).is_none()).collect();
    if missing.is_empty() { return Ok(InKicad::Yes) }
    if added_before && !again { return Ok(InKicad::Removed) }
    for (k, before, _) in missing {
        let row = TableRow { name: nick.into(), plugin_type: "KiCad".into(), uri: uri(k, dir, nick), options: String::new(), descr: descr.into(), disabled: false, hidden: false };
        let (after, _) = libtables::upsert_row(Some(&before), k.head(), &row, UpsertMode::AddOnly)?;
        replace_table(tables, hub_home, k, &before, &after)?;
    }
    Ok(InKicad::Yes)
}

/// Take the library out of both tables, and only the rows that point into `dir`.
pub fn remove_rows(tables: &Path, hub_home: &Path, dir: &Path, nick: &str) -> Result<(), String> {
    for k in [TableKind::Symbol, TableKind::Footprint] {
        let Ok(before) = std::fs::read_to_string(tables.join(k.filename())) else { continue };
        let ours = libtables::parse_rows(&before, k.head()).unwrap_or_default().iter().any(|r| r.name == nick && r.uri == uri(k, dir, nick));
        if !ours { continue }
        let (after, _) = libtables::remove_row(&before, k.head(), nick, true)?;
        replace_table(tables, hub_home, k, &before, &after)?;
    }
    Ok(())
}

/// Replace a table whole, after a copy of it went to the hub's backups, and only if the person did not save it meanwhile.
fn replace_table(tables: &Path, hub_home: &Path, k: TableKind, before: &str, after: &str) -> Result<(), String> {
    let path = tables.join(k.filename());
    let ver = tables.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let backup = hub_home.join("backups/kicad-libtables").join(format!("{}-{ver}-{}", crate::hub::now_ms(), k.filename()));
    crate::ckpt::write_atomic(&backup, &[before.as_bytes()]).map_err(|e| format!("KiCad's {} was left as it is, because its backup failed: {e}", k.filename()))?;
    if std::fs::read_to_string(&path).ok().as_deref() != Some(before) { return Err(format!("KiCad's {} was being saved; Backplane tries again at the next sync.", k.filename())) }
    crate::ckpt::write_atomic(&path, &[after.as_bytes()]).map_err(|e| format!("KiCad's {} could not be written: {e}", k.filename()))
}

impl Placed {
    pub fn json(&self) -> Value { json!({"symbol": self.symbol, "footprint": self.footprint, "has_model": self.model, "problem": self.problem}) }
}

#[cfg(test)]
#[path = "remote_libs_tests.rs"]
mod tests;
