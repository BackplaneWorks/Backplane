//! Search the same immutable event pointers as zoom. Load only candidate pages
//! on the blocking pool, newest first. No second numbering or archive scan.
use super::{message_of, tree, Leaf, Recall, WHO};
use crate::bots::clock::{civil, days, TzRule};
use serde_json::{json, Value};

pub(super) fn definition() -> Value {
    json!({"name":"memory_search","description":"Search this conversation, including archived history. Newest first. All query words must match. Omit query for a timeline. Dates are inclusive UTC days. Open a result in one step with memory_zoom(id, 1).",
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
                .map(|v| {
                    v.as_str()
                        .and_then(day)
                        .ok_or("use a valid YYYY-MM-DD date")
                })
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
        let mut words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        words.sort();
        words.dedup();
        Ok(Self {
            start,
            end,
            role,
            words,
            limit,
        })
    }
    fn matches(&self, l: &Leaf) -> bool {
        (self.start..=self.end).contains(&l.at) && self.role.is_none_or(|r| r == l.who)
    }
    fn snippet(&self, text: &str) -> Option<String> {
        let line = tree::flat(text);
        let lower = line.to_lowercase();
        let mut first = usize::MAX;
        for word in &self.words {
            // Short identifiers and numbers are words: UI must not match
            // "build", and a search for ticket 2 must not return 312.
            let pos = lower
                .match_indices(word.as_str())
                .find(|(i, _)| {
                    (!word.starts_with(char::is_alphanumeric)
                        || !lower[..*i].ends_with(char::is_alphanumeric))
                        && (!word.ends_with(char::is_alphanumeric)
                            || !lower[*i + word.len()..].starts_with(char::is_alphanumeric))
                })?
                .0;
            first = first.min(pos);
        }
        let skip = if first == usize::MAX {
            0
        } else {
            lower[..first].chars().count().saturating_sub(72)
        };
        let mut s = String::new();
        if skip > 0 {
            s.push('…')
        }
        s.extend(line.chars().skip(skip).take(300));
        Some(s)
    }
}

impl Recall {
    pub(super) async fn search(&self, th: &str, a: &Value, now: u64) -> Result<Value, String> {
        let f = Filter::parse(a, now)?;
        let leaves = self.leaves(th).await;
        let store = self.hub.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut hits=Vec::new();
            let mut candidates=leaves.iter().enumerate().rev().filter(|(_,l)|f.matches(l));
            loop {
                let page:Vec<_>=candidates.by_ref().take(256).collect();
                if page.is_empty(){break}
                let idxs:Vec<_>=page.iter().map(|(_,l)|l.seq as usize-1).collect();
                let rows=store.get_many(&idxs).map_err(|e|e.to_string())?;
                for ((id,l),raw) in page.into_iter().zip(rows){
                    let (_,text,_)=message_of(&raw).ok_or("unreadable memory event")?;
                    if let Some(snippet)=f.snippet(&text){
                        hits.push(json!({"id":id,"date_iso":TzRule::utc0().iso(l.at),"who":WHO[l.who as usize],"snippet":snippet}));
                        if hits.len()==f.limit {return Ok(Value::Array(hits))}
                    }
                }
            }
            Ok(Value::Array(hits))
        }).await.map_err(|e|e.to_string())?
    }
}
