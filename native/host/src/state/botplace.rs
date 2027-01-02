//! Where a bot's own threads live (docs/BOT-THREADS.md): the words of their `ThreadCreated.project`. What a bot may do with them is bots/own.rs.
/// The place of a bot's own threads: `bot:<bot id>`; a linked machine's is `<link>~bot:<bot id>`.
pub const PLACE: &str = "bot:";
pub fn place(bot: &str) -> String { format!("{PLACE}{bot}") }
/// The bot that owns the threads of this place, named as this hub names it (`<link>~<id>` for a linked machine's); None for a project.
pub fn owner(project: &str) -> Option<String> {
    if let Some(b) = project.strip_prefix(PLACE) { return (!b.is_empty()).then(|| b.to_string()) }
    let (link, p) = project.split_once('~')?;
    p.strip_prefix(PLACE).filter(|b| !b.is_empty()).map(|b| format!("{link}~{b}"))
}
pub fn owned(project: &str) -> bool { project.starts_with(PLACE) || project.contains("~bot:") }
/// The name of the bot whose place `project` is, from whichever state knows it.
pub fn place_name<'a>(states: impl IntoIterator<Item = &'a super::State>, project: &str) -> Option<String> {
    let bot = owner(project)?;
    states.into_iter().find_map(|s| s.bots_nav.get(&bot).map(|b| b.name.clone()))
}
/// The setting that says how a bot works: "coordinator" or "worker"; unset, the uberbot coordinates and every other bot works itself.
pub fn mode_key(bot: &str) -> String { format!("bot.mode.{bot}") }
pub fn coordinates(mode: &str, uber: bool) -> bool { match mode { "coordinator" => true, "worker" => false, _ => uber } }
