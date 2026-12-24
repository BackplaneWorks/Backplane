//! A room's life. A room the person makes, and a role room a feature sets up (#staff, ring-requests), is permanent: listed, shown, kept.
//! A room a bot makes for one exchange (bot_send's topic room, room_create) is ephemeral: no screen of the person's lists it, no bot's context
//! (room_list, bot_whoami, plane_read) shows it, and its participants post and read it by id or topic. It closes when the exchange ends:
//! at the conversation cap (tools.rs `t_post`) or after `IDLE` with no post (`rooms_due`, on the minute tick). A closed room stays in the log
//! and is read by its id. The person keeps one (`bots.room_keep`, data/1 `room.keep`, the room page's Keep): it is permanent from then on.
//! All of it is two optional fields of RoomSet, `ephemeral` and `closed` (world.rs `life`).
use super::rpc::Bots;
use super::world::{Room, World};
use serde_json::{json, Value};

/// an ephemeral room with no post or change for this long is closed
pub const IDLE: u64 = 24 * 3600;
/// the setting that says the rooms from before ephemeral rooms were classified (once)
pub const CLASSIFIED: &str = "rooms.life";

/// Life.idle: the open ephemeral rooms of this machine idle since `now - IDLE`, by id
pub fn idle<'a>(w: &'a World, now: u64) -> Vec<&'a Room> {
    let mut v: Vec<_> = w.rooms.values().filter(|r| r.live() && r.ephemeral && !r.id.contains('~') && r.last + IDLE <= now).collect(); v.sort_by(|a, b| a.id.cmp(&b.id)); v
}

/// Life.classify: what a room from before the fields is, once. A room of exactly two members, every one a bot (here or `name@machine`), is
/// the room bot_send made for one topic: ephemeral, and closed (its exchange is long over). A role room (staff, ring-requests), a room with a
/// third member or one that names no bot is the person's: it stays permanent. Linked machines' copies (`<link>~`) are their own machine's to classify.
pub fn classify(w: &World) -> Vec<&Room> {
    const ROLE: [&str; 2] = ["staff", super::ring::ROOM_NAME];
    let bot = |m: &str| m.contains('@') || w.bot(m).is_some();
    let mut v: Vec<_> = w.rooms.values().filter(|r| !r.deleted && !r.ephemeral && !r.id.contains('~') && !r.id.starts_with("dm:")
        && !ROLE.iter().any(|n| r.name.eq_ignore_ascii_case(n)) && r.members.len() == 2 && r.members.iter().all(|m| bot(m))).collect();
    v.sort_by(|a, b| a.id.cmp(&b.id)); v
}

impl Bots {
    /// The minute tick's room work: the one classification of the rooms from before, then each idle exchange closed
    pub async fn rooms_due(&self, now: u64) {
        if crate::copy::on() { return }
        let mut evs: Vec<Value> = vec![];
        let first = self.hub.setting(CLASSIFIED).await.unwrap_or_default().is_empty();
        let _tx = self.tx_lock().await;
        {
            let w = self.world_read().await;
            if first {
                let old = classify(&w);
                for r in &old { eprintln!("bots: room {} ({}) is a bots' exchange from before: ephemeral, closed", r.id, r.name) }
                evs.extend(old.into_iter().map(|r| super::tools::close_ev(&r.id, &r.name, &r.members, now)));
                evs.push(json!({"$":"SettingSet","key":CLASSIFIED,"value":"1","at":now}));
            }
            evs.extend(idle(&w, now).into_iter().map(|r| super::tools::close_ev(&r.id, &r.name, &r.members, now)));
        }
        if evs.is_empty() { return }
        if let Err(e) = self.hub.commit_many(&evs).await { eprintln!("bots: rooms: {e:#}") }
    }
}

