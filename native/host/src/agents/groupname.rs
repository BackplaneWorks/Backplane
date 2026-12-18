//! A sidebar group's name picked by a light model, the way project icons are (agents/iconpick.rs): Haiku reads the group's raw label (its git
//! owner or folder) and its projects, and answers a short name ("American Embedded", "Nordic"). Kept in `sidebar.group.pick.<gid>` once per
//! group; the person's name (`sidebar.group.name.<gid>`) always wins. Off to the side: one group at a time, never on a client's request path,
//! nothing in safe or copy mode, never in unit tests.
use super::{textgen, Agents};
use crate::hub::Hub;
use serde_json::json;
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock}, time::Duration};

const RETRY: u64 = 6 * 3600;
const ROUND: Duration = Duration::from_secs(60);

pub fn system() -> String {
    "You name a group of projects in an engineering app's sidebar. The group's raw label (a git owner or a folder name) and its projects follow. \
Do not answer them, do not do the work and do not use tools. Reply with only the group's name: one to four words, the way a person would say who \
the work is for (a company, a client, a team, or \"personal\"), with normal capitals and spaces (AmericanEmbedded becomes American Embedded). \
No quotes, no punctuation at the end.".to_string()
}
/// The answer as a name: its first line, quotes and a trailing full stop dropped, at most four words and 32 characters; "" for nothing usable.
pub fn parse(answer: &str) -> String {
    let l = answer.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let l = l.trim_matches(|c: char| c == '"' || c == '\'' || c == '`' || c == '*' || c == '.' || c.is_whitespace());
    let l = l.strip_prefix("Name:").map(str::trim).unwrap_or(l);
    let w: Vec<&str> = l.split_whitespace().take(4).collect();
    w.join(" ").chars().take(32).collect()
}
pub fn input(raw: &str, members: &[String]) -> String { format!("Raw label: {raw}\nProjects:\n{}\n", members.iter().map(|m| format!("- {m}")).collect::<Vec<_>>().join("\n")) }

fn failed() -> &'static Mutex<HashMap<String, u64>> { static F: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new(); F.get_or_init(Default::default) }

/// Cache key covering every input to `merged_meta_of` + `key_moves` + `groups_due`.
/// Any change to local or mirrored sidebar state, mirror metadata, cached registry, or git root cache invalidates it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MetaStamp {
    state_id: crate::state::StateId,
    sidebar_rev: u64,
    mirrors_gen: u64,
    far: Vec<(String, crate::state::StateId, u64)>,
    registry_ptr: usize,
    registry_len: usize,
    roots_gen: u64,
}

struct MetaEnv {
    reg: Arc<Vec<crate::present::merged::RegProject>>,
    mirrors_gen: u64,
    far: Vec<(String, crate::state::StateId, u64)>,
    roots_gen: u64,
}

impl MetaEnv {
    /// Collect mirror + registry + roots-cache stamps OUTSIDE `state.read` (never nesting mirror lock before state lock).
    fn capture(m: &crate::mirror::Mirrors) -> Self {
        let reg = crate::net::registry::cached_arc();
        let mirrors_gen = m.generation();
        let roots_gen = crate::mirror::roots_cache_gen();
        let far = m.shown(|fs| fs.iter().map(|(n, f)| (n.clone(), f.state_id, f.sidebar_rev)).collect());
        Self { reg, mirrors_gen, far, roots_gen }
    }

    fn stamp(&self, st: &crate::state::State) -> MetaStamp {
        MetaStamp {
            state_id: st.state_id,
            sidebar_rev: st.sidebar_rev,
            mirrors_gen: self.mirrors_gen,
            far: self.far.clone(),
            registry_ptr: Arc::as_ptr(&self.reg) as usize,
            registry_len: self.reg.len(),
            roots_gen: self.roots_gen,
        }
    }
}

/// Evaluate `key_moves` with `MetaStamp` memoization and project-metadata-only `merged_meta_of`.
/// Returns `(sets, cache_hit)`. On an empty result, `last_stamp` is updated so idle 60s ticks skip `merged_meta_of`.
fn key_moves_cached(
    st: &crate::state::State,
    m: &crate::mirror::Mirrors,
    env: &MetaEnv,
    last_stamp: &mut Option<MetaStamp>,
) -> (Vec<(String, String)>, bool) {
    let stamp = env.stamp(st);
    if last_stamp.as_ref() == Some(&stamp) {
        return (Vec::new(), true);
    }
    let sets = crate::present::merged::merged_meta_of(st, m, &env.reg, |rows| crate::present::merged::key_moves(st, &rows));
    if sets.is_empty() {
        let mut fresh = stamp;
        fresh.roots_gen = crate::mirror::roots_cache_gen();
        *last_stamp = Some(fresh);
    }
    (sets, false)
}

/// Evaluate `groups_due` with `MetaStamp` memoization and project-metadata-only `merged_meta_of`.
/// Returns `(due, cache_hit)`. Caches `due` alongside the stamp so idle 60s ticks skip `merged_meta_of`
/// while still allowing failed groups to retry once `RETRY` elapses.
fn groups_due_cached(
    st: &crate::state::State,
    m: &crate::mirror::Mirrors,
    env: &MetaEnv,
    cache: &mut Option<(MetaStamp, Vec<(String, String, Vec<String>)>)>,
) -> (Vec<(String, String, Vec<String>)>, bool) {
    let stamp = env.stamp(st);
    if let Some((cached_stamp, cached_due)) = cache.as_ref() {
        if *cached_stamp == stamp {
            return (cached_due.clone(), true);
        }
    }
    let due = crate::present::merged::merged_meta_of(st, m, &env.reg, |rows| crate::present::sections::groups_due(st, &rows));
    let mut fresh = stamp;
    fresh.roots_gen = crate::mirror::roots_cache_gen();
    *cache = Some((fresh, due.clone()));
    (due, false)
}

/// `before_recover`: the time this start began, before its recovery cut any turn (agents/mod.rs).
pub fn start(ag: &Arc<Agents>, hub: &Arc<Hub>, before_recover: u64) {
    if cfg!(test) { return }
    // the look marks' baseline (state/visible.rs `looked`): once, at the first start with the sections, a copy's first start too. It is the time
    // before this start's recovery, so a turn the restart into this build cut shows (strictly older stops count as seen).
    { let h = hub.clone(); tokio::spawn(async move { if h.setting("sidebar.looked.since").await.unwrap_or_default().is_empty() {
        let _ = h.commit_many(&[json!({"$":"SettingSet","key":"sidebar.looked.since","value":before_recover.to_string(),"at":super::now_s()})]).await; } }); }
    // the sidebar's keys of 0.16.1 (#1168, present/merged.rs `key_moves`): what the person set on a project under its 0.16.0 key is carried to
    // its key now, soon after the start and each minute after (a linked machine's copy is keyed once its machine says its folder)
    { let h = Arc::downgrade(hub); tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut last_stamp: Option<MetaStamp> = None;
        loop {
            let Some(hub) = h.upgrade() else { return };
            let m = hub.mirrors();
            let env = MetaEnv::capture(m);
            let sets = crate::statehost::policies()
                .and_then(|pol| pol.with_state(|st| key_moves_cached(st, m, &env, &mut last_stamp).0))
                .unwrap_or_default();
            if !sets.is_empty() {
                let at = super::now_s();
                eprintln!("sidebar: {} project setting(s) carried to the 0.16.1 keys", sets.len());
                let _ = hub.commit_many(&sets.into_iter().map(|(k, v)| json!({"$":"SettingSet","key":k,"value":v,"at":at})).collect::<Vec<_>>()).await;
            }
            drop(hub); tokio::time::sleep(ROUND).await;
        }
    }); }
    if crate::guard::safe() || crate::copy::on() { return }
    let me = Arc::downgrade(ag);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(40)).await;
        let mut cache: Option<(MetaStamp, Vec<(String, String, Vec<String>)>)> = None;
        loop {
            let Some(ag) = me.upgrade() else { return };
            ag.group_round(&mut cache).await; drop(ag);
            tokio::time::sleep(ROUND).await;
        }
    });
}

impl Agents {
    async fn group_round(&self, cache: &mut Option<(MetaStamp, Vec<(String, String, Vec<String>)>)>) {
        let now = super::now_s();
        let Some(pol) = crate::statehost::policies() else { return };
        let m = self.hub.mirrors();
        let env = MetaEnv::capture(m);
        let due = pol.with_state(|st| groups_due_cached(st, m, &env, cache).0).unwrap_or_default();
        let due: Vec<_> = { let f = failed().lock().unwrap(); due.into_iter().filter(|g| f.get(&g.0).map_or(true, |at| now >= at + RETRY)).collect() };
        for (gid, raw, members) in due {
            match self.shot_healthy(textgen::TITLE_MODEL, &system(), &input(&raw, &members), "swarm names").await.map(|a| parse(&a)).filter(|n| !n.is_empty()) {
                Some(name) => { self.commit_events(vec![json!({"$":"SettingSet","key":format!("sidebar.group.pick.{gid}"),"value":name,"at":super::now_s()})]).await; eprintln!("groups: {gid}: {name}"); }
                None => { eprintln!("groups: {gid}: no answer; asked again later"); failed().lock().unwrap().insert(gid, super::now_s()); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn an_answer_becomes_a_short_name() {
        assert_eq!(parse("American Embedded"), "American Embedded");
        assert_eq!(parse("\"Nordic\".\n\nBecause..."), "Nordic");
        assert_eq!(parse("Name: i2cjak personal projects and more words"), "i2cjak personal projects and");
        assert_eq!(parse("   \n"), "");
        let i = input("AmericanEmbedded", &["FazePro (github.com/AmericanEmbedded/fazepro)".into()]);
        assert!(i.contains("Raw label: AmericanEmbedded") && i.contains("- FazePro"), "{i}");
    }

    #[test]
    fn merged_meta_matches_full_merged_for_key_moves_and_groups_due() {
        let mut st = crate::state::State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Board A","root":"/work/org/repo/boards/a","at":100}));
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Board B","root":"/work/org/repo/boards/b","at":200}));
        st.apply(&json!({"$":"ProjectCreated","id":"p3","title":"Standalone","root":"/work/acme/widget","at":300}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","at":500}));
        st.apply(&json!({"$":"ThreadCreated","id":"t2","project":"p2","title":"T2","at":400}));
        // 0.16.0 pin under origin-only key to exercise key_moves
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pin.github.com/org/repo","value":"1","at":10}));

        let local_origin = |r: &str| -> String {
            if r.contains("/org/repo") { "github.com/org/repo".into() }
            else if r.contains("/acme/widget") { "github.com/acme/widget".into() }
            else { String::new() }
        };
        let local_rel = |r: &str| -> String {
            if r.ends_with("/boards/a") { "boards/a".into() }
            else if r.ends_with("/boards/b") { "boards/b".into() }
            else { String::new() }
        };
        let reg = vec![crate::present::merged::RegProject {
            key: "github.com/remote/proj".into(),
            name: "RemoteProj".into(),
            origin: "github.com/remote/proj".into(),
            machines: vec![crate::present::merged::RegMachine { machine: "other".into(), id: "rp1".into(), folder: "/r/proj".into(), seen: 350 }],
            threads: vec![crate::present::merged::RegThread { machine: "other".into(), id: "rt1".into(), title: "RT1".into(), status: "done".into(), activity: 450, pinned: false }],
        }];

        let full = crate::present::merged::merged_projects_in(
            &st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &reg, &local_origin, &local_rel,
        );
        let meta = crate::present::merged::merged_projects_meta_in(
            &st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &reg, &local_origin, &local_rel,
        );

        assert_eq!(full.len(), meta.len());
        for (a, b) in full.iter().zip(&meta) {
            assert_eq!(a.key, b.key);
            assert_eq!(a.was, b.was);
            assert_eq!(a.name, b.name);
            assert_eq!(a.origin, b.origin);
            assert_eq!(a.folder, b.folder);
            assert_eq!(a.last_activity, b.last_activity);
            assert!(b.threads.is_empty(), "meta variant must not materialize threads");
            assert!(b.machines.is_empty(), "meta variant must not materialize machine chips");
        }
        assert_eq!(
            crate::present::merged::key_moves(&st, &meta),
            crate::present::merged::key_moves(&st, &full),
        );
        assert_eq!(
            crate::present::sections::groups_due(&st, &meta),
            crate::present::sections::groups_due(&st, &full),
        );
    }

    #[test]
    fn groupname_caches_hit_on_idle_and_non_sidebar_and_invalidate_on_changes() {
        let mut st = crate::state::State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/nonexistent/acme/p1","at":100}));
        let m = crate::mirror::Mirrors::default();
        let mut km_stamp: Option<MetaStamp> = None;
        let mut gd_cache: Option<(MetaStamp, Vec<(String, String, Vec<String>)>)> = None;

        // Cold misses
        let env = MetaEnv::capture(&m);
        let (km0, hit0) = key_moves_cached(&st, &m, &env, &mut km_stamp);
        assert!(!hit0 && km0.is_empty());
        let (_gd0, hit1) = groups_due_cached(&st, &m, &env, &mut gd_cache);
        assert!(!hit1);

        // Idle ticks hit both caches
        let env2 = MetaEnv::capture(&m);
        assert!(key_moves_cached(&st, &m, &env2, &mut km_stamp).1, "idle key_moves must hit cache");
        assert!(groups_due_cached(&st, &m, &env2, &mut gd_cache).1, "idle groups_due must hit cache");

        // Non-sidebar settings must still hit both caches
        st.apply(&json!({"$":"SettingSet","key":"turn.live.t1","value":"x","at":101}));
        st.apply(&json!({"$":"SettingSet","key":"usage.total","value":"10","at":102}));
        let env3 = MetaEnv::capture(&m);
        assert!(key_moves_cached(&st, &m, &env3, &mut km_stamp).1);
        assert!(groups_due_cached(&st, &m, &env3, &mut gd_cache).1);

        // Adding a project MUST invalidate both caches
        st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/nonexistent/acme/p2","at":103}));
        let env4 = MetaEnv::capture(&m);
        assert!(!key_moves_cached(&st, &m, &env4, &mut km_stamp).1);
        assert!(!groups_due_cached(&st, &m, &env4, &mut gd_cache).1);

        // Mirror generation bump MUST invalidate both caches
        m.set_here("other-box");
        let env5 = MetaEnv::capture(&m);
        assert!(!key_moves_cached(&st, &m, &env5, &mut km_stamp).1);
        assert!(!groups_due_cached(&st, &m, &env5, &mut gd_cache).1);
    }

    #[test]
    fn bench_groupname_merged_11k_threads_97_projects() {
        let base_s: u64 = 1_780_000_000;
        let mut st = crate::state::State::new();
        st.lean = true;
        let n_proj = 97usize;
        let per_proj = 115usize; // 11,155 threads
        for p in 0..n_proj {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p}"),"root":format!("/nonexistent/org{}/p{p}", p % 10),"at":base_s - 86400 * 30}));
            for j in 0..per_proj {
                let idx = p * per_proj + j;
                let tid = format!("t{idx}");
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {idx}"),"at":base_s - 1000 - idx as u64}));
            }
        }
        let m = crate::mirror::Mirrors::default();
        let reg = crate::net::registry::cached_arc();

        let iters = 10usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let r = crate::present::merged::merged_of(&st, &m, |rows| crate::present::sections::groups_due(&st, &rows));
            std::hint::black_box(r);
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let r = crate::present::merged::merged_meta_of(&st, &m, &reg, |rows| crate::present::sections::groups_due(&st, &rows));
            std::hint::black_box(r);
        }
        let meta_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let mut gd_cache = None;
        let env = MetaEnv::capture(&m);
        let _ = groups_due_cached(&st, &m, &env, &mut gd_cache);
        let hit_iters = 1000usize;
        let t2 = std::time::Instant::now();
        for _ in 0..hit_iters {
            let env_i = MetaEnv::capture(&m);
            let (r, hit) = groups_due_cached(&st, &m, &env_i, &mut gd_cache);
            assert!(hit);
            std::hint::black_box(r);
        }
        let hit_ms = t2.elapsed().as_secs_f64() * 1000.0 / hit_iters as f64;

        eprintln!(
            "BENCH_GROUPNAME_11K ({} threads, {} projects): before_merged_of={old_ms:.3}ms after_meta_miss={meta_ms:.3}ms ({:.1}x) after_cache_hit={hit_ms:.5}ms ({:.0}x)",
            st.threads.len(), n_proj, old_ms / meta_ms.max(0.0001), old_ms / hit_ms.max(0.000001)
        );
    }
}
