//! The 0.14 import on the fixture home (test/fixtures/v014-home, made by test/fixtures/make-v014-home.py), copied to a temp folder first.
use super::*;
use crate::{api::Observer, hub::Cfg, presenter::Canned};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

fn fixture() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/fixtures/v014-home") }
fn tmp(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("import014-{tag}")) }
/// The fixture copied to `<dir>/old`, with the bot's agent history filed under its folder there (the path depends on where the copy is).
fn old_home(dir: &Path) -> PathBuf {
    let old = dir.join("old"); files::copy_tree(&fixture(), &old, &[]).unwrap();
    let proj = old.join("providers/accounts-v1/5e70d94b-6252-4f29-8eed-d3bd8c4b961a/02b33ae0-d452-432d-8838-bc364d86404d/projects");
    let key = crate::bots::relocate::munge(&old.join("bots/b1790292962-8017").to_string_lossy());
    std::fs::create_dir_all(proj.join(&key)).unwrap(); std::fs::write(proj.join(&key).join("s-bot.jsonl"), "{\"bot\":true}\n").unwrap();
    old
}
/// Every file under a folder: path, size, content hash, modified time. Equal before and after means nothing in it was touched.
fn snapshot(d: &Path) -> Vec<(String, u64, String, std::time::SystemTime)> {
    use sha2::{Digest, Sha256};
    let mut v = vec![]; let mut stack = vec![d.to_path_buf()];
    while let Some(p) = stack.pop() { for e in std::fs::read_dir(&p).unwrap().flatten() { let m = e.metadata().unwrap(); if m.is_dir() { stack.push(e.path()) } else {
        v.push((e.path().strip_prefix(d).unwrap().to_string_lossy().into_owned(), m.len(), hex::encode(Sha256::digest(std::fs::read(e.path()).unwrap())), m.modified().unwrap())) } } }
    v.sort(); v
}
/// Sees every batch the ordinary way in: none of the import's lines may reach it.
struct Probe(AtomicUsize);
impl Observer for Probe { fn committed(&self, _h: &Arc<Hub>, events: &[Value], _f: u32) { self.0.fetch_add(events.iter().filter(|e| e["$"] != "SettingSet" && e["$"] != "PushOrdered").count(), SeqCst); } }

/// The import's state is process-wide (`NOW`, the guard's folding count): one rig at a time, or another test's import is read as this one's (and its end as this one's).
static ONE: std::sync::OnceLock<Arc<tokio::sync::Mutex<()>>> = std::sync::OnceLock::new();
struct Rig { hub: Arc<Hub>, imp: Arc<Importer>, old: PathBuf, home: PathBuf, probe: Arc<Probe>, _reg: Arc<crate::net::pairing::Registry>, _dir: crate::plat::tmp::TempDir, _one: tokio::sync::OwnedMutexGuard<()> }
async fn rig(tag: &str) -> Rig { let dir = tmp(tag); let old = old_home(&dir); rig_on(dir, old).await }
async fn rig_on(dir: crate::plat::tmp::TempDir, old: PathBuf) -> Rig {
    let _one = ONE.get_or_init(Default::default).clone().lock_owned().await;
    let home = dir.join("new"); std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("token"), "0123456789abcdef0123456789abcdef\n").unwrap();
    let cfg = Cfg { home: home.clone(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let _p = crate::statehost::start(hub.clone());
    let (reg, _routes) = crate::net::start::open(&home, "127.0.0.1", 3799).unwrap();
    crate::settings::accounts_hub::start_cli(&hub, None, crate::agents::proc::Cli::standin(&dir.join("agents")));
    let probe = Arc::new(Probe(AtomicUsize::new(0))); hub.register_observer(probe.clone());
    let imp = start_from(&hub, Some(old.clone()));
    Rig { hub, imp, old, home, probe, _reg: reg, _dir: dir, _one }
}
fn log(h: &Hub) -> Vec<String> { h.store.range(0, h.store.len()).unwrap() }
fn has(h: &Hub, pat: &str) -> usize { log(h).iter().filter(|l| l.contains(pat)).count() }

#[tokio::test] async fn a_0_14_home_comes_across_once_and_is_left_as_it_was() {
    let r = rig("full").await; let before = snapshot(&r.old);
    let n0 = r.hub.store.len();
    let scan = r.imp.scan(&r.hub, false).await;
    assert_eq!(scan["state"], "ready", "{scan}");
    let c = &scan["counts"];
    assert_eq!((c["projects"].as_u64(), c["threads"].as_u64(), c["bots"].as_u64(), c["rooms"].as_u64(), c["routines"].as_u64(), c["devices"].as_u64(), c["pushes"].as_u64()), (Some(1), Some(3), Some(1), Some(1), Some(1), Some(1), Some(1)), "{c}");
    assert_eq!((c["runs"].as_u64(), c["deleted"].as_u64(), c["removed"].as_u64()), (Some(1), Some(2), Some(1)), "{c}");
    // counting writes nothing: what the hub's own start may write meanwhile is a setting of its own, never a line of the 0.14 log (CI run 42452044244)
    let meanwhile: Vec<String> = r.hub.store.range(n0, r.hub.store.len()).unwrap();
    assert!(meanwhile.iter().all(|l| l.starts_with("{\"$\":\"SettingSet\"") && !l.contains("ui.theme") && !l.contains(DONE)), "counting wrote {meanwhile:?}");

    let res = r.imp.run(&r.hub, false).await;
    assert_eq!(res["state"], "done", "{res}");
    let h = &r.hub;
    // the person's threads, with their history; not the mail run, the deleted thread or the one in a removed project
    { let m = h.model().await;
      for t in ["t1790175755-10", "t1790175900-20", "t1790292962-8017"] { assert!(m.threads.contains_key(t), "{t}"); assert_ne!(m.threads[t].turn, "running", "{t} imported as running") }
      for t in ["run1792383741-196955", "t1790175910-24", "t1790175930-26"] { assert!(!m.threads.contains_key(t), "{t}") }
      assert!(m.projects.contains_key("p1790175753-8") && !m.projects.contains_key("p1790175760-9")); }
    assert_eq!(has(h, "\"msg\":\"m1790175780-13\""), 1); assert_eq!(has(h, "\\ufffd"), 1, "the lone surrogate is cleaned as the store reads it");
    for gone in ["\"TurnChanged\"", "\"AskOpened\"", "\"TurnQueued\"", "\"WakeSet\"", "\"LockChanged\"", "\"UsageSet\"", "\"TurnUsage\"", "\"MailPosted\"", "\"RunSet\"", "\"PeerSet\"", "\"BotWoke\"", "\"RoutineFired\"", "\"DeployBuilt\"", "\"CtxNoted\"", "\"HookSet\"", "\"torn", "m0123456789abcdef", "liveness.", "told.", "allowance.codex\",\"value\":\"{}"] {
        assert_eq!(has(h, gone), 0, "{gone} came across") }
    assert_eq!(has(h, "\"RoutineSet\""), 1); assert_eq!(has(h, "\"on\":false"), 1, "the routine arrives off"); assert_eq!(has(h, "\"on\":true"), 0);
    assert_eq!(has(h, "\"state\":\"interrupted\""), 1, "the task left running is interrupted");
    assert_eq!(has(h, "\"key\":\"ui.theme\",\"value\":\"dark\""), 1); assert_eq!(has(h, "\"key\":\"agent.provider\",\"value\":\"claude\""), 1); assert_eq!(has(h, "summary.at.t1790175755-10"), 1); assert_eq!(has(h, "summary.at.run"), 0);
    assert_eq!(has(h, "\"UberSet\""), 1); assert_eq!(has(h, &format!("\"token\":\"{}\"", "a".repeat(64))), 1); assert_eq!(has(h, &"b".repeat(64)), 0, "a dropped push token stays");
    assert_eq!(r.probe.0.load(SeqCst), 0, "no observer saw an imported line (no push, no feed, no alert)");
    // files: copied, never the logins without keys
    assert!(r.home.join("attachments/desktop_3787_t1790175755-10/datasheet.txt").is_file() && r.home.join("message-images/00a0.json").is_file());
    assert!(r.home.join("bots/b1790292962-8017/notes.md").is_file());
    let store = r.home.join("providers/accounts-v1/5e70d94b-6252-4f29-8eed-d3bd8c4b961a/02b33ae0-d452-432d-8838-bc364d86404d");
    assert!(store.join("projects/-home-a-Documents-Nordic/47119e0e-5017-4813-8353-70a01f309d22.jsonl").is_file() && !store.join(".credentials.json").exists());
    assert!(store.join("projects").join(crate::bots::relocate::munge(&r.home.join("bots/b1790292962-8017").to_string_lossy())).join("s-bot.jsonl").is_file(), "the bot's agent history follows its folder");
    assert!(!r.home.join("secrets/openai.key").exists() && !r.home.join("mail").exists() && !r.home.join("browser-profile").exists());
    let acc = crate::settings::accounts_hub::live(&r.home).unwrap(); assert_eq!(acc.ids(), vec!["5e70d94b-6252-4f29-8eed-d3bd8c4b961a".to_string()]);
    assert_eq!(res["signin"], json!(["Work"])); assert_eq!(res["counts"]["devices"], 1, "one paired device joined");
    let reg = crate::net::start::registry(&r.home).unwrap(); assert_eq!(reg.device_keys(), vec![("1".repeat(32), "2".repeat(64))], "the live device, not the revoked one");
    let notes: Vec<&str> = res["notes"].as_array().unwrap().iter().filter_map(|n| n["k"].as_str()).collect();
    for k in ["runs", "routines-off", "machines", "keys-stay", "google", "fresh", "sign-in"] { assert!(notes.contains(&k), "{k} in {notes:?}") }
    assert_eq!(h.setting(DONE).await.map(|v| v.contains("\"state\":\"done\"")), Some(true));

    // a second import adds nothing
    let n1 = h.store.len();
    let again = r.imp.run(&r.hub, false).await;
    assert_eq!(again["counts"]["lines"], 0, "{again}"); assert!(again["counts"]["already"].as_u64().unwrap() > 0);
    // only the result (a policy refolding may add a setting of its own at any time: never an imported line)
    let new: Vec<String> = h.store.range(n1, h.store.len()).unwrap();
    assert!(new.iter().all(|l| l.starts_with("{\"$\":\"SettingSet\"") && !l.contains("ui.theme")), "{new:?}"); assert_eq!(new.iter().filter(|l| l.contains(DONE)).count(), 1, "{new:?}");
    assert_eq!(reg.device_keys().len(), 1); assert_eq!(acc.ids().len(), 1);
    assert_eq!(snapshot(&r.old), before, "the 0.14 home is unchanged");
}

#[tokio::test] async fn keys_and_sign_ins_come_only_when_asked() {
    let r = rig("keys").await; let before = snapshot(&r.old);
    let res = r.imp.run(&r.hub, true).await; assert_eq!(res["state"], "done", "{res}");
    let store = r.home.join("providers/accounts-v1/5e70d94b-6252-4f29-8eed-d3bd8c4b961a/02b33ae0-d452-432d-8838-bc364d86404d");
    assert!(store.join(".credentials.json").is_file(), "the login comes with keys");
    assert_eq!(std::fs::read_to_string(r.home.join("secrets/openai.key")).unwrap(), "sk-fixture-not-real\n");
    assert!(r.home.join("secrets/hooks/h1790305792-9226").is_file() && r.home.join("secrets/hooks/h1790305792-9226.token").is_file());
    assert_eq!(has(&r.hub, "\"HookSet\""), 1, "the webhook comes with its secret");
    #[cfg(unix)] { use crate::plat::fs::PermissionsExt; assert_eq!(std::fs::metadata(r.home.join("secrets/openai.key")).unwrap().permissions().mode() & 0o777, 0o600); }
    assert!(res["notes"].as_array().unwrap().iter().all(|n| n["k"] != "keys-stay" && n["k"] != "sign-in"));
    assert_eq!(snapshot(&r.old), before);
}

#[tokio::test] async fn an_import_after_0_14_kept_working_adds_only_what_is_new() {
    let r = rig("more").await;
    r.imp.run(&r.hub, false).await;
    let n = r.hub.store.len();
    // 0.14 went on: a reply in a thread already imported, and a torn line finished
    let mut f = std::fs::OpenOptions::new().append(true).open(r.old.join("events.jsonl")).unwrap();
    std::io::Write::write_all(&mut f, b"\",\"role\":\"user\",\"text\":\"one more\",\"at\":1790175999}\n{\"$\":\"MessagePosted\",\"thread\":\"t1790175755-10\",\"msg\":\"m1790176000-90\",\"role\":\"assistant\",\"text\":\"later\",\"at\":1790176000}\n").unwrap();
    let res = r.imp.run(&r.hub, false).await;
    assert_eq!(res["counts"]["messages"], 2, "{res}");
    let new: Vec<String> = r.hub.store.range(n, r.hub.store.len()).unwrap();
    assert_eq!(new.iter().filter(|l| !l.starts_with("{\"$\":\"SettingSet\"") && !l.starts_with("{\"$\":\"PushOrdered\"")).count(), 2, "the two messages and nothing else: {new:?}");
    assert_eq!(has(&r.hub, "m1790176000-90"), 1);
}

#[test] fn a_buy_threads_marks_and_its_orders_come_across() {
    for k in ["buy.t1-2", "buy.last.t1-2", "order.quote.t1-2", "order.estimates", "order.server", "order.enabled"] { assert!(plan::keeps_setting(k), "{k}") }
    assert!(!plan::keeps_setting("order.wait.t1-2"), "a quote being made is waited on again from its record, not from a stale mark");
    let d = tmp("orders"); let (old, home) = (d.join("old"), d.join("home")); std::fs::create_dir_all(old.join("orders")).unwrap();
    let rec = |id: &str, th: &str| serde_json::json!({"id":id,"token":"tok","thread":th,"server":"http://s","status":"paid"}).to_string();
    for (f, t) in [("q_kept.json", rec("q_kept", "t1-2")), ("q_other.json", rec("q_other", "t9-9")), ("q_liar.json", rec("q_x", "t1-2")), ("none.json", "{}".into())] { std::fs::write(old.join("orders").join(f), t).unwrap() }
    std::fs::create_dir_all(home.join("orders")).unwrap(); std::fs::write(home.join("orders/q_here.json"), "mine").unwrap(); std::fs::write(old.join("orders/q_here.json"), rec("q_here", "t1-2")).unwrap();
    let ths: std::collections::HashSet<String> = ["t1-2".to_string()].into();
    assert_eq!(files::copy_orders(&old, &home, &ths), 1, "only a record of a thread that came across, named as it says");
    assert!(home.join("orders/q_kept.json").is_file()); assert_eq!(std::fs::read_to_string(home.join("orders/q_here.json")).unwrap(), "mine", "never over one that is here");
    use crate::plat::fs::PermissionsExt; assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(home.join("orders/q_kept.json")).unwrap().permissions().mode() & 0o777, 0o600), 0o600);
}

/// The fixture's log with these 0.14 settings at its end.
fn with_settings(old: &Path, kv: &[(&str, &str)]) {
    let log = old.join("events.jsonl"); let mut t = std::fs::read_to_string(&log).unwrap(); if !t.ends_with('\n') { t.push('\n') }
    for (k, v) in kv { t.push_str(&json!({"$":"SettingSet","key":k,"value":v,"at":1790175999}).to_string()); t.push('\n'); }
    std::fs::write(&log, t).unwrap();
}
const OFF_014: &[(&str, &str)] = &[("telemetry.share", "off"), ("telemetry.asked", "1"), ("telemetry.usage.asked", "0"), ("telemetry.choice.revision", "1"), ("telemetry.choice.receipts", "[\"x\"]")];
const ON_014: &[(&str, &str)] = &[("telemetry.share", "on"), ("telemetry.asked", "1"), ("telemetry.usage.asked", "1"), ("telemetry.choice.revision", "1")];

/// Imported with 0.14 Off: the same state as an explicit Off here. No notice, nothing to send, Settings, Privacy shows Off; On and unset as they were.
#[tokio::test] async fn an_import_with_0_14_off_is_off_here() {
    for (n, kv) in [("off", OFF_014), ("on", ON_014), ("unset", &[][..])] {
        let dir = tmp(&format!("tm-run-{n}")); let old = old_home(&dir); with_settings(&old, kv);
        let r = rig_on(dir, old).await; crate::settings::telemetry_send::TEST_CAPABLE.store(true, SeqCst);
        super::telemetry::settle(&r.hub).await; // (the start's settling: nothing imported yet, nothing to mend)
        assert_eq!(r.imp.run(&r.hub, false).await["state"], "done", "{n}");
        let s = crate::settings::telemetry::state(&r.hub).await; let off = crate::settings::telemetry::off(&s.share, &s.usage_asked, &s.onboard_usage);
        assert_eq!(off, n == "off", "{n}: {s:?}");
        let notice = crate::settings::telemetry::notice_offer(&s, true, true);
        if n == "off" { assert_eq!((s.share.as_str(), s.asked.as_str(), s.usage_asked.as_str()), ("off", "1", "0")); assert!(notice.is_null() && !crate::settings::telemetry::may_send(&s.share, &s.usage_asked, &s.onboard_usage, "shown")); }
        else { assert!(notice.is_object(), "{n}: the one-time notice as for any home this version is new to"); assert_eq!(s.share, if n == "on" { "on" } else { "" }); }
        // nothing left for the mend: the import carried it
        assert_eq!(super::telemetry::mend(&r.hub).await, if n == "unset" { "kept" } else { "" }, "{n}");
    }
}
