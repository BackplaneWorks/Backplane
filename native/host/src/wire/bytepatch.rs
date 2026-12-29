//! A byte patch: what a client gets in place of bytes it holds nearly all of already (the phones' sidebar, docs/PHONE-DATA.md "Byte patches").
//! The client names the hash of the bytes it holds; a hub that still has exactly those answers with copies out of them and the new bytes, and
//! the hash of the whole. The client puts it together and uses it only when the hash is right; else it asks for the whole. Neither side
//! needs to know what the bytes mean.

/// The hash both sides name bytes by: FNV-1a, 64 bits (as a 3D model's id, `plot::mesh_id`), 16 hex digits on the wire.
pub fn id(d: &[u8]) -> u64 { crate::files::kicad::plot::mesh_id(d) }
pub fn hex(id: u64) -> String { format!("{id:016x}") }

/// A piece of the new bytes: `Copy(at, n)` of the held ones, or `New(from, to)` of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece { Copy(usize, usize), New(usize, usize) }

/// The shortest run looked for.
const RUN: usize = 32;
/// What a copy costs on the wire, about.
const COPY: usize = 12;

fn mix(b: &[u8]) -> u64 {
    b.chunks_exact(8).fold(0x9e37_79b9_7f4a_7c15u64, |h, c| {
        let h = (h ^ u64::from_le_bytes(c.try_into().unwrap())).wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^ (h >> 32)
    })
}
/// Whether text may be cut before byte `i`.
fn whole(b: &[u8], i: usize) -> bool { b.get(i).is_none_or(|x| x & 0xc0 != 0x80) }

/// `new` as pieces of `old` and its own bytes; None when that is over half of `new`, or either is empty. `text`: both are UTF-8 and no character is cut.
pub fn find(old: &[u8], new: &[u8], text: bool) -> Option<Vec<Piece>> {
    if old.len() < RUN || new.is_empty() || old.len() > u32::MAX as usize / 2 { return None }
    let (mut out, mut cost) = (vec![], 0);
    // where each run of the old bytes starts (the first of equal ones), made at the first difference
    let mut table: Vec<u32> = vec![];
    let slots = (old.len() / RUN * 2).next_power_of_two().max(8);
    // `lit`: where the new bytes not placed yet start; `next`: where the old ones go on after the last copy
    let (mut i, mut lit, mut next) = (0, 0, 0);
    while i + RUN <= new.len() {
        let run = &new[i..i + RUN];
        let go_on = next + (i - lit);
        let at = if old.get(go_on..go_on + RUN) == Some(run) { Some(go_on) } else {
            if table.is_empty() {
                table = vec![0; slots];
                for at in (0..=old.len() - RUN).step_by(RUN) {
                    let mut k = mix(&old[at..at + RUN]) as usize & (slots - 1);
                    // (equal runs, a table's zeros, take one place; the bound keeps a crowd of others short)
                    for _ in 0..8 {
                        if table[k] == 0 { table[k] = at as u32 + 1; break }
                        let had = table[k] as usize - 1;
                        if old[had..had + RUN] == old[at..at + RUN] { break }
                        k = (k + 1) & (slots - 1);
                    }
                }
            }
            let mut k = mix(run) as usize & (slots - 1);
            (0..8).find_map(|_| {
                let had = table[k] as usize;
                k = (k + 1) & (slots - 1);
                (had != 0 && &old[had - 1..had - 1 + RUN] == run).then(|| had - 1)
            })
        };
        let Some(mut at) = at else {
            i += 1;
            if cost + (i - lit) > new.len() / 2 { return None }
            continue
        };
        let (mut from, mut to) = (i, i + RUN);
        while from > lit && at > 0 && old[at - 1] == new[from - 1] { from -= 1; at -= 1 }
        to += old[at + (to - from)..].iter().zip(&new[to..]).take_while(|(a, b)| a == b).count();
        if text {
            while !whole(new, from) { from += 1; at += 1 }
            while !whole(new, to) { to -= 1 }
        }
        if from > lit { out.push(Piece::New(lit, from)); cost += from - lit }
        out.push(Piece::Copy(at, to - from));
        cost += COPY;
        next = at + (to - from);
        (i, lit) = (to, to);
        if cost > new.len() / 2 { return None }
    }
    if lit < new.len() { out.push(Piece::New(lit, new.len())); cost += new.len() - lit }
    (cost <= new.len() / 2).then_some(out)
}

/// The patch from `old` (its hash is `have`) to `new` as JSON: `{"from","hash","patch":[at,n | "text", ...]}`. None: send the whole.
pub fn json(old: &str, have: u64, new: &str) -> Option<String> {
    let pieces = find(old.as_bytes(), new.as_bytes(), true)?;
    let mut o = format!("{{\"from\":\"{}\",\"hash\":\"{}\",\"patch\":[", hex(have), hex(id(new.as_bytes())));
    for (k, p) in pieces.iter().enumerate() {
        if k > 0 { o.push(',') }
        match *p {
            Piece::Copy(at, n) => { use std::fmt::Write; let _ = write!(o, "{at},{n}"); }
            Piece::New(a, b) => o.push_str(&serde_json::to_string(new.get(a..b)?).ok()?),
        }
    }
    o.push_str("]}");
    Some(o)
}

/// The most pieces of a model's patch: every app's reader of frames takes that many.
const PIECES: usize = 50_000;
/// A 3D model's frame `new` as a patch of the frame `old` of the same source (kicad/plot.rs `patch_frame`). None: send the whole.
pub fn model(key: &str, old: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    use crate::files::kicad::plot::Op;
    let pieces = find(old, new, false).filter(|p| p.len() <= PIECES)?;
    let ops: Vec<Op> = pieces.iter().map(|p| match *p { Piece::Copy(at, n) => Op::Copy(at as u32, n as u32), Piece::New(a, b) => Op::New(&new[a..b]) }).collect();
    Some(crate::files::kicad::plot::patch_frame(key, id(new), &ops))
}

/// The replies a connection was sent last that its client may name: two, for one asked again before the answer came.
#[derive(Default)]
pub struct Sent(std::collections::VecDeque<(u64, std::sync::Arc<str>)>);
/// A longer reply is not kept, so a connection holds at most twice this (and shares it with the hub's own cache while that has it).
const MOST: usize = 512 << 10;
impl Sent {
    /// What to send a client that holds the reply named `have` for `new`: the patch, or None for the whole. Either way `new` is what it holds next.
    pub fn patch(&mut self, have: &str, new: std::sync::Arc<str>) -> Option<String> {
        let had = u64::from_str_radix(have, 16).ok().and_then(|h| self.0.iter().rev().find(|k| k.0 == h).cloned());
        let out = had.and_then(|(h, old)| json(&old, h, &new));
        let now = id(new.as_bytes());
        self.0.retain(|k| k.0 != now);
        if new.len() <= MOST { self.0.push_back((now, new)) }
        while self.0.len() > 2 { self.0.pop_front(); }
        out
    }
    #[cfg(test)]
    pub fn bytes(&self) -> usize { self.0.iter().map(|k| k.1.len()).sum() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(old: &[u8], new: &[u8], ps: &[Piece]) -> Vec<u8> {
        ps.iter().flat_map(|p| match *p { Piece::Copy(at, n) => old[at..at + n].to_vec(), Piece::New(a, b) => new[a..b].to_vec() }).collect()
    }
    /// As a client does it: from the JSON alone.
    fn apply_json(old: &str, j: &str) -> String {
        let v: serde_json::Value = serde_json::from_str(j).unwrap();
        assert_eq!(v["from"], hex(id(old.as_bytes())));
        let (mut out, mut at) = (vec![], None);
        for x in v["patch"].as_array().unwrap() {
            match (x.as_str(), x.as_u64(), at) {
                (Some(s), _, None) => out.extend_from_slice(s.as_bytes()),
                (_, Some(n), None) => at = Some(n as usize),
                (_, Some(n), Some(a)) => { out.extend_from_slice(&old.as_bytes()[a..a + n as usize]); at = None }
                _ => panic!("{j}"),
            }
        }
        assert_eq!(v["hash"], hex(id(&out)));
        String::from_utf8(out).unwrap()
    }
    struct Rng(u64);
    impl Rng { fn below(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 % n.max(1) as u64) as usize } }

    #[test]
    fn rebuilt_is_the_original_for_generated_bytes() {
        let mut r = Rng(42);
        let mut patched = 0;
        for round in 0..3000 {
            let (n, kinds) = (r.below(4000), if round % 3 == 0 { 2 } else { 256 }); // two kinds of byte: runs equal everywhere
            let old: Vec<u8> = (0..n).map(|_| r.below(kinds) as u8).collect();
            let mut new = old.clone();
            for _ in 0..r.below(6) {
                let at = r.below(new.len() + 1); let n = r.below(200).min(new.len() - at);
                match r.below(4) {
                    0 => { new.drain(at..at + n); }
                    1 => { let x: Vec<u8> = (0..n).map(|_| r.below(kinds) as u8).collect(); new.splice(at..at, x); }
                    2 => { let x = new[at..at + n].to_vec(); let to = r.below(new.len() + 1); new.splice(to..to, x); }
                    _ => { if n > 0 { new[at] ^= 1 } }
                }
            }
            if let Some(p) = find(&old, &new, false) { patched += 1; assert_eq!(apply(&old, &new, &p), new, "round {round}") }
        }
        assert!(patched > 2000, "{patched}");
    }
    #[test]
    fn no_character_is_cut_and_the_json_gives_the_text_back() {
        let mut r = Rng(7);
        let words = ["é", "ö", "漢", "字", "🐈", "a", "\"", "\\", "\n", "board ", "\u{1f}"];
        let mut patched = 0;
        for round in 0..2000 {
            let word = |r: &mut Rng| words[r.below(words.len())];
            let mut w: Vec<&str> = (0..r.below(900)).map(|_| word(&mut r)).collect();
            let old = w.concat();
            // é and ö, 漢 and 字 share their first bytes: a match by bytes alone ends inside a character
            for _ in 0..r.below(5) { if !w.is_empty() { let at = r.below(w.len()); w[at] = word(&mut r) } }
            let new = w.concat();
            if let Some(j) = json(&old, id(old.as_bytes()), &new) { patched += 1; assert_eq!(apply_json(&old, &j), new, "round {round}") }
        }
        assert!(patched > 1500, "{patched}");
    }
    #[test]
    fn the_ends_the_same_and_nothing_shared() {
        let old: String = (0..200).map(|i| format!("row {i}, ")).collect();
        let same = |new: &str| json(&old, id(old.as_bytes()), new).map(|j| apply_json(&old, &j) == new);
        assert_eq!(find(old.as_bytes(), old.as_bytes(), true), Some(vec![Piece::Copy(0, old.len())]));
        assert_eq!(same(&format!("first {old}")), Some(true));
        assert_eq!(same(&format!("{old} last")), Some(true));
        assert_eq!(same(&old[1..]), Some(true));
        assert_eq!(same(&old[..old.len() - 1]), Some(true));
        assert_eq!(same(""), None);
        assert_eq!(json("", id(b""), &old), None);
        assert_eq!(same(&"other words altogether ".repeat(90)), None);
        // over half new: the whole goes
        assert_eq!(same(&format!("{old}{}", (0..400).map(|i| format!("{:x}.", i * 7919)).collect::<String>())), None);
    }
    /// One reply asked twice at once finds its base; a third does not, nor a name this connection was never sent; and what is held is bounded.
    #[test]
    fn a_connection_keeps_two_replies_and_none_that_is_too_long() {
        let text = |n: usize| -> std::sync::Arc<str> { format!("{}{n}", (0..200).map(|i| format!("row {i}, ")).collect::<String>()).into() };
        let name = |n: usize| hex(id(text(n).as_bytes()));
        let mut s = Sent::default();
        assert_eq!(s.patch("", text(0)), None);
        assert!(s.patch(&name(0), text(1)).is_some());
        let again = s.patch(&name(0), text(2)).unwrap();
        assert_eq!(apply_json(&text(0), &again), *text(2));
        assert_eq!(s.patch(&name(0), text(3)), None);
        assert_eq!(s.patch("0123456789abcdef", text(4)), None);
        assert_eq!(s.patch("not a name", text(4)), None);
        assert!(s.patch(&name(4), text(4)).is_some(), "the same again is one copy");
        assert!(s.bytes() <= 2 * text(4).len());
        let long: std::sync::Arc<str> = "x".repeat(MOST + 1).into();
        s.patch("", long.clone());
        assert_eq!(s.patch(&hex(id(long.as_bytes())), text(5)), None);
        assert!(s.bytes() <= 2 * MOST);
    }
    /// The models every app's test rebuilds (test/mobile/model_patch_cases.json) are what this hub sends.
    #[test]
    fn the_clients_models_are_this_hubs() {
        use base64::Engine;
        use crate::files::kicad::plot::{short_frame, solid_frame, Short, Solid};
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/mobile/model_patch_cases.json");
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let mut r = Rng(99);
        let d: Vec<u8> = (0..900).map(|_| r.below(256) as u8).collect();
        let so = |d: Vec<u8>, n| Solid { n, b: [0, 0, 0, 9, 9, 9], d, faces: vec![3, 4], without: "", short: None };
        let (mut moved, mut longer) = (d.clone(), d.clone());
        moved[400..410].fill(7);
        longer.splice(300..300, (0..40).map(|i| i as u8));
        let short = |s: &Solid| short_frame("2|/p|b", s, &Short { n: s.n, d: s.d.clone(), faces: vec![5], same: vec![1; 40], ..Default::default() });
        let was = so(d, 20);
        let made: Vec<serde_json::Value> = [
            ("a track moved", solid_frame("2|/p|b", &was), solid_frame("2|/p|b", &so(moved.clone(), 20))),
            ("a part more", solid_frame("2|/p|b", &was), solid_frame("2|/p|b", &so(longer, 21))),
            ("equal parts written once", short(&was), short(&so(moved, 20))),
        ].iter().map(|(name, old, new)| {
            let ps = find(old, new, false).unwrap();
            assert_eq!(apply(old, new, &ps), *new, "{name}");
            let patch = model("2|/p|b", old, new).unwrap();
            assert!(patch.len() < new.len() / 2, "{name}: {}", patch.len());
            serde_json::json!({"name": name, "held": b64(old), "patch": b64(&patch), "whole": b64(new)})
        }).collect();
        assert_eq!(model("2|/p|b", b"", &solid_frame("2|/p|b", &was)), None);
        let want = serde_json::to_string_pretty(&made).unwrap() + "\n";
        if std::env::var_os("BLESS").is_some() { std::fs::write(path, &want).unwrap() }
        assert_eq!(std::fs::read_to_string(path).unwrap(), want, "BLESS=1 writes it again");
    }
    /// How long a 5 MB model takes: the frames made, the patch found, the hashes. `--ignored --nocapture`, FRAMES=<old>,<new>.
    #[test] #[ignore]
    fn how_long_a_model_takes() {
        let f = std::env::var("FRAMES").unwrap(); let (a, b) = f.split_once(',').unwrap();
        let (a, b) = (std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
        for _ in 0..5 {
            let t = std::time::Instant::now(); let p = find(&a, &b, false).map(|p| p.len()); let found = t.elapsed();
            let m = model("k", &a, &b).map(|m| m.len());
            println!("{} -> {}: {p:?} pieces, {m:?} bytes, found in {found:?}, whole {:?}", a.len(), b.len(), t.elapsed() - found);
        }
    }
    /// The cases both phones' and the web's tests rebuild (test/mobile/byte_patch_cases.json) are what this hub sends.
    #[test]
    fn the_clients_cases_are_this_hubs() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/mobile/byte_patch_cases.json");
        let row = |i: usize, s: &str| format!("{{\"id\":\"t{i}\",\"title\":\"board {i}\",\"say\":\"{s}\"}},");
        let old: String = (0..12).map(|i| row(i, "näher 漢")).collect();
        let cases: Vec<(&str, String, String)> = vec![
            ("the same", old.clone(), old.clone()),
            ("a word in the middle", old.clone(), old.replacen("board 5", "board five \\ \u{1f408}", 1)),
            ("a letter that shares its first byte", old.clone(), old.replacen("näher", "nöher", 1)),
            ("new at the front", old.clone(), format!("{}{old}", row(99, "first"))),
            ("new at the end", old.clone(), format!("{old}{}", row(98, "last"))),
            ("rows the other way round", old.clone(), format!("{}{}", &old[old.find("{\"id\":\"t6").unwrap()..], &old[..old.find("{\"id\":\"t6").unwrap()])),
        ];
        let made: Vec<serde_json::Value> = cases.iter().map(|(name, old, new)| {
            let j = json(old, id(old.as_bytes()), new).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(apply_json(old, &j), *new, "{name}");
            serde_json::json!({"name": name, "held": old, "reply": serde_json::from_str::<serde_json::Value>(&j).unwrap(), "whole": new})
        }).collect();
        let want = serde_json::to_string_pretty(&made).unwrap() + "\n";
        if std::env::var_os("BLESS").is_some() { std::fs::write(path, &want).unwrap() }
        assert_eq!(std::fs::read_to_string(path).unwrap(), want, "BLESS=1 writes it again");
    }
}
