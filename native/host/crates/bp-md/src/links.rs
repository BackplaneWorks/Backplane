//! src/core/links in Rust: the links in a text (web addresses, markdown links, file paths, Backplane refs and bare ids).
//! keeps its scan buffers reversed; here they are forward `Vec<char>`, so every "append to the reversed text"
//! reads as a push and `reverse` calls disappear. Each function names def it ports.
use super::refs::{self, Ref};

#[derive(Clone, Debug, PartialEq)]
pub enum Piece { Text(String), Link(String, String), Ref(String, String, bool), Img(String, String) }

type S = Vec<char>;
fn st(s: &[char]) -> String { s.iter().collect() }
fn sv(s: &str) -> S { s.chars().collect() }
fn starts(s: &[char], p: &str) -> bool { let p: Vec<char> = p.chars().collect(); s.len() >= p.len() && s[..p.len()] == p[..] }

pub fn is_web(s: &str) -> bool { s.starts_with("http://") || s.starts_with("https://") }
fn valid(s: &str) -> bool { is_web(s) && s != "http://" && s != "https://" }

/// A single `http://` or `https://` address with a non-empty host and no whitespace or delimiter characters.
pub fn is_web_url(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://")) else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !s.chars().any(|c| stops(c) || c == '\'' || c == '\0')
}

fn pchar(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~' | '+' | '@' | ':' | '#') }

/// Link.part: up to a line (:) or an anchor (#)
fn part(s: &str) -> String { s.chars().take_while(|&c| c != ':' && c != '#').collect() }

/// Link.ext: a dot then a letter
fn ext(s: &str) -> bool { let cs: Vec<char> = s.chars().collect(); cs.windows(2).any(|w| w[0] == '.' && w[1].is_ascii_alphabetic()) }

/// Link.sfx: what may follow the path
fn sfx(x: &str) -> bool { x.is_empty() || x.starts_with("#L") || (x.starts_with(':') && x.chars().nth(1).map_or(false, |c| c.is_ascii_digit())) }

fn last(p: &str) -> &str { p.rsplit('/').next().unwrap_or("") }

fn shape(p: &str) -> bool {
    p.starts_with("~/") || p.starts_with("./") || p.starts_with("../") || (p.starts_with('/') && p[1..].contains('/')) || ext(last(p))
}

fn ref_ok(p: &str, sfx_: &str, loose: bool) -> bool {
    sfx(sfx_) && !p.ends_with('.') && !p.starts_with("//") && ((p.contains('/') && shape(p)) || (loose && ext(p)))
}

/// Link.ref
pub fn is_ref(s: &str, loose: bool) -> bool {
    if !s.chars().all(pchar) || s.contains("://") { return false }
    let p = part(s); let n = p.chars().count();
    ref_ok(&p, &s.chars().skip(n).collect::<String>(), loose)
}

/// Link.is_path
pub fn is_path(s: &str) -> bool { is_ref(s, false) }

/// The file kinds the viewer draws, by name (present/filelink.rs opens them inside Backplane): board, schematic, project, model, gerber, or "" for none.
pub fn design_kind(name: &str) -> &'static str {
    let l = name.to_ascii_lowercase();
    let e = l.rsplit_once('.').map_or("", |(_, e)| e);
    // KiCad's inner copper layers: `.g1`…`.g30`
    let inner = e.strip_prefix('g').map_or(false, |n| !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()));
    match e {
        "kicad_pcb" | "pcbdoc" => "board", "kicad_sch" | "schdoc" => "schematic", "kicad_pro" => "project",
        "step" | "stp" | "sc" | "solidcraft" | "iges" | "igs" | "stl" | "3mf" | "obj" | "glb" => "model",
        "gbr" | "gbrjob" | "gtl" | "gbl" | "gts" | "gbs" | "gto" | "gbo" | "gtp" | "gbp" | "gko" | "gm1" | "gml" | "drl" | "xln" => "gerber",
        _ if inner => "gerber",
        _ => "",
    }
}
/// A design file named alone (`main.kicad_sch`, `case.step:3`, no folder): a link too, the viewer draws it (present/filelink.rs).
pub fn is_design(s: &str) -> bool {
    if s.is_empty() || !s.chars().all(pchar) || s.contains("://") || s.starts_with("//") { return false }
    let p = part(s); let rest: String = s.chars().skip(p.chars().count()).collect();
    sfx(&rest) && !p.ends_with('/') && !design_kind(last(&p)).is_empty() && last(&p).split('.').next().map_or(false, |n| !n.is_empty())
}
/// A `/s/<48-hex>/<name>` hub share route (normalizes query/fragment, matching `share::share_route_parts`).
pub fn share_route(u: &str) -> Option<String> {
    let s = u.trim().split('#').next().unwrap_or(u);
    let s = s.split('?').next().unwrap_or(s);
    let rest = s.strip_prefix("/s/")?;
    let (token, name) = rest.split_once('/')?;
    if token.len() != 48 || !token.bytes().all(|b| b.is_ascii_hexdigit()) { return None }
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) { return None }
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() || !b[i + 1].is_ascii_hexdigit() || !b[i + 2].is_ascii_hexdigit() { return None }
            i += 3;
        } else if b[i].is_ascii_alphanumeric() || b"-._~".contains(&b[i]) {
            i += 1;
        } else {
            return None;
        }
    }
    let decoded = refs::unpct(name);
    if decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains(['/', '\\', '\0']) { return None }
    Some(format!("/s/{token}/{name}"))
}

/// A `/blob/<id>` content-addressed image route (mirrors `web/src/md.ts`).
pub fn blob_route(u: &str) -> Option<String> {
    let s = u.trim().split('#').next().unwrap_or(u);
    let s = s.split('?').next().unwrap_or(s);
    let id = s.strip_prefix("/blob/")?;
    if id.is_empty() || id == "." || id == ".." || id.contains("..") { return None }
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) { return None }
    Some(format!("/blob/{id}"))
}

/// A hub-served inline image route allowed in chat markdown (`![alt](/s/...)` or `![alt](/blob/...)`).
pub fn inline_img_route(u: &str) -> Option<String> {
    let (u, _) = unwrap_angle(u);
    share_route(u).or_else(|| blob_route(u))
}

fn file_url_rest_ok(s: &str, allow_spaces: bool) -> bool {
    s.get(..7).filter(|p| p.eq_ignore_ascii_case("file://")).map_or(false, |_| {
        let r = &s[7..];
        let r = r.strip_prefix("localhost").filter(|rest| rest.starts_with(['/', '\\'])).unwrap_or(r);
        let r = r.split(['?', '#']).next().unwrap_or(r);
        let drive = r.len() >= 3 && r.as_bytes()[0].is_ascii_alphabetic() && r.as_bytes()[1] == b':' && (r.as_bytes()[2] == b'/' || r.as_bytes()[2] == b'\\');
        let no_bad_ws = if allow_spaces { !r.contains(['\0', '\n', '\r', '\t']) } else { !r.contains(char::is_whitespace) };
        (r.len() > 1 && r.starts_with('/') || drive) && no_bad_ws
    })
}

/// A `file:///abs/path` address (a design file's or any): a link to that file.
pub fn file_url(s: &str) -> bool { file_url_rest_ok(s, false) }

/// Strip `#L<digits>` or up to two `:<digits>` line/col suffixes from a path/href.
fn strip_line_suffix(t: &str) -> &str {
    if let Some((p, f)) = t.rsplit_once("#L") {
        if !p.is_empty() && f.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return p;
        }
    }
    let mut p = t;
    for _ in 0..2 {
        match p.rsplit_once(':') {
            Some((a, b)) if !a.is_empty() && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()) => p = a,
            _ => break,
        }
    }
    p
}

/// Whether `href` is an absolute filesystem path, `~/...`, `file://...`, `/s/<token>/<name>` share route, or `backplane://...`.
pub fn is_abs_or_share_href(href: &str) -> bool {
    let h = href.trim();
    if h.is_empty() { return false }
    if h.starts_with("backplane://") || share_route(h).is_some() { return true }
    if h.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) && file_url_rest_ok(h, true) { return true }
    let no_line = strip_line_suffix(h);
    let p = no_line.split(['?', '#']).next().unwrap_or(no_line);
    if (p.starts_with('/') && !p.starts_with("//")) || p.starts_with("~/") { return true }
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')) || p.starts_with("\\\\")
}

/// A design file named alone (`main.kicad_sch`, no folder) that is not at the root: the first of that name below it (breadth first, four levels,
/// hidden folders and build trees skipped), as an absolute path. Agents name a board by its file name; it lives in `boards/<name>/`.
pub fn find_named(root: &str, name: &str) -> Option<String> {
    if root.is_empty() || name.is_empty() || name.contains('/') || design_kind(name).is_empty() { return None }
    let mut level = vec![std::path::PathBuf::from(root)];
    for _ in 0..5 {
        let mut next = vec![];
        for d in level {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut es: Vec<_> = rd.flatten().collect(); es.sort_by_key(|e| e.file_name());
            for e in es {
                let n = e.file_name().to_string_lossy().to_string();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_file() && n == name { return Some(e.path().to_string_lossy().into_owned()) }
                if ft.is_dir() && !n.starts_with('.') && !matches!(n.as_str(), "target" | "node_modules" | "build" | "backup" | "backups") { next.push(e.path()); }
            }
            if next.len() > 400 { next.truncate(400); }
        }
        level = next;
    }
    None
}

/// Whether a relative link `href` resolves to an existing file inside one of `roots` (a project or its worktree).
pub fn rel_exists_in_roots(roots: &[&str], href: &str) -> bool {
    let h = href.trim();
    if h.is_empty() || h.contains(['\0', '\n']) || h.contains("://") { return false }
    let no_line = strip_line_suffix(h);
    let no_frag = no_line.split(['?', '#']).next().unwrap_or(no_line);
    let decoded = refs::unpct(no_frag);
    let normalized = if cfg!(windows) && decoded.contains('\\') {
        std::borrow::Cow::Owned(decoded.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(decoded.as_str())
    };
    let rel = normalized.trim_start_matches("./");
    let safe_rel = !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.starts_with('\\')
        && !rel.contains('\0')
        && rel.split(['/', '\\']).all(|p| p != "..")
        && !(cfg!(windows) && rel.contains(':'));
    if !safe_rel { return false }
    for r in roots {
        if !r.is_empty() && std::path::Path::new(r).join(rel).is_file() { return true }
    }
    if !rel.contains('/') && !design_kind(rel).is_empty() {
        for r in roots {
            if !r.is_empty() && find_named(r, rel).is_some() { return true }
        }
    }
    false
}

/// Short-TTL (10 s) cached wrapper around `rel_exists_in_roots` for hot presentation paths (`present.timeline`),
/// avoiding repeated synchronous `stat` / `find_named` directory walks on every `view.update`.
pub fn rel_exists_in_roots_cached(roots: &[&str], href: &str) -> bool {
    use std::{
        collections::HashMap,
        hash::{Hash, Hasher},
        sync::{Mutex, OnceLock},
        time::{Duration, Instant},
    };
    const TTL: Duration = Duration::from_secs(10);
    static CACHE: OnceLock<Mutex<HashMap<u64, (Instant, bool)>>> = OnceLock::new();
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        roots.len().hash(&mut h);
        for r in roots {
            r.hash(&mut h);
            0u8.hash(&mut h);
        }
        href.hash(&mut h);
        h.finish()
    };
    let cache = CACHE.get_or_init(Default::default);
    if let Some(&(at, ok)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if at.elapsed() < TTL {
            return ok;
        }
    }
    let ok = rel_exists_in_roots(roots, href);
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() > 4096 {
        g.retain(|_, (at, _)| at.elapsed() < TTL);
        if g.len() > 4096 { g.clear(); }
    }
    g.insert(key, (Instant::now(), ok));
    ok
}

/// Remove relative `file: true` links from rendered Markdown nodes when `allow_rel(href)` returns `false`,
/// unwrapping the `<a>` node to its inner `kids` (so inline code stays `<code>` with copy affordances, and prose stays text).
pub fn filter_file_links(nodes: &mut Vec<serde_json::Value>, allow_rel: &dyn Fn(&str) -> bool) {
    let mut out = Vec::with_capacity(nodes.len());
    for mut n in std::mem::take(nodes) {
        let is_file_link = n.get("tag").and_then(serde_json::Value::as_str) == Some("a")
            && n.get("file").and_then(serde_json::Value::as_bool) == Some(true)
            && n.get("ref").is_none();
        if is_file_link {
            if let Some(href) = n.get("href").and_then(serde_json::Value::as_str) {
                if !is_abs_or_share_href(href) && !allow_rel(href) {
                    if let Some(serde_json::Value::Array(mut kids)) = n.get_mut("kids").map(serde_json::Value::take) {
                        filter_file_links(&mut kids, allow_rel);
                        out.extend(kids);
                    }
                    continue;
                }
            }
        }
        if let Some(serde_json::Value::Array(kids)) = n.get_mut("kids") {
            filter_file_links(kids, allow_rel);
        }
        out.push(n);
    }
    *nodes = out;
}

fn url_path(r: &str) -> String {
    let r = r.strip_prefix("localhost").filter(|rest| rest.starts_with(['/', '\\'])).unwrap_or(r);
    let r = refs::unpct(r);
    #[cfg(windows)]
    if r.len() >= 4 && r.starts_with('/') && r.as_bytes()[1].is_ascii_alphabetic() && r.as_bytes()[2] == b':' && (r.as_bytes()[3] == b'/' || r.as_bytes()[3] == b'\\') {
        return r[1..].to_string();
    }
    r
}

fn unwrap_angle(u: &str) -> (&str, bool) {
    let t = u.trim();
    if t.starts_with('<') && t.ends_with('>') && t.len() >= 2 { (&t[1..t.len() - 1], true) } else { (t, false) }
}

/// Link.target: a markdown target, `file://` decoded (with `#L<line>` kept), share route normalized
fn target(u: &str) -> String {
    let (u, _) = unwrap_angle(u);
    if let Some(route) = share_route(u) {
        return route;
    }
    if u.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) {
        let rest = &u[7..];
        let (before_frag, frag) = match rest.split_once('#') {
            Some((a, f)) if f.starts_with('L') && f[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) => (a, Some(f)),
            Some((a, _)) => (a, None),
            None => (rest, None),
        };
        let before_query = before_frag.split('?').next().unwrap_or(before_frag);
        let decoded = url_path(before_query);
        return match frag { Some(f) => format!("{decoded}#{f}"), None => decoded };
    }
    u.to_string()
}

enum Scan { Text(S), Url(S, S), Lab(S, S), Mid(S, S), Href(S, S, S, usize) }

fn text(acc: &[char], out: &mut Vec<Piece>) { if !acc.is_empty() { out.push(Piece::Text(st(acc))) } }
fn word_end(acc: &[char]) -> bool { acc.last().map_or(false, |c| c.is_ascii_alphanumeric()) }

/// Link.starts: h + ttp(s):// or b + ackplane://, not inside a word
fn starts_url(acc: &[char], t: &[char]) -> bool { (starts(t, "ttp://") || starts(t, "ttps://") || starts(t, "ackplane://")) && !word_end(acc) }

/// Link.text.step: one char of plain text
fn text_step(mut acc: S, out: &mut Vec<Piece>, c: char, t: &[char]) -> Scan {
    if (c == 'h' || c == 'b') && starts_url(&acc, t) { Scan::Url(acc, vec![c]) }
    else if c == '[' { Scan::Lab(acc, vec![]) }
    else { acc.push(c); let _ = out; Scan::Text(acc) }
}

fn stops(c: char) -> bool { c.is_ascii_whitespace() || c == '\u{b}' || matches!(c, '<' | '>' | '"' | '`') }
fn punct(c: char) -> bool { matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | ']') }

fn piece(m: Option<Ref>, label: String, url: String) -> Piece { match m { Some(r) => Piece::Ref(label, refs::uri(&r), false), None => Piece::Link(label, url) } }

/// Link.url_end: a bare address ended: trailing sentence punctuation (and a ) it did not open) goes back to the text
fn url_end(acc: S, u: S, out: &mut Vec<Piece>) -> S {
    // walk from the end, cutting while the char trims
    let mut keep = u.len();
    while keep > 0 {
        let c = u[keep - 1];
        let pre = &u[..keep];
        let cut = punct(c) || (c == ')' && pre.iter().filter(|&&x| x == ')').count() > pre.iter().filter(|&&x| x == '(').count());
        if cut { keep -= 1 } else { break }
    }
    let url = st(&u[..keep]); let moved: S = u[keep..].to_vec();
    if valid(&url) || refs::parse(&url).is_some() {
        text(&acc, out); out.push(piece(refs::parse(&url), url.clone(), url)); moved
    } else { let mut a = acc; a.extend_from_slice(&u); a }
}

fn bang(acc: &[char]) -> bool { acc.last() == Some(&'!') }

fn href_ok(u: &str, acc: &[char]) -> bool {
    let (u, angled) = unwrap_angle(u);
    if refs::parse(u).is_some() { return !bang(acc) }
    if valid(u) { return true }
    if bang(acc) { return false }
    if file_url_rest_ok(u, angled) || share_route(u).is_some() { return true }
    let t = target(u);
    if is_ref(&t, true) { return true }
    let decoded = refs::unpct(&t);
    let no_bad_ws = if angled { !u.contains(['\0', '\n', '\r', '\t']) } else { !u.contains(char::is_whitespace) };
    ((decoded.starts_with('/') && !decoded.starts_with("//")) || decoded.starts_with("~/"))
        && decoded.len() > 1
        && !decoded.contains('\0')
        && !decoded.contains("://")
        && no_bad_ws
}

fn lab_raw(acc: &[char], l: &[char]) -> S { let mut a = acc.to_vec(); a.push('['); a.extend_from_slice(l); a }
fn href_raw(acc: &[char], l: &[char], u: &[char]) -> S { let mut a = lab_raw(acc, l); a.push(']'); a.push('('); a.extend_from_slice(u); a }

/// Link.go: the scan over the whole text
fn scan(s: &[char]) -> Vec<Piece> {
    let mut out = Vec::new(); let mut sc = Scan::Text(vec![]);
    let mut i = 0;
    while i < s.len() {
        let c = s[i]; let t = &s[i + 1..];
        sc = match sc {
            Scan::Text(acc) => text_step(acc, &mut out, c, t),
            Scan::Url(acc, mut u) => {
                if stops(c) { let a2 = url_end(acc, u, &mut out); text_step(a2, &mut out, c, t) } else { u.push(c); Scan::Url(acc, u) }
            }
            Scan::Lab(acc, mut l) => {
                if c == ']' { Scan::Mid(acc, l) }
                else if c == '\n' || c == '[' { let a = lab_raw(&acc, &l); text_step(a, &mut out, c, t) }
                else { l.push(c); Scan::Lab(acc, l) }
            }
            Scan::Mid(acc, l) => {
                if c == '(' { Scan::Href(acc, l, vec![], 0) }
                else { let mut a = lab_raw(&acc, &l); a.push(']'); text_step(a, &mut out, c, t) }
            }
            Scan::Href(acc, l, mut u, pd) => {
                if c == ')' && pd == 0 {
                    let us = st(&u);
                    if bang(&acc) {
                        if let Some(src) = inline_img_route(&us) {
                            let mut before = acc;
                            before.pop();
                            text(&before, &mut out);
                            out.push(Piece::Img(st(&l), src));
                            Scan::Text(vec![])
                        } else if href_ok(&us, &acc) {
                            text(&acc, &mut out);
                            let label = if l.is_empty() { us.clone() } else { st(&l) };
                            let (clean_u, _) = unwrap_angle(&us);
                            out.push(piece(refs::parse(clean_u), label, target(&us))); Scan::Text(vec![])
                        } else { let mut a = href_raw(&acc, &l, &u); a.push(')'); Scan::Text(a) }
                    } else if href_ok(&us, &acc) {
                        text(&acc, &mut out);
                        let label = if l.is_empty() { us.clone() } else { st(&l) };
                        let (clean_u, _) = unwrap_angle(&us);
                        out.push(piece(refs::parse(clean_u), label, target(&us))); Scan::Text(vec![])
                    } else { let mut a = href_raw(&acc, &l, &u); a.push(')'); Scan::Text(a) }
                } else if c == '(' {
                    u.push(c); Scan::Href(acc, l, u, pd + 1)
                } else if c == ')' {
                    u.push(c); Scan::Href(acc, l, u, pd - 1)
                } else if stops(c) && !(u.first() == Some(&'<') && !u.contains(&'>') && c == ' ') {
                    let a = href_raw(&acc, &l, &u); text_step(a, &mut out, c, t)
                } else { u.push(c); Scan::Href(acc, l, u, pd) }
            }
        };
        i += 1;
    }
    match sc {
        Scan::Text(acc) => text(&acc, &mut out),
        Scan::Url(acc, u) => { let a = url_end(acc, u, &mut out); text(&a, &mut out) }
        Scan::Lab(acc, l) => text(&lab_raw(&acc, &l), &mut out),
        Scan::Mid(acc, l) => { let mut a = lab_raw(&acc, &l); a.push(']'); text(&a, &mut out) }
        Scan::Href(acc, l, u, _) => text(&href_raw(&acc, &l, &u), &mut out),
    }
    out
}

// ---- bare paths and ids ----

struct Bw { txt: S, word: S, out: Vec<Piece>, image: u8, bang: bool }

fn wrap(c: char) -> bool { matches!(c, '(' | '[' | '"' | '\'' | '*' | '<' | '`') }
fn after(c: char) -> bool { punct(c) || matches!(c, '"' | ')' | '*' | '>' | '`') }
fn idchar(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '~') }

fn lead(w: &[char]) -> usize { w.iter().take_while(|&&c| wrap(c)).count() }
fn trail(w: &[char]) -> usize { w.iter().rev().take_while(|&&c| after(c)).count() }

/// Link.ids.part.flush: the word as a bare ref or back to text
fn ids_part(b: &mut Bw) {
    if b.word.is_empty() { return }
    let w = st(&b.word);
    match refs::bare(&w) { Some(r) => { text(&b.txt, &mut b.out); b.txt.clear(); b.out.push(Piece::Ref(w, refs::uri(&r), true)); }, None => b.txt.extend_from_slice(&b.word) }
    b.word.clear();
}

/// Link.ids.retry with a dot: try each dot-separated part by itself
fn ids_dots(b: &mut Bw, w: &[char]) {
    b.word.clear();
    for &c in w {
        if c == '.' { ids_part(b); b.txt.push('.') } else { b.word.push(c) }
    }
    ids_part(b);
}

/// Link.ids.test / end / miss / edge: a finished word that may be a bare id
fn ids_test(b: &mut Bw, muted: bool) {
    if b.word.is_empty() { return }
    let w = std::mem::take(&mut b.word);
    if muted { b.txt.extend_from_slice(&w); return }
    if let Some(r) = refs::bare(&st(&w)) { text(&b.txt, &mut b.out); b.txt.clear(); b.out.push(Piece::Ref(st(&w), refs::uri(&r), true)); return }
    if w.contains(&'.') {
        let tr = trail(&w);
        let stem = &w[..w.len() - tr];
        if let Some(r) = refs::bare(&st(stem)) {
            text(&b.txt, &mut b.out); b.txt = w[w.len() - tr..].to_vec();
            b.out.push(Piece::Ref(st(stem), refs::uri(&r), true));
        } else { b.txt_retry(&w) }
    } else { b.txt.extend_from_slice(&w) }
}
impl Bw { fn txt_retry(&mut self, w: &[char]) { ids_dots(self, w) } }

fn ids_push(b: &mut Bw, c: char) { b.txt.push(c); b.bang = false; }

fn ids_normal(b: &mut Bw, c: char, muted: bool) {
    if idchar(c) { b.word.push(c); b.bang = false }
    else {
        ids_test(b, muted);
        b.txt.push(c);
        if b.bang && c == '[' { b.image = 1 }
        b.bang = c == '!';
    }
}

fn ids_step(b: &mut Bw, c: char, muted: bool) {
    match b.image {
        0 => ids_normal(b, c, muted),
        1 => { ids_push(b, c); b.image = if c == ']' { 2 } else { 1 } }
        2 => if c == '(' { ids_push(b, c); b.image = 3 } else { b.image = 0; ids_normal(b, c, muted) }
        n => { ids_push(b, c); b.image = if c == ')' { 0 } else { n } }
    }
}

/// Link.ids.go over one word
fn ids_go(w: &[char], b: &mut Bw, muted: bool) {
    // call starts from the state with an empty word
    for &c in w { ids_step(b, c, muted) }
    ids_test(b, muted);
}

/// Link.bare.flush / word / core / hit
fn bare_flush(b: &mut Bw) {
    if b.word.is_empty() { return }
    let w = std::mem::take(&mut b.word);
    if w.contains(&'/') || w.contains(&'.') {
        let (l, t) = (lead(&w), trail(&w));
        let n = w.len();
        let mid_len = n.saturating_sub(l).saturating_sub(t);
        let core: S = w[l.min(n)..(l.min(n) + mid_len).min(n)].to_vec();
        let cs = st(&core);
        // a path, a design file named alone, a share route, or a file:// address
        if let Some(route) = share_route(&cs) {
            let mut txt = std::mem::take(&mut b.txt); txt.extend_from_slice(&w[..l]);
            text(&txt, &mut b.out);
            b.out.push(Piece::Link(cs, route));
            b.txt = w[(l + core.len()).min(n)..].to_vec(); b.bang = false;
            return;
        }
        if is_path(&cs) || is_design(&cs) || file_url(&cs) {
            let mut txt = std::mem::take(&mut b.txt); txt.extend_from_slice(&w[..l]);
            text(&txt, &mut b.out);
            let cs = st(&core); b.out.push(Piece::Link(cs.clone(), cs));
            b.txt = w[(l + core.len()).min(n)..].to_vec(); b.bang = false;
            return;
        }
    }
    let muted = st(&w).contains("://") && b.image == 0 && !st(&w).contains("![");
    ids_go(&w, b, muted);
}

fn bare_text(s: &str) -> Vec<Piece> {
    if !(s.contains('/') || s.contains('-') || s.split_whitespace().any(|w| is_design(w.trim_matches(|c: char| wrap(c) || after(c))))) { return vec![Piece::Text(s.to_string())] }
    let mut b = Bw { txt: vec![], word: vec![], out: vec![], image: 0, bang: false };
    for c in s.chars() {
        if c.is_ascii_whitespace() || c == '\u{b}' {
            bare_flush(&mut b);
            b.txt.push(c); if b.image == 2 { b.image = 0 } b.bang = false;
        } else { b.word.push(c) }
    }
    bare_flush(&mut b);
    text(&b.txt, &mut b.out);
    b.out
}

/// Link.pieces: text as runs of plain text and links, in order
pub fn pieces(s: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    for p in scan(&sv(s)) { match p { Piece::Text(t) => out.extend(bare_text(&t)), o => out.push(o) } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(s: &str) -> Vec<Piece> { pieces(s) }
    #[test] fn urls_trim_sentence_punctuation() {
        assert_eq!(t("see https://a.b/c, ok"), vec![Piece::Text("see ".into()), Piece::Link("https://a.b/c".into(), "https://a.b/c".into()), Piece::Text(", ok".into())]);
    }
    #[test] fn markdown_links() { assert_eq!(t("[x](https://a.b)"), vec![Piece::Link("x".into(), "https://a.b".into())]); assert_eq!(t("![x](a.png)"), vec![Piece::Text("![x](a.png)".into())]); }
    #[test] fn paths() { assert_eq!(t("open src/main.rs now"), vec![Piece::Text("open ".into()), Piece::Link("src/main.rs".into(), "src/main.rs".into()), Piece::Text(" now".into())]); }
    #[test] fn design_files_named_alone_and_file_addresses_are_links() {
        assert_eq!(t("see main.kicad_sch now"), vec![Piece::Text("see ".into()), Piece::Link("main.kicad_sch".into(), "main.kicad_sch".into()), Piece::Text(" now".into())]);
        assert_eq!(t("(case.STEP)."), vec![Piece::Text("(".into()), Piece::Link("case.STEP".into(), "case.STEP".into()), Piece::Text(").".into())]);
        assert_eq!(t("open file:///home/h/a%20b.kicad_pcb"), vec![Piece::Text("open ".into()), Piece::Link("file:///home/h/a%20b.kicad_pcb".into(), "file:///home/h/a%20b.kicad_pcb".into())]);
        assert_eq!(t("[board](file:///w/a.kicad_pcb)"), vec![Piece::Link("board".into(), "/w/a.kicad_pcb".into())]);
        assert_eq!(t("[POWER_TEST.md](file:///w/My%20Project/.backplane/worktrees/power-test/docs/POWER_TEST.md)"), vec![Piece::Link("POWER_TEST.md".into(), "/w/My Project/.backplane/worktrees/power-test/docs/POWER_TEST.md".into())]);
        assert_eq!(t("[My Doc](file:///w/My%20Doc%20(Final).pdf)"), vec![Piece::Link("My Doc".into(), "/w/My Doc (Final).pdf".into())]);
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(t(&format!("[POWER_TEST.md](/s/{tok}/POWER_TEST.md)")), vec![Piece::Link("POWER_TEST.md".into(), format!("/s/{tok}/POWER_TEST.md"))]);
        assert_eq!(t(&format!("[My Doc](/s/{tok}/My%20Doc.md)")), vec![Piece::Link("My Doc".into(), format!("/s/{tok}/My%20Doc.md"))]);
        assert_eq!(t(&format!("get /s/{tok}/My%20Doc.md.")), vec![Piece::Text("get ".into()), Piece::Link(format!("/s/{tok}/My%20Doc.md"), format!("/s/{tok}/My%20Doc.md")), Piece::Text(".".into())]);
        for plain in ["version 1.2 done", "e.g. this", "a .kicad_pcb file", "x.rs alone"] { assert!(t(plain).iter().all(|p| matches!(p, Piece::Text(_))), "{plain}: {:?}", t(plain)); }
    }
    #[test] fn bare_ids() { assert!(matches!(t("see t1700000000-1.")[1], Piece::Ref(..))); }
    #[test] fn filter_file_links_strips_relative_but_keeps_absolute_and_share_links() {
        for abs in [
            "/home/user/proj/mech/case_top.stl",
            "~/proj/docs/GUIDE.md:12",
            "file:///home/user/proj/dist/EMAIL_DRAFT.md",
            "C:\\work\\proj\\mech\\case.step",
            "/s/0123456789abcdef0123456789abcdef0123456789abcdef/bundle.zip",
            "backplane://thread/t1",
        ] {
            assert!(is_abs_or_share_href(abs), "expected abs/share: {abs}");
        }
        for rel in [
            "mech/case_top.stl",
            "docs/PLACEMENT_GUIDE.md",
            "dist/EMAIL_DRAFT.md",
            "./a.md",
            "../b.rs",
            "main.kicad_sch",
        ] {
            assert!(!is_abs_or_share_href(rel), "expected relative: {rel}");
        }
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        let md_text = format!(
            "Code `mech/case_top.stl` and `docs/PLACEMENT_GUIDE.md` and `dist/EMAIL_DRAFT.md`, bare mech/case_base.stl, [Guide](docs/PLACEMENT_GUIDE.md), abs `/home/user/proj/mech/case_top.stl`, home ~/proj/docs/GUIDE.md, [Draft](file:///home/user/proj/dist/EMAIL_DRAFT.md), [Zip](/s/{tok}/f.zip), [Th](backplane://thread/t1), [Web](https://example.com)."
        );
        let mut nodes = crate::nodes_json(&crate::render(&md_text));
        filter_file_links(&mut nodes, &|_| false);
        let s = serde_json::to_string(&nodes).unwrap();
        // Relative inline code unwraps to plain <code> with copy="path", no <a> wrapper
        assert!(s.contains(r#"{"tag":"code","kids":[{"text":"mech/case_top.stl"}],"copy":"path"}"#), "{s}");
        assert!(s.contains(r#"{"tag":"code","kids":[{"text":"docs/PLACEMENT_GUIDE.md"}],"copy":"path"}"#), "{s}");
        assert!(s.contains(r#"{"tag":"code","kids":[{"text":"dist/EMAIL_DRAFT.md"}],"copy":"path"}"#), "{s}");
        assert!(!s.contains(r#""href":"mech/case_top.stl""#), "{s}");
        assert!(!s.contains(r#""href":"mech/case_base.stl""#), "{s}");
        assert!(!s.contains(r#""href":"docs/PLACEMENT_GUIDE.md""#), "{s}");
        assert!(!s.contains(r#""href":"dist/EMAIL_DRAFT.md""#), "{s}");
        // Absolute, ~/, file://, /s/, backplane://, and https:// links remain clickable
        assert!(s.contains(r#""href":"/home/user/proj/mech/case_top.stl","file":true"#), "{s}");
        assert!(s.contains(r#""href":"~/proj/docs/GUIDE.md","file":true"#), "{s}");
        assert!(s.contains(r#""href":"/home/user/proj/dist/EMAIL_DRAFT.md","file":true"#), "{s}");
        assert!(s.contains(&format!(r#""href":"/s/{tok}/f.zip","file":true"#)), "{s}");
        assert!(s.contains(r#""ref":"backplane://thread/t1""#), "{s}");
        assert!(s.contains(r#""href":"https://example.com","file":false"#), "{s}");
    }
    #[test] fn inline_share_and_blob_images_emit_img_nodes_and_survive_filter() {
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(t(&format!("![diagram](/s/{tok}/foo.png)")), vec![Piece::Img("diagram".into(), format!("/s/{tok}/foo.png"))]);
        assert_eq!(t(&format!("![pic](/s/{tok}/my%20pic.png?inline=1)")), vec![Piece::Img("pic".into(), format!("/s/{tok}/my%20pic.png"))]);
        assert_eq!(t("![b](/blob/abc123)"), vec![Piece::Img("b".into(), "/blob/abc123".into())]);
        assert_eq!(t("![bad](/blob/../secret)"), vec![Piece::Text("![bad](/blob/../secret)".into())]);
        let md_text = format!("See ![chart](/s/{tok}/chart.png).");
        let mut nodes = crate::nodes_json(&crate::render(&md_text));
        filter_file_links(&mut nodes, &|_| false);
        let s = serde_json::to_string(&nodes).unwrap();
        assert!(s.contains(&format!(r#"{{"tag":"img","kids":[],"src":"/s/{tok}/chart.png","alt":"chart"}}"#)), "{s}");
    }
}
