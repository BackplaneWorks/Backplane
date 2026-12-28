//! The bots lane: bots, rooms, memory and spaces, routines and reminders, mail, uber ops and the bot tools
//!. decider is a pure function from state and request to
//! changes and outs; here a request commits the same events through `Hub::commit_many`, then performs the outs.
//! A message into a bot's thread goes through `Inbox` (the agents module's `deliver`).
pub mod action;
pub mod api;
pub mod authz;
pub mod cat;
pub mod catrig;
pub mod ent_dispatch;
pub mod ident;
pub mod lease;
pub mod mail;
pub mod projection;
pub mod projindex;
pub mod projstate;
pub mod standby;
pub mod clock;
pub mod hooks;
pub mod life;
pub mod front;
pub mod far;
pub mod focus;
pub mod focus_tools;
pub mod gate;
pub mod swarm;
pub mod mesh;
pub mod ledger;
pub mod plane;
mod memory;
mod missed;
pub mod recall;
pub mod post;
pub mod relocate;
pub mod reply;
pub mod ring;
pub mod routines;
pub mod rpc;
pub mod tools;
pub mod sched_text;
pub mod uber;
pub(crate) mod ubsync;
mod waking;
pub mod world;
pub mod xswarm;
pub use api::{bot_view_from, chat_thread, page as bot_page, page_from as bot_page_from, room_page, view_meta as view_bots_meta};
pub use rpc::{Bots, Inbox};
#[cfg(test)]
mod tests;

use crate::{agents::Agents, hub::Hub};
use std::sync::Arc;

/// Start the lane: registers the `bots.*` requests. Called once after `Agents::start` (main.rs seam, asked of core).
pub async fn start(hub: Arc<Hub>, agents: Arc<Agents>) -> Arc<Bots> { Bots::start(hub, agents).await }
#[cfg(test)] pub(crate) use tests::start_recording;
