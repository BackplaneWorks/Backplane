//! Resume by itself (halt.rs has the card): systemd-oomd ends a whole agent with signal 9 when the memory all agents share is full, and the kernel
//! records no kill. The card says so and offers Resume; nothing goes on by itself unless the setting `halt.resume` is on. Then the hub presses that Resume
//! once there is room. It starts a turn with no person there, so it is bounded: at most HOLD_S of waiting, once per thread in EVERY_S, one thread at a time, GAP_S apart, and only while the thread is as the
//! kill left it. `restart.continue` = off keeps it off too. The wait is one setting, `halt.wait.<thread>`: while it
//! waits {act, until, last, provider}, once resumed {done}. Whether to go is decided in the thread's own queue (`Cmd::HaltWait`), and the resumed mark is
//! written in one commit with the message, so a Stop or a message sent before it wins and a restart never resumes twice.
use super::*;

/// On only when a person switched it on: a resumed turn uses their allowance.
pub const KEY: &str = "halt.resume";
/// The slice's `full avg10` (percent of the last 10 s in which every task in it waited for memory) at a kill that counts as this cause. systemd-oomd
/// acts at 50-60 held for 20-30 s; the reading comes up to a second or two after it and has begun to fall.
pub const PRESSED: f64 = 30.0;
/// Percent of the slice's cap held (`memscope::load_of`) below which there is room again.
pub const ROOM: u64 = 70;
pub const HOLD_S: u64 = 1800;
pub const EVERY_S: u64 = 1800;
const GAP_S: u64 = 30;
const LOOK_S: u64 = 5;

/// The threads that wait, oldest first by their deadline. The settings are the truth; this only saves looking through every thread.
#[derive(Default)]
pub struct Waits { by: StdMutex<HashMap<String, u64>>, more: tokio::sync::Notify, last: tokio::sync::Mutex<Option<Instant>>, #[cfg(test)] pub room: StdMutex<Option<(f64, u64)>> }
impl Waits {
    pub fn add(&self, th: &str, until: u64) { self.by.lock().unwrap().insert(th.into(), until); self.more.notify_one() }
    fn forget(&self, th: &str) { self.by.lock().unwrap().remove(th); }
    pub fn end(&self) { self.more.notify_one() }
}

/// Whether the hub may start a turn of this thread by itself after such a kill, whatever became of the turn.
fn may(w: &World, th: &str) -> bool {
    !crate::copy::on() && !crate::guard::safe() && !crate::state::is_mail_run_id(th) && w.setting(KEY) == "on"
        && w.setting(&format!("provider.resume.{th}")).is_empty() && w.threads.get(th).is_some_and(|t| !t.off && world::carry_may(t, &w.setting("restart.continue")))
}
/// The wait to write as the kill ends the turn, None for today's card alone: not allowed, resumed less than EVERY_S ago, or a delegated task (its
/// parent is told it failed and may start another; a second worker on the same task helps nobody).
pub fn begin(w: &World, th: &str, act: &str, now: u64) -> Option<(String, u64)> {
    let was: Value = serde_json::from_str(&w.setting(&halt::wait_key(th))).unwrap_or(Value::Null);
    if !may(w, th) || was["done"].as_u64().is_some_and(|d| now < d + EVERY_S) || w.tasks.values().any(|k| k.child == th && !k.terminal()) { return None }
    let t = w.threads.get(th)?; let until = now + HOLD_S;
    Some((json!({"act": act, "until": until, "last": t.last_user, "provider": t.provider}).to_string(), until))
}
/// Whether the thread is still as the kill left it, in time, and allowed: nobody wrote to it, retried, resumed or stopped it, settled or archived it.
fn stands(w: &World, th: &str, now: u64) -> bool {
    let raw = w.setting(&halt::wait_key(th)); if halt::waits_for(&raw).is_empty() { return false }
    let x: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    x["until"].as_u64().is_some_and(|u| now < u) && may(w, th) && w.threads.get(th).is_some_and(|t| t.turn == "failed" && x["last"] == t.last_user.as_str() && x["provider"] == t.provider.as_str())
}

impl Agents {
    /// The shared memory now: (`full avg10`, percent of the cap held). None without scopes, and then nothing waits or resumes.
    pub(super) fn room(&self) -> Option<(f64, u64)> {
        #[cfg(test)] let now = || *self.halt_wait.room.lock().unwrap(); // a test says it, None (no scopes) too: never this machine's own slice
        #[cfg(not(test))] let now = crate::memscope::slice_now;
        now()
    }
    /// At the hub's start: those a restart left waiting go on waiting, from `hold` seconds on (the guard's wait, as for the restart's own line).
    pub(super) async fn halt_start(self: &Arc<Self>, hold: u64) {
        if crate::copy::on() || crate::guard::safe() { return }
        let st = { self.world().await.st.clone() };
        let cands: Vec<(String, u64)> = st.entries_with_prefix("halt.wait.").into_iter().filter_map(|(k, raw)| {
            let th = k.strip_prefix("halt.wait.")?;
            if halt::waits_for(&raw).is_empty() { return None }
            let until = serde_json::from_str::<Value>(&raw).ok().and_then(|x| x["until"].as_u64()).unwrap_or(0);
            Some((th.to_string(), until))
        }).collect();
        if !cands.is_empty() {
            let w = self.world().await;
            for (th, until) in cands {
                if w.threads.contains_key(&th) {
                    self.halt_wait.add(&th, until);
                }
            }
        }
        let (me, ws) = (Arc::downgrade(self), self.halt_wait.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(hold)).await;
            loop {
                if ws.by.lock().unwrap().is_empty() { ws.more.notified().await }
                tokio::time::sleep(Duration::from_secs(LOOK_S)).await;
                let Some(ag) = me.upgrade() else { return }; if ag.stopped.load(Relaxed) { return }
                ag.halt_tick().await;
            }
        });
    }
    /// One look: those that no longer stand lose their wait (the card is then today's), and with room the oldest of the rest is resumed.
    pub(crate) async fn halt_tick(self: &Arc<Self>) {
        let mut last = self.halt_wait.last.lock().await; let now = now_s();
        let mut q: Vec<(u64, String)> = self.halt_wait.by.lock().unwrap().iter().map(|(th, u)| (*u, th.clone())).collect(); q.sort();
        let mut next = None;
        for (_, th) in q {
            let ok = stands(&*self.world().await, &th, now) && !crate::net::homemove::holds(&self.hub, &th).await;
            if !ok { self.halt_ask(&th, false).await } else if next.is_none() { next = Some(th) }
        }
        let Some(th) = next else { return };
        if last.is_some_and(|at| at.elapsed() < Duration::from_secs(GAP_S)) || self.carry_gone.load(Relaxed) { return }
        if !self.room().is_some_and(|(full, held)| full < PRESSED && held < ROOM) { return }
        self.healthy(&th).await; // the account, as before any turn
        *last = Some(Instant::now());
        self.halt_ask(&th, true).await
    }
    async fn halt_ask(self: &Arc<Self>, th: &str, go: bool) {
        let (reply, rx) = oneshot::channel();
        if self.actor(th).try_send(Cmd::HaltWait { go, reply }).is_ok() { let _ = rx.await; }
    }
}

impl Actor {
    /// The wait's end, in the thread's own order: `go` resumes it when it still stands; one that no longer does is taken back.
    pub(super) async fn halt_go(&mut self, go: bool) {
        let (now, th) = (now_s(), self.th.clone()); let key = halt::wait_key(&th);
        let (raw, ok, card, last) = { let w = self.ag.world().await; let raw = w.setting(&key).to_string();
            let card = w.setting(&halt::key(&th, &halt::waits_for(&raw))).to_string(); (raw, stands(&w, &th, now), card, w.threads.get(&th).map(|t| t.last_user.clone()).unwrap_or_default()) };
        if ok && !go { return }
        if ok {
            let id = halt::resume_id(&halt::waits_for(&raw));
            let mut with = vec![set(key.clone(), json!({"done": now}).to_string(), now), set(halt::key(&th, &halt::waits_for(&raw)), halt::took(&card, "auto"), now)];
            if !last.is_empty() { with.push(set(format!("failed.{last}"), String::new(), now)) }
            if let Err(e) = self.user(None, false, id, halt::RESUME_TEXT.into(), "user".into(), Some(("backplane".into(), "halt".into(), String::new())), with, Value::Null).await { eprintln!("agents: {th}: not resumed after a memory stop: {e}") }
        }
        // still there: it did not stand, or the turn was refused (a budget). One try: the card is the person's again
        self.halt_drop().await;
    }
    /// The wait is over without a resume (a Stop too): the card keeps its buttons.
    /// false: the log did not take it.
    pub(super) async fn halt_drop(&mut self) -> bool {
        let key = halt::wait_key(&self.th); let waits = { let w = self.ag.world().await; !halt::waits_for(&w.setting(&key)).is_empty() };
        self.ag.halt_wait.forget(&self.th);
        !waits || self.commit(vec![set(key, String::new(), now_s())]).await
    }
}
