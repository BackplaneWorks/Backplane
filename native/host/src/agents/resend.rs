//! A Retry on its way (session/resend.rs names the copy after the message it repeats): while one is being posted, the same one again is the second press.
use crate::hub::Hub;
use std::{collections::HashSet, path::PathBuf, sync::Mutex};

type Key = (PathBuf, String, String);
static ON_WAY: Mutex<Option<HashSet<Key>>> = Mutex::new(None);
pub struct OnWay(Key);
impl OnWay {
    /// None: the same copy is being posted now.
    pub fn take(hub: &Hub, thread: &str, msg: &str) -> Option<OnWay> {
        let k = (hub.cfg.home.clone(), thread.to_string(), msg.to_string());
        let first = ON_WAY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(k.clone());
        // made only for the first, and with the lock let go: dropping one takes the lock, and lets the copy go that another holds
        if first { Some(OnWay(k)) } else { None }
    }
}
impl Drop for OnWay { fn drop(&mut self) { if let Some(s) = ON_WAY.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { s.remove(&self.0); } } }
