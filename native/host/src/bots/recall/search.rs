//! Search the same immutable event pointers as zoom. Load only candidate pages
//! on the blocking pool, newest first. No second numbering or archive scan.
use super::{tree, Leaf, Recall, WHO};
use crate::bots::clock::{civil, days, TzRule};
use serde_json::{json, Value};

pub(super) fn definition() -> Value {
    json!({"name":"memory_search","description":"Search this conversation, including archived history. All words must match. Quote exact phrases. Phrase and nearby matches first, newest within each group. Omit query for a timeline. Dates are inclusive UTC days. Open a result in one step with memory_zoom(id, 1).",
      "inputSchema":{"type":"object","properties":{
        "query":{"type":"string"},"from_date":{"type":"string","description":"YYYY-MM-DD"},
        "to_date":{"type":"string","description":"YYYY-MM-DD"},"last_hours":{"type":"integer","minimum":1},
        "role":{"type":"string","enum":["user","assistant","system","you","note"]},
        "limit":{"type":"integer","minimum":1,"maximum":100,"default":20}}}})
}

struct Filter {
    start: u64,
    end: u64,
    role: Option<u8>,
    words: Vec<String>,
    phrase: String,
    limit: usize,
}

fn day(s: &str) -> Option<u64> {
    if s.len() != 10 {
        return None;
    }
    let (y, m, d) = (
        s.get(..4)?.parse().ok()?,
        s.get(5..7)?.parse().ok()?,
        s.get(8..)?.parse().ok()?,
    );
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || s != format!("{y:04}-{m:02}-{d:02}")
    {
        return None;
    }
    let day = days(y, m, d);
    (civil(day) == (y, m, d)).then_some(day * 86400)
}

impl Filter {
    fn parse(a: &Value, now: u64) -> Result<Self, &'static str> {
        let date = |k: &str| {
            a.get(k)
                .map(|v| v.as_str().and_then(day).ok_or("use a valid YYYY-MM-DD date"))
                .transpose()
        };
        let mut start = date("from_date")?.unwrap_or(0);
        let mut end = date("to_date")?.map_or(u64::MAX, |d| d + 86399);
        if start > end {
            return Err("from_date must precede or equal to_date");
        }
        if let Some(hours) = a.get("last_hours") {
            let h = hours
                .as_u64()
                .filter(|h| *h > 0)
                .ok_or("last_hours must be a positive integer")?;
            start = start.max(now.saturating_sub(h.saturating_mul(3600)));
            end = end.min(now);
        }
        let role = match a.get("role").map(Value::as_str) {
            None => None,
            Some(Some("user")) => Some(0),
            Some(Some("assistant" | "you")) => Some(1),
            Some(Some("system" | "note")) => Some(3),
            _ => return Err("invalid role"),
        };
        let limit = match a.get("limit") {
            None => 20,
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=100).contains(n))
                .ok_or("limit must be 1–100")? as usize,
        };
        let query = match a.get("query") {
            None => "",
            Some(v) => v.as_str().ok_or("query must be text")?,
        };
        let mut words = Vec::new();
        let term = |s: &str| {
            let word = s.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_');
            // Keep language suffixes such as C++ and C#.
            word.trim_end_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '+' | '#')).to_lowercase()
        };
        for (i, chunk) in query.split('"').enumerate() {
            if i % 2 == 1 {
                let phrase = term(chunk);
                if !phrase.is_empty() {
                    words.push(phrase);
                }
            } else {
                words.extend(chunk.split_whitespace().map(term).filter(|s| !s.is_empty()));
            }
        }
        if words.is_empty() && !query.trim().is_empty() {
            return Err("enter a word or phrase");
        }
        let phrase = words.join(" ");
        words.sort();
        words.dedup();
        Ok(Self {
            start,
            end,
            role,
            words,
            phrase,
            limit,
        })
    }
    fn matches(&self, l: &Leaf) -> bool {
        (self.start..=self.end).contains(&l.at) && self.role.is_none_or(|r| r == l.who)
    }
    // Class 0 is an exact phrase, 1 is a local match, 2 is a scattered match.
    // Use original character offsets even when Unicode lowercasing expands.
    fn snippet(&self, text: &str) -> Option<(u8, String)> {
        let line = tree::flat(text);
        if self.words.is_empty() {
            return Some((0, line.chars().take(300).collect()));
        }
        let lower = line.to_lowercase();
        let ident = |c: char| c.is_alphanumeric() || c == '_';
        let boundary =
            |start: usize, end: usize| !lower[..start].ends_with(ident) && !lower[end..].starts_with(ident);
        // Exact matches are already the best possible class. Avoid building
        // a position list for common single terms.
        if let Some((pos, phrase)) = lower
            .match_indices(&self.phrase)
            .find(|(i, s)| boundary(*i, *i + s.len()))
        {
            let center = pos + phrase.len() / 2;
            let center = if line.is_ascii() {
                center
            } else {
                let mut bytes = 0;
                line.chars()
                    .take_while(|c| {
                        bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
                        bytes <= center
                    })
                    .count()
            };
            return Some((0, excerpt(&line, center)));
        }
        let mut hits = Vec::new();
        for (id, word) in self.words.iter().enumerate() {
            let before = hits.len();
            for (pos, _) in lower.match_indices(word) {
                if boundary(pos, pos + word.len()) {
                    hits.push((pos, pos + word.len(), id));
                }
            }
            if hits.len() == before {
                return None;
            }
        }
        let mut offsets = Vec::new();
        if !line.is_ascii() {
            for (i, c) in line.chars().enumerate() {
                for folded in c.to_lowercase() {
                    offsets.extend(std::iter::repeat_n(i, folded.len_utf8()));
                }
            }
            offsets.push(line.chars().count());
        }
        let index = |pos: usize| offsets.get(pos).copied().unwrap_or(pos);
        hits.sort_unstable();
        let mut counts = vec![0; self.words.len()];
        let mut left = 0;
        let mut distinct = 0;
        let mut best = (usize::MAX, 0);
        // A phrase and a word can overlap, so keep the rightmost end in the window.
        let mut ends = std::collections::BTreeSet::new();
        for (right, &(_, end, id)) in hits.iter().enumerate() {
            if counts[id] == 0 {
                distinct += 1;
            }
            counts[id] += 1;
            ends.insert((end, right));
            while distinct == counts.len() {
                let (start, stop, old) = hits[left];
                let first = index(start);
                best = best.min((index(ends.last()?.0) - first, first));
                counts[old] -= 1;
                if counts[old] == 0 {
                    distinct -= 1;
                }
                ends.remove(&(stop, left));
                left += 1;
            }
        }
        let (width, start) = best;
        let (class, center) = if width <= 400 {
            (1, start + width / 2)
        } else {
            (2, start)
        };
        Some((class, excerpt(&line, center)))
    }
}

fn excerpt(line: &str, center: usize) -> String {
    let skip = center.saturating_sub(150);
    let mut s = if skip > 0 { "…".to_owned() } else { String::new() };
    s.extend(line.chars().skip(skip).take(300));
    s
}

impl Recall {
    pub(super) async fn search(&self, th: &str, a: &Value, now: u64) -> Result<Value, String> {
        let f = Filter::parse(a, now)?;
        let leaves = self.leaves(th).await;
        let store = self.hub.store.clone();
        let cache = self.leaf_texts.clone();
        tokio::task::spawn_blocking(move || {
            let mut groups = [Vec::new(), Vec::new(), Vec::new()];
            let mut candidates = leaves.iter().enumerate().rev().filter(|(_, l)| f.matches(l));
            let empty = super::Kept::default();
            let lens = Default::default();
            loop {
                let page: Vec<_> = candidates.by_ref().take(256).collect();
                if page.is_empty() { break; }
                let r = super::Reader::with_caches(&store, &empty, &leaves, &lens, None, Some(&cache));
                let parts: Vec<_> = page.iter().map(|(id, _)| (0, *id as u64)).collect();
                r.preload_messages(&parts);
                for (id, l) in page {
                    let messages = r.parsed_msgs.borrow();
                    let msg = messages.get(&(l.seq as usize)).ok_or("unreadable memory event")?;
                    if let Some((class, snippet)) = f.snippet(&msg.1) {
                        let group = &mut groups[class as usize];
                        if group.len() < f.limit {
                            group.push(json!({"id":id,"date_iso":TzRule::utc0().iso(l.at),"who":WHO[l.who as usize],"snippet":snippet}));
                        }
                    }
                    if groups[0].len() == f.limit { break; }
                }
                if groups[0].len() == f.limit { break; }
            }
            Ok(Value::Array(groups.into_iter().flatten().take(f.limit).collect()))
        }).await.map_err(|e| e.to_string())?
    }
}
