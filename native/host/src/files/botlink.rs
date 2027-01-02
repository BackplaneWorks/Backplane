//! A file a bot links in its own chat opens for the person (docs/file-links.md, "A bot's own files"). The bots' folder stays closed to every other
//! way in (`share::rule`): here a file passes only when
//! - the thread is a live bot's own chat, and the file is a document or media file of that bot's own folder (`share::open_share`'s check: no journal,
//!   memory, run, configuration or secret, no link of either kind on the way, looked at again on the handle opened), and
//! - a message of that bot in that thread names exactly that file.
//!
//! The caller's credential was checked before (the hub's token, a paired device or browser, a linked machine of the owner's).
use super::share::{self, Opened, Who};
use crate::hub::Hub;
use std::{collections::HashSet, path::{Path, PathBuf}, sync::{Arc, LazyLock, Mutex}, time::{Duration, Instant}};

/// The longest a request reads the chat back for the message that names the file (the newest first).
const LOOK: Duration = Duration::from_secs(3);
/// (home, thread, file) a message was found for. A message never changes, so this holds; the thread, the bot and the file are asked anew each time.
type Found = HashSet<(PathBuf, String, PathBuf)>;
static FOUND: LazyLock<Mutex<Found>> = LazyLock::new(Default::default);

/// The file `path` (absolute, `~/`, or from the bot's folder) of the bot whose own chat `thread` is, and its path from that folder.
pub(crate) async fn open(hub: &Arc<Hub>, thread: &str, path: &str) -> Option<(Opened, String)> {
    if thread.is_empty() || thread.contains('~') || path.is_empty() { return None }
    let bot = {
        let bots = crate::bots::api::of(hub)?;
        let world = bots.world_read().await;
        world.bots.values().find(|b| !b.deleted && b.thread == thread)?.id.clone()
    };
    if hub.model().await.threads.get(thread).is_none_or(|t| t.deleted) { return None }
    let home = hub.cfg.home.clone();
    let folder = crate::bots::relocate::root(&home).join(&bot);
    let asked = if crate::plat::fs::is_abs(path) || path.starts_with("~/") { path.to_string() }
        else if super::fm::files_safe(path) { folder.join(path).to_string_lossy().into_owned() }
        else { return None };
    // (no roots: a file outside the bots' folder is not this function's)
    let opened = tokio::task::spawn_blocking(move || share::open_share(Who::Native, &[], &home, &asked, Some(&bot))).await.ok()?.ok()?;
    let real_folder = { let f = folder.clone(); tokio::task::spawn_blocking(move || crate::plat::fs::canonicalize(&f)).await.ok()?.ok()? };
    let rel = opened.real.strip_prefix(&real_folder).ok()?.to_path_buf();
    if !named(hub, thread, &[folder.join(&rel), opened.real.clone()]).await { return None }
    let rel = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    Some((opened, rel))
}

/// `open` for a request that names no thread (`/file?path=`, as the apps ask for a file of this machine): the chat of the bot whose folder holds it.
pub(crate) async fn open_anywhere(hub: &Arc<Hub>, path: &str) -> Option<Opened> {
    let full = share::local_path(path)?;
    let root = crate::bots::relocate::root(&hub.cfg.home);
    let real = super::mimg::physical_bot_path(&hub.cfg.home, &root).unwrap_or_else(|| root.clone());
    let rel = full.strip_prefix(&root).or_else(|_| full.strip_prefix(&real)).ok()?;
    let id = rel.iter().next()?.to_str()?;
    let thread = {
        let bots = crate::bots::api::of(hub)?;
        let world = bots.world_read().await;
        world.bots.get(id).filter(|b| !b.deleted)?.thread.clone()
    };
    Some(open(hub, &thread, path).await?.0)
}

fn names(text: &str, file: &[PathBuf]) -> bool {
    text.contains('/') && share::candidates(text).iter().filter_map(|c| share::local_path(c)).any(|c| file.contains(&c))
}

/// Whether a message of the bot's in its chat names `file` (given in each of its spellings), read back a page at a time.
async fn named(hub: &Arc<Hub>, thread: &str, file: &[PathBuf; 2]) -> bool {
    let key = (hub.cfg.home.clone(), thread.to_string(), file[1].clone());
    if FOUND.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) { return true }
    // (the paragraphs of a reply on show before it is posted: a link in one can be pressed already)
    if hub.paras.shown(thread).iter().any(|(_, text)| names(text, file)) { return true }
    let (t0, mut before) = (Instant::now(), 0);
    while t0.elapsed() < LOOK {
        let picks = { let snap = hub.model().await.data_snap(thread, before); snap.resolve().page_picks(before, 32) };
        let Some(next) = picks.ids.iter().min().copied() else { return false };
        let (h, th, f) = (hub.clone(), thread.to_string(), file.clone());
        let hit = tokio::task::spawn_blocking(move || crate::model::Model::hydrate_page(&h.store, picks)
            .is_ok_and(|page| page.rows.iter().any(|r| r.kind == "msg" && r.role == "assistant" && r.thread == th && names(&r.text, &f)))).await.unwrap_or(false);
        if hit {
            let mut g = FOUND.lock().unwrap_or_else(|e| e.into_inner());
            if g.len() >= 4096 { g.clear() }
            g.insert(key);
            return true
        }
        if next <= 1 || before != 0 && next >= before { return false }
        before = next;
    }
    false
}

/// Whether the apps' viewers show such a file. The rest (video, office files) is downloaded and opened by the system's own preview.
pub(crate) fn viewed(name: &str) -> bool {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "md" | "txt" | "csv" | "pdf" | "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp")
}

#[cfg(test)]
#[path = "botlink_tests.rs"]
mod tests;
