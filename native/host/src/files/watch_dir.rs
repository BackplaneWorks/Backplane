//! The folders an open Files page shows, watched on disk: an agent (or anything) adding, removing, renaming or growing a file there makes the hub tell every view
//! (`Hub::bump_views` → `view.changed`), so the page asks again and draws the new listing without the person pressing anything. A page registers the folder it drew with
//! the signature of what it drew (`touch`, from present/viewer.rs); a 400 ms poll compares the folder's listing now and, on a difference, bumps once. Entries
//! expire five minutes after the last draw, and at most 32 folders are kept, so a closed panel costs nothing for long.
use crate::hub::Hub;
use std::{collections::{hash_map::DefaultHasher, HashMap}, hash::{Hash, Hasher}, path::Path, sync::{atomic::{AtomicU64, Ordering}, Arc, LazyLock, Mutex}, time::{Duration, Instant}};

const KEEP: Duration = Duration::from_secs(300);
const MAX: usize = 32;
type Key = (String, String);
#[derive(Default)]
struct Watch {
    folders: Mutex<HashMap<Key, (Instant, u64)>>,
    active: tokio::sync::Notify,
    generation: AtomicU64,
}
static WATCHED: LazyLock<Watch> = LazyLock::new(Default::default);

/// Monotonic generation bumped whenever `poll()` observes a changed folder listing.
pub fn generation() -> u64 { WATCHED.generation.load(Ordering::Relaxed) }

pub fn signature(listing: &str) -> u64 { let mut h = DefaultHasher::new(); listing.hash(&mut h); h.finish() }
/// A view drew `dir` of `root` showing a listing with this signature.
pub fn touch(root: &str, dir: &str, sig: u64) {
    WATCHED.touch(root, dir, sig);
}
/// Tests only: forget every folder of `root` (a test's folder is removed when it ends, and its listing would then differ from what a page drew, which another test's poll would count).
#[cfg(test)] pub fn forget_root(root: &str) { WATCHED.folders.lock().unwrap().retain(|(r, _), _| r != root); }

impl Watch {
    // Register under the insertion lock. notify_waiters reaches a Notified even
    // if the first touch races ahead of its first poll.
    fn idle(&self) -> Option<tokio::sync::futures::Notified<'_>> {
        let folders = self.folders.lock().unwrap();
        folders.is_empty().then(|| self.active.notified())
    }

    fn touch(&self, root: &str, dir: &str, sig: u64) {
        let mut w = self.folders.lock().unwrap();
        let first = w.is_empty();
        if w.len() >= MAX && !w.contains_key(&(root.to_string(), dir.to_string())) { if let Some(old) = w.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| k.clone()) { w.remove(&old); } }
        w.insert((root.to_string(), dir.to_string()), (Instant::now(), sig));
        if first { self.active.notify_waiters(); }
    }

    /// One poll: the folders whose listing differs from what was last drawn or seen (their signature is replaced, so each change is reported once), expired ones dropped.
    fn poll(&self) -> usize {
        let keys: Vec<(Key, u64)> = { let mut w = self.folders.lock().unwrap(); w.retain(|_, v| v.0.elapsed() < KEEP); w.iter().map(|(k, v)| (k.clone(), v.1)).collect() };
        let mut changed = 0;
        for ((root, dir), sig) in keys {
            let now = signature(&super::dir::list(Path::new(&root), &dir).unwrap_or_default());
            if now != sig { if let Some(e) = self.folders.lock().unwrap().get_mut(&(root, dir)) { e.1 = now; changed += 1; } }
        }
        if changed > 0 { self.generation.fetch_add(1, Ordering::Relaxed); }
        changed
    }
}

pub fn start(hub: Arc<Hub>) {
    tokio::spawn(async move {
        loop {
            while let Some(wake) = WATCHED.idle() { wake.await; }
            let mut tick = tokio::time::interval(Duration::from_millis(400));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if tokio::task::spawn_blocking(|| WATCHED.poll()).await.unwrap_or(0) > 0 { hub.bump_views(); }
                if WATCHED.folders.lock().unwrap().is_empty() { break }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn first_touch_before_wait_is_polled_is_not_lost() {
        let watch = Watch::default();
        let wake = watch.idle().unwrap();
        watch.touch("project", "", 0);
        assert!(wake.now_or_never().is_some());
        assert!(watch.idle().is_none());
    }

    #[test]
    fn expiry_parks_and_reactivation_reports_external_change_once() {
        let watch = Watch::default();
        let dir = crate::plat::tmp::dir("files-watch");
        let root = dir.to_str().unwrap();
        let sig = signature(&crate::files::dir::list(&dir, "").unwrap());
        watch.touch(root, "", sig);
        watch.folders.lock().unwrap().values_mut().next().unwrap().0 -= KEEP;
        assert_eq!(watch.poll(), 0);
        let wake = watch.idle().unwrap();
        watch.touch(root, "", sig);
        assert!(wake.now_or_never().is_some());
        assert_eq!(watch.poll(), 0);
        assert_eq!(watch.generation.load(Ordering::Relaxed), 0);
        std::fs::write(dir.join("added"), "new").unwrap();
        assert_eq!(watch.poll(), 1);
        assert_eq!(watch.poll(), 0);
        assert_eq!(watch.generation.load(Ordering::Relaxed), 1);
    }
}
