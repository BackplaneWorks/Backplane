//! One project list over machines (docs/ALWAYS-ON.md section 5): every project of this hub, of each linked machine's mirror and of the
//! registry (machines that are off) folded into one row per key. The key is the project's normalized git origin (`mirror::normalize_origin`,
//! D5) and its folder inside the repository (`github.com/o/r` at the top, `github.com/o/r/boards/a` for a board's folder: one repository holds
//! several projects, #1168); a project with no origin is `<machine>/<id>`, unless a hand link (`project.link.<id>` = another project's key)
//! joins it to another. Copies on one machine never merge by origin: of two clones of one folder there, the older keeps the key and the
//! other is `<machine>/<id>`. So the same folder of a repository on two machines is one row, and different folders, or one machine's clones,
//! are not.
//! Pure: the sidebar sections (present/sections.rs), data/1 `projects.list` and the composer's machine picker all read this and decide nothing
//! of their own about which projects are one.
use crate::mirror::{key_name, mark_of};
use crate::state::State;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

/// A project as the registry on the uberbot's home holds it for a machine that may be off (net/registry.rs fills it).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RegProject { pub key: String, pub name: String, pub origin: String, pub machines: Vec<RegMachine>, pub threads: Vec<RegThread> }
/// One machine's copy of a registry project: its id there (as that machine keys it), folder and when that machine last sent its rows (s).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RegMachine { pub machine: String, pub id: String, pub folder: String, pub seen: u64 }
/// A thread the registry knows: its machine, its id there, title, status (`present::sections::status`'s word) and last activity (s).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RegThread { pub machine: String, pub id: String, pub title: String, pub status: String, pub activity: u64, #[serde(default)] pub pinned: bool }

/// One row of the merged list.
#[derive(Clone, Debug)]
pub struct MergedProject<'a> {
    /// the normalized origin and folder, or `<machine>/<id>`, or the key a hand link names
    pub key: Cow<'a, str>,
    /// the key 0.16.0 gave it (the origin alone): its pins, groups and quiet marks kept under that are carried to `key` (`key_moves`)
    pub was: Cow<'a, str>,
    /// this machine's name for it, else the most recently active machine's
    pub name: Cow<'a, str>,
    pub origin: Cow<'a, str>,
    /// this machine's folder, else the most recently active machine's
    pub folder: Cow<'a, str>,
    /// this machine's project id when it has the project
    pub here: Option<Cow<'a, str>>,
    /// every copy: (machine name, "" for this machine; the project id as that state keys it: `<link>~<id>` for a mirror's), this machine first, then by activity
    pub ids: Arc<Vec<(String, String)>>,
    /// a chip per machine that has it, in `ids` order: `mirror::mark_of` plus `here` (this machine), `state` "here" | "on" | "away" (linked, not
    /// answering) | "off" (known only from the registry), `dim` (away or off) and `note` ("desktop is off") for a dimmed one
    pub machines: Arc<Vec<Value>>,
    /// every machine's threads, newest first, archived ones too (`MergedThread::archived`)
    pub threads: Vec<MergedThread<'a>>,
    /// the newest activity of any copy (s)
    pub last_activity: u64,
    /// carried from this machine's copy, else the newest (migration: nothing is rewritten)
    pub icon: &'static str, pub color: Cow<'a, str>, pub css: &'static str,
    /// the state and id the settings (pins, icons, order) of the row are read from: this machine's copy, else the newest live one
    pub settings_of: Option<(&'a State, Cow<'a, str>)>,
}
#[derive(Clone, Debug)]
pub struct MergedThread<'a> {
    /// "" for this machine
    pub machine: Cow<'a, str>,
    /// as its state keys it (`<link>~<id>` for a mirror's)
    pub id: Cow<'a, str>,
    pub title: Cow<'a, str>,
    pub activity: u64,
    pub pinned: bool,
    /// archived on its machine (kept: the sections show an archived thread that needs the person; other readers skip it)
    pub archived: bool,
    /// the live state holding it; None: a registry-only row (its machine is off)
    pub src: Option<&'a State>,
    /// direct reference to the live `Thread` in `src` (avoids repeated HashMap lookups per thread)
    pub thread: Option<&'a crate::state::Thread>,
    /// the registry's status word when `src` is None, else ""
    pub status: Cow<'a, str>,
}

/// What a machine is to the list: this one, a live linked one (its name), or one only the registry knows.
fn chip(machine: &str, here_name: &str, state: &str) -> Value {
    let name = if machine.is_empty() { here_name } else { machine };
    let mut m = mark_of(if name.is_empty() { "this machine" } else { name }, state == "away" || state == "off");
    let dim = state == "away" || state == "off";
    m["here"] = json!(machine.is_empty()); m["state"] = json!(state); m["dim"] = json!(dim);
    let short = m["short"].as_str().unwrap_or("").to_string();
    m["note"] = json!(match state { "off" => format!("{short} is off"), "away" => format!("{short} is off"), /* a linked machine that does not answer: to the person it is off */ _ => String::new() });
    m
}

/// A project's key: its origin; else a hand link's key; else `<machine>/<id>` (`machine` "" is this one, named `here`). `origin` is the
/// project's (`ident`: the origin and its folder in the repository).
pub fn key_of(origin: &str, link: &str, machine: &str, here: &str, id: &str) -> String {
    if !origin.is_empty() { return origin.to_string() }
    if !link.is_empty() { return link.to_string() }
    let local = id.rsplit('~').next().unwrap_or(id);
    format!("{}/{local}", key_name(if machine.is_empty() { if here.is_empty() { "here" } else { here } } else { machine }))
}
/// What names a project across machines: its repository's origin and its folder in it (`rel`, `/`-separated, "" at the top), "" for no origin.
pub fn ident(origin: &str, rel: &str) -> String {
    let rel = rel.trim_matches('/');
    if origin.is_empty() { String::new() } else if rel.is_empty() { origin.to_string() } else { format!("{origin}/{rel}") }
}
/// The folder a key names inside its repository (`ident` read back): `boards/a` of `github.com/o/r/boards/a` with origin `github.com/o/r`.
pub fn rel_in_key(origin: &str, key: &str) -> String {
    if origin.is_empty() { return String::new() }
    key.strip_prefix(origin).and_then(|r| r.strip_prefix('/')).unwrap_or("").to_string()
}
/// One machine's keys for its projects (`(id, created, origin, rel, link)`): `key_of` over `ident`, except that a key an older project of the
/// machine has already taken (two clones of one folder) is that copy's `<machine>/<id>` (or its hand link): one machine's copies never merge.
pub fn keys_of(ps: &[(String, u64, String, String, String)], machine: &str, here: &str) -> HashMap<String, String> {
    let mut v: Vec<&(String, u64, String, String, String)> = ps.iter().collect();
    v.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut taken = std::collections::HashSet::new(); let mut out = HashMap::new();
    for (id, _, o, rel, link) in v {
        let mut k = key_of(&ident(o, rel), link, machine, here, id);
        if taken.contains(&k) { k = key_of("", link, machine, here, id); if taken.contains(&k) { k = key_of("", "", machine, here, id); } }
        taken.insert(k.clone()); out.insert(id.clone(), k);
    }
    out
}
/// This machine's keys (`keys_of` over its projects, `origin` and `rel` read from each folder): what the sidebar, the registry rows and
/// machine_list all say, so every machine computes the same key for a copy.
pub fn local_keys(st: &State, here: &str, origin: &dyn Fn(&str) -> String, rel: &dyn Fn(&str) -> String) -> HashMap<String, String> {
    let ps: Vec<(String, u64, String, String, String)> = st.projects.iter().filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id))
        .map(|(id, p)| (id.clone(), p.created, origin(&p.root), rel(&p.root), st.settings.get(&format!("project.link.{id}")).cloned().unwrap_or_default())).collect();
    keys_of(&ps, "", here)
}
/// `local_keys` read from the folders on disk.
pub fn local_keys_here(st: &State, here: &str) -> HashMap<String, String> { local_keys(st, here, &|r| crate::mirror::origin_of_root(r), &|r| crate::mirror::repo_rel_of_root(r)) }

/// The per-project settings of the sidebar kept by key (pinned, moved to a group, made quiet, folded).
pub const KEYED: [&str; 4] = ["sidebar.pin.", "sidebar.group.of.", "sidebar.archived.", "sidebar.fold."];
/// The settings that carry what the person set on a project under its 0.16.0 key (`was`, the origin alone, which every project of one
/// repository shared) to its key now, once per key (`sidebar.keys.moved.<key>`): every project of the repository keeps the pin, group and
/// quiet mark its shared row had. Nothing is copied over what is already set under the new key, and nothing is removed. Pure.
pub fn key_moves(st: &State, rows: &[MergedProject]) -> Vec<(String, String)> {
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let mut out = vec![];
    for p in rows {
        if p.was.is_empty() || p.was == p.key { continue }
        let mark = format!("sidebar.keys.moved.{}", p.key);
        if !get(&mark).is_empty() { continue }
        for pre in KEYED { let (old, new) = (format!("{pre}{}", p.was), format!("{pre}{}", p.key)); if !get(&old).is_empty() && get(&new).is_empty() { out.push((new, get(&old).to_string())) } }
        out.push((mark, p.was.to_string()));
    }
    out
}

/// The merged list. `st` is this hub's state, `far` the shown linked machines' mirrors `(machine, state)`, `away(machine)` whether a linked machine
/// did not answer, `origin(far id)` a mirrored project's origin (`Mirrors::origin`), `here` this machine's name, `reg` the registry's projects (a
/// machine in it that is neither here nor in `far` is off). Sorted by last activity, newest first.
pub fn merged_projects<'a>(st: &'a State, far: &[(String, &'a State)], away: &dyn Fn(&str) -> bool, origin: &dyn Fn(&str) -> String, here: &str, reg: &[RegProject]) -> Vec<MergedProject<'a>> {
    prof!("present.merged_projects");
    merged_projects_in(st, far, away, origin, &|_| String::new(), here, reg, &|r| crate::mirror::origin_of_root(r), &|r| crate::mirror::repo_rel_of_root(r))
}
/// `merged_projects` with `rel(far id)`, a mirrored project's folder in its repository (`Mirrors::rel`), and this machine's folders read by
/// `local_origin` and `local_rel` (a project's root -> its origin, its folder in the repository).
#[allow(clippy::too_many_arguments)]
pub fn merged_projects_in<'a>(st: &'a State, far: &[(String, &'a State)], away: &dyn Fn(&str) -> bool, origin: &dyn Fn(&str) -> String, rel: &dyn Fn(&str) -> String, here: &str, reg: &[RegProject],
    local_origin: &dyn Fn(&str) -> String, local_rel: &dyn Fn(&str) -> String) -> Vec<MergedProject<'a>> {
    merged_projects_core(st, far, away, origin, rel, here, reg, local_origin, local_rel, true)
}

/// Project-metadata-only variant of `merged_projects_in`: skips collecting, sorting, and materializing
/// `MergedThread` vectors, machine chips, and badge styling. Preserves exact `key`, `was`, `name`, `origin`,
/// `folder`, `here`, `ids`, `last_activity`, `settings_of`, and project sort order.
#[allow(clippy::too_many_arguments)]
pub fn merged_projects_meta_in<'a>(st: &'a State, far: &[(String, &'a State)], away: &dyn Fn(&str) -> bool, origin: &dyn Fn(&str) -> String, rel: &dyn Fn(&str) -> String, here: &str, reg: &[RegProject],
    local_origin: &dyn Fn(&str) -> String, local_rel: &dyn Fn(&str) -> String) -> Vec<MergedProject<'a>> {
    merged_projects_core(st, far, away, origin, rel, here, reg, local_origin, local_rel, false)
}

#[allow(clippy::too_many_arguments)]
fn merged_projects_core<'a>(st: &'a State, far: &[(String, &'a State)], away: &dyn Fn(&str) -> bool, origin: &dyn Fn(&str) -> String, rel: &dyn Fn(&str) -> String, here: &str, reg: &[RegProject],
    local_origin: &dyn Fn(&str) -> String, local_rel: &dyn Fn(&str) -> String, include_threads: bool) -> Vec<MergedProject<'a>> {
    struct Copy<'a> { machine: String, id: String, st: Option<&'a State>, name: String, folder: String, origin: String, activity: u64, was: String }
    let est_projs = st.projects.len() + far.iter().map(|(_, f)| f.projects.len()).sum::<usize>() + reg.len();
    let mut by: Vec<(String, Vec<Copy<'a>>)> = Vec::with_capacity(est_projs);
    let mut slot: crate::state::FastMap<String, usize> = crate::state::FastMap::with_capacity_and_hasher(est_projs, Default::default());
    let mut put = |key: String, c: Copy<'a>| { let i = *slot.entry(key.clone()).or_insert_with(|| { by.push((key, vec![])); by.len() - 1 }); by[i].1.push(c) };
    // Group live non-run-hidden threads per project via `PebbleIndex::project_visible_thread_ids`,
    // skipping all 10k+ hidden mailroom runs (`run*`/`mailcoord-*`), deleted threads, and per-thread project HashMap lookups.
    // When `include_threads` is false, compute only max `activity` per project with zero thread Vec allocations.
    let index_threads = |s: &'a State| -> crate::state::FastMap<&'a str, (u64, Vec<(&'a str, &'a crate::state::Thread, u64)>)> {
        let mut by_p: crate::state::FastMap<&'a str, (u64, Vec<(&'a str, &'a crate::state::Thread, u64)>)> = crate::state::FastMap::with_capacity_and_hasher(s.projects.len(), Default::default());
        for (pid, p) in &s.projects {
            if p.removed || pid.as_str() == crate::sidebar::SCRATCH || crate::sidebar::is_chats(pid)
                || pid.rsplit_once('~').is_some_and(|(_, r)| r == crate::sidebar::SCRATCH)
            {
                continue;
            }
            let cap = if include_threads { s.pebble.project_visible_count(pid) } else { 0 };
            let mut max_act = 0u64;
            let mut vec = Vec::with_capacity(cap);
            if !include_threads {
                // O(1) project activity via `project_best_live` instead of scanning all 15k+ threads.
                // Falls back to scanning `project_visible_thread_ids` only when invalidated (`None`).
                match s.pebble.project_best_live(pid) {
                    Some("") => {}
                    Some(best_id) => {
                        if let Some(t) = s.threads.get(best_id) {
                            if !t.deleted && (t.pebble_bits & crate::state::PB_RUN) == 0 && !crate::state::is_mail_run_id(best_id) {
                                max_act = t.activity.max(t.created);
                            }
                        }
                    }
                    None => {
                        for tid in s.pebble.project_visible_thread_ids(pid) {
                            let Some((k, t)) = s.threads.get_key_value(tid) else { continue };
                            if t.deleted || (t.pebble_bits & crate::state::PB_RUN) != 0 || crate::state::is_mail_run_id(k) { continue }
                            let act = t.activity.max(t.created);
                            if act > max_act { max_act = act; }
                        }
                    }
                }
            } else {
                for tid in s.pebble.project_visible_thread_ids(pid) {
                    let Some((k, t)) = s.threads.get_key_value(tid) else { continue };
                    if t.deleted || (t.pebble_bits & crate::state::PB_RUN) != 0 || crate::state::is_mail_run_id(k) { continue }
                    let act = t.activity.max(t.created);
                    if act > max_act { max_act = act; }
                    vec.push((k.as_str(), t, act));
                }
            }
            by_p.insert(pid.as_str(), (max_act, vec));
        }
        by_p
    };
    let mut state_threads: crate::state::FastMap<usize, crate::state::FastMap<&'a str, (u64, Vec<(&'a str, &'a crate::state::Thread, u64)>)>> = crate::state::FastMap::with_capacity_and_hasher(1 + far.len(), Default::default());
    state_threads.insert(st as *const State as usize, index_threads(st));
    for (_, f) in far { state_threads.entry(*f as *const State as usize).or_insert_with(|| index_threads(f)); }
    let live_act = |s: &State, id: &str, created: u64| state_threads.get(&(s as *const State as usize)).and_then(|m| m.get(id)).map_or(created, |(a, _)| *a);
    // Pre-scan sparse `project.{link,pick,color,icon}.*` settings for local `st` via `settings_prefix`
    // to avoid 4 * P 100k-entry BTreeMap lookups on every `JoinKey` miss.
    let scan_proj_prefix = |s: &'a State, pre: &str| -> crate::state::FastMap<&'a str, &'a str> {
        s.settings_prefix(pre)
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix(pre).map(|id| (id, v.as_str()))).flatten())
            .collect()
    };
    let local_links = scan_proj_prefix(st, "project.link.");
    let local_picks = if include_threads { scan_proj_prefix(st, "project.pick.") } else { Default::default() };
    let local_colors = if include_threads { scan_proj_prefix(st, "project.color.") } else { Default::default() };
    let local_icons = if include_threads { scan_proj_prefix(st, "project.icon.") } else { Default::default() };
    let mut kbuf = String::with_capacity(64);
    let mut set_prefixed = |s: &'a State, pre: &str, id: &str| -> &'a str {
        if std::ptr::eq(s, st) {
            return match pre {
                "project.link." => local_links.get(id).copied().unwrap_or(""),
                "project.pick." => local_picks.get(id).copied().unwrap_or(""),
                "project.color." => local_colors.get(id).copied().unwrap_or(""),
                "project.icon." => local_icons.get(id).copied().unwrap_or(""),
                _ => {
                    kbuf.clear(); kbuf.push_str(pre); kbuf.push_str(id);
                    s.settings.get(&kbuf).map(String::as_str).unwrap_or("")
                }
            };
        }
        kbuf.clear(); kbuf.push_str(pre); kbuf.push_str(id);
        s.settings.get(&kbuf).map(String::as_str).unwrap_or("")
    };
    // this machine's, oldest first (so of two local projects of one repository the older names the row)
    let mut lp: Vec<_> = st.projects.iter().filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id)).collect();
    lp.sort_by(|a, b| a.1.created.cmp(&b.1.created).then(a.0.cmp(b.0)));
    let lp_meta: Vec<(String, u64, String, String, String)> = lp.iter()
        .map(|(id, p)| ((*id).clone(), p.created, local_origin(&p.root), local_rel(&p.root), set_prefixed(st, "project.link.", id).to_string()))
        .collect();
    let keys = keys_of(&lp_meta, "", here);
    for ((id, p), (_, _, o, _, link)) in lp.into_iter().zip(lp_meta) {
        let was = key_of(&o, &link, "", here, id);
        put(keys[id].clone(), Copy { machine: String::new(), id: id.clone(), st: Some(st), name: p.title.clone(), folder: p.root.clone(), origin: o, activity: live_act(st, id, p.created), was });
    }
    let live_names: Vec<&str> = far.iter().map(|(n, _)| n.as_str()).collect();
    for (m, f) in far {
        let mut fp: Vec<_> = f.projects.iter().filter(|(id, p)| !p.removed && !id.rsplit_once('~').is_some_and(|(_, r)| r == crate::sidebar::SCRATCH) && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id)).collect();
        fp.sort_by(|a, b| a.1.created.cmp(&b.1.created).then(a.0.cmp(b.0)));
        // (one machine's copies never merge with each other: `keys_of`'s rule, applied to the keys as this hub learns them)
        let mut taken = std::collections::HashSet::new();
        for (id, p) in fp {
            let local = id.rsplit('~').next().unwrap_or(id);
            let mut o = origin(id);
            let mut key = None;
            // its machine has not said its origin yet (a link just made): the registry's key for that copy, else it waits (never machine/id while the
            // origin is only unknown: the same repository would be two rows); a machine that does not answer is keyed by machine/id as it has no say
            if o == crate::mirror::UNKNOWN || o.is_empty() {
                // (the registry has the copy's key as that machine computed it: it wins over "none" too, which a machine that will not say gets)
                match reg.iter().find(|r| r.machines.iter().any(|c| c.machine == *m && c.id == local)) {
                    Some(r) => { o = r.origin.clone(); key = Some(r.key.clone()); }
                    None if o.is_empty() || away(m) => { o = String::new(); }
                    None => continue,
                }
            }
            let link = set_prefixed(f, "project.link.", local);
            let was = key_of(&o, link, m, here, id);
            let mut key = key.unwrap_or_else(|| key_of(&ident(&o, &rel(id)), link, m, here, id));
            if taken.contains(&key) { key = key_of("", link, m, here, id); if taken.contains(&key) { key = key_of("", "", m, here, id); } }
            taken.insert(key.clone());
            put(key, Copy { machine: m.clone(), id: id.clone(), st: Some(*f), name: p.title.clone(), folder: p.root.clone(), origin: o, activity: live_act(f, id, p.created), was });
        }
    }
    // the registry: only machines that are neither this one nor live (theirs come from their mirrors)
    let mut reg_threads: HashMap<String, Vec<&RegThread>> = HashMap::new();
    for r in reg {
        for c in &r.machines {
            if c.machine == here || live_names.contains(&c.machine.as_str()) { continue }
            let act = r.threads.iter().filter(|t| t.machine == c.machine && !crate::state::is_mail_run_id(&t.id)).map(|t| t.activity).max().unwrap_or(c.seen);
            put(r.key.clone(), Copy { machine: c.machine.clone(), id: c.id.clone(), st: None, name: r.name.clone(), folder: c.folder.clone(), origin: r.origin.clone(), activity: act, was: if r.origin.is_empty() { r.key.clone() } else { r.origin.clone() } });
            if include_threads {
                reg_threads.entry(r.key.clone()).or_default().extend(r.threads.iter().filter(|t| t.machine == c.machine && !crate::state::is_mail_run_id(&t.id)));
            }
        }
    }
    let mut out: Vec<MergedProject<'a>> = by.into_iter().map(|(key, mut cs)| {
        // this machine first, then the livelier
        cs.sort_by(|a, b| (!a.machine.is_empty()).cmp(&!b.machine.is_empty()).then(b.activity.cmp(&a.activity)));
        let lead = &cs[0];
        let newest = cs.iter().max_by_key(|c| c.activity).unwrap();
        let (name, folder) = if lead.machine.is_empty() { (lead.name.clone(), lead.folder.clone()) } else { (newest.name.clone(), newest.folder.clone()) };
        let origin = cs.iter().map(|c| c.origin.clone()).find(|o| !o.is_empty()).unwrap_or_default();
        let settings_of = cs.iter().find(|c| c.st.is_some()).map(|c| (c.st.unwrap(), Cow::Owned(c.id.clone())));
        let (icon, color, css) = if !include_threads {
            ("", Cow::Borrowed(""), "")
        } else {
            match &settings_of {
                Some((s, id)) => { let pick = set_prefixed(s, "project.pick.", id); let c = crate::present::badge::color_eff(set_prefixed(s, "project.color.", id), pick, id).to_string();
                    let css = crate::present::badge::css_of(&c);
                    (crate::present::badge::icon_eff(set_prefixed(s, "project.icon.", id), pick, &name), Cow::Owned(c), css) }
                None => { let c = crate::present::badge::color_eff("", "", &key).to_string(); let css = crate::present::badge::css_of(&c); (crate::present::badge::icon_eff("", "", &name), Cow::Owned(c), css) }
            }
        };
        let mut machines = if include_threads { Vec::with_capacity(cs.len()) } else { Vec::new() };
        let mut threads: Vec<MergedThread<'a>> = Vec::new();
        if include_threads {
            let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::with_capacity(cs.len());
            let reg_list = reg_threads.remove(&key).unwrap_or_default();
            let single_live_copy = cs.len() == 1 && reg_list.is_empty();
            for c in &cs {
                if seen.insert(c.machine.as_str()) {
                    let state = if c.machine.is_empty() { "here" } else if c.st.is_none() { "off" } else if away(&c.machine) { "away" } else { "on" };
                    machines.push(chip(&c.machine, here, state));
                }
                if let Some(s) = c.st {
                    if let Some((_, list)) = state_threads.get_mut(&(s as *const State as usize)).and_then(|m| m.get_mut(c.id.as_str())) {
                        if single_live_copy {
                            // Sort compact 24-byte tuples before materializing 120-byte `MergedThread`s in sorted order.
                            list.sort_unstable_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));
                        }
                        let is_local = c.machine.is_empty();
                        threads.reserve(list.len());
                        for (tid, t, act) in list.drain(..) {
                            let m = if is_local { Cow::Borrowed("") } else { Cow::Owned(c.machine.clone()) };
                            threads.push(MergedThread {
                                machine: m,
                                id: Cow::Borrowed(tid),
                                title: Cow::Borrowed(t.title.as_str()),
                                activity: act,
                                pinned: t.pinned,
                                archived: t.archived,
                                src: Some(s),
                                thread: Some(t),
                                status: Cow::Borrowed(""),
                            });
                        }
                    }
                }
            }
            for t in reg_list {
                threads.push(MergedThread { machine: Cow::Owned(t.machine.clone()), id: Cow::Owned(t.id.clone()), title: Cow::Owned(t.title.clone()), activity: t.activity, pinned: t.pinned, archived: false, src: None, thread: None, status: Cow::Owned(t.status.clone()) });
            }
            if !single_live_copy {
                threads.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then(a.id.as_ref().cmp(b.id.as_ref())));
            }
        }
        let last_activity = cs.iter().map(|c| c.activity).max().unwrap_or(0);
        let here_id = cs.iter().find(|c| c.machine.is_empty()).map(|c| Cow::Owned(c.id.clone()));
        // the 0.16.0 key of the copy the settings are read from
        let was = settings_of.as_ref().and_then(|(_, id)| cs.iter().find(|c| c.id.as_str() == id.as_ref())).map(|c| c.was.clone()).unwrap_or_default();
        MergedProject { key: Cow::Owned(key), was: Cow::Owned(was), name: Cow::Owned(name), origin: Cow::Owned(origin), folder: Cow::Owned(folder), here: here_id, ids: Arc::new(cs.iter().map(|c| (c.machine.clone(), c.id.clone())).collect()), machines: Arc::new(machines), threads, last_activity, icon, color, css, settings_of }
    }).collect();
    out.sort_by(|a, b| b.last_activity.cmp(&a.last_activity).then(a.key.cmp(&b.key)));
    out
}

/// `merged_projects` over this hub's mirrors and the registry the home sent last (`net::registry::cached`): `f` gets the list (it borrows the
/// mirrors' lock, so it is handed in rather than returned).
/// `far`: `Mirrors::shown`'s, taken before `st` was read (lockorder.rs).
pub fn merged_of<R>(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, f: impl FnOnce(Vec<MergedProject>) -> R) -> R {
    merged_of_with_far(st, far, m, |list, _, _| f(list))
}

/// Like `merged_of`, also passing the borrowed `far` slice and cached registry slice without cloning the registry.
pub fn merged_of_with_far<R>(
    st: &State,
    far: &[(String, &State)],
    m: &crate::mirror::Mirrors,
    f: impl FnOnce(Vec<MergedProject>, &[(String, &State)], &[RegProject]) -> R,
) -> R {
    let reg = crate::net::registry::cached_arc();
    let here = m.here();
    let mut list = merged_projects_in(
        st,
        far,
        &|n| m.mark(n)["away"] == true,
        &|id| m.origin(id),
        &|id| m.rel(id),
        &here,
        &reg,
        &|r| crate::mirror::origin_of_root(r),
        &|r| crate::mirror::repo_rel_of_root(r),
    );
    crate::mirror::live_chips_all(m, &mut list);
    m.label_chips(&mut list);
    f(list, far, &reg)
}

/// Project-metadata-only `merged_of`: skips building/sorting `Vec<MergedThread>`, machine chips, and badges,
/// and takes a pre-fetched `&[RegProject]` slice so callers don't clone the cached registry.
pub fn merged_meta_of<R>(st: &State, far: &[(String, &State)], m: &crate::mirror::Mirrors, reg: &[RegProject], f: impl FnOnce(Vec<MergedProject>) -> R) -> R {
    let here = m.here();
    let list = merged_projects_meta_in(
        st,
        far,
        &|n| m.mark(n)["away"] == true,
        &|id| m.origin(id),
        &|id| m.rel(id),
        &here,
        reg,
        &|r| crate::mirror::origin_of_root(r),
        &|r| crate::mirror::repo_rel_of_root(r),
    );
    f(list)
}

/// Owned, compact cache of `Vec<MergedProject>` keyed by `JoinKey` so `JoinKey` hits can hydrate
/// `Vec<MergedProject<'a>>` without re-running `merged_projects_in` or touching mirror locks.
/// Thread IDs, offline titles, machine names, and statuses are packed into contiguous arenas/tables
/// to eliminate all per-thread heap allocations on `JoinKey` misses and maximize cache locality on hydrate.
pub struct CachedMergedThread {
    /// `None` for registry-only threads, `Some(0)` for local `st`, `Some(i + 1)` for `far[i]`.
    pub state_idx: Option<u16>,
    /// Index into `CachedMerged::machines_table` (`0` = `""` for local threads).
    pub machine_idx: u16,
    /// Index into `CachedMerged::status_table` (`0` = `""` for live threads).
    pub status_idx: u16,
    pub id_off: u32,
    pub id_len: u32,
    /// An offline title immediately follows its ID in the shared UTF-8 arena.
    pub title_len: u32,
    pub activity: u64,
    pub pinned: bool,
    pub archived: bool,
}
pub struct CachedMergedProject {
    pub key: String,
    pub was: String,
    pub name: String,
    pub origin: String,
    pub folder: String,
    pub here: Option<String>,
    pub ids: Arc<Vec<(String, String)>>,
    pub machines: Arc<Vec<Value>>,
    /// Compact per-project UTF-8 arena holding thread IDs (and offline titles immediately after their ID).
    /// Owning the arena per project allows incremental local-join updates to `Arc::clone` unchanged
    /// `CachedMergedProject` entries in O(1) without touching a monolithic arena.
    pub id_arena: String,
    pub threads: Vec<CachedMergedThread>,
    pub base_activity: u64,
    pub last_activity: u64,
    pub icon: &'static str,
    pub color: String,
    pub css: &'static str,
    pub settings_of: Option<(u16, String)>,
    /// True when every thread in `threads` is a local live thread (`state_idx == Some(0)`, `machine_idx == 0`, `status_idx == 0`).
    pub all_local: bool,
    /// Indices into `threads` of threads with `PB_LIVE_SWARM_MEMBER` when built (empty for ended-only swarms).
    pub live_swarm_indices: Vec<u32>,
    /// Per-project local thread-membership join revision (`st.proj_join_rev(here)`) when built.
    pub proj_join_rev: u64,
    /// Per-project sidebar revision (`st.proj_sidebar_rev(here)`) when built.
    pub proj_sidebar_rev: u64,
    /// Per-project signature of only the peer(s) and remote project ID(s) referenced in `ids` (`0` for local-only).
    pub far_rev_sig: u64,
}

impl CachedMergedProject {
    #[inline]
    pub fn thread_id_of(&self, t: &CachedMergedThread) -> &str {
        let off = t.id_off as usize;
        &self.id_arena[off..(off + t.id_len as usize)]
    }

    #[inline]
    pub fn offline_title_of(&self, t: &CachedMergedThread) -> &str {
        let start = t.id_off as usize + t.id_len as usize;
        &self.id_arena[start..start + t.title_len as usize]
    }
}

/// Deterministic signature of only the peer state(s) and remote project ID(s) referenced by `ids`.
/// Returns `0` when no remote machine is present in `ids`.
#[inline]
pub(crate) fn merged_far_rev_sig(ids: &[(String, String)], far: &[(String, &State)]) -> u64 {
    use std::hash::{Hash, Hasher};
    if !ids.iter().any(|(m, _)| !m.is_empty()) {
        return 0;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (machine, rpid) in ids {
        if machine.is_empty() {
            continue;
        }
        if let Some((far_idx, (_, fs))) = far.iter().enumerate().find(|(_, (m, _))| m == machine) {
            1u8.hash(&mut h);
            far_idx.hash(&mut h);
            (*fs as *const State as usize).hash(&mut h);
            fs.state_id.0.hash(&mut h);
            fs.proj_sidebar_rev(rpid).hash(&mut h);
            fs.proj_sidebar_global_rev.hash(&mut h);
        } else {
            0u8.hash(&mut h);
            machine.hash(&mut h);
            rpid.hash(&mut h);
        }
    }
    h.finish()
}
pub struct CachedMerged {
    pub machines_table: Arc<Vec<String>>,
    pub status_table: Arc<Vec<String>>,
    pub projects: Vec<Arc<CachedMergedProject>>,
    /// True if any project has no local copy and >= 2 remote copies (where remote activity could reorder `Join::rows`).
    pub has_multi_far_only: bool,
    /// `sidebar_rev` of each `far` state when this cache entry was built (only checked when `has_multi_far_only` is true).
    pub far_revs: Vec<u64>,
    /// `(state_id, sidebar_rev)` of every `far` state when built, enabling unchanged fast-path and lazy deferral for paired projects.
    pub far_state_revs: Vec<(u64, u64)>,
    /// Local `State` identity and `non_swarm_sidebar_rev` when built (enables zero-sort fast path on swarm-only churn).
    pub state_id: u64,
    pub non_swarm_sidebar_rev: u64,
    /// Global project sidebar revision (`st.proj_sidebar_global_rev`) when built.
    pub proj_sidebar_global_rev: u64,
}
impl CachedMerged {
    pub fn from_merged(list: &[MergedProject<'_>], st: &State, far: &[(String, &State)]) -> Self {
        let state_idx_of = |s: &State| -> Option<u16> {
            if std::ptr::eq(s, st) { return Some(0); }
            far.iter().position(|(_, f)| std::ptr::eq(*f, s)).map(|i| (i + 1) as u16)
        };
        let mut machines_table: Vec<String> = vec![String::new()];
        let mut status_table: Vec<String> = vec![String::new()];
        let intern = |table: &mut Vec<String>, s: &str| -> u16 {
            if s.is_empty() { return 0; }
            if let Some(i) = table.iter().position(|x| x == s) { return i as u16; }
            let idx = table.len().min(u16::MAX as usize) as u16;
            if table.len() < u16::MAX as usize { table.push(s.to_string()); }
            idx
        };
        let has_multi_far_only = list.iter().any(|p| p.here.is_none() && p.ids.len() >= 2);
        let far_revs: Vec<u64> = if has_multi_far_only { far.iter().map(|(_, f)| f.sidebar_rev).collect() } else { Vec::new() };
        let far_state_revs: Vec<(u64, u64)> = far.iter().map(|(_, f)| (f.state_id.0, f.sidebar_rev)).collect();
        let projects = list.iter().map(|p| {
            let mut id_arena = String::with_capacity(p.threads.len().saturating_mul(20));
            let mut threads = Vec::with_capacity(p.threads.len());
            let mut max_th = 0u64;
            let mut all_local = true;
            let mut live_swarm_indices: Vec<u32> = Vec::new();
            for (tidx, t) in p.threads.iter().enumerate() {
                let id_str = t.id.as_ref();
                if t.thread.or_else(|| st.threads.get(id_str)).is_some_and(|th| (th.pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER) != 0) {
                    live_swarm_indices.push(tidx as u32);
                }
                let id_off = id_arena.len() as u32;
                let id_len = id_str.len() as u32;
                id_arena.push_str(id_str);
                if t.activity > max_th { max_th = t.activity; }
                // Fast path for local live threads (99%+ of threads on single-machine hubs)
                if t.src.is_some_and(|s| std::ptr::eq(s, st)) && t.machine.is_empty() && t.status.is_empty() {
                    threads.push(CachedMergedThread {
                        state_idx: Some(0),
                        machine_idx: 0,
                        status_idx: 0,
                        id_off,
                        id_len,
                        title_len: 0,
                        activity: t.activity,
                        pinned: t.pinned,
                        archived: t.archived,
                    });
                    continue;
                }
                let state_idx = t.src.and_then(&state_idx_of);
                let title_len = if state_idx.is_some() { 0 } else {
                    id_arena.push_str(&t.title);
                    t.title.len() as u32
                };
                let machine_idx = intern(&mut machines_table, t.machine.as_ref());
                let status_idx = intern(&mut status_table, t.status.as_ref());
                if state_idx != Some(0) || machine_idx != 0 || status_idx != 0 {
                    all_local = false;
                }
                threads.push(CachedMergedThread {
                    state_idx,
                    machine_idx,
                    status_idx,
                    id_off,
                    id_len,
                    title_len,
                    activity: t.activity,
                    pinned: t.pinned,
                    archived: t.archived,
                });
            }
            let base_activity = if p.last_activity > max_th { p.last_activity } else { 0 };
            let settings_of = p.settings_of.as_ref().and_then(|(s, id)| state_idx_of(s).map(|idx| (idx, id.to_string())));
            let proj_join_rev = p.here.as_deref().map_or(0, |h| st.proj_join_rev(h));
            let proj_sidebar_rev = p.here.as_deref().map_or(0, |h| st.proj_sidebar_rev(h));
            let far_rev_sig = if all_local { 0 } else { merged_far_rev_sig(&p.ids, far) };
            Arc::new(CachedMergedProject {
                key: p.key.to_string(),
                was: p.was.to_string(),
                name: p.name.to_string(),
                origin: p.origin.to_string(),
                folder: p.folder.to_string(),
                here: p.here.as_deref().map(str::to_string),
                ids: Arc::clone(&p.ids),
                machines: Arc::clone(&p.machines),
                id_arena,
                threads,
                base_activity,
                last_activity: p.last_activity,
                icon: p.icon,
                color: p.color.to_string(),
                css: p.css,
                settings_of,
                all_local,
                live_swarm_indices,
                proj_join_rev,
                proj_sidebar_rev,
                far_rev_sig,
            })
        }).collect();
        Self {
            machines_table: Arc::new(machines_table),
            status_table: Arc::new(status_table),
            projects,
            has_multi_far_only,
            far_revs,
            far_state_revs,
            state_id: st.state_id.0,
            non_swarm_sidebar_rev: st.non_swarm_sidebar_rev,
            proj_sidebar_global_rev: st.proj_sidebar_global_rev,
        }
    }

    /// Incrementally rebuild ONLY the local projects whose `proj_join_rev` changed since `self` was
    /// built, `Arc::clone`ing all unchanged `CachedMergedProject`s in O(1) and preserving `self`'s
    /// snapshot baseline revs so `hydrate_inner` refreshes any non-dirty project whose `sidebar_rev`
    /// moved independently. Precondition: topology (`join_topo_rev`, `far`, `mirrors`, `here`, `reg`)
    /// is identical to when `self` was built.
    pub fn update_dirty_local_projects(
        &self,
        st: &State,
        far: &[(String, &State)],
        here: &str,
        reg: &[RegProject],
    ) -> Self {
        let mut projects: Vec<Arc<CachedMergedProject>> = Vec::with_capacity(self.projects.len());
        let mut any_rebuilt = false;
        for p in &self.projects {
            let Some(pid) = p.here.as_deref() else {
                projects.push(Arc::clone(p));
                continue;
            };
            let cur_jrev = st.proj_join_rev(pid);
            if cur_jrev == p.proj_join_rev {
                projects.push(Arc::clone(p));
                continue;
            }
            any_rebuilt = true;
            projects.push(Arc::new(Self::rebuild_local_project(p, pid, cur_jrev, st, far, here, reg)));
        }
        if any_rebuilt {
            projects.sort_by(|a, b| b.last_activity.cmp(&a.last_activity).then_with(|| a.key.cmp(&b.key)));
        }
        Self {
            machines_table: Arc::clone(&self.machines_table),
            status_table: Arc::clone(&self.status_table),
            projects,
            has_multi_far_only: self.has_multi_far_only,
            far_revs: self.far_revs.clone(),
            far_state_revs: self.far_state_revs.clone(),
            state_id: self.state_id,
            non_swarm_sidebar_rev: self.non_swarm_sidebar_rev,
            proj_sidebar_global_rev: self.proj_sidebar_global_rev,
        }
    }

    fn rebuild_local_project(
        prev: &CachedMergedProject,
        pid: &str,
        cur_jrev: u64,
        st: &State,
        far: &[(String, &State)],
        here: &str,
        reg: &[RegProject],
    ) -> CachedMergedProject {
        struct RawTh<'a> {
            id: &'a str,
            offline_title: &'a str,
            state_idx: Option<u16>,
            machine_idx: u16,
            status_idx: u16,
            activity: u64,
            pinned: bool,
            archived: bool,
            live_swarm: bool,
        }
        let est_local = st.pebble.project_visible_count(pid);
        let mut raw: Vec<RawTh<'_>> = Vec::with_capacity(est_local + if prev.all_local { 0 } else { prev.threads.len() / 4 });
        let mut all_local = true;
        // 1. Preserve non-local threads (remote mirrors + offline registry copies) from `prev`.
        if !prev.all_local {
            for t in &prev.threads {
                if t.state_idx == Some(0) && t.machine_idx == 0 && t.status_idx == 0 {
                    continue;
                }
                all_local = false;
                let id = prev.thread_id_of(t);
                let (activity, pinned, archived, offline_title) = match t.state_idx {
                    Some(idx) if idx > 0 => {
                        let th = far.get((idx - 1) as usize).and_then(|(_, fs)| fs.threads.get(id));
                        match th {
                            Some(th) => (th.activity.max(th.created), th.pinned, th.archived, ""),
                            None => (t.activity, t.pinned, t.archived, ""),
                        }
                    }
                    _ => (t.activity, t.pinned, t.archived, prev.offline_title_of(t)),
                };
                raw.push(RawTh {
                    id,
                    offline_title,
                    state_idx: t.state_idx,
                    machine_idx: t.machine_idx,
                    status_idx: t.status_idx,
                    activity,
                    pinned,
                    archived,
                    live_swarm: false,
                });
            }
        }
        // 2. Re-index local live non-run-hidden threads for `pid`.
        for tid in st.pebble.project_visible_thread_ids(pid) {
            let Some((k, t)) = st.threads.get_key_value(tid) else { continue };
            if t.deleted || (t.pebble_bits & crate::state::PB_RUN) != 0 || crate::state::is_mail_run_id(k) {
                continue;
            }
            let act = t.activity.max(t.created);
            let live_swarm = (t.pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER) != 0;
            raw.push(RawTh {
                id: k.as_str(),
                offline_title: "",
                state_idx: Some(0),
                machine_idx: 0,
                status_idx: 0,
                activity: act,
                pinned: t.pinned,
                archived: t.archived,
                live_swarm,
            });
        }
        // 3. Exact same sort order as `merged_projects_core`: `(activity desc, id asc)`.
        raw.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then_with(|| a.id.cmp(b.id)));
        let mut id_arena = String::with_capacity(raw.len().saturating_mul(20));
        let mut threads = Vec::with_capacity(raw.len());
        let mut live_swarm_indices: Vec<u32> = Vec::new();
        let mut max_th = 0u64;
        for (tidx, r) in raw.into_iter().enumerate() {
            if r.live_swarm {
                live_swarm_indices.push(tidx as u32);
            }
            let id_off = id_arena.len() as u32;
            let id_len = r.id.len() as u32;
            id_arena.push_str(r.id);
            let title_len = if r.state_idx.is_some() {
                0
            } else {
                id_arena.push_str(r.offline_title);
                r.offline_title.len() as u32
            };
            if r.activity > max_th { max_th = r.activity; }
            threads.push(CachedMergedThread {
                state_idx: r.state_idx,
                machine_idx: r.machine_idx,
                status_idx: r.status_idx,
                id_off,
                id_len,
                title_len,
                activity: r.activity,
                pinned: r.pinned,
                archived: r.archived,
            });
        }
        // Compute exact offline registry `c.seen` floor (0 for local-only projects).
        let base_activity = if all_local && prev.ids.len() == 1 {
            0
        } else {
            let mut reg_floor = prev.base_activity;
            if let Some(rp) = reg.iter().find(|r| r.key == prev.key) {
                for c in &rp.machines {
                    if c.machine == here || far.iter().any(|(m, _)| m == &c.machine) {
                        continue;
                    }
                    let has_reg_th = rp.threads.iter().any(|t| t.machine == c.machine && !crate::state::is_mail_run_id(&t.id));
                    if !has_reg_th && c.seen > reg_floor {
                        reg_floor = c.seen;
                    }
                }
            }
            if reg_floor > max_th { reg_floor } else { 0 }
        };
        let last_activity = base_activity.max(max_th);
        let far_rev_sig = if all_local { 0 } else { merged_far_rev_sig(&prev.ids, far) };
        CachedMergedProject {
            key: prev.key.clone(),
            was: prev.was.clone(),
            name: prev.name.clone(),
            origin: prev.origin.clone(),
            folder: prev.folder.clone(),
            here: prev.here.clone(),
            ids: Arc::clone(&prev.ids),
            machines: Arc::clone(&prev.machines),
            id_arena,
            threads,
            base_activity,
            last_activity,
            icon: prev.icon,
            color: prev.color.clone(),
            css: prev.css,
            settings_of: prev.settings_of.clone(),
            all_local,
            live_swarm_indices,
            proj_join_rev: cur_jrev,
            proj_sidebar_rev: st.proj_sidebar_rev(pid),
            far_rev_sig,
        }
    }

    #[inline]
    pub fn hydrate_local_thread<'a>(p: &'a CachedMergedProject, t: &CachedMergedThread, st: &'a State) -> MergedThread<'a> {
        let id = p.thread_id_of(t);
        let thread = st.threads.get(id);
        let title = match thread {
            Some(th) => Cow::Borrowed(th.title.as_str()),
            None => Cow::Borrowed(""),
        };
        MergedThread {
            machine: Cow::Borrowed(""),
            id: Cow::Borrowed(id),
            title,
            activity: t.activity,
            pinned: t.pinned,
            archived: t.archived,
            src: Some(st),
            thread,
            status: Cow::Borrowed(""),
        }
    }

    #[inline]
    pub fn hydrate_local_thread_live<'a>(p: &'a CachedMergedProject, t: &CachedMergedThread, st: &'a State) -> MergedThread<'a> {
        let id = p.thread_id_of(t);
        let thread = st.threads.get(id);
        let (title, activity, pinned, archived) = match thread {
            Some(th) => (Cow::Borrowed(th.title.as_str()), th.activity.max(th.created), th.pinned, th.archived),
            None => (Cow::Borrowed(""), t.activity, t.pinned, t.archived),
        };
        MergedThread {
            machine: Cow::Borrowed(""),
            id: Cow::Borrowed(id),
            title,
            activity,
            pinned,
            archived,
            src: Some(st),
            thread,
            status: Cow::Borrowed(""),
        }
    }

    pub fn hydrate_local_project_threads<'a>(&'a self, cm_idx: usize, st: &'a State) -> Vec<MergedThread<'a>> {
        let p = &self.projects[cm_idx];
        let same_rev = st.state_id.0 == self.state_id
            && st.proj_sidebar_global_rev == self.proj_sidebar_global_rev
            && p.here.as_deref().map_or(true, |h| st.proj_sidebar_rev(h) == p.proj_sidebar_rev);
        if same_rev && p.live_swarm_indices.is_empty() {
            let mut threads = Vec::with_capacity(p.threads.len());
            for t in &p.threads {
                threads.push(Self::hydrate_local_thread(p, t, st));
            }
            return threads;
        }
        let mut threads = Vec::with_capacity(p.threads.len());
        let mut need_sort = false;
        let mut prev_act = u64::MAX;
        let mut prev_id = "";
        for t in &p.threads {
            let mt = Self::hydrate_local_thread_live(p, t, st);
            let act = mt.activity;
            let id = match mt.id { Cow::Borrowed(s) => s, Cow::Owned(_) => "" };
            if !need_sort && !prev_id.is_empty() && (act > prev_act || (act == prev_act && id < prev_id)) {
                need_sort = true;
            }
            prev_act = act;
            prev_id = id;
            threads.push(mt);
        }
        if need_sort {
            threads.sort_by(|a, b| b.activity.cmp(&a.activity).then(a.id.cmp(&b.id)));
        }
        threads
    }

    pub fn hydrate_project_threads<'a>(&'a self, cm_idx: usize, st: &'a State, far: &[(String, &'a State)]) -> Vec<MergedThread<'a>> {
        let p = &self.projects[cm_idx];
        if p.all_local {
            return self.hydrate_local_project_threads(cm_idx, st);
        }
        let state_of = |idx: u16| -> Option<&'a State> {
            if idx == 0 { Some(st) } else { far.get((idx - 1) as usize).map(|(_, f)| *f) }
        };
        let arena = p.id_arena.as_str();
        let local_rev_unchanged = st.state_id.0 == self.state_id
            && st.proj_sidebar_global_rev == self.proj_sidebar_global_rev
            && p.here.as_deref().map_or(true, |h| st.proj_sidebar_rev(h) == p.proj_sidebar_rev);
        let far_rev_unchanged = (far.len() == self.far_state_revs.len()
            && far.iter().zip(&self.far_state_revs).all(|((_, f), &(sid, srev))| f.state_id.0 == sid && f.sidebar_rev == srev))
            || merged_far_rev_sig(&p.ids, far) == p.far_rev_sig;
        let refresh_local = !local_rev_unchanged || !p.live_swarm_indices.is_empty();
        let refresh_far = !far_rev_unchanged;
        let check_order = refresh_local || refresh_far;
        let mut threads = Vec::with_capacity(p.threads.len());
        let mut need_sort = false;
        let mut prev_act = u64::MAX;
        let mut prev_id = "";
        for t in &p.threads {
            let off = t.id_off as usize;
            let id = &arena[off..(off + t.id_len as usize)];
            let src = t.state_idx.and_then(&state_of);
            let thread = src.and_then(|s| s.threads.get(id));
            let (title, activity, pinned, archived) = match thread {
                Some(th) if (t.state_idx == Some(0) && refresh_local) || (t.state_idx != Some(0) && refresh_far) => {
                    (Cow::Borrowed(th.title.as_str()), th.activity.max(th.created), th.pinned, th.archived)
                }
                Some(th) => (Cow::Borrowed(th.title.as_str()), t.activity, t.pinned, t.archived),
                None => (
                    {
                        let start = off + id.len();
                        Cow::Borrowed(&arena[start..start + t.title_len as usize])
                    },
                    t.activity,
                    t.pinned,
                    t.archived,
                ),
            };
            let machine = self.machines_table.get(t.machine_idx as usize).map_or("", String::as_str);
            let status = self.status_table.get(t.status_idx as usize).map_or("", String::as_str);
            if check_order && !need_sort && !prev_id.is_empty() && (activity > prev_act || (activity == prev_act && id < prev_id)) {
                need_sort = true;
            }
            prev_act = activity;
            prev_id = id;
            threads.push(MergedThread {
                machine: Cow::Borrowed(machine),
                id: Cow::Borrowed(id),
                title,
                activity,
                pinned,
                archived,
                src,
                thread,
                status: Cow::Borrowed(status),
            });
        }
        if need_sort {
            threads.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then(a.id.as_ref().cmp(b.id.as_ref())));
        }
        threads
    }

    pub fn hydrate<'a>(&'a self, st: &'a State, far: &[(String, &'a State)]) -> Vec<MergedProject<'a>> {
        self.hydrate_inner(st, far, false, false).0
    }

    /// Like `hydrate`, but skips hydrating `threads` for unchanged local-only projects,
    /// returning a parallel `Vec<Option<usize>>` mapping each output project index to its
    /// `CachedMerged::projects` index when its `threads` were deferred (`None` when already hydrated).
    #[cfg(test)]
    pub fn hydrate_lazy<'a>(&'a self, st: &'a State, far: &[(String, &'a State)]) -> (Vec<MergedProject<'a>>, Vec<Option<usize>>) {
        self.hydrate_inner(st, far, true, false)
    }

    /// Like `hydrate_lazy`, also deferring unchanged paired/multi-machine projects when all `far`
    /// states have unchanged `(state_id, sidebar_rev)`. Pair with `build_and_jump_cached_with_page_lazy_far`.
    pub fn hydrate_lazy_all<'a>(&'a self, st: &'a State, far: &[(String, &'a State)]) -> (Vec<MergedProject<'a>>, Vec<Option<usize>>) {
        self.hydrate_inner(st, far, true, true)
    }

    fn hydrate_inner<'a>(&'a self, st: &'a State, far: &[(String, &'a State)], lazy: bool, allow_paired_lazy: bool) -> (Vec<MergedProject<'a>>, Vec<Option<usize>>) {
        let state_of = |idx: u16| -> Option<&'a State> {
            if idx == 0 { Some(st) } else { far.get((idx - 1) as usize).map(|(_, f)| *f) }
        };
        let local_threads = &st.threads;
        let same_state = st.state_id.0 == self.state_id;
        let non_swarm_unchanged = far.is_empty()
            && same_state
            && st.non_swarm_sidebar_rev == self.non_swarm_sidebar_rev;
        let local_global_unchanged = same_state
            && st.proj_sidebar_global_rev == self.proj_sidebar_global_rev;
        let far_unchanged = far.len() == self.far_state_revs.len()
            && far.iter().zip(&self.far_state_revs).all(|((_, f), &(sid, srev))| f.state_id.0 == sid && f.sidebar_rev == srev);
        let mut projects_sorted = true;
        let mut prev_proj_act = u64::MAX;
        let mut prev_proj_key: Option<&str> = None;
        let mut out: Vec<(MergedProject<'a>, Option<usize>)> = Vec::with_capacity(self.projects.len());
        for (orig_idx, p) in self.projects.iter().enumerate() {
            let arena = p.id_arena.as_str();
            let local_rev_unchanged = non_swarm_unchanged
                || (local_global_unchanged
                    && p.here.as_deref().map_or(true, |h| st.proj_sidebar_rev(h) == p.proj_sidebar_rev));
            let far_rev_unchanged = p.all_local || far_unchanged || merged_far_rev_sig(&p.ids, far) == p.far_rev_sig;
            let rev_unchanged = local_rev_unchanged && far_rev_unchanged;
            let proj_unchanged = rev_unchanged && p.live_swarm_indices.is_empty();
            // Even when a hot project's local `proj_sidebar_rev` bumped (e.g. a single thread turn update
            // in a 5,000-thread project), defer hydrating its threads if every mutation since `p.proj_sidebar_rev`
            // is in `State::proj_dirty_threads_since` and `p.last_activity` can be computed in O(|dirty|).
            let dirty_defer_max: Option<u64> = if lazy
                && !rev_unchanged
                && local_global_unchanged
                && far_rev_unchanged
                && (p.all_local || allow_paired_lazy)
            {
                p.here.as_deref().and_then(|pid| {
                    if st.proj_join_rev(pid) != p.proj_join_rev {
                        return None;
                    }
                    let dirty = st.proj_dirty_threads_since(pid, p.proj_sidebar_rev)?;
                    let top_safe = p.threads.first().is_none_or(|top| {
                        let top_id = p.thread_id_of(top);
                        !dirty.contains(&top_id)
                            || local_threads.get(top_id).is_some_and(|th| th.activity.max(th.created) >= top.activity)
                    });
                    if !top_safe {
                        return None;
                    }
                    let mut m = p.last_activity;
                    for tid in dirty {
                        if let Some(th) = local_threads.get(tid) {
                            let act = th.activity.max(th.created);
                            if act > m { m = act; }
                        }
                    }
                    Some(m)
                })
            } else {
                None
            };
            let can_defer = (lazy && rev_unchanged && (p.all_local || allow_paired_lazy)) || dirty_defer_max.is_some();
            let mut deferred_idx: Option<usize> = None;
            let mut max_th = 0u64;
            // Maintain sorted order incrementally when only a handful of active threads moved up
            // (avoiding O(N log N) re-sort of thousands of 120-byte `MergedThread`s on every view update).
            const MAX_INCR_MOVES: usize = 16;
            let mut incr_moves = 0usize;
            let mut need_full_sort = false;
            #[inline]
            fn fix_order(threads: &mut Vec<MergedThread<'_>>, incr_moves: &mut usize, need_full_sort: &mut bool) {
                if *need_full_sort || threads.len() < 2 { return; }
                let last = threads.len() - 1;
                let a = &threads[last];
                let prev = &threads[last - 1];
                if a.activity > prev.activity || (a.activity == prev.activity && a.id.as_ref() < prev.id.as_ref()) {
                    if *incr_moves < MAX_INCR_MOVES {
                        let act = a.activity;
                        let id = a.id.as_ref();
                        let pos = threads[..last].partition_point(|x| x.activity > act || (x.activity == act && x.id.as_ref() < id));
                        threads[pos..=last].rotate_right(1);
                        *incr_moves += 1;
                    } else {
                        *need_full_sort = true;
                    }
                }
            }
            let mut threads: Vec<MergedThread<'a>> = if can_defer {
                deferred_idx = Some(orig_idx);
                max_th = dirty_defer_max.unwrap_or(p.last_activity);
                for &lidx in &p.live_swarm_indices {
                    if let Some(ct) = p.threads.get(lidx as usize) {
                        let id = p.thread_id_of(ct);
                        if let Some(th) = local_threads.get(id) {
                            let act = th.activity.max(th.created);
                            if act > max_th { max_th = act; }
                        }
                    }
                }
                Vec::new()
            } else if proj_unchanged && p.all_local {
                // Fast path: no non-swarm thread in this project changed since `CachedMerged` was built,
                // so order, activity, pinned, archived, and `last_activity` are guaranteed unchanged.
                let mut threads = Vec::with_capacity(p.threads.len());
                for t in &p.threads {
                    let off = t.id_off as usize;
                    let id = &arena[off..(off + t.id_len as usize)];
                    let thread = local_threads.get(id);
                    let title = match thread {
                        Some(th) => Cow::Borrowed(th.title.as_str()),
                        None => Cow::Borrowed(""),
                    };
                    threads.push(MergedThread {
                        machine: Cow::Borrowed(""),
                        id: Cow::Borrowed(id),
                        title,
                        activity: t.activity,
                        pinned: t.pinned,
                        archived: t.archived,
                        src: Some(st),
                        thread,
                        status: Cow::Borrowed(""),
                    });
                }
                max_th = p.last_activity;
                threads
            } else if p.all_local {
                let mut threads = Vec::with_capacity(p.threads.len());
                let mut prev_act = u64::MAX;
                let mut prev_id = "";
                for t in &p.threads {
                    let off = t.id_off as usize;
                    let id = &arena[off..(off + t.id_len as usize)];
                    let thread = local_threads.get(id);
                    let (title, activity, pinned, archived) = match thread {
                        Some(th) => (Cow::Borrowed(th.title.as_str()), th.activity.max(th.created), th.pinned, th.archived),
                        None => (Cow::Borrowed(""), t.activity, t.pinned, t.archived),
                    };
                    if activity > max_th { max_th = activity; }
                    threads.push(MergedThread {
                        machine: Cow::Borrowed(""),
                        id: Cow::Borrowed(id),
                        title,
                        activity,
                        pinned,
                        archived,
                        src: Some(st),
                        thread,
                        status: Cow::Borrowed(""),
                    });
                    if !need_full_sort && !prev_id.is_empty() && (activity > prev_act || (activity == prev_act && id < prev_id)) {
                        if incr_moves < MAX_INCR_MOVES {
                            let last = threads.len() - 1;
                            let pos = threads[..last].partition_point(|x| x.activity > activity || (x.activity == activity && x.id.as_ref() < id));
                            threads[pos..=last].rotate_right(1);
                            incr_moves += 1;
                            let tail = &threads[last];
                            prev_act = tail.activity;
                            prev_id = match tail.id { Cow::Borrowed(s) => s, Cow::Owned(_) => "" };
                        } else {
                            need_full_sort = true;
                        }
                    } else {
                        prev_act = activity;
                        prev_id = id;
                    }
                }
                threads
            } else if proj_unchanged {
                // Fast path for unchanged paired/remote projects: order, activity, pinned, archived,
                // and `last_activity` are guaranteed unchanged, so skip `fix_order` / sorting.
                let mut threads = Vec::with_capacity(p.threads.len());
                for t in &p.threads {
                    let off = t.id_off as usize;
                    let id = &arena[off..(off + t.id_len as usize)];
                    let src = t.state_idx.and_then(&state_of);
                    let thread = src.and_then(|s| s.threads.get(id));
                    let title = match thread {
                        Some(th) => Cow::Borrowed(th.title.as_str()),
                        None => {
                            let start = off + id.len();
                            Cow::Borrowed(&arena[start..start + t.title_len as usize])
                        }
                    };
                    let machine = self.machines_table.get(t.machine_idx as usize).map_or("", String::as_str);
                    let status = self.status_table.get(t.status_idx as usize).map_or("", String::as_str);
                    threads.push(MergedThread {
                        machine: Cow::Borrowed(machine),
                        id: Cow::Borrowed(id),
                        title,
                        activity: t.activity,
                        pinned: t.pinned,
                        archived: t.archived,
                        src,
                        thread,
                        status: Cow::Borrowed(status),
                    });
                }
                max_th = p.last_activity;
                threads
            } else {
                let mut threads = Vec::with_capacity(p.threads.len());
                for t in &p.threads {
                    let off = t.id_off as usize;
                    let id = &arena[off..(off + t.id_len as usize)];
                    let src = t.state_idx.and_then(&state_of);
                    let thread = src.and_then(|s| s.threads.get(id));
                    let (title, activity, pinned, archived) = match thread {
                        Some(th) => (Cow::Borrowed(th.title.as_str()), th.activity.max(th.created), th.pinned, th.archived),
                        None => (
                            {
                                let start = off + id.len();
                                Cow::Borrowed(&arena[start..start + t.title_len as usize])
                            },
                            t.activity,
                            t.pinned,
                            t.archived,
                        ),
                    };
                    if activity > max_th { max_th = activity; }
                    let machine = self.machines_table.get(t.machine_idx as usize).map_or("", String::as_str);
                    let status = self.status_table.get(t.status_idx as usize).map_or("", String::as_str);
                    threads.push(MergedThread {
                        machine: Cow::Borrowed(machine),
                        id: Cow::Borrowed(id),
                        title,
                        activity,
                        pinned,
                        archived,
                        src,
                        thread,
                        status: Cow::Borrowed(status),
                    });
                    fix_order(&mut threads, &mut incr_moves, &mut need_full_sort);
                }
                threads
            };
            if need_full_sort {
                threads.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then(a.id.as_ref().cmp(b.id.as_ref())));
            }
            let last_activity = p.base_activity.max(max_th);
            if projects_sorted {
                if let Some(pk) = prev_proj_key {
                    if last_activity > prev_proj_act || (last_activity == prev_proj_act && p.key.as_str() < pk) {
                        projects_sorted = false;
                    }
                }
            }
            prev_proj_act = last_activity;
            prev_proj_key = Some(p.key.as_str());
            let settings_of = p.settings_of.as_ref().and_then(|(idx, id)| state_of(*idx).map(|s| (s, Cow::Borrowed(id.as_str()))));
            out.push((MergedProject {
                key: Cow::Borrowed(p.key.as_str()),
                was: Cow::Borrowed(p.was.as_str()),
                name: Cow::Borrowed(p.name.as_str()),
                origin: Cow::Borrowed(p.origin.as_str()),
                folder: Cow::Borrowed(p.folder.as_str()),
                here: p.here.as_deref().map(Cow::Borrowed),
                ids: Arc::clone(&p.ids),
                machines: Arc::clone(&p.machines),
                threads,
                last_activity,
                icon: p.icon,
                color: Cow::Borrowed(p.color.as_str()),
                css: p.css,
                settings_of,
            }, deferred_idx));
        }
        if !projects_sorted {
            out.sort_by(|a, b| b.0.last_activity.cmp(&a.0.last_activity).then(a.0.key.cmp(&b.0.key)));
        }
        let mut projects = Vec::with_capacity(out.len());
        let mut deferred = if lazy { Vec::with_capacity(out.len()) } else { Vec::new() };
        for (mp, di) in out {
            projects.push(mp);
            if lazy { deferred.push(di); }
        }
        (projects, deferred)
    }
}

/// The sidebar's join (present/screen.rs, data/1): which project id draws each merged row (its owner: this machine's copy, else the copy of the
/// first shown machine that has it, `far` order, then the lowest id: stable while activity moves) and every other live copy -> that owner.
/// `rows` is per owner: `key`, `name`, `origin`, `machineChips` (every machine with a copy, `machines`' chips) and `off` (the copies only the
/// registry knows: `{machine, id, folder}`, and their threads as `{machine, id, title, status, activity, pinned}`).
pub struct Join { pub far: HashMap<String, String>, pub rows: HashMap<String, Value> }
pub fn join_of(list: &[MergedProject], far_order: &[String]) -> Join {
    let (mut far, mut rows) = (HashMap::new(), HashMap::with_capacity(list.len()));
    let rank = |m: &str| far_order.iter().position(|n| n == m).unwrap_or(usize::MAX);
    let pair_obj = |m: &str, i: &str| -> Value {
        let mut o = serde_json::Map::with_capacity(2);
        o.insert("machine".into(), Value::String(m.to_string()));
        o.insert("id".into(), Value::String(i.to_string()));
        Value::Object(o)
    };
    for p in list {
        // Fast path: single local copy (common case on single-machine hubs)
        if p.ids.len() == 1 && p.ids[0].0.is_empty() {
            let id = &p.ids[0].1;
            let mut off = serde_json::Map::with_capacity(2);
            off.insert("copies".into(), Value::Array(Vec::new()));
            off.insert("threads".into(), Value::Array(Vec::new()));
            let mut row = serde_json::Map::with_capacity(7);
            row.insert("key".into(), Value::String(p.key.as_ref().into()));
            row.insert("name".into(), Value::String(p.name.as_ref().into()));
            row.insert("origin".into(), Value::String(p.origin.as_ref().into()));
            row.insert("machineChips".into(), Value::Array((*p.machines).clone()));
            let def = pair_obj("", id);
            row.insert("default".into(), def.clone());
            row.insert("ids".into(), Value::Array(vec![def]));
            row.insert("off".into(), Value::Object(off));
            rows.insert(id.clone(), Value::Object(row));
            continue;
        }
        let live: Vec<&(String, String)> = p.ids.iter().filter(|(m, _)| m.is_empty() || far_order.iter().any(|n| n == m)).collect();
        let Some(owner) = live.iter().min_by(|a, b| (!a.0.is_empty(), rank(&a.0), &a.1).cmp(&(!b.0.is_empty(), rank(&b.0), &b.1))).map(|x| x.1.clone()) else { continue };
        for (_, id) in &live { if *id != owner { far.insert(id.clone(), owner.clone()); } }
        let off_ids: Vec<Value> = if live.len() == p.ids.len() { vec![] } else { p.ids.iter().filter(|c| !live.contains(c)).map(|(m, i)| pair_obj(m, i)).collect() };
        let off_threads: Vec<Value> = if off_ids.is_empty() { vec![] } else { p.threads.iter().filter(|t| t.src.is_none()).map(|t| json!({"machine":t.machine,"id":t.id,"title":t.title,"status":t.status,"activity":t.activity,"pinned":t.pinned})).collect() };
        // where new work on it runs by default (D6): this machine's copy, else the most recently active live machine's (`ids` is in that order)
        let default = live.first().map(|(m, i)| pair_obj(m, i)).unwrap_or(Value::Null);
        let mut off = serde_json::Map::with_capacity(2);
        off.insert("copies".into(), Value::Array(off_ids));
        off.insert("threads".into(), Value::Array(off_threads));
        let mut row = serde_json::Map::with_capacity(7);
        row.insert("key".into(), Value::String(p.key.as_ref().into()));
        row.insert("name".into(), Value::String(p.name.as_ref().into()));
        row.insert("origin".into(), Value::String(p.origin.as_ref().into()));
        row.insert("machineChips".into(), Value::Array((*p.machines).clone()));
        row.insert("default".into(), default);
        row.insert("ids".into(), Value::Array(live.iter().map(|(m, i)| pair_obj(m, i)).collect()));
        row.insert("off".into(), Value::Object(off));
        rows.insert(owner, Value::Object(row));
    }
    Join { far, rows }
}
/// Only the registry's projects none of whose machines is live (every copy off): drawn as rows of their own.
pub fn all_off<'a, 'b>(list: &'b [MergedProject<'a>]) -> Vec<&'b MergedProject<'a>> { list.iter().filter(|p| p.settings_of.is_none() && !p.ids.is_empty()).collect() }

/// A merged row as JSON (data/1 `projects.list`'s merged fields, and what the sections draw): `key, name, origin, folder, here, ids, machines,
/// lastActivity, icon, color, css, threadCount`. Threads are not in it (they page separately).
pub fn row_json(p: &MergedProject) -> Value {
    row_json_with_count(p, p.threads.iter().filter(|t| !t.archived).count())
}
pub fn row_json_with_count(p: &MergedProject, thread_count: usize) -> Value {
    row_json_with_count_cap(p, thread_count, 12)
}
pub fn row_json_with_count_cap(p: &MergedProject, thread_count: usize, cap: usize) -> Value {
    let mut m = serde_json::Map::with_capacity(cap.max(12));
    m.insert("key".into(), Value::String(p.key.as_ref().into()));
    m.insert("name".into(), Value::String(p.name.as_ref().into()));
    m.insert("origin".into(), Value::String(p.origin.as_ref().into()));
    m.insert("folder".into(), Value::String(p.folder.as_ref().into()));
    m.insert("here".into(), match &p.here { Some(h) => Value::String(h.as_ref().into()), None => Value::Null });
    m.insert("ids".into(), Value::Array(p.ids.iter().map(|(mc, i)| {
        let mut im = serde_json::Map::with_capacity(2);
        im.insert("machine".into(), Value::String(mc.clone()));
        im.insert("id".into(), Value::String(i.clone()));
        Value::Object(im)
    }).collect()));
    m.insert("machines".into(), Value::Array((*p.machines).clone()));
    m.insert("lastActivity".into(), json!(p.last_activity));
    m.insert("icon".into(), Value::String(p.icon.into()));
    m.insert("color".into(), Value::String(p.color.as_ref().into()));
    m.insert("css".into(), Value::String(p.css.into()));
    m.insert("threadCount".into(), json!(thread_count));
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn st(evs: &[Value]) -> State { let mut s = State::new(); s.lean = true; for e in evs { s.apply(e); } s }
    fn pc(id: &str, title: &str, root: &str, at: u64) -> Value { json!({"$":"ProjectCreated","id":id,"title":title,"root":root,"at":at}) }
    fn tc(id: &str, p: &str, at: u64) -> Value { json!({"$":"ThreadCreated","id":id,"project":p,"title":format!("T {id}"),"at":at}) }

    #[test] fn one_row_per_key_across_this_machine_linked_machines_and_the_registry() {
        let here = st(&[pc("p1", "Local", "", 1), tc("t1", "p1", 10)]);
        // two linked machines with the same repository and none here: one row, not "Backplane on framework" and "Backplane on boat-hub"
        let fw = st(&[pc("L~p7", "Backplane", "/fw/bp", 2), tc("L~t7", "L~p7", 30), pc("L~p8", "Notes", "/fw/n", 2)]);
        let bh = st(&[pc("M~p3", "Backplane", "/bh/bp", 3), tc("M~t3", "M~p3", 20)]);
        let far = vec![("framework".to_string(), &fw), ("boat-hub".to_string(), &bh)];
        let origin = |id: &str| if id == "L~p7" || id == "M~p3" { "github.com/o/bp".to_string() } else { String::new() };
        let reg = vec![RegProject { key: "github.com/o/bp".into(), name: "Backplane".into(), origin: "github.com/o/bp".into(),
            machines: vec![RegMachine { machine: "desktop".into(), id: "p9".into(), folder: "/d/bp".into(), seen: 5 }, RegMachine { machine: "framework".into(), id: "p7".into(), folder: "/fw/bp".into(), seen: 5 }],
            threads: vec![RegThread { machine: "desktop".into(), id: "desktop~t9".into(), title: "off one".into(), status: "needs".into(), activity: 40, pinned: false }, RegThread { machine: "framework".into(), id: "framework~t7".into(), title: "dup".into(), status: "idle".into(), activity: 30, pinned: false }] }];
        let v = merged_projects(&here, &far, &|m| m == "boat-hub", &origin, "laptop", &reg);
        let keys: Vec<&str> = v.iter().map(|p| p.key.as_ref()).collect();
        assert_eq!(keys, ["github.com/o/bp", "laptop/p1", "framework/p8"], "newest first; no-origin projects stay per machine");
        let bp = &v[0];
        assert_eq!(bp.name, "Backplane"); assert_eq!(bp.here, None); assert_eq!(bp.folder, "/d/bp", "the newest copy's folder (desktop's, from the registry)");
        let states: Vec<(&str, &str, bool)> = bp.machines.iter().map(|m| (m["short"].as_str().unwrap(), m["state"].as_str().unwrap(), m["dim"].as_bool().unwrap())).collect();
        assert_eq!(states, [("desktop", "off", true), ("framework", "on", false), ("boat-hub", "away", true)]);
        assert_eq!(bp.machines[0]["note"], "desktop is off");
        let ts: Vec<(&str, &str, bool)> = bp.threads.iter().map(|t| (t.id.as_ref(), t.machine.as_ref(), t.src.is_some())).collect();
        assert_eq!(ts, [("desktop~t9", "desktop", false), ("L~t7", "framework", true), ("M~t3", "boat-hub", true)], "a live machine's registry rows are not doubled");
        assert_eq!(bp.threads[0].status, "needs");
        assert_eq!(v[1].here.as_deref(), Some("p1")); assert_eq!(v[1].machines[0]["here"], true);
        // the join: framework's copy draws the row (first shown machine), boat-hub's joins it, desktop's is off
        let j = join_of(&v, &["framework".to_string(), "boat-hub".to_string()]);
        assert_eq!(j.far.get("M~p3").map(String::as_str), Some("L~p7")); assert!(!j.far.contains_key("L~p7"));
        let r = &j.rows["L~p7"]; assert_eq!(r["key"], "github.com/o/bp"); assert_eq!(r["off"]["copies"], json!([{"machine":"desktop","id":"p9"}]));
        assert_eq!(r["off"]["threads"][0]["id"], "desktop~t9"); assert_eq!(r["machineChips"].as_array().unwrap().len(), 3);
        assert!(all_off(&v).is_empty());
        let only_off = merged_projects(&here, &[], &|_| false, &|_| String::new(), "laptop", &reg);
        assert_eq!(all_off(&only_off).len(), 1, "with every machine off, the registry's project is still a row");
    }

    /// #1168: one repository with three projects (its top and two boards' folders) on one machine is three rows; the same folder on another
    /// machine joins its row, a folder only there is its own; two clones of one folder on one machine stay apart (the older keeps the key).
    #[test] fn projects_in_folders_of_one_repository_are_rows_of_their_own_and_merge_only_with_the_same_folder_elsewhere() {
        let here = st(&[pc("p1", "repo", "/r", 1), pc("p2", "Board A", "/r/boards/a", 2), pc("p3", "Board B", "/r/boards/b", 3), pc("p4", "repo clone", "/r2", 4),
            tc("t1", "p1", 40), tc("t2", "p2", 10), tc("t3", "p3", 20), tc("t4", "p4", 5)]);
        let lo = |r: &str| if r.starts_with("/r") { "example.org/acme/repo".to_string() } else { String::new() };
        let lr = |r: &str| r.strip_prefix("/r2").or_else(|| r.strip_prefix("/r")).unwrap_or("").trim_start_matches('/').to_string();
        let v = merged_projects_in(&here, &[], &|_| false, &|_| String::new(), &|_| String::new(), "desk", &[], &lo, &lr);
        let mut keys: Vec<(&str, &str)> = v.iter().map(|p| (p.name.as_ref(), p.key.as_ref())).collect(); keys.sort();
        assert_eq!(keys, [("Board A", "example.org/acme/repo/boards/a"), ("Board B", "example.org/acme/repo/boards/b"), ("repo", "example.org/acme/repo"), ("repo clone", "desk/p4")]);
        for p in &v { assert_eq!(p.threads.len(), 1, "each its own threads: {}", p.name); assert_eq!(p.was, "example.org/acme/repo", "the 0.16.0 key: {}", p.name); }
        assert_eq!(local_keys(&here, "desk", &lo, &lr)["p2"], "example.org/acme/repo/boards/a", "what machine_list and the registry rows say");
        // the laptop has the repository too: its top and Board A join those rows, its board C is a row of its own; its second clone of boards/a stays apart
        let lap = st(&[pc("L~q1", "repo", "/home/x/repo", 1), pc("L~q2", "A", "/home/x/repo/boards/a", 2), pc("L~q3", "C", "/home/x/repo/boards/c", 3), pc("L~q4", "A again", "/home/x/other/boards/a", 4),
            tc("L~u2", "L~q2", 50)]);
        let far = vec![("laptop".to_string(), &lap)];
        let fo = |_: &str| "example.org/acme/repo".to_string();
        let fr = |id: &str| match id { "L~q2" | "L~q4" => "boards/a".to_string(), "L~q3" => "boards/c".to_string(), _ => String::new() };
        let v = merged_projects_in(&here, &far, &|_| false, &fo, &fr, "desk", &[], &lo, &lr);
        let row = |k: &str| v.iter().find(|p| p.key == k).unwrap_or_else(|| panic!("{k}: {v:?}"));
        assert_eq!(row("example.org/acme/repo").ids.as_slice(), [("".to_string(), "p1".to_string()), ("laptop".to_string(), "L~q1".to_string())]);
        let a = row("example.org/acme/repo/boards/a");
        assert_eq!(a.ids.as_slice(), [("".to_string(), "p2".to_string()), ("laptop".to_string(), "L~q2".to_string())]);
        assert_eq!((a.name.as_ref(), a.threads.len()), ("Board A", 2), "this machine names it; both machines' threads");
        assert_eq!(row("example.org/acme/repo/boards/c").ids.as_slice(), [("laptop".to_string(), "L~q3".to_string())]);
        assert_eq!(row("laptop/q4").ids.as_slice(), [("laptop".to_string(), "L~q4".to_string())], "one machine's clones never merge");
        assert_eq!(v.len(), 6);
        // a laptop of 0.16.0 says no folder: its copies key by the origin alone, so only its top's merge as before
        let v = merged_projects_in(&here, &far, &|_| false, &fo, &|_| String::new(), "desk", &[], &lo, &lr);
        assert!(v.iter().any(|p| p.key == "example.org/acme/repo" && p.ids.len() == 2));
        assert_eq!(ident("o/r", ""), "o/r"); assert_eq!(ident("o/r", "/b/a/"), "o/r/b/a"); assert_eq!(ident("", "b"), "");
        assert_eq!(rel_in_key("o/r", "o/r/b/a"), "b/a"); assert_eq!(rel_in_key("o/r", "o/r"), ""); assert_eq!(rel_in_key("o/r", "o/rx/b"), ""); assert_eq!(rel_in_key("", "desk/p1"), "");
    }

}
