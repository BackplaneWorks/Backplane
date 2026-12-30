//! The room guards and the wake-up batching (docs/SWARM.md): pure functions of a room's recent posts, so every room (a swarm, the person's,
//! a bots' exchange) is bounded the same way. They replace the old fixed hop cap; the hop count is still carried and kept only as a backstop.
use std::collections::HashSet;

/// What the gate knows of one post (folded from RoomPosted in `world`): the newest `keep(members)` of a room are kept.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct PostMeta {
    pub id: String,
    /// who posted: a member key (`thread:<id>`, a bot's id or name), "" for the person, `hub` for a guard's own post
    pub member: String,
    pub tags: Vec<String>,
    /// the start of the text (for the circular guard)
    pub text: String,
    pub at: u64,
    /// nobody was woken by it
    pub held: bool,
}
impl PostMeta {
    pub fn person(&self) -> bool { self.member.is_empty() }
    pub fn hub(&self) -> bool { self.member == "hub" }
    pub fn has(&self, t: &str) -> bool { self.tags.iter().any(|x| x == t) }
    /// a post that shows work moving: a claim, a done, a synthesis
    pub fn progress(&self) -> bool { self.has("claim") || self.has("done") || self.has("synthesis") }
    /// a post that starts the counters again: the person's, or the hub's resume
    pub fn fresh(&self) -> bool { self.person() || (self.hub() && self.has("resume")) }
}
pub const KEEP: usize = 64;
/// Retain enough posts for two full rounds without expanding the similarity search.
pub fn keep(members: usize) -> usize { KEEP.max(members * 2) }
pub const TEXT: usize = 400;

pub const TAGS: [&str; 6] = ["idea", "critique", "claim", "done", "question", "synthesis"];
/// the tags given, known ones only, each once, in the order given
pub fn tags_of(given: &[String]) -> Vec<String> { let mut v: Vec<String> = vec![]; for t in given { let t = t.trim().to_lowercase(); if TAGS.contains(&t.as_str()) && !v.contains(&t) { v.push(t) } } v }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// a member posts at most `rate_n` times in `rate_win` seconds
    pub rate_n: usize, pub rate_win: u64,
    /// member posts in a row with no progress and no person
    pub chatter: usize,
    /// the circular guard looks at this many member posts and fires at this mean similarity
    pub circ_n: usize, pub circ_sim: f64,
    /// Similar introductions by separate peers are not a conversation loop.
    pub allow_intros: bool,
    /// every member idle this long (swarms)
    pub idle: u64,
    /// a hop this deep is held whatever the guards say (the old cap's safety net)
    pub backstop: u64,
    /// a member hears at most once in this many seconds (thread members)
    pub batch: u64,
}
pub const LIMITS: Limits = Limits { rate_n: 6, rate_win: 300, chatter: 12, circ_n: 8, circ_sim: 0.5, allow_intros: false, idle: 600, backstop: 30, batch: 20 };
/// Limits when `limits.budgets = off`: disables post-rate, consecutive-post chatter, and hop-backstop caps (0 = disabled).
pub const UNLIMITED_LIMITS: Limits = Limits { rate_n: 0, chatter: 0, backstop: 0, ..LIMITS };

pub fn room_limits(members: usize, budgets: bool) -> Limits {
    let base = if budgets { LIMITS } else { UNLIMITED_LIMITS };
    Limits {
        chatter: if budgets { base.chatter.max(2 * members) } else { 0 },
        allow_intros: members > base.circ_n,
        ..base
    }
}

/// A swarm's budget (`RoomSet.budget`); 0 is no limit.
#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Budget { #[serde(default)] pub posts: u64, #[serde(default)] pub turns: u64, #[serde(default)] pub tokens: u64 }
pub const SWARM_BUDGET: Budget = Budget { posts: 300, turns: 120, tokens: 4_000_000 };
/// Allow an initial turn and a follow-up per peer before the next post can trip the guard.
pub fn swarm_budget(members: usize) -> Budget {
    Budget { turns: SWARM_BUDGET.turns.max(2 * members as u64 + 1), ..SWARM_BUDGET }
}
impl Budget {
    /// Apply an optional JSON budget patch (`{posts?, turns?, tokens?}`): explicitly passing `0` clears a field to unlimited; omitted fields keep `self`.
    pub fn apply_patch(mut self, raw: Option<&serde_json::Value>) -> Budget {
        let Some(obj) = raw.and_then(serde_json::Value::as_object) else { return self };
        if let Some(v) = obj.get("posts").and_then(serde_json::Value::as_u64) { self.posts = v; }
        if let Some(v) = obj.get("turns").and_then(serde_json::Value::as_u64) { self.turns = v; }
        if let Some(v) = obj.get("tokens").and_then(serde_json::Value::as_u64) { self.tokens = v; }
        self
    }
    /// which part of the budget `used` has reached, if any
    pub fn hit(&self, used: &Budget) -> Option<&'static str> {
        if self.posts > 0 && used.posts >= self.posts { return Some("posts") }
        if self.turns > 0 && used.turns >= self.turns { return Some("turns") }
        if self.tokens > 0 && used.tokens >= self.tokens { return Some("tokens") }
        None
    }
}

/// The verdict on a new post by a member (not the person, who is never refused or held).
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// posted, and heard
    Live,
    /// not posted: the member posts too fast
    Refuse(String),
    /// posted, heard by nobody (`why`: paused, backstop)
    Hold(&'static str),
    /// posted and heard, then the room pauses (`why`: circular, chatter, budget)
    Pause(&'static str),
}

/// the posts since the counters last started again (the person's newest post or a resume), oldest first
pub fn since_fresh(posts: &[PostMeta]) -> &[PostMeta] { match posts.iter().rposition(PostMeta::fresh) { Some(i) => &posts[i + 1..], None => posts } }

/// rate: how many posts `member` made in the window ending `now`
/// (since the counters last started again: the person's word gives every member a fresh allowance, so a member asked for a synthesis right
/// after a debate can post it; the live run of Nov 11 had one refused)
pub fn rate_count(posts: &[PostMeta], member: &str, now: u64, lim: &Limits) -> usize { since_fresh(posts).iter().filter(|p| p.member == member && now.saturating_sub(p.at) < lim.rate_win).count() }

/// chatter: member posts in a row (since fresh) with no progress
pub fn chatter_run(posts: &[PostMeta]) -> usize { since_fresh(posts).iter().rev().filter(|p| !p.hub()).take_while(|p| !p.progress()).count() }

/// Word shingles (pairs of words, lower case, letters and digits) of a text, hashed.
pub fn shingles(t: &str) -> HashSet<u64> {
    let w: Vec<String> = t.split(|c: char| !c.is_alphanumeric()).filter(|x| x.chars().count() >= 2).map(str::to_lowercase).collect();
    let h = |s: &str| crate::ckpt::fnv(s.as_bytes());
    if w.len() < 2 { return w.iter().map(|x| h(x)).collect() }
    w.windows(2).map(|p| h(&format!("{} {}", p[0], p[1]))).collect()
}
pub fn jaccard(a: &HashSet<u64>, b: &HashSet<u64>) -> f64 { if a.is_empty() && b.is_empty() { return 1.0 } let i = a.intersection(b).count() as f64; let u = (a.len() + b.len()) as f64 - i; if u == 0.0 { 0.0 } else { i / u } }

/// circular: the last `circ_n` member posts (since fresh) hold no progress, and each repeats an earlier post of the room (its best match among
/// all posts kept before it) by `circ_sim` on average
pub fn circular(posts: &[PostMeta], lim: &Limits) -> bool {
    if lim.allow_intros {
        // A burst of first posts isn't a loop, even if another peer posted twice earlier.
        let fresh = since_fresh(posts);
        let mut tail = HashSet::new();
        let mut authors = fresh.iter().rev().filter(|p| !p.hub()).map(|p| &p.member);
        if authors.by_ref().take(lim.circ_n).all(|m| tail.insert(m)) && !authors.any(|m| tail.contains(m)) { return false }
    }
    let posts = &posts[posts.len().saturating_sub(KEEP + 1)..];
    let all: Vec<&PostMeta> = posts.iter().filter(|p| !p.hub()).collect();
    let fresh = since_fresh(posts).iter().filter(|p| !p.hub()).count();
    if fresh < lim.circ_n || all.len() < lim.circ_n + 1 { return false }
    let tail = &all[all.len() - lim.circ_n..];
    if tail.iter().any(|p| p.progress() || p.person()) { return false }
    let sh: Vec<HashSet<u64>> = all.iter().map(|p| shingles(&p.text)).collect();
    let start = all.len() - lim.circ_n;
    let mean = (start..all.len()).map(|i| (0..i).map(|j| jaccard(&sh[i], &sh[j])).fold(0.0, f64::max)).sum::<f64>() / lim.circ_n as f64;
    mean >= lim.circ_sim
}

/// The verdict on a member's post `next` (its text and tags) to a room in `paused` state or not, with the hop it would go out at.
/// `posts` are the room's kept posts before it. Order: rate refuses first; a paused room or a hop past the backstop holds; then the guards
/// that pause the room look at the posts with this one added.
pub fn verdict(posts: &[PostMeta], next: &PostMeta, paused: bool, hop: u64, budget: &Budget, used: &Budget, lim: &Limits) -> Verdict {
    if lim.rate_n > 0 && !next.person() && !next.hub() && rate_count(posts, &next.member, next.at, lim) >= lim.rate_n {
        return Verdict::Refuse(format!("you have posted {} times in {} minutes here: slow down. Do the work you claimed, read the board (room_read) and post when you have something new.", lim.rate_n, lim.rate_win / 60))
    }
    if next.person() { return Verdict::Live }
    if paused { return Verdict::Hold("paused") }
    if lim.backstop > 0 && hop > lim.backstop { return Verdict::Hold("backstop") }
    let mut with: Vec<PostMeta> = posts.to_vec(); with.push(next.clone());
    let used = Budget { posts: used.posts + 1, ..*used };
    if budget.hit(&used).is_some() { return Verdict::Pause("budget") }
    if circular(&with, lim) { return Verdict::Pause("circular") }
    if lim.chatter > 0 && chatter_run(&with) >= lim.chatter { return Verdict::Pause("chatter") }
    Verdict::Live
}

/// What a guard's own post says when it pauses a room.
pub fn pause_text(why: &str, lim: &Limits) -> String {
    match why {
        "circular" => "Paused: the last posts go round in circles (they repeat earlier ones, and nobody claimed or finished anything). Nobody is woken until the person posts or resumes.".into(),
        "chatter" => format!("Paused: {} posts in a row with no claim and no done. Nobody is woken until the person posts or resumes.", lim.chatter),
        "budget" => "Paused: the room's budget is used up. Nobody is woken until the person raises it or resumes.".into(),
        "idle" => format!("Paused: every member has been idle for {} minutes.", lim.idle / 60),
        "person" => "Paused by the person.".into(),
        _ => format!("Paused ({why})."),
    }
}

/// Batching: when a member that last heard the room at `last` (0: never) is next given what waits, from `now`. `urgent` (the person's post, a
/// mention of the member) is at once.
pub fn due(last: u64, now: u64, urgent: bool, lim: &Limits) -> u64 { if urgent || last == 0 { now } else { now.max(last + lim.batch) } }

/// Mentions: the members a text names with `@name` (any case, whole names, including beside unspaced CJK text), from `names` (member, name).
pub fn mentions(text: &str, names: &[(String, String)]) -> Vec<String> {
    let l = text.to_lowercase(); let mut out: Vec<String> = vec![];
    for (m, n) in names {
        if mentions_name(&l, &n.to_lowercase()) && !out.contains(m) { out.push(m.clone()) }
    }
    out
}

/// Room mail uses the same word boundaries but preserves the case of both strings.
pub(super) fn mentions_name(text: &str, name: &str) -> bool {
    // Adjacent kana, Han or Hangul can be prose around a Latin name, or part of a longer CJK name.
    fn cjk(c: char) -> bool {
        matches!(c as u32, 0x1100..=0x11ff | 0x3040..=0x30ff | 0x3130..=0x318f | 0x31f0..=0x31ff |
            0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xa960..=0xa97f | 0xac00..=0xd7ff | 0xf900..=0xfaff |
            0xff66..=0xffdc | 0x1aff0..=0x1b16f | 0x20000..=0x2a6df | 0x2a700..=0x2ee5f |
            0x2f800..=0x2fa1f | 0x30000..=0x3347f)
    }
    let joins = |c: char, edge: Option<char>| c.is_alphanumeric() && (!cjk(c) || edge.is_some_and(cjk));
    let pat = format!("@{name}");
    text.match_indices(pat.as_str()).any(|(at, _)| {
        let before_ok = !text[..at].chars().next_back().is_some_and(|c| joins(c, name.chars().next()));
        let after_ok = !text[at + pat.len()..].chars().next().is_some_and(|c| joins(c, name.chars().next_back()) || c == '-' || c == '_');
        before_ok && after_ok
    })
}

/// A member's short name from a role hint or its model and provider (`opus`, `gemini`, `codex`), unique among `taken` (`-2`, `-3`... added).
pub fn short_name(role: &str, provider: &str, model: &str, taken: &[String]) -> String {
    let clean = |s: &str| s.chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect::<String>().to_lowercase();
    let r = clean(role.split_whitespace().next().unwrap_or(""));
    let base = if !r.is_empty() { r } else {
        let m = model.to_lowercase();
        let known = ["opus", "sonnet", "haiku", "fable", "gemini", "grok", "codex", "gpt", "muse", "pi"];
        known.iter().find(|k| m.contains(*k)).map(|k| k.to_string()).unwrap_or_else(|| match provider { "antigravity" => "gemini".into(), "" => "peer".into(), p => clean(p) })
    };
    // at most 16 characters, cut between words when there is a word to keep (`firmware-safety`, not `firmware-safety-`; `bench`, not `bench-measuremen`)
    let base: String = if base.chars().count() <= 16 { base } else {
        let cut: String = base.chars().take(16).collect();
        match cut.rfind(|c| c == '-' || c == '_') { Some(i) if i >= 4 => cut[..i].to_string(), _ => cut }
    };
    if !taken.iter().any(|t| t.eq_ignore_ascii_case(&base)) { return base }
    (2..).map(|i| format!("{base}-{i}")).find(|c| !taken.iter().any(|t| t.eq_ignore_ascii_case(c))).unwrap()
}
/// The member colours, in order of joining (distinct in light and dark; the clients draw them as given).
pub const COLORS: [&str; 8] = ["#3b82f6", "#f97316", "#10b981", "#a855f7", "#ef4444", "#eab308", "#06b6d4", "#ec4899"];
pub fn color(i: usize) -> &'static str { COLORS[i % COLORS.len()] }

#[cfg(test)]
mod tests {
    use super::*;
    fn p(id: &str, m: &str, tags: &[&str], text: &str, at: u64) -> PostMeta { PostMeta { id: id.into(), member: m.into(), tags: tags.iter().map(|t| t.to_string()).collect(), text: text.into(), at, held: false } }
    const L: Limits = LIMITS;
    const NONE: Budget = Budget { posts: 0, turns: 0, tokens: 0 };

    #[test] fn the_rate_guard_refuses_a_seventh_post_in_five_minutes_and_lets_it_through_after() {
        let posts: Vec<PostMeta> = (0..6).map(|i| p(&format!("p{i}"), "thread:a", &["idea"], &format!("thought number {i} about pumps"), 100 + i)).collect();
        assert!(matches!(verdict(&posts, &p("x", "thread:a", &[], "one more", 110), false, 1, &NONE, &NONE, &L), Verdict::Refuse(_)));
        assert_eq!(verdict(&posts, &p("x", "thread:b", &[], "a different member", 110), false, 1, &NONE, &NONE, &L), Verdict::Live, "the rate is per member");
        assert_eq!(verdict(&posts, &p("x", "thread:a", &[], "later on", 100 + 300 + 1), false, 1, &NONE, &NONE, &L), Verdict::Live, "the window moves on");
        let mut steered = posts.clone(); steered.push(p("y", "", &[], "the person decides", 108));
        assert_eq!(verdict(&steered, &p("x", "thread:a", &["synthesis"], "the synthesis", 110), false, 1, &NONE, &NONE, &L), Verdict::Live, "the person's word starts the count again");
    }
    #[test] fn a_paused_room_and_the_backstop_hold() {
        assert_eq!(verdict(&[], &p("x", "thread:a", &[], "hi", 1), true, 1, &NONE, &NONE, &L), Verdict::Hold("paused"));
        assert_eq!(verdict(&[], &p("x", "thread:a", &[], "hi", 1), false, L.backstop + 1, &NONE, &NONE, &L), Verdict::Hold("backstop"));
        assert_eq!(verdict(&[], &p("x", "thread:a", &[], "hi", 1), false, L.backstop, &NONE, &NONE, &L), Verdict::Live);
    }
    #[test] fn mentions_are_whole_names_in_any_case() {
        let names = vec![("thread:1".to_string(), "opus".to_string()), ("thread:2".to_string(), "codex".to_string()), ("thread:3".to_string(), "codex-2".to_string())];
        assert_eq!(mentions("@Opus what do you think? cc @codex-2.", &names), vec!["thread:1", "thread:3"]);
        assert_eq!(mentions("mail me at x@opusmail.com", &names), Vec::<String>::new());
        assert_eq!(mentions("@codex, @codex", &names), vec!["thread:2"]);
    }
    #[test] fn mentions_beside_unspaced_text_check_the_near_end_of_the_name() {
        let names = vec![("k".into(), "Kai".into()), ("s".into(), "Sol".into()), ("b".into(), "板".into())];
        for text in ["@Kaiさん見て", "見て@Kai", "看@kai这边", "カイ@Kaiサン", "봐@Kai님"] {
            assert_eq!(mentions(text, &names), ["k"], "{text}");
        }
        assert!(mentions("@Solé @Kai-2 @板倉 見て@板", &names).is_empty());
        assert_eq!(mentions("@板!", &names), ["b"]);
        assert!(mentions_name("見て@Kai板", "Kai板"));
        assert!(!mentions_name("@Kai板倉", "Kai板"));
    }
    #[test] fn budget_patch_preserves_omitted_fields_and_allows_explicit_zero_unlimited() {
        let p = SWARM_BUDGET.apply_patch(Some(&serde_json::json!({"posts": 0, "turns": 50})));
        assert_eq!(p, Budget { posts: 0, turns: 50, tokens: SWARM_BUDGET.tokens });
        let all_off = SWARM_BUDGET.apply_patch(Some(&serde_json::json!({"posts": 0, "turns": 0, "tokens": 0})));
        assert_eq!(all_off, NONE);
        assert_eq!(SWARM_BUDGET.apply_patch(None), SWARM_BUDGET);
    }
}
