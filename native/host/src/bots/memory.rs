//! Durable memories. Both prompt selection and explicit recall use the same token
//! weights. Archiving is a read-time filter, so old notes remain recoverable.
use super::world::Mem;
use std::collections::{BTreeSet, HashMap, HashSet};

const STOP: &[&str] = &[
    "to", "of", "in", "on", "at", "is", "it", "be", "or", "as", "we", "my", "so", "no", "if", "do",
    "by", "an", "up", "go", "the", "and", "for", "you", "your", "with", "that", "this", "are",
    "was", "can", "will", "what", "how", "please", "from", "have", "not", "but", "about", "into",
    "our", "any", "all",
];

fn tokens(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().nth(1).is_some())
        .map(str::to_lowercase)
        .filter(|t| !STOP.contains(&t.as_str()))
}

pub fn archived(m: &Mem, now: u64) -> bool {
    m.kind == "note" && now.saturating_sub(m.updated) > 30 * 86400
}

// Only conflate simple plurals. Never expand short technical terms into prefixes.
fn stem(s: &str) -> &str {
    if s.len() > 4 && !s.ends_with("ss") {
        s.strip_suffix('s').unwrap_or(s)
    } else {
        s
    }
}

/// BM25 (k1=1.2, b=0.75) with title/tag weighting and an exact-token bonus.
/// Keep only query terms in the per-document frequency maps. Sorted terms and a
/// key tie-break make the ordering independent of the memory map's iteration order.
pub fn rank<'a>(ms: &[&'a Mem], query: &str) -> Vec<(f64, &'a Mem)> {
    let words: BTreeSet<_> = tokens(query).collect();
    let terms: HashMap<_, _> = words
        .iter()
        .map(|t| stem(t))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, t)| (t, i))
        .collect();
    let mut df = vec![0usize; terms.len()];
    let mut total = 0usize;
    let mut docs = Vec::with_capacity(ms.len());
    for &m in ms {
        let mut counts = std::collections::BTreeMap::new();
        let mut len = 0usize;
        if !terms.is_empty() {
            for (field, weight) in [(&m.key, 3), (&m.tags, 3), (&m.text, 1)] {
                for word in tokens(field) {
                    len += 1;
                    if let Some(&i) = terms.get(stem(&word)) {
                        let entry = counts.entry(i).or_insert((0usize, false));
                        if entry.0 == 0 {
                            df[i] += 1;
                        }
                        entry.0 += weight;
                        entry.1 |= words.contains(&word);
                    }
                }
            }
        }
        total += len;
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
                .map(|(i, (tf, exact))| {
                    let idf = ((n + 1.0) / (df[i] as f64 + 0.5)).ln();
                    idf * (2.2 * tf as f64 / (tf as f64 + norm) + if exact { 0.4 } else { 0.0 })
                })
                .sum();
            (score, m)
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
            .filter(|m| m.kind == kind)
            .filter_map(|m| {
                let other = keys(&m.key);
                (5 * q.intersection(&other).count() > 3 * q.union(&other).count())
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
    for (score, m) in rank(&eligible, &query) {
        let scoped = m.scope.starts_with("project:");
        if matches!(m.kind.as_str(), "user" | "pref") {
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
        for m in list {
            let line = super::mail::route::mem_line(m);
            let len = line.chars().count() + 1;
            if len > room {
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
    fn token_boundaries_frequency_and_exact_match() {
        let query = "UI PR 3D CI CD V2 OS VM RF IP DC SD IO";
        assert_eq!(tokens(query).count(), 13);
        assert_eq!(tokens("to my we the").count(), 0);
        let a = mem("project.hybrid", "fact", "build profile router", 1);
        let b = mem("project.ui", "fact", "routers", 2);
        let c = mem("project.3d", "fact", "board", 3);
        let ms = [&a, &b, &c];
        let first = rank(&ms, "UI 3D");
        assert_eq!(first, rank(&ms, "UI UI 3D UI"));
        assert_eq!(first[2], (0., &a));
        assert_eq!(rank(&ms, "router")[0].1, &a);
        assert!(rank(&ms, "PR").iter().all(|(score, _)| *score == 0.0));
        assert_eq!(rank(&ms, "board project")[0].1, &c);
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
            "project.fresh",
            "<memory_index>Showing",
            "49 total",
        ] {
            assert!(block.contains(word), "{word}")
        }
        for word in ["project.stale", "pref.oversize", "fact.rf"] {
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
}
