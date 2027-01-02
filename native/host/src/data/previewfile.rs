//! The row previews kept across a start, in `<home>/ckpt/previews.json`: without them the first list after every start reads each listed thread's newest
//! messages from the log again. A preview is used only at the tip it was read at (`Model::tip`: how many entries the thread has and the newest one's log
//! line) and only with the log it was read from: the file carries the log's fingerprint at the last line it covers, so a log cut at its end, also one
//! that has grown past there since, does not match. A file of another build's text rules, a damaged one or one of another log is taken away and the log
//! read as before. It holds nothing the log does not, but a deleted or masked text does not wait in it for 5,000 more lines: the next round writes it anew.
use super::*;
use crate::ckpt;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

type Tip = (usize, u32, usize, u32);
#[derive(Serialize, Deserialize)]
struct Saved { lines: usize, /** quarantined lines of the log: one more, and a preview may be of a line that is not shown any more */ held: usize, rows: Vec<(String, Tip, String)> }

/// What this hub knows of its file.
#[derive(Default)]
pub(crate) struct Kept { loaded: bool, file: bool, /** the log's length at the last save */ at: Option<usize>, /** searched for deletions up to here */ seen: usize, /** the secrets the file was checked against */ mask: Option<u64> }

fn path(store: &Store) -> PathBuf { ckpt::dir(store.path()).join("previews.json") }

/// The file's previews into the table, once for a hub: at the first list that needs one, or at the first round.
pub(super) fn load(hub: &Hub) { load_once(hub, &mut hub.previews_kept.lock().unwrap()) }
fn load_once(hub: &Hub, k: &mut Kept) {
    if std::mem::replace(&mut k.loaded, true) { return }
    let (p, store) = (path(&hub.store), &hub.store);
    if !p.exists() { return }
    let Some(s) = ckpt::load_json::<Saved>(&p, store, ckpt::stamps::PREVIEWS, |s| s.lines).filter(|s| s.held == store.quarantine_count()) else { let _ = std::fs::remove_file(&p); return };
    (k.file, k.at, k.seen) = (true, Some(s.lines), s.lines);
    let mut c = PREVIEWS.lock().unwrap();
    for (id, tip, text) in s.rows { c.entry((store.path().to_path_buf(), id)).or_insert_with(|| previews::Kept::of(tip, text)); }
}

/// Writes the file in the round that saves the others: when the log has grown by as much as it takes for those, or when it may hold a text that has been
/// deleted, or masked, since. True when it wrote.
pub(crate) fn save_if_due(hub: &Hub) -> bool {
    let mut k = hub.previews_kept.lock().unwrap();
    load_once(hub, &mut k);
    let store = &hub.store;
    let mut rows: Vec<(String, Tip, String)> = PREVIEWS.lock().unwrap().iter().filter(|((p, _), _)| p == store.path()).map(|((_, id), k)| { let (tip, text) = k.row(); (id.clone(), tip, text.to_string()) }).collect();
    if rows.is_empty() { return false } // no list was asked for yet, and no file to look after
    let secrets = crate::settings::mask::snapshot();
    let mask = ckpt::fnv_parts(&secrets.iter().flat_map(|v| [v.as_bytes(), &[0xff]]).collect::<Vec<_>>());
    let hides = |text: &str| !crate::settings::mask::clean_with(&secrets, text);
    let n = store.len();
    let due = k.at.is_none_or(|at| n >= at + 5_000)
        || k.file && k.mask != Some(mask) && rows.iter().any(|r| hides(&r.2))
        || k.file && deleted(store, k.seen, n);
    k.mask = Some(mask);
    if !due { k.seen = n; return false }
    // An empty preview can also be a line that could not be read just now: it is asked for again after the next start.
    rows.retain(|r| !r.2.is_empty() && !hides(&r.2));
    let lines = {
        let m = prof_lock!("model.read", hub.model.blocking_read());
        rows.retain(|(id, tip, _)| m.threads.get(id).is_some_and(|t| !t.deleted) && m.tip(id) == *tip);
        m.lines as usize // every tip is at or before this line
    };
    rows.sort_unstable();
    (k.at, k.seen) = (Some(lines), lines);
    ckpt::save_json_private(&path(store), store, lines, ckpt::stamps::PREVIEWS, &Saved { lines, held: store.quarantine_count(), rows });
    k.file = path(store).exists();
    true
}
/// Whether a message or a thread was deleted in these lines. A log that cannot be read counts as yes.
fn deleted(store: &Store, from: usize, to: usize) -> bool {
    let mut hit = false;
    store.replay(from, to, |_, lines| hit |= lines.iter().any(|l| l.contains("\"MessageDeleted\"") || l.contains("\"ThreadDeleted\""))).is_err() || hit
}

/// Every thread's preview of a log, for the fold's golden result.
#[cfg(test)]
pub(crate) fn all(store: &Store) -> Vec<(String, Tip, String)> {
    let m = crate::model::Model::build(store).unwrap();
    let mut wants: Vec<_> = m.threads.iter().filter(|(_, t)| !t.deleted).map(|(id, t)| (id.clone(), m.tip(id), previews::Want::new(id, m.tip(id), m.preview_snap(id), t))).collect();
    wants.sort_by(|a, b| a.0.cmp(&b.0));
    let (tips, wants): (Vec<_>, Vec<_>) = wants.into_iter().map(|(id, tip, w)| ((id, tip), w)).unzip();
    tips.into_iter().zip(previews::read(store, wants)).map(|((id, tip), (of, text))| { assert_eq!(id, of); (id, tip, text) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{Cfg, TestHub};
    use crate::plat::fs::PermissionsExt;
    use crate::presenter::Canned;

    async fn up(dir: crate::plat::tmp::TempDir) -> TestHub {
        let cfg = Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        TestHub::new(Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap(), dir)
    }
    /// The next start: the log and the saved previews in another home, so nothing of this process's table is found.
    async fn again(h: &TestHub, name: &str, change: impl FnOnce(&std::path::Path)) -> TestHub {
        let d = crate::plat::tmp::dir(&format!("previewfile-{name}")); std::fs::create_dir_all(d.join("ckpt")).unwrap();
        std::fs::copy(h.store.path(), d.join("events.jsonl")).unwrap();
        if path(&h.store).exists() { std::fs::copy(path(&h.store), d.join("ckpt/previews.json")).unwrap(); }
        change(&d); up(d).await
    }
    async fn save(h: &TestHub) -> bool { let h = h.hub.clone(); tokio::task::spawn_blocking(move || save_if_due(&h)).await.unwrap() }
    fn file(h: &TestHub) -> String { std::fs::read_to_string(path(&h.store)).unwrap_or_default() }
    /// The previews a list shows, and whether the log was read for them.
    async fn shown(h: &TestHub) -> (Vec<String>, bool) {
        let ids = ["t1", "t2", "t3"]; h.store.reset_get_many_calls();
        let mut snaps = { let g = h.hub.model().await; ThreadSnap::capture_many(h.store.path(), &g, ids) };
        previews::fill(&h.hub, &mut snaps).await;
        (ids.iter().map(|i| snaps.get(*i).map_or("(gone)".into(), |s| s.preview.clone().unwrap())).collect(), h.store.get_many_calls() > 0)
    }
    fn said(th: &str, id: &str, text: &str) -> Value { json!({"$":"MessagePosted","thread":th,"msg":id,"role":"assistant","text":text,"at":1700000099}) }
    async fn home(name: &str) -> TestHub {
        let d = crate::plat::tmp::dir(&format!("previewfile-{name}")); let mut log = json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}).to_string() + "\n";
        for t in ["t1", "t2", "t3"] {
            log += &(json!({"$":"ThreadCreated","id":t,"project":"p1","title":t,"at":2}).to_string() + "\n");
            for (n, w) in ["first", "last"].iter().enumerate() { log += &(said(t, &format!("{t}-{n}"), &format!("{w} words of {t}")).to_string() + "\n"); }
        }
        std::fs::write(d.join("events.jsonl"), log).unwrap(); up(d).await
    }
    const ALL: [&str; 3] = ["last words of t1", "last words of t2", "last words of t3"];

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_start_shows_the_saved_previews_and_reads_no_log() {
        let h = home("start").await; assert!(!save(&h).await, "nothing was listed yet: nothing to save");
        assert_eq!(shown(&h).await, (ALL.map(String::from).to_vec(), true));
        assert!(save(&h).await); assert!(!save(&h).await, "not at each round");
        assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(path(&h.store)).unwrap().permissions().mode() & 0o777, 0o600), 0o600);
        let b = again(&h, "start2", |_| ()).await;
        assert_eq!(shown(&b).await, (ALL.map(String::from).to_vec(), false), "the log was read again");
        // a new message, and a thread moved to another project: the first is read, the others stay
        b.hub.commit_many(&[said("t2", "n", "newer"), json!({"$":"ProjectCreated","id":"p2","title":"Q","root":"/q","at":3}), json!({"$":"ThreadProjectSet","id":"t3","project":"p2","at":4})]).await.unwrap();
        let c = again(&b, "start3", |_| ()).await;
        assert_eq!(shown(&c).await.0, ["last words of t1", "newer", "last words of t3"]);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_log_cut_at_its_end_is_not_shown_the_old_previews() {
        let h = home("cut").await; shown(&h).await; assert!(save(&h).await);
        let log = std::fs::read_to_string(h.store.path()).unwrap(); let last = log.find("\"t3-1\"").unwrap(); let short = &log[..log[..last].rfind('\n').unwrap() + 1]; // the hub's own lines at its start come after it
        let cut = again(&h, "cut2", |d| std::fs::write(d.join("events.jsonl"), short).unwrap()).await;
        assert_eq!(shown(&cut).await.0[2], "first words of t3");
        // grown again past where it was cut: the same count of entries and the same line number, other words
        let mut other = format!("{short}{}\n{}\n", said("t3", "x", "said after the cut"), said("t1", "y", "one more"));
        while other.lines().count() <= log.lines().count() { other += &(json!({"$":"SettingSet","key":"k","value":"v","at":5}).to_string() + "\n"); }
        let grown = again(&h, "cut3", |d| std::fs::write(d.join("events.jsonl"), other).unwrap()).await;
        assert_eq!(shown(&grown).await.0, ["one more", "last words of t2", "said after the cut"]);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_damaged_file_and_another_builds_are_ignored() {
        let h = home("bad").await; shown(&h).await; assert!(save(&h).await); let good = file(&h);
        let stamp = format!("\"stamp\":{}", ckpt::stamps::PREVIEWS); assert!(good.contains(&stamp));
        let other = { let body = good.split_once(',').unwrap().1.replace(&stamp, "\"stamp\":7").replace("last words", "wrong"); let p = h._tmp.join("other.json"); ckpt::write_summed(&p, format!("{{{body}").as_bytes()).unwrap(); std::fs::read_to_string(p).unwrap() };
        for (n, bad) in [("a", good.replace("last words", "lost words")), ("b", good[..good.len() / 2].into()), ("c", String::new()), ("d", "{}".into()), ("e", other)] {
            let b = again(&h, &format!("bad-{n}"), |d| std::fs::write(d.join("ckpt/previews.json"), &bad).unwrap()).await;
            assert_eq!(shown(&b).await, (ALL.map(String::from).to_vec(), true), "{n}");
            assert!(save(&b).await, "{n}: a good one takes its place"); assert!(file(&b).contains("last words of t1"));
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_deleted_text_leaves_the_file_at_the_next_round() {
        let h = home("gone").await; shown(&h).await; assert!(save(&h).await); assert!(file(&h).contains("last words of t1") && file(&h).contains("last words of t2"));
        h.hub.commit_many(&[json!({"$":"MessageDeleted","thread":"t1","msg":"t1-1","at":9}), json!({"$":"ThreadDeleted","id":"t2","at":9})]).await.unwrap();
        // the hub ends before its next round: the one after the start does it, with no list asked for
        let b = again(&h, "gone2", |_| ()).await;
        for x in [&h, &b] { assert!(save(x).await); assert!(!file(x).contains("last words of t1") && !file(x).contains("last words of t2"), "{}", file(x)); assert!(file(x).contains("last words of t3")); }
        assert_eq!(shown(&again(&h, "gone3", |_| ()).await).await.0, ["first words of t1", "(gone)", "last words of t3"]);
    }
    /// A preview carried on over new entries is saved with the tip it is right at, and a deleted or masked text leaves it as it leaves one just read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_preview_carried_on_is_saved_at_its_new_tip() {
        const KEY: &str = "PREVIEWFILE-FIXTURE-78"; let _set = crate::settings::vault::TEST_LOCK.lock().unwrap();
        let act = |t: &str, n: usize| json!({"$":"ActivityLogged","thread":t,"act":format!("{t}-a{n}"),"tone":"tool","kind":"Bash","summary":"ls","at":8});
        let h = home("carry").await; h.hub.commit(&said("t3", "k", &format!("use {KEY} there"))).await.unwrap(); shown(&h).await;
        for n in 0..3 { for t in ["t1", "t2", "t3"] { h.hub.commit(&act(t, n)).await.unwrap(); } shown(&h).await; }
        assert!(save(&h).await);
        let want = ["last words of t1".to_string(), "last words of t2".into(), format!("use {KEY} there")];
        let b = again(&h, "carry2", |_| ()).await;
        assert_eq!(shown(&b).await, (want.to_vec(), false), "right at the tips in the file");
        for x in [&h, &b] { // in the hub that carried them on, and after a start from its file with entries since
            x.hub.commit_many(&[act("t1", 9), act("t2", 9), act("t3", 9)]).await.unwrap(); assert_eq!(shown(x).await.0, want);
            x.hub.commit(&json!({"$":"MessageDeleted","thread":"t1","msg":"t1-1","at":9})).await.unwrap();
            x.hub.commit(&act("t1", 10)).await.unwrap();
            crate::settings::mask::retire_now(KEY);
            let wrote = save(x).await; let text = file(x); crate::settings::mask::forget_retired();
            assert!(wrote); assert!(!text.contains("last words of t1") && !text.contains(KEY), "{text}"); assert!(text.contains("last words of t2"));
            assert_eq!(shown(x).await.0[0], "first words of t1");
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_text_the_mask_covers_is_not_in_the_file() {
        const KEY: &str = "PREVIEWFILE-FIXTURE-77"; let _set = crate::settings::vault::TEST_LOCK.lock().unwrap();
        let h = home("mask").await; h.hub.commit(&said("t1", "k", &format!("use {KEY} there"))).await.unwrap();
        let before = shown(&h).await.0; assert!(save(&h).await); assert!(file(&h).contains(KEY), "no secret yet, an ordinary word");
        crate::settings::mask::retire_now(KEY);
        let wrote = save(&h).await; let text = file(&h); let b = again(&h, "mask2", |_| ()).await; let after = shown(&b).await.0;
        crate::settings::mask::forget_retired();
        assert!(wrote); assert!(!text.contains(KEY)); assert!(text.contains("last words of t2")); assert_eq!(after, before, "the list is as it was");
    }
}
