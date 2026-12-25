//! Cross-probing between the chat, Backplane's own viewers and the embedded KiCad (docs/embedded-editors.md, "Cross-probing").
//!
//! - `editor.kicad.select {project | thread, references[], nets[], pins[], zoom, show?: "PCB"|"SCH", from?: "viewer"}`: the names are selected in the
//!   project's open KiCad editors and, unless they came from a viewer tap (which keeps its own probe), lit in Backplane's viewers too (the hub's
//!   board probe, `probe:<root>|<board>`, which every page lights). `show` switches the pane to that editor first. The answer says what KiCad
//!   found: `{kicad, found, not_found, probe}`; `kicad: false` when no KiCad is open for the project (the viewers still light it).
//!   bp.9 runtimes: `kiapi.backplane.embed.SelectItems {kind, references, nets, pins, zoom}` to each open PCB/SCH frame.
//!   bp.8 runtimes: `ShowFrame {kind, item: <first reference>}` (KIWAY cross-probe: select and centre) on the shown editor, or on `show`.
//! - `kicad.names {project | thread}`: the project's reference designators and net names (the board's footprints and nets, the schematic's symbols and
//!   labels, every sheet), for the timeline to make them clickable.
//! - KiCad's `ET_SELECTION_CHANGED` (bp.9, the person's own selection): published as info `kicad.sel.<digest>` and set as the board probe, so the
//!   viewers light it. KiCad's PCB<->SCH cross-probe is KiCad's own (KIWAY), so the other frame is left alone.
use super::{embed, ipc, kserve as ks, project, sexpr};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{borrow::Cow, collections::{BTreeSet, HashMap}, path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock, Weak}};

// Pure rules -----------------------------------------------------------------------------------------------------------------

/// Names to select: reference designators ("U3"), net names ("GND", "/SDA") and pins ("U3.4").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Names { pub references: Vec<String>, pub nets: Vec<String>, pub pins: Vec<String> }

const MAX_NAMES: usize = 256;

/// A reference designator: letters (or `#`) then a number, maybe a unit letter ("U3", "R12", "SW1", "U3A"). Power symbols (`#PWR01`) are not parts.
pub fn is_reference(s: &str) -> bool {
    let b = s.as_bytes();
    let letters = b.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    let digits = b[letters..].iter().take_while(|c| c.is_ascii_digit()).count();
    let tail = &b[letters + digits..];
    (1..=6).contains(&letters) && digits >= 1 && digits <= 6 && tail.len() <= 1 && tail.iter().all(|c| c.is_ascii_uppercase())
}
/// A pin: `<reference>.<pad number>` ("U3.4", "J1.A12").
pub fn is_pin(s: &str) -> bool {
    match s.split_once('.') { Some((r, n)) => is_reference(r) && !n.is_empty() && n.len() <= 16 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), None => false }
}
fn clean_net(s: &str) -> bool { !s.is_empty() && s.len() <= 200 && !s.contains(['\n', '\r', '\0', ';', '\u{1}']) }

fn strings(v: &Value) -> Vec<String> {
    match v { Value::Array(a) => a.iter().filter_map(|x| x.as_str()).map(|x| x.trim().to_string()).collect(), Value::String(s) => vec![s.trim().to_string()], _ => vec![] }
}
fn dedup(v: Vec<String>, ok: impl Fn(&str) -> bool) -> Vec<String> {
    let mut seen = BTreeSet::new();
    v.into_iter().filter(|x| ok(x) && seen.insert(x.clone())).take(MAX_NAMES).collect()
}
/// The names of a request (or an event's `selection`): trimmed, checked, without repeats.
pub fn names_of(p: &Value) -> Names {
    Names {
        references: dedup(strings(&p["references"]), is_reference),
        nets: dedup(strings(&p["nets"]), clean_net),
        pins: dedup(strings(&p["pins"]), is_pin),
    }
}
impl Names {
    pub fn is_empty(&self) -> bool { self.references.is_empty() && self.nets.is_empty() && self.pins.is_empty() }
    pub fn to_json(&self) -> Value { json!({"references": self.references, "nets": self.nets, "pins": self.pins}) }
    /// The part bp.8 can cross-probe (one reference): the first reference, else the first pin's part.
    pub fn first_part(&self) -> Option<String> {
        self.references.first().cloned().or_else(|| self.pins.first().and_then(|p| p.split_once('.')).map(|(r, _)| r.to_string()))
    }
}

/// `show`: "PCB" or "SCH" (also "board"/"schematic"), "" for none.
pub fn show_frame(show: &str) -> &'static str {
    match show.trim().to_ascii_lowercase().as_str() { "pcb" | "board" | "fk_pcb" => "PCB", "sch" | "schematic" | "fk_sch" => "SCH", _ => "" }
}

/// The SelectItems body for one editor (bp.9).
pub fn select_msg(kind: &str, n: &Names, zoom: bool) -> Value {
    json!({"kind": if kind == "SCH" { "FK_SCH" } else { "FK_PCB" }, "references": n.references, "nets": n.nets, "pins": n.pins, "zoom": zoom})
}

/// The editors a selection goes to: the open PCB and SCH frames, the one to show first. bp.8 (one ShowFrame with an item, which also maps
/// it) only the shown one, or the one to show.
pub fn targets(open: &[(String, bool)], show: &str, bp9: bool) -> Vec<&'static str> {
    let has = |k: &str| open.iter().any(|(f, _)| f == k);
    let shown = open.iter().find(|(f, s)| *s && (f == "PCB" || f == "SCH")).map(|(f, _)| if f == "SCH" { "SCH" } else { "PCB" });
    if !bp9 {
        return if !show.is_empty() { vec![if show == "SCH" { "SCH" } else { "PCB" }] } else { shown.into_iter().collect() }
    }
    let mut out: Vec<&'static str> = vec![];
    if show == "SCH" || show == "PCB" { out.push(if show == "SCH" { "SCH" } else { "PCB" }); }
    // the frame on screen next: what the person sees is selected first, the hidden frame after
    if let Some(k) = shown { if has(k) && !out.contains(&k) { out.push(k) } }
    for k in ["PCB", "SCH"] { if has(k) && !out.contains(&k) { out.push(k) } }
    out
}

/// What SelectItems answered, merged over the editors: a name is found when any editor found it, not found when none did.
pub fn merge_found(replies: &[Value]) -> (Names, Names) {
    let mut found = Names::default(); let mut missing = Names::default();
    for r in replies {
        let f = names_of(&r["found"]); let m = names_of(&r["not_found"]);
        found.references.extend(f.references); found.nets.extend(f.nets); found.pins.extend(f.pins);
        missing.references.extend(m.references); missing.nets.extend(m.nets); missing.pins.extend(m.pins);
    }
    let d = |v: Vec<String>| dedup(v, |_| true);
    let found = Names { references: d(found.references), nets: d(found.nets), pins: d(found.pins) };
    let not = |v: Vec<String>, f: &[String]| d(v.into_iter().filter(|x| !f.contains(x)).collect());
    let missing = Names { references: not(missing.references, &found.references), nets: not(missing.nets, &found.nets), pins: not(missing.pins, &found.pins) };
    (found, missing)
}

/// The board probe for names, as kicad.info's text ("title;k=v;..."; screens/plot.rs `card`): a part lights by its `ref` on the board and the
/// schematic; a net by `net` on the board, and on the schematic through the board's drawing (`g=<board key>\u{1}`). "" for nothing.
pub fn probe_text(n: &Names, board_key: &str) -> String {
    let clean = |s: &str| s.replace([';', '\n', '\u{1}'], ",");
    if let Some(r) = n.first_part() {
        let mut t = format!("footprint {};ref={}", clean(&r), clean(&r));
        if let Some(p) = n.pins.iter().find(|p| p.starts_with(&format!("{r}."))) { t.push_str(&format!(";pin={}", clean(p.split_once('.').map(|x| x.1).unwrap_or("")))); }
        return t
    }
    if let Some(net) = n.nets.first() {
        let mut t = format!("net {};net={}", clean(net), clean(net));
        if !board_key.is_empty() { t.push_str(&format!(";g={board_key}\u{1}")); }
        return t
    }
    String::new()
}

fn rel_under(root: &str, path: &str) -> Option<String> {
    let is_sep = |b: u8| b == b'/' || b == b'\\';
    let r = root.trim_end_matches(['/', '\\']);
    if r.is_empty() || path.len() <= r.len() { return None }
    let same = r.bytes().enumerate().all(|(i, a)| {
        let b = path.as_bytes()[i];
        a == b || (is_sep(a) && is_sep(b)) || (i == 0 && r.as_bytes().get(1) == Some(&b':') && a.eq_ignore_ascii_case(&b))
    });
    if !same || !is_sep(path.as_bytes()[r.len()]) { return None }
    Some(path[r.len() + 1..].trim_start_matches(['/', '\\']).replace('\\', "/"))
}

/// The settings that keep a board's probe (present/viewer.rs `probe_key`): for every project root holding the KiCad project, its own board
/// ("<root>|") and the board by its path from the root.
pub fn probe_keys(roots: &[String], pcb: &str) -> Vec<String> {
    let mut out = vec![];
    for r in roots {
        let rt = r.trim_end_matches(['/', '\\']); if rt.is_empty() { continue }
        let Some(rel) = rel_under(rt, pcb) else { continue };
        out.push(format!("probe:{rt}|"));
        if !rel.is_empty() { out.push(format!("probe:{rt}|{rel}")); }
    }
    out
}

/// An ET_SELECTION_CHANGED event: the editor (PCB or SCH) and the person's selection (empty: cleared).
pub fn selection_event(ev: &Value) -> Option<(&'static str, Names)> {
    let ty = &ev["type"];
    if !(ty == "ET_SELECTION_CHANGED" || ty.as_i64() == Some(14)) { return None }
    let kind = embed::kind_of_fk_val(&ev["frame"]["kind"]);
    let kind = if kind == "SCH" { "SCH" } else { "PCB" };
    Some((kind, names_of(&ev["selection"])))
}

// The project's names (`kicad.names`) -----------------------------------------------------------------------------------------
//
// Zero-allocation streaming S-expression scanner over `&[u8]`: skips non-matching top-level forms
// (`segment`, `via`, `zone`, `gr_*`, `wire`, `junction`, `lib_symbols`, ...) and inner sublists
// (`pad`, `fp_*`, `pin`, `polyline`, ...) in a tight byte loop instead of allocating a `Vec<&[u8]>` and
// full `sexpr::Sx` AST trees across 20+ MB boards. Unbalanced or mid-write files (where
// `sexpr::forms` returns `None`) discard partial results for exact parity.

#[inline]
fn sx_skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] <= 32 { i += 1; }
    i
}

#[inline]
fn sx_skip_string(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    let n = b.len();
    while j < n {
        let c = b[j];
        if c == b'"' {
            return Some(j + 1);
        }
        if c == b'\\' {
            j += 2;
        } else {
            j += 1;
        }
    }
    None
}

/// Skip the remainder of a parenthesized list starting right after `(` (depth = 1).
#[inline]
fn sx_skip_list(b: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 1u32;
    let n = b.len();
    while i < n {
        let c = b[i];
        i += 1;
        if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
            if depth == 0 { return Some(i); }
        } else if c == b'"' {
            i = sx_skip_string(b, i - 1)?;
        }
    }
    None
}

#[inline]
fn sx_decode_slice(slice: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(slice) {
        Ok(s) => Cow::Borrowed(s),
        Err(_) => Cow::Owned(sexpr::decode(slice)),
    }
}

fn sx_read_quoted(b: &[u8], i: usize) -> Option<(Cow<'_, str>, usize)> {
    let start = i + 1;
    let n = b.len();
    let mut pos = start;
    while pos < n && b[pos] != b'"' && b[pos] != b'\\' {
        pos += 1;
    }
    if pos >= n { return None; }
    if b[pos] == b'"' {
        return Some((sx_decode_slice(&b[start..pos]), pos + 1));
    }
    let mut acc = b[start..pos].to_vec();
    let mut j = pos;
    let mut closed = false;
    while j < b.len() {
        let c = b[j];
        if c == b'\\' {
            j += 1;
            if j < b.len() {
                acc.push(if b[j] == b'n' { 10 } else { b[j] });
                j += 1;
            }
        } else if c == b'"' {
            j += 1;
            closed = true;
            break;
        } else {
            acc.push(c);
            j += 1;
        }
    }
    if !closed { return None; }
    let s = match String::from_utf8(acc) {
        Ok(s) => s,
        Err(e) => sexpr::decode(e.as_bytes()),
    };
    Some((Cow::Owned(s), j))
}

#[inline]
fn sx_read_atom(b: &[u8], i: usize) -> (Cow<'_, str>, usize) {
    let mut j = i;
    while j < b.len() && b[j] > 32 && !matches!(b[j], b'(' | b')' | b'"') {
        j += 1;
    }
    (sx_decode_slice(&b[i..j]), j)
}

/// Read the head atom of a child list starting right after `(`. Returns `(head_bytes, next_idx)`.
/// If the list does not start with an atom (e.g. `("str" ...)` or `()`), returns `(&[], next_idx)`.
#[inline]
fn sx_child_head(b: &[u8], i: usize) -> (&[u8], usize) {
    let start = sx_skip_ws(b, i);
    if start >= b.len() || matches!(b[start], b'(' | b')' | b'"') {
        return (&[], start);
    }
    let mut j = start;
    while j < b.len() && b[j] > 32 && !matches!(b[j], b'(' | b')' | b'"') {
        j += 1;
    }
    (&b[start..j], j)
}

/// Read the next argument inside a list (not at `)`). A nested list counts as an arg whose text is `""`.
/// Returns `Ok(None)` if `)` is reached, `Ok(Some((text, next_i)))` for an arg, or `Err(())` on unbalanced/unclosed input.
#[inline]
fn sx_next_arg<'a>(b: &'a [u8], i: usize) -> Result<Option<(Cow<'a, str>, usize)>, ()> {
    let i = sx_skip_ws(b, i);
    if i >= b.len() { return Err(()); }
    match b[i] {
        b')' => Ok(None),
        b'(' => {
            let next = sx_skip_list(b, i + 1).ok_or(())?;
            Ok(Some((Cow::Borrowed(""), next)))
        }
        b'"' => {
            let (s, next) = sx_read_quoted(b, i).ok_or(())?;
            Ok(Some((s, next)))
        }
        _ => {
            let (s, next) = sx_read_atom(b, i);
            Ok(Some((s, next)))
        }
    }
}

/// Iterate top-level forms (depth 1 -> 2) in `b`, calling `on_form(head, after_head_pos)` which must
/// consume the rest of the form up to and including its closing `)` and return the next byte index.
/// Returns `true` iff the entire buffer was balanced with no unclosed strings (matching `sexpr::forms`).
fn sx_scan_top(b: &[u8], mut on_form: impl FnMut(&[u8], usize) -> Option<usize>) -> bool {
    let mut i = 0usize;
    let mut depth = 0u32;
    let n = b.len();
    while i < n {
        let c = b[i];
        if c == b'"' {
            let Some(next) = sx_skip_string(b, i) else { return false };
            i = next;
        } else if c == b'(' {
            if depth == 0 {
                depth = 1;
                i += 1;
            } else {
                // depth == 1: top-level form starts at `i`.
                let head_start = i + 1;
                let mut h_end = head_start;
                while h_end < n && b[h_end] > 32 && !matches!(b[h_end], b'(' | b')' | b'"') {
                    h_end += 1;
                }
                let head = &b[head_start..h_end];
                let Some(next) = on_form(head, h_end) else { return false };
                i = next;
            }
        } else if c == b')' {
            if depth == 0 { return false; }
            depth -= 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    depth == 0
}

fn scan_footprint_ref(b: &[u8], mut i: usize) -> Option<(Option<String>, usize)> {
    let mut prop_ref: Option<String> = None;
    let mut fp_text_ref: Option<String> = None;
    loop {
        i = sx_skip_ws(b, i);
        if i >= b.len() { return None; }
        match b[i] {
            b')' => {
                let found = prop_ref.filter(|s| !s.is_empty()).or(fp_text_ref);
                return Some((found, i + 1));
            }
            b'"' => { i = sx_skip_string(b, i)?; }
            b'(' => {
                let (head, after_head) = sx_child_head(b, i + 1);
                if prop_ref.is_none() && head == b"property" {
                    let mut j = after_head;
                    if let Ok(Some((a0, j1))) = sx_next_arg(b, j) {
                        j = j1;
                        if a0 == "Reference" {
                            if let Ok(Some((a1, j2))) = sx_next_arg(b, j) {
                                j = j2;
                                let val = a1.into_owned();
                                let non_empty = !val.is_empty();
                                prop_ref = Some(val);
                                i = sx_skip_list(b, j)?;
                                if non_empty {
                                    // Found non-empty (property "Reference" "..."); skip rest of footprint.
                                    let end = sx_skip_list(b, i)?;
                                    return Some((prop_ref, end));
                                }
                                continue;
                            } else {
                                prop_ref = Some(String::new());
                            }
                        }
                    }
                    i = sx_skip_list(b, j)?;
                } else if fp_text_ref.is_none() && head == b"fp_text" {
                    let mut j = after_head;
                    if let Ok(Some((a0, j1))) = sx_next_arg(b, j) {
                        j = j1;
                        if a0 == "reference" {
                            if let Ok(Some((a1, j2))) = sx_next_arg(b, j) {
                                j = j2;
                                fp_text_ref = Some(a1.into_owned());
                            } else {
                                fp_text_ref = Some(String::new());
                            }
                        }
                    }
                    i = sx_skip_list(b, j)?;
                } else {
                    i = sx_skip_list(b, after_head)?;
                }
            }
            _ => {
                let (_, next) = sx_read_atom(b, i);
                i = next;
            }
        }
    }
}

fn scan_symbol_refs(b: &[u8], mut i: usize, out_refs: &mut Vec<String>) -> Option<usize> {
    let mut any_inst = false;
    let mut prop_ref: Option<String> = None;
    loop {
        i = sx_skip_ws(b, i);
        if i >= b.len() { return None; }
        match b[i] {
            b')' => {
                if !any_inst {
                    if let Some(r) = prop_ref {
                        if is_reference(&r) { out_refs.push(r); }
                    }
                }
                return Some(i + 1);
            }
            b'"' => { i = sx_skip_string(b, i)?; }
            b'(' => {
                let (head, after_head) = sx_child_head(b, i + 1);
                if head == b"instances" {
                    // (instances (project "..." (path "..." (reference "R1") ...)))
                    let mut j = after_head;
                    loop {
                        j = sx_skip_ws(b, j);
                        if j >= b.len() { return None; }
                        match b[j] {
                            b')' => { i = j + 1; break; }
                            b'"' => { j = sx_skip_string(b, j)?; }
                            b'(' => {
                                let (phead, pafter) = sx_child_head(b, j + 1);
                                if phead == b"project" {
                                    let mut k = pafter;
                                    loop {
                                        k = sx_skip_ws(b, k);
                                        if k >= b.len() { return None; }
                                        match b[k] {
                                            b')' => { j = k + 1; break; }
                                            b'"' => { k = sx_skip_string(b, k)?; }
                                            b'(' => {
                                                let (path_head, path_after) = sx_child_head(b, k + 1);
                                                if path_head == b"path" {
                                                    let mut m = path_after;
                                                    let mut got_ref = false;
                                                    loop {
                                                        m = sx_skip_ws(b, m);
                                                        if m >= b.len() { return None; }
                                                        match b[m] {
                                                            b')' => { k = m + 1; break; }
                                                            b'"' => { m = sx_skip_string(b, m)?; }
                                                            b'(' => {
                                                                let (rhead, rafter) = sx_child_head(b, m + 1);
                                                                if !got_ref && rhead == b"reference" {
                                                                    got_ref = true;
                                                                    let mut n = rafter;
                                                                    if let Ok(Some((r, n1))) = sx_next_arg(b, n) {
                                                                        n = n1;
                                                                        if is_reference(&r) {
                                                                            out_refs.push(r.into_owned());
                                                                            any_inst = true;
                                                                        }
                                                                    }
                                                                    m = sx_skip_list(b, n)?;
                                                                } else {
                                                                    m = sx_skip_list(b, rafter)?;
                                                                }
                                                            }
                                                            _ => { let (_, next) = sx_read_atom(b, m); m = next; }
                                                        }
                                                    }
                                                } else {
                                                    k = sx_skip_list(b, path_after)?;
                                                }
                                            }
                                            _ => { let (_, next) = sx_read_atom(b, k); k = next; }
                                        }
                                    }
                                } else {
                                    j = sx_skip_list(b, pafter)?;
                                }
                            }
                            _ => { let (_, next) = sx_read_atom(b, j); j = next; }
                        }
                    }
                } else if prop_ref.is_none() && head == b"property" {
                    let mut j = after_head;
                    if let Ok(Some((a0, j1))) = sx_next_arg(b, j) {
                        j = j1;
                        if a0 == "Reference" {
                            if let Ok(Some((a1, j2))) = sx_next_arg(b, j) {
                                j = j2;
                                prop_ref = Some(a1.into_owned());
                            } else {
                                prop_ref = Some(String::new());
                            }
                        }
                    }
                    i = sx_skip_list(b, j)?;
                } else {
                    i = sx_skip_list(b, after_head)?;
                }
            }
            _ => {
                let (_, next) = sx_read_atom(b, i);
                i = next;
            }
        }
    }
}

fn scan_sheet_file(b: &[u8], mut i: usize) -> Option<(Option<String>, usize)> {
    let mut sf1: Option<String> = None;
    let mut sf2: Option<String> = None;
    loop {
        i = sx_skip_ws(b, i);
        if i >= b.len() { return None; }
        match b[i] {
            b')' => {
                let found = sf1.filter(|s| !s.is_empty()).or(sf2).filter(|s| !s.is_empty());
                return Some((found, i + 1));
            }
            b'"' => { i = sx_skip_string(b, i)?; }
            b'(' => {
                let (head, after_head) = sx_child_head(b, i + 1);
                if head == b"property" {
                    let mut j = after_head;
                    if let Ok(Some((a0, j1))) = sx_next_arg(b, j) {
                        j = j1;
                        if sf1.is_none() && a0 == "Sheetfile" {
                            if let Ok(Some((a1, j2))) = sx_next_arg(b, j) {
                                j = j2;
                                let val = a1.into_owned();
                                let non_empty = !val.is_empty();
                                sf1 = Some(val);
                                i = sx_skip_list(b, j)?;
                                if non_empty {
                                    let end = sx_skip_list(b, i)?;
                                    return Some((sf1, end));
                                }
                                continue;
                            } else {
                                sf1 = Some(String::new());
                            }
                        } else if sf2.is_none() && a0 == "Sheet file" {
                            if let Ok(Some((a1, j2))) = sx_next_arg(b, j) {
                                j = j2;
                                sf2 = Some(a1.into_owned());
                            } else {
                                sf2 = Some(String::new());
                            }
                        }
                    }
                    i = sx_skip_list(b, j)?;
                } else {
                    i = sx_skip_list(b, after_head)?;
                }
            }
            _ => {
                let (_, next) = sx_read_atom(b, i);
                i = next;
            }
        }
    }
}

/// A board's reference designators and net names.
pub fn board_names(b: &[u8], refs: &mut BTreeSet<String>, nets: &mut BTreeSet<String>) {
    let mut local_refs: Vec<String> = Vec::new();
    let mut local_nets: Vec<String> = Vec::new();
    let balanced = sx_scan_top(b, |head, after_head| {
        match head {
            b"footprint" | b"module" => {
                let (r, end) = scan_footprint_ref(b, after_head)?;
                if let Some(r) = r {
                    if is_reference(&r) { local_refs.push(r); }
                }
                Some(end)
            }
            // (net 3 "GND") in KiCad 9 and before, (net "GND") after
            b"net" => {
                let (a0, j1) = match sx_next_arg(b, after_head).ok()? {
                    Some((v, j)) => (v, j),
                    None => return Some(sx_skip_ws(b, after_head) + 1),
                };
                let (chosen, j2) = match sx_next_arg(b, j1).ok()? {
                    Some((a1, j)) => (a1, j),
                    None => (a0, j1),
                };
                if clean_net(&chosen) { local_nets.push(chosen.into_owned()); }
                sx_skip_list(b, j2)
            }
            _ => sx_skip_list(b, after_head),
        }
    });
    if balanced {
        refs.extend(local_refs);
        nets.extend(local_nets);
    }
}

/// A schematic sheet's references and labels, and the sheet files it names (relative to its folder).
pub fn sheet_names(b: &[u8], refs: &mut BTreeSet<String>, nets: &mut BTreeSet<String>) -> Vec<String> {
    let mut local_refs: Vec<String> = Vec::new();
    let mut local_nets: Vec<String> = Vec::new();
    let mut local_subs: Vec<String> = Vec::new();
    let balanced = sx_scan_top(b, |head, after_head| {
        match head {
            b"symbol" => scan_symbol_refs(b, after_head, &mut local_refs),
            b"label" | b"global_label" | b"hierarchical_label" => {
                let (n, j1) = match sx_next_arg(b, after_head).ok()? {
                    Some((v, j)) => (v, j),
                    None => return Some(sx_skip_ws(b, after_head) + 1),
                };
                if clean_net(&n) { local_nets.push(n.into_owned()); }
                sx_skip_list(b, j1)
            }
            b"sheet" => {
                let (f, end) = scan_sheet_file(b, after_head)?;
                if let Some(f) = f { local_subs.push(f); }
                Some(end)
            }
            _ => sx_skip_list(b, after_head),
        }
    });
    if balanced {
        refs.extend(local_refs);
        nets.extend(local_nets);
        local_subs
    } else {
        Vec::new()
    }
}
/// The project's names: its board's and every sheet's (at most 64 sheets).
pub fn project_names(pcb: &str, sch: &str) -> (Vec<String>, Vec<String>) {
    let (mut refs, mut nets) = (BTreeSet::new(), BTreeSet::new());
    if !pcb.is_empty() { if let Ok(b) = std::fs::read(pcb) { board_names(&b, &mut refs, &mut nets); } }
    let mut todo = if sch.is_empty() { vec![] } else { vec![std::path::PathBuf::from(sch)] };
    let mut seen = BTreeSet::new();
    while let Some(p) = todo.pop() {
        if seen.len() >= 64 || !seen.insert(p.clone()) { continue }
        let Ok(b) = std::fs::read(&p) else { continue };
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        for s in sheet_names(&b, &mut refs, &mut nets) { if !s.contains("..") && !s.starts_with(['/', '\\']) && !crate::plat::fs::is_abs(&s) { todo.push(dir.join(s)); } }
    }
    let mut refs: Vec<String> = refs.into_iter().collect(); refs.sort_by(|a, b| super::bom::cmp_ref(a, b));
    (refs, nets.into_iter().collect())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FileCacheKey {
    path: PathBuf,
    is_board: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    mtime_ns: u128,
    len: u64,
}
struct ParsedFile {
    stamp: FileStamp,
    refs: Vec<String>,
    nets: Vec<String>,
    subs: Vec<String>,
}
struct ProjectNamesEntry {
    pcb: String,
    sch: String,
    stamps: Vec<(PathBuf, Option<FileStamp>)>,
    value: Value,
}

struct FilesOfEntry {
    files: Option<project::Files>,
    watch_stamps: Vec<(PathBuf, Option<FileStamp>)>,
    watch_exists: Vec<(PathBuf, bool)>,
    expires_at: Option<std::time::Instant>,
}
const FILE_NAMES_CAP: usize = 512;
const PROJECT_NAMES_CAP: usize = 64;
const FILES_OF_CAP: usize = 128;
const FILES_OF_NEG_TTL: std::time::Duration = std::time::Duration::from_secs(5);
static FILE_NAMES: OnceLock<Mutex<HashMap<FileCacheKey, Arc<ParsedFile>>>> = OnceLock::new();
static NAMES: OnceLock<Mutex<HashMap<String, ProjectNamesEntry>>> = OnceLock::new();
static FILES_OF: OnceLock<Mutex<HashMap<String, FilesOfEntry>>> = OnceLock::new();
#[cfg(test)]
static XPROBE_PARSE_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
thread_local! {
    // files_of walks synchronously. Other tests can look up unrelated projects in parallel.
    static XPROBE_FILES_WALK_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn file_stamp(p: &Path) -> Option<FileStamp> {
    let m = std::fs::metadata(p).ok()?;
    let mtime_ns = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    Some(FileStamp { mtime_ns, len: m.len() })
}

fn cached_parse_file(path: &Path, is_board: bool) -> (Option<FileStamp>, Option<Arc<ParsedFile>>) {
    let Some(stamp) = file_stamp(path) else { return (None, None) };
    let key = FileCacheKey { path: path.to_path_buf(), is_board };
    let cache = FILE_NAMES.get_or_init(Default::default);
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if hit.stamp == stamp {
            return (Some(stamp), Some(Arc::clone(hit)));
        }
    }
    let Ok(b) = std::fs::read(path) else { return (Some(stamp), None) };
    #[cfg(test)]
    XPROBE_PARSE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (mut refs, mut nets) = (BTreeSet::new(), BTreeSet::new());
    let subs = if is_board {
        board_names(&b, &mut refs, &mut nets);
        Vec::new()
    } else {
        sheet_names(&b, &mut refs, &mut nets)
    };
    let parsed = Arc::new(ParsedFile {
        stamp,
        refs: refs.into_iter().collect(),
        nets: nets.into_iter().collect(),
        subs,
    });
    {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= FILE_NAMES_CAP && !g.contains_key(&key) {
            g.clear();
        }
        g.insert(key, Arc::clone(&parsed));
    }
    (Some(stamp), Some(parsed))
}

/// `kicad.names`' answer for a project, kept while its board, root sheet, and all discovered sub-sheets are unchanged.
/// When one file changes, unchanged files reuse the per-file parse cache instead of re-parsing the whole project.
pub fn names_answer(files: &project::Files) -> Value {
    let cache = NAMES.get_or_init(Default::default);
    if let Some(cached) = {
        let g = cache.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&files.pro).and_then(|e| {
            if e.pcb == files.pcb && e.sch == files.sch {
                Some((e.stamps.clone(), e.value.clone()))
            } else {
                None
            }
        })
    } {
        if cached.0.iter().all(|(p, st)| file_stamp(p) == *st) {
            return cached.1;
        }
    }
    let (mut refs, mut nets) = (BTreeSet::new(), BTreeSet::new());
    let mut stamps: Vec<(PathBuf, Option<FileStamp>)> = Vec::new();
    if !files.pcb.is_empty() {
        let p = PathBuf::from(&files.pcb);
        let (st, parsed) = cached_parse_file(&p, true);
        stamps.push((p, st));
        if let Some(pf) = parsed {
            refs.extend(pf.refs.iter().cloned());
            nets.extend(pf.nets.iter().cloned());
        }
    }
    let mut todo = if files.sch.is_empty() { vec![] } else { vec![PathBuf::from(&files.sch)] };
    let mut seen = BTreeSet::new();
    while let Some(p) = todo.pop() {
        if seen.len() >= 64 || !seen.insert(p.clone()) { continue }
        let (st, parsed) = cached_parse_file(&p, false);
        stamps.push((p.clone(), st));
        let Some(pf) = parsed else { continue };
        refs.extend(pf.refs.iter().cloned());
        nets.extend(pf.nets.iter().cloned());
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        for s in &pf.subs {
            if !s.contains("..") && !s.starts_with(['/', '\\']) && !crate::plat::fs::is_abs(s) {
                todo.push(dir.join(s));
            }
        }
    }
    let mut refs: Vec<String> = refs.into_iter().collect();
    refs.sort_by(|a, b| super::bom::cmp_ref(a, b));
    let nets: Vec<String> = nets.into_iter().collect();
    let v = json!({"pro": files.pro, "pcb": files.pcb, "sch": files.sch, "references": refs, "nets": nets});
    {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= PROJECT_NAMES_CAP && !g.contains_key(&files.pro) {
            g.clear();
        }
        g.insert(files.pro.clone(), ProjectNamesEntry {
            pcb: files.pcb.clone(),
            sch: files.sch.clone(),
            stamps,
            value: v.clone(),
        });
    }
    v
}

// Hub side ------------------------------------------------------------------------------------------------------------------------

static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);

pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap() = Some(Arc::downgrade(hub));
    hub.register_rpc(Arc::new(XprobeRpc));
}

fn files_of_watch_stamps(raw: &str, files: &project::Files, cfg: &Value) -> (Vec<(PathBuf, Option<FileStamp>)>, Vec<(PathBuf, bool)>) {
    let mut paths: Vec<PathBuf> = Vec::with_capacity(8);
    let pcb_p = (!files.pcb.is_empty()).then(|| PathBuf::from(&files.pcb));
    let sch_p = (!files.sch.is_empty()).then(|| PathBuf::from(&files.sch));
    let is_board_or_sheet = |p: &Path| {
        pcb_p.as_deref() == Some(p) || sch_p.as_deref() == Some(p)
    };
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !is_board_or_sheet(&p) && !paths.contains(&p) {
            paths.push(p);
        }
    };
    let raw_p = PathBuf::from(raw);
    push_unique(raw_p.clone());
    if raw_p.is_dir() {
        push_unique(raw_p.join(".backplane.json"));
    } else if let Some(parent) = raw_p.parent() {
        push_unique(parent.to_path_buf());
    }
    let pro_p = PathBuf::from(&files.pro);
    if let Some(pro_dir) = pro_p.parent() {
        push_unique(pro_dir.to_path_buf());
        push_unique(pro_dir.join(".backplane.json"));
        // Also watch intermediate directories strictly between `raw` and `pro_dir` (e.g. `boards/`).
        // Never walk above `raw_p`, otherwise unrelated writes in parent dirs (like `$HOME` or `$BP_TMP`) invalidate the cache.
        if raw_p.is_dir() && pro_dir != raw_p.as_path() && pro_dir.starts_with(&raw_p) {
            let mut cur = pro_dir.parent();
            for _ in 0..4 {
                let Some(d) = cur else { break };
                push_unique(d.to_path_buf());
                if d == raw_p.as_path() { break }
                cur = d.parent();
            }
        }
    }
    push_unique(pro_p.clone());
    // Only explicit paths can be selected without existing. For discovered files keep
    // the walk's answer so a later create/delete cannot validate a stale selection.
    let mut exists = Vec::with_capacity(2);
    let kicad = files.pro.ends_with(".kicad_pro");
    for (selected, key, ext) in [(pcb_p, "pcb", "kicad_pcb"), (sch_p, "schematic", "kicad_sch")] {
        if !kicad || cfg[key].as_str().is_some_and(|s| !s.is_empty()) {
            if let Some(path) = selected {
                let present = path.is_file();
                exists.push((path, present));
            }
        } else {
            match selected {
                Some(path) => exists.push((path, true)),
                None => exists.push((pro_p.with_extension(ext), false)),
            }
        }
    }
    let stamps = paths.into_iter().map(|p| { let st = file_stamp(&p); (p, st) }).collect();
    (stamps, exists)
}

fn files_of_neg_watch_stamps(raw: &str) -> Vec<(PathBuf, Option<FileStamp>)> {
    let mut paths: Vec<PathBuf> = Vec::with_capacity(8);
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !paths.contains(&p) {
            paths.push(p);
        }
    };
    let raw_p = PathBuf::from(raw);
    push_unique(raw_p.clone());
    if raw_p.is_dir() {
        push_unique(raw_p.join(".backplane.json"));
        for sub in ["boards", "hw", "pcb", "kicad"] {
            push_unique(raw_p.join(sub));
        }
    } else if let Some(parent) = raw_p.parent() {
        push_unique(parent.to_path_buf());
        push_unique(parent.join(".backplane.json"));
    }
    paths.into_iter().map(|p| { let st = file_stamp(&p); (p, st) }).collect()
}

/// The KiCad project's files, from any path in it (main's canonical copy).
/// Mtime-validated cache avoids walking the project directory on every periodic `kicad.names` call
/// (including negative results for non-KiCad repos, validated by root/boards dir mtimes + short TTL)
/// while immediately detecting added/removed/edited `.kicad_pro`/`.kicad_pcb`/`.kicad_sch` or `.backplane.json`.
pub fn files_of(path: &str) -> Option<project::Files> {
    let cache = FILES_OF.get_or_init(Default::default);
    if let Some((watch_stamps, watch_exists, files, expires_at)) = {
        let g = cache.lock().unwrap_or_else(|e| e.into_inner());
        g.get(path).map(|e| (e.watch_stamps.clone(), e.watch_exists.clone(), e.files.clone(), e.expires_at))
    } {
        let fresh = expires_at.map_or(true, |exp| std::time::Instant::now() < exp);
        if fresh
            && watch_stamps.iter().all(|(p, st)| file_stamp(p) == *st)
            && watch_exists.iter().all(|(p, ex)| p.is_file() == *ex)
        {
            return files;
        }
    }
    #[cfg(test)]
    XPROBE_FILES_WALK_COUNT.set(XPROBE_FILES_WALK_COUNT.get() + 1);
    let pro = ipc::pro_of(path);
    if pro.is_empty() {
        let watch_stamps = files_of_neg_watch_stamps(path);
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= FILES_OF_CAP && !g.contains_key(path) {
            g.clear();
        }
        g.insert(path.to_string(), FilesOfEntry {
            files: None,
            watch_stamps,
            watch_exists: Vec::new(),
            expires_at: Some(std::time::Instant::now() + FILES_OF_NEG_TTL),
        });
        return None;
    }
    let norm = |s: &str| {
        let mut n = s.replace('\\', "/");
        if n.len() >= 2 && n.as_bytes()[0].is_ascii_alphabetic() && n.as_bytes()[1] == b':' { n.make_ascii_lowercase(); }
        n
    };
    let dir = Path::new(&pro).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
    let (mut f, mut cfg) = project::read_with_config(&dir, project::backend());
    if f.pro.is_empty() || norm(&f.pro) != norm(&pro) {
        cfg = Value::Null;
        let p = Path::new(&pro);
        let (pcb, sch) = (p.with_extension("kicad_pcb"), p.with_extension("kicad_sch"));
        f = project::Files { pro: pro.clone(), pcb: if pcb.is_file() { pcb.to_string_lossy().into() } else { String::new() }, sch: if sch.is_file() { pcb_or_sch_str(&sch) } else { String::new() }, all: vec![] };
    }
    let (watch_stamps, watch_exists) = files_of_watch_stamps(path, &f, &cfg);
    {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= FILES_OF_CAP && !g.contains_key(path) {
            g.clear();
        }
        g.insert(path.to_string(), FilesOfEntry { files: Some(f.clone()), watch_stamps, watch_exists, expires_at: None });
    }
    Some(f)
}
fn pcb_or_sch_str(p: &Path) -> String { p.to_string_lossy().into() }

/// The path a request names: `project` (or `path`), else the design root of `thread` (its project's root; a worktree's main copy).
async fn named_path(hub: &Arc<Hub>, p: &Value) -> String {
    let raw = p["project"].as_str().or_else(|| p["path"].as_str()).unwrap_or("");
    if !raw.is_empty() { return raw.to_string() }
    let tid = p["thread"].as_str().unwrap_or(""); if tid.is_empty() { return String::new() }
    let m = hub.model().await;
    let Some(t) = m.threads.get(tid) else { return String::new() };
    if !t.worktree.is_empty() { return super::canonical::design_root(&t.worktree) }
    m.projects.get(&t.project).filter(|p| !p.removed).map(|p| p.root.clone()).unwrap_or_default()
}

async fn roots(hub: &Arc<Hub>) -> Vec<String> { let m = hub.model().await; m.projects.values().filter(|p| !p.removed).map(|p| p.root.clone()).collect() }

/// The board probe set for every root holding the project (the viewers light it).
async fn set_probe(hub: &Arc<Hub>, files: &project::Files, n: &Names) -> String {
    let rs = roots(hub).await;
    let board_key = rs.iter().find(|r| !files.pcb.is_empty() && rel_under(r, &files.pcb).is_some()).map(|r| format!("0|{}|{}", r.trim_end_matches(['/', '\\']), files.pcb)).unwrap_or_default();
    let text = probe_text(n, &board_key);
    let at = crate::hub::now_ms() / 1000;
    let anchor = if files.pcb.is_empty() { files.sch.clone() } else { files.pcb.clone() };
    let batch: Vec<Value> = probe_keys(&rs, &anchor).into_iter().map(|k| json!({"$":"SettingSet","key":k,"value":text,"at":at})).collect();
    if !batch.is_empty() { let _ = hub.commit_many(&batch).await; }
    text
}

/// BACKPLANE_HUB_TIMING=1: each cross-probe's steps (ms from the request) as one `HUB_TIMING` line on stderr, for the real-use measurements.
pub struct Steps { t0: std::time::Instant, marks: Vec<(String, u128)> }
impl Steps {
    pub fn new() -> Self { Steps { t0: std::time::Instant::now(), marks: vec![] } }
    pub fn mark(&mut self, what: &str) { self.marks.push((what.to_string(), self.t0.elapsed().as_millis())) }
    pub fn print(&self, what: &str) {
        if std::env::var("BACKPLANE_HUB_TIMING").map_or(true, |v| v.is_empty() || v == "0") { return }
        eprintln!("HUB_TIMING {}", json!({"what": what, "steps": self.marks.iter().map(|(k, ms)| json!([k, ms])).collect::<Vec<_>>()}));
    }
}

/// The open frames of the project's GUI KiCad: (kind, shown).
async fn open_frames(route: &embed::GuiRoute) -> Vec<(String, bool)> {
    let o = embed::gui_call(route, "kiapi.backplane.embed.GetFrames", json!({})).await;
    if !o["ok"].as_bool().unwrap_or(false) { return vec![] }
    embed::parse_get_frames(&o["message"]).2.into_iter().map(|f| (f.kind, f.shown)).collect()
}

/// Whether the GUI's runtime has bp.9's SelectItems.
pub(crate) fn has_select_items(route: &embed::GuiRoute) -> bool {
    route.mode == "fork" && !route.desc.is_empty() && super::proto::load(&route.desc).has_own("kiapi.backplane.embed.SelectItems")
}

/// Select `n` in the project's open KiCad: Ok({kicad, found, not_found, via}); kicad false when none is open.
pub async fn select_in_kicad(pro: &str, n: &Names, zoom: bool, show: &str) -> Result<Value, String> { select_in_kicad_steps(pro, n, zoom, show, false, &mut Steps::new()).await }
async fn select_in_kicad_steps(pro: &str, n: &Names, zoom: bool, show: &str, quick: bool, st: &mut Steps) -> Result<Value, String> {
    let Some(route) = embed::gui_route(pro) else { return Ok(json!({"kicad": false})) };
    let bp9 = has_select_items(&route);
    let open = if route.mode == "fork" { open_frames(&route).await } else { vec![] };
    st.mark("frames");
    if !show.is_empty() && bp9 { embed::show_for(pro, show, "").await?; st.mark("shown"); }
    if !bp9 {
        // bp.8 (and stock): ShowFrame's item cross-probes one part through KIWAY (select and centre); a net or nothing found is not selected
        let item = n.first_part();
        let target = targets(&open, show, false).first().copied().unwrap_or("");
        if route.mode != "fork" || target.is_empty() {
            if !show.is_empty() { embed::show_for(pro, show, "").await?; }
            return Ok(json!({"kicad": true, "via": "none", "found": Names::default().to_json(), "not_found": n.to_json()}))
        }
        embed::show_for(pro, target, item.as_deref().unwrap_or("")).await?;
        let found = Names { references: item.clone().into_iter().collect(), ..Default::default() };
        let mut rest = n.clone(); rest.references.retain(|r| Some(r) != item.as_ref());
        return Ok(json!({"kicad": true, "via": "ShowFrame", "frames": [target], "found": found.to_json(), "not_found": rest.to_json()}))
    }
    let mut replies = vec![]; let mut sent = vec![];
    let all = targets(&open, show, true);
    // quick (a person's press in a panel): the answer as soon as the frame on screen has it; the hidden frames are selected after, unanswered
    let (now, later): (Vec<&'static str>, Vec<&'static str>) = if quick && all.len() > 1 { (all[..1].to_vec(), all[1..].to_vec()) } else { (all, vec![]) };
    if !later.is_empty() {
        let (route, msg_of) = (route.clone(), later.iter().map(|k| (*k, select_msg(k, n, zoom))).collect::<Vec<_>>());
        tokio::spawn(async move { for (_, m) in msg_of { let _ = embed::gui_call(&route, "kiapi.backplane.embed.SelectItems", m).await; } });
    }
    for kind in now {
        let mut tries = 0;
        loop {
            let o = embed::gui_call(&route, "kiapi.backplane.embed.SelectItems", select_msg(kind, n, zoom)).await;
            st.mark(&format!("select {kind}"));
            if o["ok"].as_bool().unwrap_or(false) { replies.push(o["message"].clone()); sent.push(kind); break }
            let st = o["status"].as_str().unwrap_or("");
            if st == "AS_BUSY" { return Err(format!("KiCad is busy: {}", o["error"].as_str().unwrap_or("a dialog is open"))) }
            // a frame not open yet answers AS_UNHANDLED; AS_NOT_READY while it opens
            if st == "AS_NOT_READY" && tries < 5 { tries += 1; tokio::time::sleep(std::time::Duration::from_millis(150)).await; continue }
            break
        }
    }
    let (found, missing) = if replies.is_empty() { (Names::default(), n.clone()) } else { merge_found(&replies) };
    Ok(json!({"kicad": true, "via": "SelectItems", "frames": sent, "later": later, "found": found.to_json(), "not_found": missing.to_json()}))
}

/// KiCad's ET_SELECTION_CHANGED (the person's selection in the PCB or schematic editor): info `kicad.sel.<digest>` and the board probe.
pub fn kicad_selected(pro: &str, ev: &Value) {
    let Some((kind, n)) = selection_event(ev) else { return };
    let Some(hub) = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade) else { return };
    let pro = pro.to_string();
    tokio::spawn(async move {
        let Some(files) = files_of(&pro) else { return };
        let probe = set_probe(&hub, &files, &n).await;
        let v = json!({"project": pro, "frame": kind, "selection": n.to_json(), "probe": probe, "at": crate::hub::now_ms()});
        hub.set_info(&format!("kicad.sel.{}", ks::digest(&pro)), &v.to_string()).await;
    });
}

/// `editor.kicad.select` from anywhere in the hub (the MCP tool `kicad_select`): KiCad's selection, and the viewers' probe unless `from_viewer`.
pub async fn select(hub: &Arc<Hub>, p: &Value) -> Result<Value, String> {
    let raw = named_path(hub, p).await; let raw = raw.as_str();
    if !crate::plat::fs::is_abs(raw) { return Err("project must be an absolute path (.kicad_pro, .kicad_pcb, .kicad_sch, or project folder)".into()) }
    let Some(files) = files_of(raw) else { return Err(format!("no KiCad project (.kicad_pro) found for {raw}")) };
    let root = Path::new(&files.pro).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
    if !super::known_root(hub, &root, "").await { return Err(format!("{} is not in a project this hub knows", files.pro)) }
    let n = names_of(p);
    let show = show_frame(p["show"].as_str().unwrap_or(""));
    if n.is_empty() && show.is_empty() { return Err("nothing to select: give references (U3), nets (GND) or pins (U3.4)".into()) }
    let zoom = p["zoom"].as_bool().unwrap_or(true);
    let mut st = Steps::new(); st.mark("checked");
    let probe = if p["from"] == "viewer" { String::new() } else { set_probe(hub, &files, &n).await };
    st.mark("probe");
    // `quick`: a person's press (the panels): answered once the shown frame has it; agents (kicad_select) get every frame's found/not_found
    let quick = p["quick"].as_bool().unwrap_or(false);
    let mut out = select_in_kicad_steps(&files.pro, &n, zoom, show, quick, &mut st).await?;
    st.print("editor.kicad.select");
    out["project"] = json!(files.pro); out["probe"] = json!(probe);
    Ok(out)
}

pub struct XprobeRpc;
impl RpcHandler for XprobeRpc {
    fn methods(&self) -> &'static [&'static str] { &["editor.kicad.select", "kicad.names"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let reply = |r: Result<Value, String>| match r {
                Ok(v) => { let mut o = json!({"t":"reply","id":id,"ok":true}); if let Some(m) = v.as_object() { for (k, x) in m { o[k] = x.clone(); } } vec![o] }
                Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
            };
            match method {
                "editor.kicad.select" => {
                    if crate::copy::on() { return reply(Err("a hub on a copied log (BACKPLANE_COPY=1) does not control GUI KiCad".into())) }
                    reply(select(hub, p).await)
                }
                "kicad.names" => {
                    let raw = named_path(hub, p).await;
                    if raw.is_empty() { return reply(Ok(json!({"references": [], "nets": [], "pro": "", "thread": p["thread"]}))) }
                    if !crate::plat::fs::is_abs(&raw) { return reply(Err("project must be an absolute path".into())) }
                    let raw_fs = raw.clone();
                    let Some(files) = tokio::task::spawn_blocking(move || files_of(&raw_fs)).await.ok().flatten() else {
                        return reply(Ok(json!({"references": [], "nets": [], "pro": ""})))
                    };
                    let root = Path::new(&files.pro).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
                    if !super::known_root(hub, &root, "").await { return reply(Err(format!("{} is not in a project this hub knows", files.pro))) }
                    let mut v = tokio::task::spawn_blocking(move || names_answer(&files)).await.unwrap_or_else(|_| json!({}));
                    v["project"] = json!(raw); v["thread"] = p["thread"].clone();
                    reply(Ok(v))
                }
                _ => reply(Err("unknown method".into())),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn names_answer_per_file_cache_detects_pcb_root_and_subsheet_edits() {
        let d = crate::plat::tmp::dir("xprobe-per-file-cache");
        let pro = d.join("proj.kicad_pro");
        let pcb = d.join("proj.kicad_pcb");
        let sch = d.join("proj.kicad_sch");
        let sub_a = d.join("sub_a.kicad_sch");
        let sub_b = d.join("sub_b.kicad_sch");
        std::fs::write(&pro, "{}").unwrap();
        std::fs::write(&pcb, r#"(kicad_pcb (net 1 "GND") (footprint "R_0603" (property "Reference" "R1")))"#).unwrap();
        std::fs::write(&sch, r#"(kicad_sch (symbol (property "Reference" "U1")) (label "SDA")
  (sheet (property "Sheetfile" "sub_a.kicad_sch"))
  (sheet (property "Sheetfile" "sub_b.kicad_sch")))"#).unwrap();
        std::fs::write(&sub_a, r#"(kicad_sch (symbol (property "Reference" "C1")) (hierarchical_label "NET_A"))"#).unwrap();
        std::fs::write(&sub_b, r#"(kicad_sch (symbol (property "Reference" "L1")) (hierarchical_label "NET_B"))"#).unwrap();
        let files = project::Files {
            pro: pro.to_string_lossy().into(),
            pcb: pcb.to_string_lossy().into(),
            sch: sch.to_string_lossy().into(),
            all: vec![],
        };

        // 1. Cold call parses all 4 files (pcb + root sch + sub_a + sub_b)
        let c0 = XPROBE_PARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        let v1 = names_answer(&files);
        let c1 = XPROBE_PARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(c1 - c0, 4, "cold call should parse all 4 files");
        assert_eq!(v1["references"], json!(["C1", "L1", "R1", "U1"]));
        assert_eq!(v1["nets"], json!(["GND", "NET_A", "NET_B", "SDA"]));

        // 2. Warm call parses 0 files
        let v2 = names_answer(&files);
        let c2 = XPROBE_PARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(c2 - c1, 0, "warm call should parse 0 files");
        assert_eq!(v2, v1);

        // 3. Edit ONLY sub_a (root sch and pcb unchanged!): must detect edit and re-parse ONLY 1 file
        std::fs::write(&sub_a, r#"(kicad_sch (symbol (property "Reference" "C1")) (symbol (property "Reference" "R99")) (hierarchical_label "NET_A") (hierarchical_label "NET_NEW"))"#).unwrap();
        let v3 = names_answer(&files);
        let c3 = XPROBE_PARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(c3 - c2, 1, "sub-sheet edit should re-parse ONLY the 1 changed sub-sheet");
        assert_eq!(v3["references"], json!(["C1", "L1", "R1", "R99", "U1"]));
        assert_eq!(v3["nets"], json!(["GND", "NET_A", "NET_B", "NET_NEW", "SDA"]));

        // 4. Edit ONLY pcb: must re-parse ONLY 1 file
        std::fs::write(&pcb, r#"(kicad_pcb (net 1 "GND") (footprint "R_0603" (property "Reference" "R1")) (footprint "C_0402" (property "Reference" "C77")))"#).unwrap();
        let v4 = names_answer(&files);
        let c4 = XPROBE_PARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(c4 - c3, 1, "pcb edit should re-parse ONLY the pcb");
        assert_eq!(v4["references"], json!(["C1", "C77", "L1", "R1", "R99", "U1"]));

        // 5. Edit ONLY root sch: must re-parse ONLY 1 file
        std::fs::write(&sch, r#"(kicad_sch (symbol (property "Reference" "U1")) (symbol (property "Reference" "U55")) (label "SDA")
  (sheet (property "Sheetfile" "sub_a.kicad_sch"))
  (sheet (property "Sheetfile" "sub_b.kicad_sch")))"#).unwrap();
        let v5 = names_answer(&files);
        let c5 = XPROBE_PARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(c5 - c4, 1, "root sheet edit should re-parse ONLY the root sheet");
        assert_eq!(v5["references"], json!(["C1", "C77", "L1", "R1", "R99", "U1", "U55"]));

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test] fn streaming_board_and_sheet_names_exact_parity_with_sexpr_parse() {
        fn ref_board_names(b: &[u8], refs: &mut BTreeSet<String>, nets: &mut BTreeSet<String>) {
            for f in sexpr::forms(b).unwrap_or_default() {
                if !matches!(super::super::schematic::head(f), b"footprint" | b"module" | b"net") { continue }
                let x = sexpr::parse(f);
                match x.name() {
                    "footprint" | "module" => {
                        let r = super::super::board::prop(&x, "Reference");
                        let r = if r.is_empty() { x.all("fp_text").find(|t| t.arg(0) == "reference").map(|t| t.arg(1)).unwrap_or("") } else { r };
                        if is_reference(r) { refs.insert(r.to_string()); }
                    }
                    "net" => { let n = if x.args().len() >= 2 { x.arg(1) } else { x.arg(0) }; if clean_net(n) { nets.insert(n.to_string()); } }
                    _ => {}
                }
            }
        }
        fn ref_sheet_names(b: &[u8], refs: &mut BTreeSet<String>, nets: &mut BTreeSet<String>) -> Vec<String> {
            let mut subs = vec![];
            for f in sexpr::forms(b).unwrap_or_default() {
                if !matches!(super::super::schematic::head(f), b"symbol" | b"label" | b"global_label" | b"hierarchical_label" | b"sheet") { continue }
                let x = sexpr::parse(f);
                match x.name() {
                    "symbol" => {
                        let mut any = false;
                        for inst in x.all("instances") { for p in inst.all("project") { for path in p.all("path") { let r = path.get("reference").arg(0); if is_reference(r) { refs.insert(r.to_string()); any = true; } } } }
                        if !any { let r = super::super::board::prop(&x, "Reference"); if is_reference(r) { refs.insert(r.to_string()); } }
                    }
                    "label" | "global_label" | "hierarchical_label" => { let n = x.arg(0); if clean_net(n) { nets.insert(n.to_string()); } }
                    "sheet" => { let f = super::super::schematic::sheet_prop(&x, "Sheetfile", "Sheet file"); if !f.is_empty() { subs.push(f.to_string()); } }
                    _ => {}
                }
            }
            subs
        }

        let pcb = br##"(kicad_pcb (version 20241229)
  (net 0 "")
  (net 1 "GND")
  (net 2 "/I2C/SDA\"_\\line")
  (net "VBUS_K10")
  (net UNQUOTED_NET)
  (segment (start 1 2) (end 3 4) (width 0.25) (layer "F.Cu") (net 1))
  (via (at 1 2) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 1))
  (zone (net 1) (net_name "GND") (polygon (pts (xy 0 0) (xy 10 0) (xy 10 10))))
  (footprint "R_0603" (layer "F.Cu") (property "Value" "10k") (property "Reference" "R12") (pad "1" smd rect (net 1 "GND")))
  (footprint "C_0402" (layer "F.Cu") (property "Reference" "") (fp_text reference "C99" (at 0 0)))
  (module "SOT-23" (layer "F.Cu") (fp_text value "BSS138") (fp_text reference "Q1") (pad "1" smd rect))
  (footprint "PWR" (layer "F.Cu") (property "Reference" "#PWR01"))
  (footprint "MULTI" (layer "F.Cu") (property "Reference" "U3A") (property "Reference" "U99"))
)"##;
        let (mut r_new, mut n_new) = (BTreeSet::new(), BTreeSet::new());
        let (mut r_old, mut n_old) = (BTreeSet::new(), BTreeSet::new());
        board_names(pcb, &mut r_new, &mut n_new);
        ref_board_names(pcb, &mut r_old, &mut n_old);
        assert_eq!(r_new, r_old);
        assert_eq!(n_new, n_old);
        assert!(r_new.contains("R12") && r_new.contains("C99") && r_new.contains("Q1") && r_new.contains("U3A"));
        assert!(!r_new.contains("U99") && !r_new.contains("#PWR01"));
        assert!(n_new.contains("GND") && n_new.contains("VBUS_K10") && n_new.contains("UNQUOTED_NET"));

        let sch = br##"(kicad_sch (version 20231120)
  (lib_symbols (symbol "Device:R" (property "Reference" "R999")))
  (wire (pts (xy 0 0) (xy 10 0)))
  (junction (at 0 0))
  (symbol (lib_id "Device:R") (property "Reference" "R1")
    (instances (project "p" (path "/a" (reference "R10A") (unit 1)) (path "/b" (reference "R10B") (unit 1)))))
  (symbol (lib_id "Device:C") (property "Reference" "C7")
    (instances (project "p" (path "/c" (reference "#PWR02")))))
  (symbol (lib_id "Device:L") (property "Reference" "L3"))
  (label "SCL" (at 0 0 0))
  (global_label "NET_\"ESC\"_\\1" (shape input))
  (hierarchical_label HIER_ATOM (shape output))
  (sheet (property "Sheetname" "a") (property "Sheetfile" "sub_a.kicad_sch"))
  (sheet (property "Sheet name" "b") (property "Sheet file" "sub_b.kicad_sch"))
  (sheet (property "Sheetfile" "") (property "Sheet file" "fallback.kicad_sch"))
)"##;
        let (mut sr_new, mut sn_new) = (BTreeSet::new(), BTreeSet::new());
        let (mut sr_old, mut sn_old) = (BTreeSet::new(), BTreeSet::new());
        let subs_new = sheet_names(sch, &mut sr_new, &mut sn_new);
        let subs_old = ref_sheet_names(sch, &mut sr_old, &mut sn_old);
        assert_eq!(sr_new, sr_old);
        assert_eq!(sn_new, sn_old);
        assert_eq!(subs_new, subs_old);
        assert!(sr_new.contains("R10A") && sr_new.contains("R10B") && sr_new.contains("C7") && sr_new.contains("L3"));
        assert!(!sr_new.contains("R1") && !sr_new.contains("R999"));
        assert_eq!(subs_new, vec!["sub_a.kicad_sch", "sub_b.kicad_sch", "fallback.kicad_sch"]);

        // Truncated / unbalanced files must discard partial results (exact parity with sexpr::forms == None).
        for bad in [
            &b"(kicad_pcb (net 1 \"GND\") (footprint \"R\" (property \"Reference\" \"R1\"))"[..],
            &b"(kicad_pcb (net 1 \"GND\") (footprint \"R\" (property \"Reference\" \"R1\")) \"unclosed)"[..],
            &b"(kicad_pcb (net 1 \"GND\")))"[..],
        ] {
            let (mut r1, mut n1) = (BTreeSet::new(), BTreeSet::new());
            board_names(bad, &mut r1, &mut n1);
            assert!(r1.is_empty() && n1.is_empty(), "unbalanced board must yield empty");
            let s1 = sheet_names(bad, &mut r1, &mut n1);
            assert!(r1.is_empty() && n1.is_empty() && s1.is_empty(), "unbalanced sheet must yield empty");
        }
    }

    #[test]
    fn files_of_caches_configured_paths_before_the_files_exist() {
        let d = crate::plat::tmp::dir("xprobe-configured");
        std::fs::write(d.join("b.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join(".backplane.json"), r#"{"pcb":"new.kicad_pcb","schematic":"new.kicad_sch"}"#).unwrap();
        let dir = d.to_str().unwrap();
        let files = files_of(dir).unwrap();
        assert_eq!(Path::new(&files.pcb), d.join("new.kicad_pcb"));
        assert_eq!(Path::new(&files.sch), d.join("new.kicad_sch"));
        let walks = XPROBE_FILES_WALK_COUNT.get();
        assert_eq!(files_of(dir).unwrap(), files);
        assert_eq!(XPROBE_FILES_WALK_COUNT.get(), walks);
    }

    #[test]
    fn files_of_watches_the_board_and_sheet_as_seen_during_the_walk() {
        let d = crate::plat::tmp::dir("xprobe-walk-stamps");
        let pcb = d.join("b.kicad_pcb");
        let sch = d.join("b.kicad_sch");
        std::fs::write(d.join("b.kicad_pro"), "{}").unwrap();
        std::fs::write(&pcb, "").unwrap();
        let dir = d.to_str().unwrap();
        let files = project::read(dir);
        std::fs::remove_file(&pcb).unwrap();
        std::fs::write(&sch, "").unwrap();
        let (_, exists) = files_of_watch_stamps(dir, &files, &Value::Null);
        assert!(exists.contains(&(pcb, true)));
        assert!(exists.contains(&(sch, false)));
    }

    #[test] fn files_of_cache_survives_inplace_pcb_edit_and_invalidates_on_delete_or_add() {
        let d = crate::plat::tmp::dir("xprobe-files-of-inplace");
        let pro = d.join("b.kicad_pro");
        let pcb = d.join("b.kicad_pcb");
        let sch = d.join("b.kicad_sch");
        std::fs::write(&pro, "{}").unwrap();
        std::fs::write(&pcb, "(kicad_pcb (version 20240108))").unwrap();
        std::fs::write(&sch, "(kicad_sch (version 20231120))").unwrap();
        let dir_s = d.to_string_lossy().to_string();
        let pcb_s = pcb.to_string_lossy().to_string();

        // Cold call walks once for dir_s and once for pcb_s.
        let w0 = XPROBE_FILES_WALK_COUNT.get();
        let f1 = files_of(&dir_s).unwrap();
        assert_eq!(f1.pcb, pcb_s);
        let w1 = XPROBE_FILES_WALK_COUNT.get();
        assert_eq!(w1 - w0, 1);

        let f_pcb1 = files_of(&pcb_s).unwrap();
        assert_eq!(f_pcb1.pcb, pcb_s);
        let w2 = XPROBE_FILES_WALK_COUNT.get();
        assert_eq!(w2 - w1, 1);

        // In-place edit of .kicad_pcb and .kicad_sch must NOT invalidate FILES_OF for either dir_s or pcb_s!
        std::fs::write(&pcb, "(kicad_pcb (version 20240108) (net 1 \"GND\") (footprint \"R\" (property \"Reference\" \"R1\")))").unwrap();
        std::fs::write(&sch, "(kicad_sch (version 20231120) (label \"SDA\"))").unwrap();
        let f2 = files_of(&dir_s).unwrap();
        let f_pcb2 = files_of(&pcb_s).unwrap();
        let w3 = XPROBE_FILES_WALK_COUNT.get();
        assert_eq!(w3 - w2, 0, "in-place .kicad_pcb/.kicad_sch edit must stay a FILES_OF cache hit");
        assert_eq!(f2.pcb, pcb_s);
        assert_eq!(f_pcb2.pcb, pcb_s);

        // Deleting .kicad_pcb must invalidate FILES_OF immediately.
        std::fs::remove_file(&pcb).unwrap();
        let f3 = files_of(&dir_s).unwrap();
        let w4 = XPROBE_FILES_WALK_COUNT.get();
        assert_eq!(w4 - w3, 1, "deleting .kicad_pcb must invalidate FILES_OF");
        assert!(f3.pcb.is_empty(), "deleted .kicad_pcb must no longer be reported");

        // Simulate a filesystem where the directory stamp (both mtime and length) stayed
        // the same across re-creation. Leave the walk result and file watches untouched.
        std::fs::write(&pcb, "(kicad_pcb (version 20240108))").unwrap();
        {
            let mut cache = FILES_OF.get().unwrap().lock().unwrap();
            let entry = cache.get_mut(&dir_s).unwrap();
            let (_, stamp) = entry.watch_stamps.iter_mut().find(|(p, _)| p == d.path()).unwrap();
            *stamp = file_stamp(&d);
        }
        let f4 = files_of(&dir_s).unwrap();
        let w5 = XPROBE_FILES_WALK_COUNT.get();
        assert_eq!(w5 - w4, 1, "re-creating .kicad_pcb must invalidate FILES_OF");
        assert_eq!(f4.pcb, pcb_s);

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[ignore]
    fn bench_board_names_21mb_streaming_vs_sexpr_parse() {
        fn old_board_names(b: &[u8], refs: &mut BTreeSet<String>, nets: &mut BTreeSet<String>) {
            for f in sexpr::forms(b).unwrap_or_default() {
                if !matches!(super::super::schematic::head(f), b"footprint" | b"module" | b"net") { continue }
                let x = sexpr::parse(f);
                match x.name() {
                    "footprint" | "module" => {
                        let r = super::super::board::prop(&x, "Reference");
                        let r = if r.is_empty() { x.all("fp_text").find(|t| t.arg(0) == "reference").map(|t| t.arg(1)).unwrap_or("") } else { r };
                        if is_reference(r) { refs.insert(r.to_string()); }
                    }
                    "net" => { let n = if x.args().len() >= 2 { x.arg(1) } else { x.arg(0) }; if clean_net(n) { nets.insert(n.to_string()); } }
                    _ => {}
                }
            }
        }
        // Build a realistic ~21 MB synthetic .kicad_pcb: 300 nets, 500 rich footprints (40 pads + 24 fp_lines each),
        // 85,000 segments, 20,000 vias, and 40 copper zones.
        let mut pcb = String::with_capacity(24 * 1024 * 1024);
        pcb.push_str("(kicad_pcb (version 20241229) (generator \"pcbnew\")\n  (setup (stackup (copper_finish \"ENIG\")))\n");
        for i in 0..300 {
            pcb.push_str(&format!("  (net {i} \"NET_{i}_SIGNAL\")\n"));
        }
        for i in 1..=500 {
            pcb.push_str(&format!("  (footprint \"Package_QFP:LQFP-48_7x7mm\" (layer \"F.Cu\") (uuid \"00000000-0000-0000-0000-{i:012}\") (at 100.0 100.0)\n"));
            pcb.push_str(&format!("    (property \"Reference\" \"U{i}\" (at 0 -5 0) (layer \"F.SilkS\"))\n"));
            pcb.push_str("    (property \"Value\" \"STM32G474\" (at 0 5 0) (layer \"F.Fab\"))\n");
            for p in 1..=40 {
                pcb.push_str(&format!("    (pad \"{p}\" smd roundrect (at {p}.0 3.5) (size 0.3 1.2) (layers \"F.Cu\" \"F.Paste\" \"F.Mask\") (net {} \"NET_{}_SIGNAL\"))\n", p % 300, p % 300));
            }
            for l in 0..24 {
                pcb.push_str(&format!("    (fp_line (start {l}.0 0) (end {l}.0 7.0) (stroke (width 0.12) (type solid)) (layer \"F.SilkS\"))\n"));
            }
            pcb.push_str("  )\n");
        }
        for i in 0..85_000 {
            pcb.push_str(&format!("  (segment (start 10.123 20.456) (end 30.789 40.012) (width 0.2) (layer \"F.Cu\") (net {}) (uuid \"11111111-1111-1111-1111-{i:012}\"))\n", i % 300));
        }
        for i in 0..20_000 {
            pcb.push_str(&format!("  (via (at 15.5 25.5) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net {}) (uuid \"22222222-2222-2222-2222-{i:012}\"))\n", i % 300));
        }
        for z in 0..40 {
            pcb.push_str(&format!("  (zone (net {}) (net_name \"NET_{}_SIGNAL\") (layer \"In1.Cu\") (filled_polygon (layer \"In1.Cu\") (pts", z % 300, z % 300));
            for k in 0..1000 {
                pcb.push_str(&format!(" (xy {k}.12 {z}.34)"));
            }
            pcb.push_str(")))\n");
        }
        pcb.push_str(")\n");
        let bytes = pcb.as_bytes();
        let mb = bytes.len() as f64 / (1024.0 * 1024.0);

        let (mut r_old, mut n_old) = (BTreeSet::new(), BTreeSet::new());
        let (mut r_new, mut n_new) = (BTreeSet::new(), BTreeSet::new());
        old_board_names(bytes, &mut r_old, &mut n_old);
        board_names(bytes, &mut r_new, &mut n_new);
        assert_eq!(r_new, r_old);
        assert_eq!(n_new, n_old);

        let iters = 10;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            let (mut r, mut n) = (BTreeSet::new(), BTreeSet::new());
            old_board_names(bytes, &mut r, &mut n);
            std::hint::black_box((r, n));
        }
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            let (mut r, mut n) = (BTreeSet::new(), BTreeSet::new());
            board_names(bytes, &mut r, &mut n);
            std::hint::black_box((r, n));
        }
        let new_ms = t_new.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "XPROBE_BOARD_NAMES_BENCH ({mb:.2} MB, {} refs, {} nets): old={old_ms:.2}ms | new={new_ms:.2}ms | speedup={:.1}x",
            r_new.len(),
            n_new.len(),
            old_ms / new_ms.max(0.001)
        );
    }
}
