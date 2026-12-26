//! Durable memories. Both prompt selection and explicit recall use the same token
//! weights. Archiving is a read-time filter, so old notes remain recoverable.
use super::world::Mem;
use std::collections::{BTreeSet, HashSet};

const STOP: &[&str] = &[
    "to", "of", "in", "on", "at", "is", "it", "be", "or", "as", "we", "my", "so", "no", "if", "do",
    "by", "an", "up", "go", "the", "and", "for", "you", "your", "with", "that", "this", "are",
    "was", "can", "will", "what", "how", "please", "from", "have", "not", "but", "about", "into",
    "our", "any", "all", "working", "system", "currently", "using", "does", "did", "has",
    "had", "been", "just", "really", "make", "want", "need", "right", "now", "also", "still",
    "check", "status", "would", "could", "should", "there", "here", "doing", "get", "then",
];

fn tokens(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().nth(1).is_some())
        .map(str::to_lowercase)
        .filter(|t| !STOP.contains(&t.as_str()))
}

pub fn archived(m: &Mem, now: u64) -> bool {
    if m.pinned || m.kind == "user" { return false }
    let days = match m.kind.as_str() {
        "note" => 30,
        "pref" | "fact" => 90,
        _ => return false,
    };
    now.saturating_sub(m.updated) > days * 86400
}

pub fn preference(m: &Mem) -> bool {
    m.kind == "pref" || m.key.starts_with("pref.")
}

// Only conflate simple plurals. Never expand short technical terms into prefixes.
fn stem(s: &str) -> &str {
    if s.len() > 4 && !s.ends_with("ss") {
        s.strip_suffix('s').unwrap_or(s)
    } else {
        s
    }
}

#[inline]
fn is_stop(w: &str) -> bool {
    STOP.contains(&w)
}

/// Zero-allocation ASCII fast-path token visitor matching `tokens(s)` identically.
#[inline]
fn for_each_token(s: &str, mut f: impl FnMut(&str)) {
    let mut stack = [0u8; 64];
    for raw in s.split(|c: char| !c.is_alphanumeric()) {
        if raw.len() < 2 {
            continue;
        }
        if raw.is_ascii() {
            if raw.len() <= stack.len() {
                for (dst, &b) in stack.iter_mut().zip(raw.as_bytes()) {
                    *dst = b.to_ascii_lowercase();
                }
                // SAFETY: `raw` is valid ASCII and lowercasing preserves ASCII validity.
                let w = unsafe { std::str::from_utf8_unchecked(&stack[..raw.len()]) };
                if !is_stop(w) {
                    f(w);
                }
            } else {
                let w = raw.to_ascii_lowercase();
                if !is_stop(&w) {
                    f(&w);
                }
            }
        } else if raw.chars().nth(1).is_some() {
            let w = raw.to_lowercase();
            if !is_stop(&w) {
                f(&w);
            }
        }
    }
}

/// BM25 (k1=1.2, b=0.75) with title/tag weighting and an exact-token bonus.
/// Keep only query terms in the per-document frequency maps. Sorted terms and a
/// key tie-break make the ordering independent of the memory map's iteration order.
pub fn rank<'a>(ms: &[&'a Mem], query: &str, now: u64) -> Vec<(f64, &'a Mem)> {
    let words: BTreeSet<_> = tokens(query).collect();
    let terms: crate::state::FastMap<&str, usize> = words
        .iter()
        .map(|t| stem(t))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, t)| (t, i))
        .collect();
    let n_terms = terms.len();
    let mut df = vec![0usize; n_terms];
    let mut total = 0usize;
    let mut docs: Vec<(&'a Mem, usize, Vec<(usize, usize, bool)>)> = Vec::with_capacity(ms.len());
    let mut scratch: Vec<(usize, bool)> = vec![(0, false); n_terms];
    let mut touched: Vec<usize> = Vec::with_capacity(n_terms);
    for &m in ms {
        let mut len = 0usize;
        if n_terms > 0 {
            for (field, weight) in [(&m.key, 3usize), (&m.tags, 3usize), (&m.text, 1usize)] {
                for_each_token(field, |word| {
                    len += 1;
                    if let Some(&i) = terms.get(stem(word)) {
                        let entry = &mut scratch[i];
                        if entry.0 == 0 {
                            df[i] += 1;
                            touched.push(i);
                        }
                        entry.0 += weight;
                        if !entry.1 && words.contains(word) {
                            entry.1 = true;
                        }
                    }
                });
            }
        }
        total += len;
        let counts: Vec<(usize, usize, bool)> = if touched.is_empty() {
            Vec::new()
        } else {
            touched.sort_unstable();
            let v = touched.iter().map(|&i| {
                let (tf, exact) = scratch[i];
                scratch[i] = (0, false);
                (i, tf, exact)
            }).collect();
            touched.clear();
            v
        };
        docs.push((m, len, counts));
    }
    let n = ms.len() as f64;
    let avg = total.max(1) as f64 / n.max(1.0);
    let mut out: Vec<_> = docs
        .into_iter()
        .map(|(m, len, counts)| {
            let norm = 1.2 * (0.25 + 0.75 * len as f64 / avg);
            let score: f64 = counts
                .into_iter()
                .map(|(i, tf, exact)| {
                    let idf = ((n + 1.0) / (df[i] as f64 + 0.5)).ln();
                    idf * (2.2 * tf as f64 / (tf as f64 + norm) + if exact { 0.4 } else { 0.0 })
                })
                .sum();
            let age = if m.pinned || m.kind == "user" { 0 } else { now.saturating_sub(m.updated) };
            (score / (1.0 + age as f64 / (30.0 * 86400.0)), m)
        })
        .collect();
    out.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(b.1.updated.cmp(&a.1.updated))
            .then(a.1.key.cmp(&b.1.key))
    });
    out
}

pub fn guidance(ms: &[&Mem], key: &str, kind: &str, text: &str) -> String {
    let max = if kind == "note" { 800 } else { 400 };
    let mut note = format!("remembered {key}");
    if text.chars().count() > max {
        note.push_str(&format!(
            ". Try to keep {kind} entries under {max} characters and leave details in the thread."
        ));
    }
    if !ms.iter().any(|m| m.key == key) {
        let keys = |s: &str| tokens(s).collect::<HashSet<_>>();
        let q = keys(key);
        let mut similar: Vec<_> = ms
            .iter()
            .filter(|m| m.kind == kind || (key.starts_with("pref.") && preference(m)))
            .filter_map(|m| {
                let other = keys(&m.key);
                let common = q.intersection(&other).count();
                let union = q.len() + other.len() - common;
                (5 * common > 3 * union || (common >= 3 && 2 * common >= union))
                    .then_some(m.key.as_str())
            })
            .collect();
        similar.sort_unstable();
        if !similar.is_empty() {
            note.push_str(&format!(
                " Similar existing keys include {}. Consider updating one of them.",
                similar.into_iter().take(4).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    note
}

pub fn priority(m: &Mem) -> bool {
    m.pinned || m.scope == "global" || m.kind == "user"
}

pub fn block(ms: &[&Mem], text: &str, now: u64, project: &str, name: &str) -> String {
    if ms.is_empty() {
        return String::new();
    }
    let eligible: Vec<_> = ms
        .iter()
        .copied()
        .filter(|m| {
            !archived(m, now)
                && m.scope
                    .strip_prefix("project:")
                    .is_none_or(|id| !project.is_empty() && id == project)
        })
        .collect();
    let mut standing = vec![];
    let mut recalled = vec![];
    let query = if project.is_empty() {
        text.to_owned()
    } else {
        format!("{text} {name} {project}")
    };
    for (score, m) in rank(&eligible, &query, now) {
        let scoped = m.scope.starts_with("project:");
        if m.kind == "user" || preference(m) {
            standing.push((priority(m), scoped || score > 0.0, m));
        } else if score > 0.0 || scoped {
            recalled.push(m);
        }
    }
    // Stable within each tier, retaining relevance then recency.
    standing.sort_by_key(|(global, matched, _)| (!global, !matched));
    let matched = standing.len() + recalled.len();
    let mut shown = 0;
    let mut out = String::from("<memory>\n");
    for (tag, mut room, list) in [
        (
            "standing_rules",
            6000usize,
            standing.into_iter().map(|(_, _, m)| m).collect::<Vec<_>>(),
        ),
        ("recalled_memory", 4000, recalled),
    ] {
        out.push_str(&format!("<{tag}>\n"));
        let mut skips = 0;
        for m in list {
            let mut line = super::mail::route::mem_line(m);
            if tag == "recalled_memory" && line.chars().nth(600).is_some() {
                line = line.chars().take(599).collect();
                line.push('…');
            }
            let len = line.chars().count() + 1;
            if len > room {
                skips += 1;
                if skips > 2 { break; }
                continue;
            }
            room -= len;
            shown += 1;
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str(&format!("</{tag}>\n"));
    }
    out.push_str(&format!("<memory_index>Showing {shown} of {matched} matching memories ({} total); use memory_recall(query) for more</memory_index>\n</memory>", ms.len()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(key: &str, kind: &str, text: &str, updated: u64) -> Mem {
        Mem {
            key: key.into(),
            kind: kind.into(),
            text: text.into(),
            created: updated,
            updated,
            bot: "bot".into(),
            tags: String::new(),
            pinned: false,
            scope: String::new(),
        }
    }

    #[test]
    fn independent_unicode_budgets_and_scope() {
        let now = 4_000_000;
        let mut ms: Vec<_> = (0..40)
            .map(|i| mem(&format!("pref.filler{i}"), "pref", &"é".repeat(450), now))
            .collect();
        ms.push(mem("pref.pin", "pref", "preserve this", 1));
        ms.last_mut().unwrap().pinned = true;
        ms.push(mem("pref.global", "pref", "always", 2));
        ms.last_mut().unwrap().scope = "global".into();
        ms.push(mem("pref.rf", "pref", "prioritize", 3));
        ms.push(mem("pref.oversize", "user", &"X".repeat(6200), now));
        ms.push(mem("project.local", "howto", "scoped", now));
        ms.last_mut().unwrap().scope = "project:p1".into();
        ms.push(mem("project.match", "fact", "Orchard", now));
        ms.push(mem("project.stale", "note", "RF", 1));
        ms.push(mem("project.fresh", "note", "RF", now - 30 * 86400));
        ms.push(mem("fact.rf", "fact", &"RF ".repeat(1800), now));
        let refs = ms.iter().collect::<Vec<_>>();
        let block = block(&refs, "RF", now, "p1", "Orchard");
        for word in [
            "pref.pin",
            "pref.global",
            "pref.rf",
            "project.local",
            "project.match",
            "fact.rf",
            "project.fresh",
            "<memory_index>Showing",
            "49 total",
        ] {
            assert!(block.contains(word), "{word}")
        }
        for word in ["project.stale", "pref.oversize"] {
            assert!(!block.contains(word), "{word}")
        }
        for (tag, max) in [("standing_rules", 6000), ("recalled_memory", 4000)] {
            let body = block
                .split_once(&format!("<{tag}>\n"))
                .unwrap()
                .1
                .split_once(&format!("</{tag}>"))
                .unwrap()
                .0;
            assert!(body.chars().count() <= max && !body.is_empty());
        }
        assert!(!super::block(&refs, "scoped", now, "p2", "").contains("project.local"));
    }

    #[test]
    fn audit_age_weight_exemptions_and_meta_words() {
        let now = 4_000_000;
        let recent = mem("a", "fact", "memory", now);
        let old = mem("b", "fact", "memory", now - 30 * 86400);
        let mut pinned = old.clone();
        pinned.pinned = true;
        let user = mem("c", "user", "memory", old.updated);
        let ranked = rank(&[&recent, &old, &pinned, &user], "memory", now);
        assert_eq!(ranked[0].0, ranked[2].0);
        assert!(ranked[3].0 < ranked[2].0);
        assert_eq!(tokens("How's the memory system working? currently using does did has had been just really make want need right now also still check status").collect::<Vec<_>>(),["memory"]);
    }

    #[test]
    fn audit_archiving_duplicate_keys_and_misclassified_rules() {
        let now = 100 * 86400;
        let mut m = mem("pref.claude-opus-direct", "fact", "choose provider", 1);
        assert!(archived(&m, now));
        m.pinned = true;
        assert!(!archived(&m, now));
        assert!(block(&[&m], "", now, "", "").contains(&m.key));
        assert!(guidance(&[&m], "pref.claude-opus-provider", "pref", "").contains(&m.key));
        assert!(!archived(&mem("x", "user", "y", 1), now));
        assert!(archived(&mem("x", "pref", "y", 1), now));
    }

    #[test]
    fn audit_caps_recalled_notes_and_stops_packing_after_misses() {
        let huge = mem("mega", "note", &"target ".repeat(450), 20);
        let rendered = block(&[&huge], "target", 20, "", "");
        assert!(rendered.contains("…") && rendered.chars().count() < 900);
        let mut rules: Vec<_> = (0..16)
            .map(|i| mem(&format!("pref.{i}"), "pref", &"x".repeat(500), 20))
            .collect();
        rules.push(mem("pref.stale", "pref", "short", 1));
        assert!(!block(&rules.iter().collect::<Vec<_>>(), "", 20, "", "").contains("pref.stale"));
    }
}
