//! Opening an unread thread while the disk is busy: phones (`thread.open`) and the window (`view.open`) do not wait for the read mark's write.
use super::*;

/// Holds the hub's writer before it writes, as a busy disk does, while `held` is set (at most 20 s in all, so a test that fails ends).
#[derive(Default)] struct Busy { held: Mutex<bool>, go: std::sync::Condvar }
impl Busy { fn hold(&self, on: bool) { *self.held.lock().unwrap() = on; self.go.notify_all(); } }
struct Held(Arc<Busy>);
impl crate::api::Transform for Held {
    // (`block_in_place`: a real disk is waited for off the runtime's threads, which also read the sockets)
    fn before_commit(&self, _f: u64, e: Vec<Value>) -> Vec<Value> { tokio::task::block_in_place(|| { let (mut h, t) = self.0.go.wait_timeout_while(self.0.held.lock().unwrap(), Duration::from_secs(20), |h| *h).unwrap(); if t.timed_out() { *h = false } }); e }
    fn commit_failed(&self, _s: u64) {}
}
struct Rig { hub: crate::hub::TestHub, port: u16, disk: Arc<Busy>, _pol: Arc<crate::statehost::Policies> }
impl Rig {
    async fn new(name: &str) -> Rig {
        let (hub, port) = up(name).await; let pol = crate::statehost::start_unshared(hub.hub.clone());
        for _ in 0..500 { if pol.booted() { break } tokio::time::sleep(Duration::from_millis(10)).await } assert!(pol.booted());
        let disk = Arc::new(Busy::default()); hub.register_transform(Arc::new(Held(disk.clone())));
        Rig { hub, port, disk, _pol: pol }
    }
    fn unread(&self) -> bool { crate::statehost::with_state_of(&self.hub.hub, |st| st.pebble.is_autosettle_unread("t1")).unwrap() }
    /// The answers marked read in the log, in its order.
    fn marks(&self) -> Vec<String> { self.hub.store.all().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|e| e["key"] == "autosettle.read.t1").map(|e| s(&e, "value").to_string()).collect() }
    async fn written(&self, n: usize) { for _ in 0..1000 { if self.marks().len() >= n { return } tokio::time::sleep(Duration::from_millis(10)).await } panic!("{:?}", self.marks()) }
    async fn answer(&self, id: &str) { self.hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":id,"role":"assistant","text":"new","at":1700000100})).await.unwrap(); }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn an_unread_thread_opens_while_the_disk_is_busy() {
    let r = Rig::new("read-open").await; assert!(r.unread(), "an answer nobody opened"); let mut ws = open(r.port, "&enc=json").await; next(&mut ws).await;
    r.disk.hold(true);
    let hub = r.hub.hub.clone(); let other = tokio::spawn(async move { hub.commit(&json!({"$":"SettingSet","key":"x","value":"1","at":1})).await }); // the writer is busy with another line
    let a = ask(&mut ws, 1, "thread.open", json!({"thread":"t1"})).await; assert_eq!(a["ok"], true, "{a}");
    assert!(!r.unread(), "read in every picture from here on"); assert!(r.marks().is_empty(), "and not written yet");
    assert_eq!(ask(&mut ws, 2, "thread.open", json!({"thread":"t1"})).await["ok"], true);
    r.disk.hold(false); other.await.unwrap().unwrap(); r.written(1).await; r.answer("m9").await;
    assert_eq!(r.marks(), ["m2"], "two opens, one mark"); assert!(r.unread(), "the new answer is unread");
    ask(&mut ws, 3, "thread.open", json!({"thread":"t1"})).await; r.written(2).await; assert_eq!(r.marks(), ["m2", "m9"]); assert!(!r.unread());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn an_unread_thread_opens_in_the_window_while_the_disk_is_busy() {
    let r = Rig::new("read-view").await; assert!(r.unread()); r.disk.hold(true);
    let (mut c, _) = r.hub.connect(true); let hub = r.hub.hub.clone();
    let v = json!({"id":(1u64 << 47) + 1,"m":"view.open","p":{"version":1,"hub":"http://x","generation":c.gen,"epoch":hub.epoch,"requestRevision":1,"target":{"kind":"thread","id":"t1"},"session":{}}});
    let a = tokio::time::timeout(Duration::from_secs(5), hub.request(&mut c, &v)).await.expect("the window waits for the disk"); assert_eq!(a[0]["ok"], true, "{}", a[0]["error"]);
    assert!(!r.unread()); assert!(r.marks().is_empty());
    r.disk.hold(false); r.written(1).await; assert_eq!(r.marks(), ["m2"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_read_mark_the_disk_refused_is_written_at_the_next_open() {
    let r = Rig::new("read-fail").await; let mut ws = open(r.port, "&enc=json").await; next(&mut ws).await;
    r.hub.fail_writes.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(ask(&mut ws, 1, "thread.open", json!({"thread":"t1"})).await["ok"], true);
    for _ in 0..500 { if r.hub.commit(&json!({"$":"SettingSet","key":"x","value":"1","at":1})).await.is_err() { break } }
    r.hub.fail_writes.store(false, std::sync::atomic::Ordering::Relaxed);
    let mut unread = false; for _ in 0..1000 { unread = crate::statehost::with_state_of(&r.hub.hub, |st| st.pebble.is_autosettle_unread("t1")).unwrap_or(false); if unread { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert!(unread, "folded again from the log, which has no mark"); assert!(r.marks().is_empty());
    ask(&mut ws, 2, "thread.open", json!({"thread":"t1"})).await; r.written(1).await; assert_eq!(r.marks(), ["m2"]);
}
