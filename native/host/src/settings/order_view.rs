//! What the hub says about an order and draws of it, with no dependency on the agents: the quote's words, the Order card, the Buy now link.
//! present/ uses it (and the screen-audit bin, which builds present/ without the agents); settings/order.rs re-exports all of it.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, io::Read, path::{Path, PathBuf}, sync::{LazyLock, Mutex, RwLock}, time::{Duration, Instant}};

/// Od.print: the design's files as a quote was made for them: the names and contents of every board, schematic, model and fab file outside
/// mfg/, extra/, .git/ and .backplane/, in name order. The same bytes 0.14's `find | sort | sha256sum | cut -c1-32` hashed: a quote kept by any
/// hub since is held against them, so they never change. Rules are not in it: they do not change what is made.
pub fn design_print(root: &Path) -> String { let mut h = Sha256::new(); add_files(&mut h, root, &design_files(root)); hex::encode(h.finalize())[..32].to_string() }
/// What a review rests on: the design's files (`design_files`), and the rules it was checked against: every .kicad_dru, and of every
/// .kicad_pro what DRC and ERC read (`rules_of`). A review is current only while all of it is as it was.
/// Not in it: mfg/ (an order exports it anew after the review), the libraries, a drawing sheet file, the fab profile.
/// `REVIEW_PRINT` leads it, so a record of a hub that left the rules out is told from a changed design (`before_rules`).
pub fn fingerprint(root: &Path) -> String {
    let mut h = Sha256::new(); add_files(&mut h, root, &design_files(root));
    for p in rule_files(root) {
        if p.ends_with(b".kicad_dru") { add_files(&mut h, root, &[p]); continue }
        let Ok(b) = crate::plat::read_file(root.join(crate::plat::fs::name_from(&p[2..]))) else { continue };
        h.update(&p); h.update(b"\n"); h.update(rules_of(&b));
    }
    format!("{REVIEW_PRINT}{}", &hex::encode(h.finalize())[..32])
}
const REVIEW_PRINT: &str = "2:";
/// A recorded fingerprint of a hub that did not note the rules.
pub fn before_rules(fp: &str) -> bool { !fp.is_empty() && !fp.starts_with(REVIEW_PRINT) }
fn add_files(h: &mut Sha256, root: &Path, files: &[Vec<u8>]) {
    let mut buf = vec![0u8; 1 << 16];
    for p in files {
        h.update(p); h.update(b"\n");
        if let Ok(mut f) = crate::plat::open_file(root.join(crate::plat::fs::name_from(&p[2..]))) { while let Ok(n) = f.read(&mut buf) { if n == 0 { break } h.update(&buf[..n]) } }
    }
}
/// The design's files ("./name" bytes), in name order.
pub fn design_files(root: &Path) -> Vec<Vec<u8>> { files_named(root, &[b".kicad_pcb", b".kicad_sch", b".step", b".stp", b".dxf", b".fab.json"]) }
/// The files the design is checked by (custom rules, projects), in name order.
pub fn rule_files(root: &Path) -> Vec<Vec<u8>> { files_named(root, &[b".kicad_dru", b".kicad_pro"]) }
fn files_named(root: &Path, ends: &[&[u8]]) -> Vec<Vec<u8>> {
    fn walk(dir: &Path, rel: &[u8], ends: &[&[u8]], out: &mut Vec<Vec<u8>>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = crate::plat::fs::name_bytes(&e.file_name()); let n = name.as_slice();
            let mut p = rel.to_vec(); p.push(b'/'); p.extend_from_slice(n);
            if [&b"./mfg"[..], b"./extra", b"./.git", b"./.backplane"].contains(&p.as_slice()) || n == b"node_modules" || n.windows(6).any(|w| w == b"backup") { continue }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() { if !crate::plat::tcc_protected_dir(&e.path()) { walk(&e.path(), &p, ends, out) } }
            else if ft.is_file() && !n.starts_with(b"_autosave-") && ends.iter().any(|s| n.ends_with(s)) { out.push(p) }
        }
    }
    let mut files = vec![]; walk(root, b".", ends, &mut files); files.sort(); files
}
/// The parts of a .kicad_pro that decide what DRC and ERC say, written one way whatever order KiCad wrote them in: board setup (rules,
/// severities, exclusions), net classes, ERC's own, component classes, tuning, text variables, the grid, bus aliases and drawing sheets.
/// Left out: what KiCad keeps there of its windows (layer presets, viewports, last paths, libraries, BOM and plot choices), colours, and
/// the sizes a track or via can be picked from. Within board setup, net classes and ERC a key not known here counts: better one review too
/// many. A file that is not JSON counts whole.
pub fn rules_of(pro: &[u8]) -> Vec<u8> {
    const PARTS: [(&str, &str); 13] = [("board", "design_settings"), ("net_settings", ""), ("erc", ""), ("component_class_settings", ""), ("time_domain_parameters", ""), ("tuning_profiles", ""), ("text_variables", ""),
        ("schematic", "connection_grid_size"), ("schematic", "bus_aliases"), ("schematic", "page_layout_descr_file"), ("schematic", "top_level_sheets"), ("schematic", "variants"), ("pcbnew", "page_layout_descr_file")];
    const NOT: [&str; 11] = ["meta", "track_widths", "via_dimensions", "diff_pair_dimensions", "tuning_pattern_settings", "net_colors", "pcb_color", "schematic_color", "wire_width", "bus_width", "line_style"];
    fn write(v: &Value, all: bool, out: &mut String) {
        match v {
            Value::Object(m) => {
                let mut ks: Vec<&String> = m.keys().filter(|k| all || !NOT.contains(&k.as_str())).collect(); ks.sort();
                out.push('{'); for k in ks { out.push_str(&json!(k).to_string()); out.push(':'); write_key(k, &m[k], all, out); out.push(',') } out.push('}')
            }
            Value::Array(a) => { out.push('['); for x in a { write(x, all, out); out.push(',') } out.push(']') }
            // 1, 1.0 and 1e0 are one size
            Value::Number(n) => out.push_str(&n.as_f64().map_or_else(|| n.to_string(), |f| f.to_string())),
            x => out.push_str(&x.to_string()),
        }
    }
    // KiCad writes the exclusions in the order of its last run
    // (a net is a person's own name too: none of NOT's)
    fn write_key(k: &str, v: &Value, all: bool, out: &mut String) {
        let all = all || k == "netclass_assignments";
        let Some(a) = v.as_array().filter(|_| k == "drc_exclusions" || k == "erc_exclusions") else { return write(v, all, out) };
        let mut xs: Vec<String> = a.iter().map(|x| { let mut s = String::new(); write(x, true, &mut s); s }).collect(); xs.sort(); out.push_str(&xs.join("\n"))
    }
    let Ok(v) = serde_json::from_slice::<Value>(pro) else { return pro.to_vec() };
    let mut out = String::new();
    for (a, b) in PARTS {
        let x = if b.is_empty() { &v[a] } else { &v[a][b] };
        // a person's own names (text variables) are never one of NOT's
        if !x.is_null() { out.push_str(&format!("{a}.{b}=")); write(x, a == "text_variables", &mut out); out.push('\n') }
    }
    out.into_bytes()
}
static FP_CACHE: LazyLock<Mutex<HashMap<PathBuf, (Instant, String)>>> = LazyLock::new(Default::default);
static FP_INFLIGHT: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);
const FP_CACHE_CAP: usize = 32;
const FP_TTL: Duration = Duration::from_secs(2);
fn fp_cache_put(key: PathBuf, fp: String) {
    let mut g = FP_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= FP_CACHE_CAP && !g.contains_key(&key) {
        if let Some(oldest) = g.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone()) {
            g.remove(&oldest);
        }
    }
    g.insert(key, (Instant::now(), fp));
}
/// Seed the presenter's design fingerprint cache (e.g. after `order_quote` hashes the folder off-thread).
pub fn seed_fingerprint(root: &Path, fp: &str) {
    if !fp.is_empty() { fp_cache_put(root.to_path_buf(), fp.to_string()); }
}
/// Non-blocking cached design fingerprint for presenter/card rendering:
/// when a Tokio runtime is active, refreshes stale or cold entries off-thread via `spawn_blocking`
/// so `present.unified` and `with_state` never stall on directory walks or file hashing.
pub fn cached_fingerprint(root: &Path) -> String {
    if !root.is_dir() { return String::new() }
    if cfg!(test) { return design_print(root) }
    cached_fingerprint_with(root, FP_TTL)
}
pub(crate) fn cached_fingerprint_with(root: &Path, ttl: Duration) -> String {
    if !root.is_dir() { return String::new() }
    let key = root.to_path_buf();
    let cached = {
        let g = FP_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        g.get(&key).cloned()
    };
    if let Some((at, ref fp)) = cached {
        if at.elapsed() < ttl { return fp.clone() }
    }
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if FP_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone()) {
            let r = key.clone();
            handle.spawn_blocking(move || {
                let fresh = if r.is_dir() { design_print(&r) } else { String::new() };
                fp_cache_put(r.clone(), fresh);
                FP_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).remove(&r);
            });
        }
        return cached.map(|(_, fp)| fp).unwrap_or_default();
    }
    let fp = design_print(root);
    fp_cache_put(key, fp.clone());
    fp
}
/// Whether a kept quote summary carries a design fingerprint and is in a quotable state worth comparing against disk.
pub fn quote_needs_fingerprint(sum: &str) -> bool {
    let Ok(q) = serde_json::from_str::<Value>(sum) else { return false };
    !sv(&q, "fingerprint").is_empty() && matches!(sv(&q, "state"), "ready" | "quoted")
}

fn sv<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
pub const STATUS_SENT: &str = "The files are sent; the quote is being made (usually 1-2 minutes). Backplane posts it in this thread and tells you. Nothing is wrong and there is nothing for the person to press: say it is on its way and end your turn.";
pub const LAST_MARK: &str = " · last time";
pub fn ask_value(choice: &str) -> &str { choice.strip_suffix(LAST_MARK).map_or(choice, str::trim) }

// ---- what a quote says ----

/// Order.payable: worked out and nothing to fix.
pub fn payable(q: &Value) -> bool { sv(q, "status") == "ready" && q["quote"]["problems"].as_array().map_or(true, Vec::is_empty) && !unavailable(q) && stock_choices(q).is_empty() }
/// What the person may choose from when the fab has too few of a part ({id, label, total, lead_days}): empty for a quote that waits on no choice.
pub fn stock_choices(q: &Value) -> Vec<&Value> { q["quote"]["choices"].as_array().into_iter().flatten().filter(|c| !sv(c, "id").is_empty() && !sv(c, "label").trim().is_empty() && !sv(c, "label").contains('\n')).collect() }
const CHOOSING_NOTE: &str = "The fab has too few of a part. Backplane posted what is short and asks the person how to go on (their choices are buttons in this thread, each with its price and days). Nothing can be paid yet. Do not ask the same question yourself or repeat the table: say in one line that their choice is needed and end your turn. The quote with its Buy now link is posted once they choose. If they answer in their own words instead (another number to assemble, say), change the manifest to that and call order_quote again.";
/// Order.unavailable: parts the order server could not price right now (its distributor lookups were out of reach). Not a fault of the board: ask again later.
pub fn unavailable(q: &Value) -> bool { q["quote"]["unavailable"].as_array().is_some_and(|a| !a.is_empty()) }
pub const UNAVAILABLE_LINE: &str = "Can't be priced right now — ask again later";
/// Shown on the Order card when the project's design files changed after the quote was exported.
pub const STALE_LINE: &str = "This quote is for files before the latest changes.";
/// What Re-quote tells the agent when parts could not be priced due to distributor unavailability.
pub const REQUOTE_UNAVAILABLE_TEXT: &str = "Make a new quote: the parts could not be priced a moment ago (sourcing was unavailable); nothing needs to change on the board.";
/// What Re-quote tells the agent when the design changed after the quote was made.
pub const REQUOTE_STALE_TEXT: &str = "Export the latest design files and make a new quote: the design changed after the last quote.";
pub fn requote_text(stale: bool) -> &'static str { if stale { REQUOTE_STALE_TEXT } else { REQUOTE_UNAVAILABLE_TEXT } }
/// Order.pending: the order server is still working it out.
pub fn pending(q: &Value) -> bool { matches!(sv(q, "status"), "received" | "analysing") }
/// Order.ddp
pub fn ddp(q: &Value) -> bool { q["quote"]["shipping"]["ddp"].as_bool().unwrap_or(false) }
/// Order.customs: what the price covers about customs, said where the total is.
pub fn customs(ddp: bool) -> &'static str { if ddp { "Includes import VAT and duties: nothing to pay on delivery." } else { "Excludes customs: the courier will contact you to pay any duties and taxes before delivery." } }
/// Order.state: the order's state once there is one (a checkout that expired unpaid is no order); on a pilot server paid is "pilot": nothing was charged or ordered.
pub fn state(q: &Value) -> String {
    let order = sv(&q["order"], "status"); let st = if order.is_empty() || order == "cancelled" { sv(q, "status") } else { order };
    if q["pilot"].as_bool().unwrap_or(false) && st == "paid" { "pilot".into() } else { st.to_string() }
}
/// Order.done: nothing more will happen to it.
pub fn done(st: &str) -> bool { matches!(st, "delivered" | "refunded" | "pilot" | "expired" | "failed" | "gone") }
/// Order.every: while unpaid it is checked each minute, after that every ten.
pub fn every(st: &str) -> Duration { Duration::from_secs(if matches!(st, "ready" | "quoted" | "") { 60 } else { 600 }) }
/// Order.status.text: an order's progress, said once each in the buy thread.
pub fn status_text(st: &str, tracking: &str) -> String {
    match st {
        "paid" => "**Paid.** Thank you. We're placing the order now; this thread will say when it ships.".into(),
        "placed" => "**Ordered.** It's in production.".into(),
        "shipped" => if tracking.is_empty() { "**Shipped.**".into() } else { format!("**Shipped.** Tracking: {}", plain(tracking)) },
        "delivered" => "**Delivered.**".into(),
        "refunded" => "**Refunded.** The money is on its way back to you.".into(),
        "expired" => "This quote has expired. Ask here for a new one when you're ready.".into(),
        "pilot" => "**Test payment received.** Ordering through Backplane is a pilot: your card was not charged and nothing is ordered. To get the parts made now, order them from any fabricator with the files exported to `mfg/` here.".into(),
        _ => String::new(),
    }
}
/// Order.status.note: the alert it raises on the person's devices, "" for none (not Expired, not a pilot's: it alerts no one).
pub fn status_note(st: &str, tracking: &str) -> String {
    match st {
        "paid" => "Paid: your order is being placed.".into(), "placed" => "Ordered: your order is in production.".into(),
        "shipped" => if tracking.is_empty() { "Shipped.".into() } else { format!("Shipped. Tracking: {}", plain(tracking)) },
        "delivered" => "Delivered.".into(), "refunded" => "Refunded: the money is on its way back to you.".into(), _ => String::new(),
    }
}
/// The order server's own words made safe to draw: no image (a remote one is fetched by every client and tells its host the quote was opened), no raw HTML,
/// no hidden-href link (`[text](url)` becomes text with its URL in code beside it), no reference-style link definitions. Plain text and tables stay.
pub fn plain(md: &str) -> String {
    let c: Vec<char> = md.chars().collect(); let mut o = String::new(); let mut i = 0;
    // the end of a `[..]` starting at c[i] (c[i] == '['), and what follows it
    let close = |i: usize| -> Option<usize> { let mut d = 0; for (j, ch) in c.iter().enumerate().skip(i) { match ch { '[' => d += 1, ']' => { d -= 1; if d == 0 { return Some(j) } } '\n' => return None, _ => {} } } None };
    let paren = |j: usize| -> Option<usize> { if c.get(j + 1) != Some(&'(') { return None } let mut d = 0; for (k, ch) in c.iter().enumerate().skip(j + 1) { match ch { '(' => d += 1, ')' => { d -= 1; if d == 0 { return Some(k) } } '\n' => return None, _ => {} } } None };
    while i < c.len() {
        let line_start = i == 0 || c[i - 1] == '\n';
        if line_start && c[i..].iter().take_while(|x| **x != '\n').collect::<String>().trim_start().starts_with('[') {
            let l: String = c[i..].iter().take_while(|x| **x != '\n').collect(); let t = l.trim_start();
            if t.find("]:").is_some_and(|p| !t[1..p].contains(']')) { i += l.chars().count(); continue }
        }
        match c[i] {
            '!' if c.get(i + 1) == Some(&'[') => { // an image: only its alt text stays
                if let Some(j) = close(i + 1) { let alt: String = c[i + 2..j].iter().collect();
                    let e = if let Some(k) = paren(j) { k } else if c.get(j + 1) == Some(&'[') { close(j + 1).unwrap_or(j) } else { j };
                    if !alt.trim().is_empty() { o.push_str(&format!("[image: {}]", alt.trim())) } else { o.push_str("[image]") } i = e + 1; continue }
                o.push('!'); i += 1 }
            '[' => { if let Some(j) = close(i) { if let Some(k) = paren(j) {
                    let text: String = c[i + 1..j].iter().collect(); let url: String = c[j + 2..k].iter().collect();
                    let url = url.split_whitespace().next().unwrap_or("").replace('`', "");
                    o.push_str(&plain(&text)); if !url.is_empty() && !text.trim().eq_ignore_ascii_case(&url) { o.push_str(&format!(" (`{url}`)")) } i = k + 1; continue } }
                o.push('['); i += 1 }
            '<' => { let end = c[i..].iter().take(2000).position(|x| *x == '>' || *x == '\n');
                match end { Some(p) if c[i + p] == '>' => { let inner: String = c[i + 1..i + p].iter().collect();
                    if inner.starts_with("http://") || inner.starts_with("https://") { if !inner.contains(char::is_whitespace) { o.push_str(&format!("`{}`", inner.replace('`', ""))) } }
                    i += p + 1 }
                    _ => { o.push_str("&lt;"); i += 1 } } }
            ch => { o.push(ch); i += 1 }
        }
    }
    o
}
/// Order.said: what the agent hears back: never the token or the Buy now link.
pub fn said(q: &Value) -> Value {
    let failed = sv(q, "status") == "failed";
    let why = format!("The quote could not be worked out: {}. Nothing was posted with a Buy now link; say so in a line and offer to make a new quote.", sv(q, "error").trim_end_matches('.'));
    let note = if failed { why.as_str() } else if unavailable(q) && sv(q, "status") == "ready" { "Backplane posted the quote with NO Buy now link because the order server could not price some parts right now (sourcing is unavailable). Nothing is wrong with the board or the parts: do NOT say they cannot be bought or ask for a change. Tell the person the parts can't be priced right now, to ask again later, and make a new quote when they do." } else if sv(q, "status") == "expired" { "The quote has expired (the server keeps a quote for a few days). Make a new quote if the person still wants it." } else if pending(q) { STATUS_SENT } else if sv(q, "status") == "ready" && !stock_choices(q).is_empty() { CHOOSING_NOTE } else if payable(q) { "Backplane posted the quote with its Buy now link in this thread; do not repeat its table." }
        else { "Backplane posted the quote in this thread with NO Buy now link: it cannot be paid until its problems are fixed. Do not say a link is there. Tell the person each problem in plain words and what fixes it (for a destination that cannot be priced, ask for another country), then make a new quote." };
    let or = |v: &Value, d: Value| if v.is_null() { d } else { v.clone() };
    json!({"status":sv(q, "status"),"total":q["quote"]["total"],"lead_days":q["quote"]["lead_days"],"problems":or(&q["quote"]["problems"], json!([])),"unavailable":or(&q["quote"]["unavailable"], json!([])),"warnings":or(&q["quote"]["warnings"], json!([])),"order":q["order"],"note":note})
}
/// Order.quote.md after Order.quote.customs: the order server's text, what the price covers, and Buy now only when it can be paid. The link names the quote, never its token.
pub fn quote_md(q: &Value) -> String { quote_md_with_payment(q, true) }
pub fn quote_md_with_payment(q: &Value, allow_payment: bool) -> String {
    let md = plain(sv(&q["quote"], "markdown")); let md = md.as_str();
    let md = if md.trim().is_empty() { md.to_string() } else { format!("{md}\n\n{}", customs(ddp(q))) };
    if allow_payment && payable(q) { let l = sv(&q["quote"], "pay_label"); format!("{md}\n\n[{}]({LINK}{})", if l.is_empty() { "Buy now" } else { l }, sv(q, "id")) } else { md }
}
pub fn total_of(label: &str, raw: &Value) -> String {
    if let Some(t) = label.strip_prefix("Buy now · ") { return t.to_string() }
    match raw { Value::Null => String::new(), Value::String(s) if s.is_empty() => String::new(), Value::String(s) => format!("${s}"), v => format!("${v}") }
}
fn warnings_text(v: &Value) -> String {
    let mut out: Vec<String> = vec![];
    for w in v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|w| !w.is_empty()) {
        if !out.iter().any(|x| x == w) { out.push(w.to_string()) }
    }
    out.join("; ")
}
/// Order.sum: what the hub keeps of a quote for the card (the setting `order.quote.<thread>`), without its link: `pay_link` finds that by the id.
pub fn sum(q: &Value) -> String {
    let label = sv(&q["quote"], "pay_label");
    let mut o = json!({"id":sv(q, "id"),"state":state(q),"total":total_of(label, &q["quote"]["total"]),"ddp":ddp(q),"payable":payable(q),"unavailable":unavailable(q),"label":if label.is_empty() { "Buy now" } else { label },"tracking":sv(&q["order"], "tracking"),
        "lead_days":q["quote"]["lead_days"].as_u64().unwrap_or(0),"estimate_warnings":warnings_text(&q["quote"]["warnings"])});
    let fp = sv(q, "fingerprint");
    if !fp.is_empty() { o["fingerprint"] = json!(fp); }
    o.to_string()
}
/// Order.sum.keeps: a newer quote always takes the card; a quote's own progress only while it is the card's.
pub fn sum_keeps(fresh: bool, cur: &str, id: &str) -> bool { fresh || cur.is_empty() || serde_json::from_str::<Value>(cur).map_or(false, |v| sv(&v, "id") == id) }

// ---- the order card ----

pub const STEPS: [&str; 6] = ["Details", "Files", "Quote", "Pay", "Made", "Shipped"];
pub fn card_at(st: &str) -> usize { match st { "delivered" => 6, "shipped" => 5, "paid" | "placed" => 4, _ => 3 } }
/// Whether an order in quote state `st` may be cancelled/dismissed without `force` (anything not actively paid/placed/shipped at a fab).
pub fn can_cancel_state(st: &str) -> bool { !matches!(st, "paid" | "placed" | "shipped") }
/// Whether an order in quote state `st` is in a terminal state whose card may be dismissed.
pub fn is_terminal_state(st: &str) -> bool { matches!(st, "delivered" | "refunded" | "pilot" | "expired" | "failed") }
pub fn card_said(st: &str, pay: bool, tracking: &str, unavail: bool, stale: bool) -> String {
    if stale && matches!(st, "ready" | "quoted") { return STALE_LINE.into() }
    if unavail && matches!(st, "ready" | "quoted") { return UNAVAILABLE_LINE.into() }
    match st {
        "cancelling" => "Cancellation pending. Checkout is closed until Enterprise replies.".into(),
        "cancel_refused" => "Enterprise did not cancel this order. Check its status in Orders.".into(),
        "expired" => "This quote expired. Ask here for a new one.".into(), "failed" => "The quote could not be worked out. Ask here to try again.".into(),
        "pilot" => "Test payment: nothing was charged or ordered.".into(), "refunded" => "Refunded: the money is on its way back to you.".into(),
        _ if card_at(st) >= 4 => status_note(st, tracking),
        _ => if pay { "Quoted. Buy now to place the order.".into() } else { "The quote has something to fix first: see it above.".into() },
    }
}
/// Order.card with Mob.order.card: a buy thread's card from its open asks, the quote on its way, the quote the hub keeps, and the current design fingerprint. The hub decides it all; every client draws it.
pub fn card(name: &str, asked: bool, files: bool, waiting: bool, running: bool, sum: &str, design_fp: &str) -> Value {
    let q: Value = serde_json::from_str(sum).unwrap_or(Value::Null);
    let (st, pay, tracking) = (sv(&q, "state"), q["payable"].as_bool().unwrap_or(false), sv(&q, "tracking"));
    let i = if files { 1 } else if waiting { 2 } else if !sum.is_empty() { card_at(st) } else { 0 };
    let unavail = q["unavailable"].as_bool().unwrap_or(false);
    let quoted_fp = sv(&q, "fingerprint");
    let stale = !asked && i == 3 && matches!(st, "ready" | "quoted") && !quoted_fp.is_empty() && !design_fp.is_empty() && quoted_fp != design_fp;
    let line = if asked { "Backplane needs your answer below.".to_string() } else { match i {
        0 => if running { "Getting the order ready…".into() } else { "Reply below to go on.".into() }, 1 => "Check the files below and send them for a quote.".into(), 2 => "Getting your quote… usually 1-2 min".into(), _ => card_said(st, pay, tracking, unavail, stale) } };
    let approval = sv(&q, "approval");
    let line = if !asked && i == 3 && !stale && matches!(st, "ready" | "quoted") && !approval.is_empty() {
        approval.to_string()
    } else { line };
    let buys = i == 3 && pay && approval.is_empty() && matches!(st, "ready" | "quoted"); let (shown, total) = (i >= 3, sv(&q, "total"));
    let lead_days = q["lead_days"].as_u64().unwrap_or(0);
    let warns = { let w = sv(&q, "estimate_warnings"); if w.is_empty() { warnings_text(&q["warnings"]) } else { w.to_string() } };
    let mut o = json!({"name":name,"steps":STEPS.iter().enumerate().map(|(k, l)| json!({"label":l,"mark":if k < i { "done" } else if k == i { "on" } else { "" }})).collect::<Vec<_>>(),
        "line":line,"waiting":i == 2,"total":if shown { total } else { "" },"customs":if shown && !total.is_empty() { customs(q["ddp"].as_bool().unwrap_or(false)) } else { "" },
        "pay":if buys { pay_link(sv(&q, "id")).unwrap_or_default() } else { String::new() },"label":if buys { let l = sv(&q, "label"); if l.is_empty() { "Buy now" } else { l } } else { "" }});
    if shown && lead_days > 0 { o["lead_days"] = json!(lead_days); }
    if shown && !warns.is_empty() { o["estimate_warnings"] = json!(warns); }
    if stale {
        o["stale"] = json!(true);
        o["requote"] = json!(true);
        o["requote_text"] = json!(requote_text(true));
    } else if i == 3 && unavail && matches!(st, "ready" | "quoted") {
        o["requote"] = json!(true);
        o["requote_text"] = json!(requote_text(false));
    }
    if i < 4 && st != "cancelling" && !is_terminal_state(st) { o["cancellable"] = json!(true); }
    if i >= 3 && is_terminal_state(st) { o["dismissable"] = json!(true); }
    o
}

// ---- the boards' specs, shown before Buy now ----

/// Board kinds (what the specs list and the usage count call a board).
pub const BOARD_KINDS: [&str; 7] = ["pcb", "flex", "hdi", "aluminum", "copper_core", "rogers", "ptfe"];
/// The finish a board with none said is made with (fab/finish.rs DEFAULT; this file builds without fab/ in screen-audit).
pub const FINISH_DEFAULT: &str = "hasl_lead_free";
/// What the person reads for a finish value: never "HASL" alone, which hides whether it has lead.
pub fn finish_words(finish: &str) -> &'static str {
    match finish { "hasl" => "HASL with lead", "hasl_lead_free" => "Lead-free HASL", "enig" => "ENIG", "osp" => "OSP", _ => "" }
}
fn num(v: &Value) -> String { match v { Value::Number(n) => n.to_string(), Value::String(s) => s.trim().to_string(), _ => String::new() } }
fn color_words(c: &str) -> String {
    match c { "green" => "Green", "black" => "Black", "white" => "White", "blue" => "Blue", "red" => "Red", "yellow" => "Yellow", "purple" => "Purple", _ => return c.to_string() }.to_string()
}
/// What a positions file's sides say: "Top side", "Bottom side", "Both sides", or "" when it says neither.
pub fn sides_words(top: bool, bottom: bool) -> &'static str { match (top, bottom) { (true, true) => "Both sides", (true, false) => "Top side", (false, true) => "Bottom side", _ => "" } }
/// The names a parts list or placement file gives the column of references, and a placement file its side: the Buy it skill's and KiCad's own.
pub const REF_COLS: [&str; 7] = ["designator", "designators", "reference", "references", "refs", "ref", "refdes"];
pub const SIDE_COLS: [&str; 2] = ["layer", "side"];
/// A CSV text's rows: quoted fields with commas, line breaks and doubled quotes in them; a byte order mark and empty lines left out. None
/// when a quote is never closed.
pub fn csv_rows(text: &str) -> Option<Vec<Vec<String>>> {
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut it = text.strip_prefix('\u{feff}').unwrap_or(text).chars().peekable();
    let end = |row: &mut Vec<String>, cell: &mut String, rows: &mut Vec<Vec<String>>| { row.push(std::mem::take(cell)); let r = std::mem::take(row); if r.iter().any(|c| !c.trim().is_empty()) { rows.push(r) } };
    while let Some(c) = it.next() {
        match c {
            '"' if quoted => if it.peek() == Some(&'"') { cell.push('"'); it.next(); } else { quoted = false },
            _ if quoted => cell.push(c),
            '"' if cell.trim().is_empty() => { cell.clear(); quoted = true }
            ',' => row.push(std::mem::take(&mut cell)),
            '\n' | '\r' => end(&mut row, &mut cell, &mut rows),
            _ => cell.push(c),
        }
    }
    if quoted { return None }
    end(&mut row, &mut cell, &mut rows); Some(rows)
}
/// The column with one of these names, whatever its case.
pub fn csv_col(head: &[String], names: &[&str]) -> Option<usize> { head.iter().position(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n))) }
/// The references in one cell: separated by commas, semicolons or spaces, and a range as KiCad writes it ("R1-R4") each on its own.
pub fn csv_refs(cell: &str) -> Vec<String> {
    let cut = |s: &str| { let i = s.trim_end_matches(|c: char| c.is_ascii_digit()).len(); Some((s[..i].to_string(), s[i..].parse::<u32>().ok()?)) };
    cell.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|s| !s.is_empty()).flat_map(|s| {
        let range = s.split_once('-').and_then(|(a, b)| { let ((p, x), (q, y)) = (cut(a)?, cut(b)?); (!p.is_empty() && p == q && x < y && y - x < 10_000).then(|| (x..=y).map(|n| format!("{p}{n}")).collect::<Vec<_>>()) });
        range.unwrap_or_else(|| vec![s.to_string()])
    }).collect()
}
/// The sides a positions CSV places parts on (its Layer or Side column: top/bottom, F.Cu/B.Cu).
pub fn sides_in_csv(text: &str) -> &'static str {
    let rows = csv_rows(text).unwrap_or_default();
    let Some(i) = rows.first().and_then(|h| csv_col(h, &SIDE_COLS)) else { return "" };
    let (mut t, mut b) = (false, false);
    for l in &rows[1..] { let v = l.get(i).map_or("", String::as_str).trim().to_ascii_lowercase(); if v.starts_with("top") || v.starts_with("f.") || v == "t" { t = true } else if v.starts_with("bot") || v.starts_with("b.") || v == "b" { b = true } }
    sides_words(t, b)
}
/// Order.specs: each board of a manifest as the person checks it before paying: layers, thickness, mask colour, surface finish in words,
/// copper weight, quantity, how many are assembled and on which sides. What a rigid board leaves unsaid is the catalog's default; another kind
/// shows only what its options say. `sides` gives a part's assembly sides from its positions file.
pub fn specs_of(m: &Value, sides: &dyn Fn(&Value) -> String) -> Value {
    let rows: Vec<Value> = m["parts"].as_array().into_iter().flatten().filter(|p| BOARD_KINDS.contains(&p["kind"].as_str().unwrap_or(""))).map(|p| {
        let (o, pcb) = (&p["options"], p["kind"] == "pcb");
        let or = |k: &str, d: &str| { let v = num(&o[k]); if v.is_empty() && pcb { d.to_string() } else { v } };
        let mut r: Vec<Value> = vec![];
        let mut row = |label: &str, value: String| if !value.is_empty() { r.push(json!({"label": label, "value": value})) };
        row("Copper layers", or("layers", "2"));
        row("Thickness", { let t = or("thickness_mm", "1.6"); if t.is_empty() { t } else { format!("{t} mm") } });
        row("Solder mask", { let c = o["color"].as_str().unwrap_or(if pcb { "green" } else { "" }); color_words(c) });
        row("Surface finish", { let f = o["finish"].as_str().unwrap_or(if pcb { FINISH_DEFAULT } else { "" }); let w = finish_words(f); if w.is_empty() { f.to_string() } else { w.to_string() } });
        row("Copper weight", { let c = or("copper_oz", "1"); if c.is_empty() { c } else { format!("{c} oz") } });
        if o["panelized"].as_bool() == Some(true) { row("Delivery format", "Panelized".into()) }
        match o["via_fill"].as_str() { Some("plugged") => row("Vias", "Plugged".into()), Some("epoxy_filled") => row("Vias", "Epoxy filled and capped".into()), _ => {} }
        if pcb { let z = num(&o["impedance"]); if !z.is_empty() { let t = num(&o["impedance_tolerance_pct"]); row("Impedance control", format!("{z} Ω ±{}%", if t.is_empty() { "10".into() } else { t })) } }
        // the stackup by its build, without the fab's name in front: "XX04161H-7628" is "04161H-7628"
        if pcb { row("Stackup", o["stackup"].as_str().unwrap_or("").trim_start_matches(|c: char| c.is_ascii_alphabetic()).to_string()) }
        row("Quantity", { let q = num(&p["qty"]); if q.is_empty() { "1".into() } else { q } });
        let asm = num(&p["assemble"]); let asm = if asm.is_empty() { "0".to_string() } else { asm };
        if asm == "0" { row("Assembled", "No".into()) } else { row("Assembled", asm); row("Assembly sides", sides(p)) }
        json!({"name": p["name"].as_str().unwrap_or(""), "rows": r})
    }).collect();
    Value::Array(rows)
}
/// Order.card.specs: the card with the boards' specs (the setting `order.specs.<thread>`) once the quote is there, so the person sees what they pay for before Buy now.
pub fn with_specs(mut card: Value, specs: &str) -> Value {
    let shown = card["steps"].as_array().is_some_and(|s| s.iter().take(3).all(|x| x["mark"] == "done"));
    if let Ok(v @ Value::Array(_)) = serde_json::from_str::<Value>(specs) { if shown && v.as_array().is_some_and(|a| !a.is_empty()) { card["specs"] = v } }
    card
}
/// Notes for manufacturing are at most this many characters (the order server's own limit).
pub const NOTES_MAX: usize = 2000;

// ---- the link and the record ----

/// How the log writes a Buy now link: it names the quote, and the hub alone can turn that into the link with its token.
pub const LINK: &str = "order:";
pub static PAY: LazyLock<RwLock<HashMap<String, String>>> = LazyLock::new(Default::default);
pub fn pay_link(qid: &str) -> Option<String> { PAY.read().unwrap().get(qid).cloned() }
/// What a client is shown of a message: its Buy now link, real. Only the hub's drawing calls this; thread_read and the log keep `order:<quote>`.
pub fn pay_shown(text: &str) -> String {
    let needle = format!("]({LINK}");
    if !text.contains(&needle) { return text.to_string() }
    let (mut out, mut rest) = (String::new(), text);
    while let Some(i) = rest.find(&needle) {
        let from = i + needle.len(); let Some(end) = rest[from..].find(')') else { break }; let id = &rest[from..from + end];
        out.push_str(&rest[..i + 2]); match pay_link(id) { Some(l) => out.push_str(&l), None => { out.push_str(LINK); out.push_str(id) } } out.push(')'); rest = &rest[from + end + 1..];
    }
    out.push_str(rest); out
}

// the pick list of what to order (order_ask with `pick`): pure, so here, where screen-audit (src/bin) gets settings::order from
/// The list of what would be ordered (order_ask with `pick`): every item ticked until the person unticks it; a tap is a toggle, Continue answers.
pub const PICK_TOOL: &str = "order_ask.pick";
/// What the phones say under the list (they answer it by typing).
pub const PICK_PHONE_HINT: &str = "Answer \"all\", or say what to leave out and any parts to add.";
/// The setting holding a pick ask's unticked items (their indexes, a line each).
pub fn pick_key(ask: &str) -> String { format!("order.pick.{ask}") }
/// A tap on a pick ask's item: `toggle:<index>`.
pub fn pick_toggle(answer: &str) -> Option<usize> { answer.strip_prefix("toggle:").and_then(|n| n.trim().parse().ok()) }
/// The unticked set after a toggle of `i`, as the setting's text.
pub fn pick_flip(off: &str, i: usize) -> String {
    let mut v: Vec<usize> = off.lines().filter_map(|l| l.trim().parse().ok()).collect();
    if let Some(k) = v.iter().position(|x| *x == i) { v.remove(k); } else { v.push(i); }
    v.sort(); v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("\n")
}
/// The unticked indexes.
pub fn pick_off(off: &str) -> Vec<usize> { off.lines().filter_map(|l| l.trim().parse().ok()).collect() }
