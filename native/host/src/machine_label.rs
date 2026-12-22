//! What a machine is called where room is short: the sidebar's machine switcher, a row's badge, "on cloud-hub" after a project's name.
//!
//! A label is chosen for a machine among its fleet, never alone: `alex-cloud-hub` and `alex-cloud-hub-2` are `cloud-hub` and `cloud-hub-2`,
//! and no two machines of a fleet ever read the same. The same fleet always gives the same labels, whatever order it is listed in. Labels are
//! only drawn: what is stored or sent back (`side-machine`'s value, a project's key) is the machine's name.
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A name this short is shown as it is.
const SHORT: usize = 12;
/// The most a label takes unless only more of the name tells two machines apart.
const FIT: usize = 20;

/// Each machine's label, by its name. No two are equal, ignoring case.
pub fn labels<'a>(names: impl IntoIterator<Item = &'a str>) -> HashMap<String, String> {
    let names: BTreeSet<&str> = names.into_iter().filter(|n| !n.is_empty()).collect();
    let mut first_words: HashMap<String, usize> = HashMap::new();
    for n in &names { if let Some((w, _)) = split_first(host(n)) { *first_words.entry(w.to_lowercase()).or_default() += 1 } }
    let forms: Vec<(&str, Vec<String>)> = names.iter().map(|n| (*n, forms(n, &|w| first_words.get(&w.to_lowercase()).is_some_and(|c| *c > 1)))).collect();
    // everyone starts at their shortest form; machines that read the same each say more, until none do
    let mut at = vec![0usize; forms.len()];
    loop {
        let mut same: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, (_, f)) in forms.iter().enumerate() { same.entry(f[at[i]].to_lowercase()).or_default().push(i) }
        let mut moved = false;
        for i in same.into_values().filter(|g| g.len() > 1).flatten() { if at[i] + 1 < forms[i].1.len() { at[i] += 1; moved = true } }
        if !moved { break }
    }
    // (only full names that differ in case are left the same here: they are numbered)
    // a machine called "all" is numbered too: the switcher's own first row is "All machines"
    let mut taken: BTreeSet<String> = ["all", "all machines"].map(String::from).into();
    forms.iter().zip(at).map(|((name, f), i)| {
        let mut label = f[i].clone();
        let mut n = 2;
        while !taken.insert(label.to_lowercase()) { label = format!("{} ({n})", f[i]); n += 1 }
        (name.to_string(), label)
    }).collect()
}

/// A machine's label with no fleet to tell it from.
pub fn label(name: &str) -> String { forms(name, &|_| false).swap_remove(0) }

/// Whether `word` names this machine: its full name, its host name, or any label it can have.
pub fn answers_to(name: &str, word: &str) -> bool { !name.is_empty() && (name.eq_ignore_ascii_case(word) || forms(name, &|_| true).iter().any(|f| f.eq_ignore_ascii_case(word))) }

/// A machine's forms, shortest first and its full name last. `shared`: whether another machine's name starts with this word too.
fn forms(name: &str, shared: &dyn Fn(&str) -> bool) -> Vec<String> {
    let host = host(name);
    let mut out = vec![];
    if host.chars().count() > SHORT {
        let own = split_first(host).filter(|(w, rest)| shared(w) && tells(rest)).map(|(_, rest)| rest);
        // a host name's model reads as the other host names do ("mac-mini"); the name a person sees in macOS stays as written ("MacBook Pro")
        let model = apple_model(host).map(|m| if m.contains(' ') { m.to_string() } else { m.to_lowercase() });
        let short: Vec<String> = [model, own.map(str::to_string), Some(host.to_string())].into_iter().flatten().collect();
        out.extend(short.iter().map(|s| fit(s)));
        out.extend(short);
    } else { out.push(host.to_string()) }
    out.push(name.to_string());
    let mut seen = BTreeSet::new();
    out.retain(|f| seen.insert(f.clone()));
    out
}

/// The host in a machine's name (`desk.tail.ts.net` is `desk`); an address is all of it.
fn host(name: &str) -> &str {
    let name = name.trim();
    let first = name.split('.').next().unwrap_or("").trim();
    if first.is_empty() || first.chars().all(|c| c.is_ascii_digit()) || name.contains([':', '/']) { name } else { first }
}
fn is_gap(c: char) -> bool { matches!(c, '-' | '_' | ' ') }
fn split_first(host: &str) -> Option<(&str, &str)> { host.split_once(is_gap).filter(|(a, b)| !a.is_empty() && !b.is_empty()) }
/// Whether what is left after a shared first word still names a machine: `win01` does, `2` or `a1` does not.
fn tells(rest: &str) -> bool { rest.starts_with(char::is_alphabetic) && rest.chars().filter(|c| c.is_alphabetic()).count() >= 3 }

/// The model in the name macOS gives a Mac (`Sams-MacBook-Pro-2`, "Sam's Mac mini"): the part after its owner.
fn apple_model(host: &str) -> Option<&str> {
    let (mut from, mut prev) = (0, "");
    for w in host.split(is_gap) {
        if from > 0 && prev.ends_with(['s', 'S']) && ["mac", "macbook", "imac"].iter().any(|m| w.eq_ignore_ascii_case(m)) {
            let model = &host[from..];
            let known = |w: &str| w.trim_matches(['(', ')']).chars().all(|c| c.is_ascii_digit()) || ["mini", "studio", "pro", "air"].iter().any(|m| w.eq_ignore_ascii_case(m));
            return model.split(is_gap).skip(1).all(known).then_some(model)
        }
        from += w.len() + 1;
        prev = w;
    }
    None
}

/// `s` in the room a label has: its middle goes, since names of one fleet differ at their ends.
fn fit(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= FIT { return s.to_string() }
    let (head, tail) = ((FIT - 1) / 2, FIT / 2);
    format!("{}\u{2026}{}", c[..head].iter().collect::<String>(), c[c.len() - tail..].iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn of(names: &[&str]) -> Vec<String> { let m = labels(names.iter().copied()); names.iter().map(|n| m[*n].clone()).collect() }
    #[test] fn a_real_fleet_reads_apart_and_plain() {
        assert_eq!(of(&["desktop", "alex-cloud-hub", "alex-cloud-hub-2", "bot-home", "acmeworks-win01", "acmeworks-mac01s-Mac-mini.local"]),
            ["desktop", "cloud-hub", "cloud-hub-2", "bot-home", "win01", "mac-mini"]);
    }
    #[test] fn a_name_alone_is_never_an_initial() {
        assert_eq!(label("alex-cloud-hub"), "alex-cloud-hub", "no other machine starts with alex: the word may be what names it");
        assert_eq!(label("framework-1.tail.ts.net"), "framework-1"); assert_eq!(label("Sam\u{2019}s MacBook Pro"), "MacBook Pro");
        assert_eq!(label("a-very-long-machine-name-2"), "a-very-lo\u{2026}ine-name-2", "the end stays: it is what differs");
    }
    #[test] fn machines_that_would_read_the_same_say_more() {
        assert_eq!(of(&["desk.a.net", "desk.b.net"]), ["desk.a.net", "desk.b.net"]);
        assert_eq!(of(&["cloud-hub", "alex-cloud-hub", "alex-cloud-hub-2"]), ["cloud-hub", "alex-cloud-hub", "cloud-hub-2"]);
        assert_eq!(of(&["sams-MacBook-Pro", "alexs-MacBook-Pro"]), ["sams-MacBook-Pro", "alexs-MacBook-Pro"]);
        assert_eq!(of(&["acmeworks-mac01s-Mac-mini", "acmeworks-mac02s-Mac-mini"]), ["mac01s-Mac-mini", "mac02s-Mac-mini"]);
        assert_eq!(of(&["10.0.0.5", "10.0.0.6"]), ["10.0.0.5", "10.0.0.6"]);
        assert_eq!(of(&["Desk", "desk"]), ["Desk", "desk (2)"]);
        assert_eq!(of(&["production-1", "production-222"]), ["production-1", "production-222"], "a number alone names nothing");
    }
    #[test] fn no_fleet_has_two_machines_with_one_label_in_any_order() {
        // every pair of parts: far more shared starts, ends and middles than a real fleet has
        let parts = ["", "alex", "acme", "alexs", "Mac", "mini", "cloud", "hub", "2", "02", "a-very-long-middle-part", "MACBOOK", "Pro"];
        let mut names = vec![];
        for a in parts { for b in parts { for c in ["", ".local", ".tail.ts.net"] { let n = [a, b, "hub"].iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("-"); names.push(format!("{n}{c}")); names.push(format!("{a}-{b}{c}")) } } }
        for size in [2, 3, 7, names.len()] { for fleet in names.chunks(size) {
            let there = labels(fleet.iter().map(String::as_str));
            let unique: BTreeSet<String> = there.values().map(|l| l.to_lowercase()).collect();
            assert_eq!(unique.len(), there.len(), "{there:?}");
            assert!(there.values().all(|l| l.trim().chars().count() > 0));
            assert_eq!(there, labels(fleet.iter().rev().map(String::as_str)), "the order they are listed in changes nothing");
        } }
    }
    #[test] fn a_machine_called_all_is_not_the_switchers_all() {
        assert_eq!(of(&["all", "desktop"]), ["all (2)", "desktop"]); assert_eq!(of(&["All machines", "desktop"]), ["All machines (2)", "desktop"]);
    }
    #[test] fn a_machine_answers_to_its_names_and_labels() {
        for w in ["alex-cloud-hub.tail.ts.net", "alex-cloud-hub", "Cloud-Hub"] { assert!(answers_to("alex-cloud-hub.tail.ts.net", w), "{w}") }
        assert!(!answers_to("alex-cloud-hub", "cloud-hub-2")); assert!(!answers_to("", ""));
    }
}
