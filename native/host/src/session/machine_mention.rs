//! One snapshot and one ranking for composer.popup, mentions.list, pills and agent context.
//! No network or mirror reads on the keystroke path.
use super::{score, slug};
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock, RwLock};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MachineRow {
    pub name: String, // the person's label
    pub link: String, // empty for this hub
    // Pair links change across hubs. Only the authenticated far outbox needs the shared id.
    pub mid: String,
    pub hostname: String,
    pub alias: String, // the name the peer advertises, even after a local rename
    pub os: String,
    pub arch: String,
    pub away: bool,
    pub projects: Vec<(String, String)>,
    pub threads: Vec<(String, String)>,
}

static MACHINES: LazyLock<RwLock<Arc<Vec<MachineRow>>>> = LazyLock::new(Default::default);
pub fn set_machines(v: Vec<MachineRow>) {
    *MACHINES.write().unwrap() = Arc::new(v);
}
pub(crate) fn machines_arc() -> Arc<Vec<MachineRow>> {
    Arc::clone(&MACHINES.read().unwrap())
}
/// O(1) identity pointer of the current `MACHINES` snapshot (changes on every `set_machines` call).
pub(crate) fn machines_ptr() -> usize {
    Arc::as_ptr(&*MACHINES.read().unwrap()) as usize
}

impl MachineRow {
    pub fn local(&self) -> bool {
        self.link.is_empty()
    }

    /// A picked spelling must survive a round trip, even if a peer shares this host's name.
    fn word(&self, ms: &[Self]) -> String {
        let s = slug(&self.name);
        if self.local() {
            return "~local".into();
        }
        if s.is_empty()
            || matches!(
                s.as_str(),
                "local" | "here" | "this" | "me" | "this-machine"
            )
            || ms.iter().any(|m| {
                m.link != self.link && (slug(&m.name) == s || m.link.eq_ignore_ascii_case(&s))
            })
        {
            return format!("~{}", self.link);
        }
        format!("~{s}")
    }

    fn rank(&self, q: &str) -> u32 {
        if q.is_empty() {
            return 1;
        }
        if self.local() && matches!(q, "local" | "here" | "this" | "me" | "this-machine") {
            return 200;
        }
        if self.link.eq_ignore_ascii_case(q) {
            return 190;
        }
        if slug(&self.name) == q {
            return 180;
        }
        let mut best = 0;
        if !self.local() && q.len() >= 4 {
            let link = self.link.to_ascii_lowercase();
            if link.ends_with(q) {
                best = 150
            } else if link.starts_with(q) {
                best = 110
            }
        }
        for name in [&self.name, &self.hostname, &self.alias] {
            let short = name.split('.').next().unwrap_or("");
            for n in [name.as_str(), short] {
                let s = slug(n);
                if s == q {
                    return 170;
                }
                if s.ends_with(&format!("-{q}")) {
                    best = best.max(140)
                }
                best = best.max(score(&s, n, q));
            }
        }
        if self.local() {
            best = best.max(score("local", "local", q))
        }
        best
    }

    pub fn detail(&self) -> String {
        [&self.name, &self.os, &self.arch]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn metadata(&self) -> Value {
        json!({"name":self.name, "link":self.link, "local":self.local(), "online":!self.away,
               "hostname":self.hostname, "alias":self.alias, "os":self.os, "arch":self.arch})
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MachineMatch<'a> {
    One(&'a MachineRow),
    Ambiguous,
    Unknown,
    NotTag,
}

/// Online state breaks display ties only. Never let a reachability change redirect an ambiguous tag.
pub fn machine_match<'a>(ms: &'a [MachineRow], word: &str) -> MachineMatch<'a> {
    let Some(raw) = word.strip_prefix('~') else {
        return MachineMatch::NotTag;
    };
    if raw.is_empty()
        || raw.len() > 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return MachineMatch::NotTag;
    }
    let q = slug(raw);
    if q.is_empty() {
        return MachineMatch::NotTag;
    }
    let mut rank = 0;
    let mut result = MachineMatch::Unknown;
    for m in ms {
        let r = m.rank(&q);
        // In-order letters, substrings and partial words help find a choice, but must
        // never assign work. Only a full alias/suffix or a clear prefix can do that.
        if r < 100 || (r < 140 && q.len() < 3) {
            continue;
        }
        if r > rank {
            rank = r;
            result = MachineMatch::One(m)
        } else if r == rank {
            result = MachineMatch::Ambiguous
        }
    }
    // Approximate quantities (~10ms) and shell/Markdown syntax are not assignments.
    if rank < 150 && !raw.as_bytes()[0].is_ascii_alphabetic() {
        return MachineMatch::NotTag;
    }
    result
}

/// Freeze the composing hub's choice before an offline send or delivery to a far bot.
/// Only machine IDs travel. Names and link IDs can mean different things at the other end.
pub fn forward_targets(ms: &[MachineRow], text: &str) -> Value {
    let mut out = serde_json::Map::new();
    for word in text.split(super::ref_sep).map(super::trim_word) {
        match machine_match(ms, word) {
            MachineMatch::NotTag => continue,
            MachineMatch::One(m) => out.insert(word.into(), json!(m.mid)),
            _ => out.insert(word.into(), Value::Null),
        };
    }
    Value::Object(out)
}

/// Null means a local request. A missing binding from an older peer means an
/// empty mapping, never permission to resolve a word on a different hub.
pub fn received_targets(params: &Value) -> Value {
    match &params["machineTargets"] {
        v @ Value::Object(_) => v.clone(),
        _ => json!({}),
    }
}

/// Hold the original bindings across a second hop, including during a home move.
/// Never accept a client-supplied map as an authenticated peer's choice.
pub fn bind_forward(params: &mut Value, forwarded: bool) {
    if forwarded {
        params["machineTargets"] = received_targets(params);
    } else {
        if let Some(obj) = params.as_object_mut() {
            obj.remove("machineTargets");
        }
        if let Some(text) = params["text"].as_str().filter(|t| t.contains('~')) {
            params["machineTargets"] = forward_targets(&machines_arc(), text);
        }
    }
}

/// Resolve a forwarded tag only among this hub's own paired machines. An old or
/// incomplete pairing must never reinterpret ~local as the receiving machine.
pub fn assigned<'a>(ms: &'a [MachineRow], word: &str, bindings: &Value) -> MachineMatch<'a> {
    if !word.starts_with('~') {
        return MachineMatch::NotTag;
    }
    // A numeric suffix can be a link here and look like a quantity on the other hub.
    // Use the composing hub's binding before doing any receiver-relative matching.
    let Some(id) = bindings.get(word) else {
        return match machine_match(ms, word) {
            MachineMatch::NotTag => MachineMatch::NotTag,
            _ if bindings.is_object() => MachineMatch::Unknown,
            tag => tag,
        };
    };
    let Some(mid) = id.as_str().filter(|id| !id.is_empty()) else {
        return MachineMatch::Unknown;
    };
    let mut hits = ms.iter().filter(|m| m.mid == mid);
    match (hits.next(), hits.next()) {
        (None, _) => MachineMatch::Unknown,
        (Some(m), None) => MachineMatch::One(m),
        _ => MachineMatch::Ambiguous,
    }
}

/// A single assignment can come after its project. With multiple tags, read left to right.
pub fn initial_scope<'a>(
    text: &str,
    resolve: impl Fn(&str) -> MachineMatch<'a>,
) -> MachineMatch<'a> {
    if !text.contains('~') {
        return MachineMatch::NotTag;
    }
    let mut tags = text
        .split(super::ref_sep)
        .map(|w| resolve(super::trim_word(w)))
        .filter(|tag| !matches!(tag, MachineMatch::NotTag));
    let first = tags.next().unwrap_or(MachineMatch::NotTag);
    if tags.next().is_none() {
        first
    } else {
        MachineMatch::NotTag
    }
}

/// Both transports consume the same rows. The desktop uses desc and word, data/1 uses detail and label.
pub fn machine_choices(ms: &[MachineRow], query: &str, limit: usize) -> Vec<Value> {
    let q = slug(query);
    let mut hits: Vec<_> = ms
        .iter()
        .map(|m| (m.rank(&q), m))
        .filter(|(r, _)| *r > 0)
        .collect();
    hits.sort_by_key(|(r, m)| (std::cmp::Reverse(*r), !m.local(), m.away, m.name.as_str()));
    hits.into_iter()
        .take(limit)
        .map(|(_, m)| {
            let mut row = m.metadata();
            let desc = m.detail();
            let word = m.word(ms);
            row["sigil"] = json!("~");
            row["id"] = json!(m.link);
            row["label"] = json!(m.name);
            row["word"] = json!(word);
            row["desc"] = json!(desc);
            row["detail"] = json!(desc);
            row
        })
        .collect()
}

/// The last tag before % or > scopes the popup. Some(empty) prevents a mistaken local fallback.
pub fn scoped_choices(
    ms: &[MachineRow],
    before: &str,
    sig: char,
    query: &str,
    limit: usize,
) -> Option<Vec<Value>> {
    let m = before.split(super::ref_sep).rev().find_map(|w| {
        match machine_match(ms, super::trim_word(w)) {
            MachineMatch::NotTag => None,
            MachineMatch::One(m) => Some(Some(m)),
            _ => Some(None),
        }
    })?;
    let Some(m) = m else { return Some(vec![]) };
    if m.local() {
        return None;
    }
    let (kind, list) = if sig == '%' {
        ("project", &m.projects)
    } else {
        ("thread", &m.threads)
    };
    let mut hits = vec![];
    for (id, title) in list {
        if sig == '>' && crate::state::is_mail_run_id(id) {
            continue;
        }
        let s = slug(title);
        let rank = score(&s, title, query);
        if rank > 0 && !s.is_empty() {
            hits.push((std::cmp::Reverse(rank), s, id, title))
        }
    }
    hits.sort_unstable();
    Some(hits.into_iter().take(limit).map(|(_, s, id, title)| {
        let word = format!("{sig}{s}");
        json!({"sigil":sig, "word":word, "label":word, "id":id, "desc":format!("{kind} · {}",m.name), "detail":title})
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fleet() -> Vec<MachineRow> {
        vec![
            MachineRow {
                name: "Workstation".into(),
                hostname: "lab-01".into(),
                mid: "a".into(),
                ..Default::default()
            },
            MachineRow {
                name: "Build West".into(),
                hostname: "lab-mac.local".into(),
                alias: "Bench".into(),
                link: "pabc1234".into(),
                mid: "b".into(),
                away: true,
                os: "darwin".into(),
                arch: "arm64".into(),
                projects: vec![("pabc1234~p7".into(), "Demo".into())],
                ..Default::default()
            },
            MachineRow {
                name: "Build East".into(),
                hostname: "worker.local".into(),
                link: "pdef5678".into(),
                mid: "c".into(),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn consistent_rank_status_and_resolution() {
        let ms = fleet();
        let rows = machine_choices(&ms, "", 8);
        assert_eq!(
            rows.iter()
                .map(|r| r["word"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["~local", "~build-east", "~build-west"]
        );
        assert_eq!(rows[0]["local"], true);
        assert_eq!(rows[2]["online"], false);
        assert_eq!(rows[2]["os"], "darwin");
        assert_eq!(rows[2]["arch"], "arm64");
        assert_eq!(rows[2]["label"], "Build West");
        for q in [
            "build-west",
            "lab-mac.local",
            "lab-mac",
            "MAC",
            "bench",
            "west",
            "build-w",
            "pabc1234",
            "1234",
        ] {
            let tag = format!("~{q}");
            assert_eq!(machine_choices(&ms, q, 1)[0]["link"], "pabc1234", "{q}");
            assert_eq!(machine_match(&ms, &tag), MachineMatch::One(&ms[1]), "{q}");
            let projects = scoped_choices(&ms, &format!("do ({tag}), "), '%', "dem", 6).unwrap();
            assert_eq!(projects[0]["id"], "pabc1234~p7");
        }
        for tag in ["~local", "~here", "~workstation", "~lab-01"] {
            assert_eq!(machine_match(&ms, tag), MachineMatch::One(&ms[0]));
            assert!(scoped_choices(&ms, &format!("~west {tag} "), '%', "", 6).is_none());
        }
        assert_eq!(machine_match(&ms, "~build"), MachineMatch::Ambiguous);
        assert_eq!(machine_match(&ms, "~missing"), MachineMatch::Unknown);
        for tag in [
            "~",
            "~/src",
            "~bench/src",
            "~10ms",
            "~~west~~",
            "pabc1234~t1",
        ] {
            assert_eq!(machine_match(&ms, tag), MachineMatch::NotTag);
        }
    }

    #[test]
    fn loose_suggestions_do_not_assign_work() {
        let ms = [MachineRow {
            name: "Build Mac Mini".into(),
            link: "p1234".into(),
            ..Default::default()
        }];
        for q in ["main", "all", "bin", "build-min"] {
            let tag = format!("~{q}");
            assert_eq!(machine_match(&ms, &tag), MachineMatch::Unknown);
            assert_eq!(scoped_choices(&ms, &tag, '%', "", 6), Some(vec![]));
        }
        assert_eq!(
            machine_choices(&ms, "main", 1)[0]["word"],
            "~build-mac-mini"
        );
        assert_eq!(machine_match(&ms, "~mini"), MachineMatch::One(&ms[0]));
        assert_eq!(machine_match(&ms, "~bui"), MachineMatch::One(&ms[0]));
    }

    #[test]
    fn home_moves_preserve_the_original_binding_even_for_old_peers() {
        let ms = fleet();
        let mut params = json!({"text":"~local ~1234 ~/src"});
        bind_forward(&mut params, true);
        let empty = received_targets(&params);
        assert_eq!(assigned(&ms, "~local", &empty), MachineMatch::Unknown);
        assert_eq!(assigned(&ms, "~1234", &empty), MachineMatch::Unknown);
        assert_eq!(assigned(&ms, "~/src", &empty), MachineMatch::NotTag);
        params["machineTargets"] = json!({"~local":"b"});
        bind_forward(&mut params, true);
        assert_eq!(
            assigned(&ms, "~local", &received_targets(&params)),
            MachineMatch::One(&ms[1])
        );
        params["text"] = json!("hello");
        bind_forward(&mut params, false);
        assert!(params.get("machineTargets").is_none());
    }

    #[test]
    fn forwarded_choices_are_relative_to_the_composer_and_never_retarget() {
        let ms = fleet();
        let bindings = forward_targets(&ms, "run ~local, ~west and ~east (~5678)");
        let other = vec![
            MachineRow {
                name: "Bench".into(),
                mid: "b".into(),
                ..Default::default()
            },
            MachineRow {
                name: "Desk".into(),
                mid: "a".into(),
                link: "pabc1234".into(),
                ..Default::default()
            },
            MachineRow {
                name: "Lab".into(),
                mid: "c".into(),
                link: "pother".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            assigned(&other, "~local", &bindings),
            MachineMatch::One(&other[1])
        );
        assert_eq!(
            assigned(&other, "~west", &bindings),
            MachineMatch::One(&other[0])
        );
        assert_eq!(
            assigned(&other, "~east", &bindings),
            MachineMatch::One(&other[2])
        );
        assert_eq!(
            assigned(&other, "~5678", &bindings),
            MachineMatch::One(&other[2])
        );
        assert_eq!(
            assigned(&other[..2], "~east", &bindings),
            MachineMatch::Unknown
        );
    }
}
