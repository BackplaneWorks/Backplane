//! Dictation (docs/voice.md). `words`, `vdict`, `place`, `dictation`, `page`, `ring` and `ringbox`'s rules are pure; `session` is the IO: `bots.voice`, `/voice/in` and the helper; `resident` keeps the one recognizer loaded.
pub mod always;
pub mod cmds;
pub mod dictation;
/// Spoken messages' wrapper: compiled with the model (model.rs `voice_mark`), which the tools that read the log include alone.
pub use crate::model::voice_mark as mark;
pub mod eot;
pub mod jev;
pub mod page;
pub mod place;
pub mod resident;
pub mod ring;
pub mod ringbox;
pub mod ringpage;
pub mod session;
pub mod speaker;
pub mod vdict;
pub mod words;

/// Master switch for automatic sending of dictated messages (end of turn, spoken send phrases,
/// silence auto-send, and hold-to-talk release). On by default (unset / `""` / `"on"`); `"off"`
/// keeps dictated text in the composer for manual review and send.
pub const AUTO_SEND: &str = "voice.auto_send";

pub fn auto_send_enabled(p: &page::Prefs) -> bool {
    p.get(AUTO_SEND).map_or(true, |v| v != "off")
}
