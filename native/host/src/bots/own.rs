//! Work a bot owns (docs/BOT-THREADS.md). A bot's worker thread belongs to no project: its place is the bot itself, written once in its
//! `ThreadCreated` as the project `bot:<bot id>` (like Quick Chats' `chats`, with no `ProjectCreated`). So who owns it survives a restart by the log
//! alone, a thread it launches or delegates is the same bot's, and every list by project lists a bot's threads by the same words.
//!
//! And the coordinator's harness: a bot in coordinator mode (the uberbot, unless the person says otherwise) keeps its own chat free. What takes
//! long (browser, shell, web research, writing files, CAD, waiting) is not among its tools, and a call that comes all the same is refused with the one
//! `thread_launch` that does it. Pure functions: the MCP gate (agents/mcp/gate.rs), the agents' starts and the sidebar decide by them alike.
use crate::agents::providers::Denied;
use serde_json::{json, Value};

pub use crate::state::botplace::{coordinates, mode_key, owned, owner, place};

/// What a bot's launch names as its project when it means itself: nothing, its own name or id, or its place.
pub fn means_self(asked: &str, bot: &str, name: &str) -> bool {
    let a = asked.trim(); let a = a.strip_prefix('@').unwrap_or(a);
    a.is_empty() || a == bot || a == place(bot) || (!name.is_empty() && a.eq_ignore_ascii_case(name))
}

/// The folder a bot's thread works in: `<bots root>/<bot>/threads/<thread>`. None for an id that is no folder name.
pub fn folder(home: &std::path::Path, bot: &str, thread: &str) -> Option<std::path::PathBuf> {
    (super::rpc::safe_id(bot) && super::rpc::safe_id(thread)).then(|| super::relocate::root(home).join(bot).join("threads").join(thread))
}

/// What a bot's repository leaves alone: the folders of its own threads (`hub_id("t", ..)`), and nothing else a bot keeps in a `threads` folder.
pub const THREADS: &str = "/threads/t[-0-9]*/";
fn git_init(d: &std::path::Path) -> bool {
    let e = match crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(["init", "-q"]).current_dir(d).output() { Ok(o) if o.status.success() => return true, Ok(o) => String::from_utf8_lossy(&o.stderr).trim().to_string(), Err(e) => e.to_string() };
    eprintln!("bots: git init in {} failed: {e}", d.display()); false
}
/// A bot's folder as a repository that leaves its threads' folders alone (`THREADS`). One with no commit fails every `git add -A` around it: Changes, Commit
/// and Revert in the bot's chat. One with no `.git` is the bot's own files to git, and Revert and Discard there delete them. Err: it is a repository, and
/// the line is not in it.
pub fn repo(dir: &std::path::Path) -> Result<(), String> {
    if !dir.join(".git").exists() && !git_init(dir) { return Ok(()) } // (no repository: nothing there takes them in)
    crate::files::syncsafe::keep_line_out_of_git(&dir.join(".git"), THREADS).map_err(|e| format!("the bot's repository {} could not be told to leave its threads' folders alone: {e}", dir.display()))
}
/// The move's marker (relocate.rs) is the hub's, not a change of the bot's: out of its Changes, where a Discard took it away. A repository that has it in a
/// commit or staged keeps it as it is: git refuses to add a file by name that it has and is told to ignore.
pub fn leave_marker(dir: &std::path::Path) {
    use super::relocate::MARKER; let line = format!("/{MARKER}");
    if !dir.join(MARKER).exists() || !dir.join(".git").is_dir() || std::fs::read_to_string(dir.join(".git/info/exclude")).is_ok_and(|s| s.lines().any(|l| l == line)) { return }
    let held = crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(["ls-files", "--", MARKER]).current_dir(dir).output();
    if !held.is_ok_and(|o| o.status.success() && o.stdout.is_empty()) { return }
    if let Err(e) = crate::files::syncsafe::keep_line_out_of_git(&dir.join(".git"), &line) { eprintln!("bots: {}: {MARKER} could not be left out of its changes: {e}", dir.display()) }
}
/// Whether an entry of the index (`git ls-files -s`) is a thread's folder (a repository git holds as one entry) or a file in one.
fn of_a_thread(mode: &[u8], path: &[u8]) -> bool {
    let Some(p) = path.strip_prefix(b"threads/") else { return false }; let (name, inside) = match p.iter().position(|b| *b == b'/') { Some(i) => (&p[..i], true), None => (p, false) };
    (inside || mode == b"160000") && matches!(name, [b't', b'-' | b'0'..=b'9', ..])
}
/// The threads' folders out of the bot's index: a Commit in its chat from before `THREADS` was there took them in, and git goes on with what it has, told to
/// leave it alone or not: Changes shows it, Revert deletes such files, and the way back from that is refused. The files stay; the next Commit there leaves them out.
pub fn untrack(dir: &std::path::Path) -> Result<(), String> {
    use std::{io::Write, process::Stdio};
    if !dir.join("threads").is_dir() || !dir.join(".git").is_dir() || !std::fs::read_to_string(dir.join(".git/info/exclude")).is_ok_and(|s| s.lines().any(|l| l == THREADS)) { return Ok(()) }
    let run = |a: &[&str], feed: &[u8]| -> std::io::Result<Vec<u8>> {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(a).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let fed = c.stdin.take().map_or(Ok(()), |mut i| i.write_all(feed)); let o = c.wait_with_output()?;
        if !o.status.success() { return Err(std::io::Error::other(String::from_utf8_lossy(&o.stderr).trim().to_string())) } fed.map(|()| o.stdout)
    };
    let held = run(&["ls-files", "-s", "-z", "--", "threads"], b"").map_err(|e| e.to_string())?; let mut out = vec![];
    for e in held.split(|b| *b == 0) { if let Some(t) = e.iter().position(|b| *b == b'\t') { if of_a_thread(e.split(|b| *b == b' ').next().unwrap_or_default(), &e[t + 1..]) { out.extend_from_slice(&e[t + 1..]); out.push(0) } } }
    if out.is_empty() { Ok(()) } else { run(&["update-index", "--force-remove", "-z", "--stdin"], &out).map(|_| ()).map_err(|e| e.to_string()) }
}
/// `folder`, made, once the bot's repository leaves it alone: a repository of its own, so its files are never the bot's repository's.
pub fn make(home: &std::path::Path, bot: &str, thread: &str) -> Result<std::path::PathBuf, String> {
    let d = folder(home, bot, thread).ok_or("the bot has no folder of its own")?; let b = super::relocate::root(home).join(bot);
    let dir = |d: &std::path::Path| std::fs::create_dir_all(d).map_err(|e| format!("could not make the folder {}: {e}", d.display()));
    dir(&b)?; repo(&b)?; dir(&d)?; git_init(&d); Ok(d)
}

// ---- the coordinator's harness ----------------------------------------------------------------------------------------------

/// The agent program's own tools a coordinator's chat starts without, by each program's own switches (`Denied`).
pub const NATIVE: Denied = Denied { shell: true, write: true, search: true, fetch: true };

/// What a coordinator's chat may call of Backplane's tools: reading, triage, messages, memory, plans, launches. Everything else is work for a
/// thread, a tool added later too until it is named here.
const LIGHT: &[&str] = &[
    "thread_launch", "thread_list", "thread_read", "thread_send", "thread_reply", "thread_update", "thread_settle", "thread_interrupt",
    "delegate_task", "task_status", "task_cancel", "swarm_create", "swarm_control",
    "bot_whoami", "bot_list", "bot_send", "bot_create", "room_list", "room_create", "room_keep", "room_post", "room_read", "room_join", "room_leave",
    "memory_save", "memory_recall", "memory_forget", "memory_list", "memory_search", "memory_zoom",
    "space_set", "space_get", "space_page", "routine_list", "routine_set", "routine_delete",
    "project_list", "project_create", "project_state_set", "plane_read", "notify_person", "remind_person", "tell_person", "close_loop", "person_timezone", "voice_dictionary_add",
    "told_check", "told_mark", "task_board_list", "task_board_add", "task_board_update", "task_board_remove", "task_board_import",
    "mail", "mail_list", "mail_read", "mail_search", "mail_tag", "mail_snooze", "mail_done", "mail_dispose", "mail_context", "decide", "escalate", "charter_set",
    "gmail_search", "gmail_read", "gmail_send", "gmail_draft", "calendar_events", "calendar_create", "calendar_update", "calendar_delete", "google_accounts",
    "plan_get", "plan_propose", "plan_update", "plan_approve", "plan_route", "plan_stop", "plan_verify",
    "wake_on", "wake_list", "wake_cancel", "lock_acquire", "lock_cancel", "lock_list", "lock_release", "work_list", "work_cancel", "work_unwatch",
    "widget_set", "widget_list", "widget_delete", "skill_list", "skill_add", "skill_update", "skill_remove",
    "mcp_list", "mcp_add", "mcp_update", "mcp_remove", "mcp_test", "mcp_import", "settings_inspect", "settings_propose", "secret_list", "secret_request",
    "account_list", "model_list", "machine_list", "orchestrator_capabilities", "harness_guide", "tool_search",
    "files_list", "files_read", "files_show", "file_share", "viewer_show", "mech_tab", "link_open", "review_comment", "review_comments",
    "kicad_ipc_status", "altium_status", "solidcraft_status", "ask_user", "permission_prompt",
];
/// The agent programs' own tools a permission prompt may let through in a coordinator's chat: looking and asking.
const LIGHT_NATIVE: &[&str] = &["Read", "Glob", "Grep", "LS", "TodoWrite", "TodoRead", "ToolSearch", "Skill", "AskUserQuestion", "ExitPlanMode", "EnterPlanMode", "ListMcpResourcesTool", "ReadMcpResourceTool"];

/// A tool that holds the chat: what kind of work it is, None for one that answers at once (`LIGHT`). `tool`: a Backplane tool, or what a permission
/// prompt asks for: a program's own tool or `mcp__<server>__<tool>`.
pub fn heavy(tool: &str) -> Option<&'static str> {
    if let Some(t) = tool.strip_prefix("mcp__backplane__") { return heavy(t) }
    if tool.starts_with("mcp__pcbparts__") { return Some("parts research") }
    // the person's own servers: a few look-ups a turn, counted where the call is made (`LOOKUPS`)
    if tool.starts_with("mcp__") { return None }
    if tool.is_empty() || LIGHT.contains(&tool) || LIGHT_NATIVE.contains(&tool) || crate::bots::focus_tools::TOOL_NAMES.contains(&tool) { return None }
    const KIND: &[(&str, &str)] = &[("preview_", "browser work"), ("task_run", "browser work"), ("terminal_", "shell work"), ("work_", "shell work"), ("Bash", "shell work"), ("kicad_", "board work"),
        ("altium_", "board work"), ("tscircuit_", "board work"), ("gerber_", "board work"), ("design_review", "board work"), ("solidcraft_", "CAD work"), ("blender_", "rendering"), ("sexcrandr_", "rendering"),
        ("viewer_render", "rendering"), ("files_", "file work"), ("Write", "file work"), ("Edit", "file work"), ("MultiEdit", "file work"), ("NotebookEdit", "file work"), ("Web", "web research"), ("thread_wait", "waiting")];
    Some(match tool { "code_run" | "secret_run" => "shell work", _ => KIND.iter().find(|(p, _)| tool.starts_with(p)).map_or("work for a thread", |(_, k)| *k) })
}
/// How many calls to the person's own MCP servers one turn of a coordinator's chat makes: a look-up is quick, research is not.
pub const LOOKUPS: usize = 3;

/// The refusal: why, and the one call that does it. `ask`: the person's message this turn answers.
pub fn refusal(tool: &str, kind: &str, ask: &str) -> Value {
    if kind == "waiting" {
        return json!({"error": "This chat does not wait for a thread: it would be busy until then. End your turn; the thread's report comes to you by itself.", "errorCode": "coordinator_waits"});
    }
    let ask = ask.trim();
    let prompt: String = if ask.is_empty() { "<the whole task, with every detail it needs>".into() } else { ask.chars().take(4000).collect() };
    json!({
        "error": format!("{tool} is {kind}, and you coordinate: this chat stays free for the person, so it runs no long work. Start one thread for it now with thread_launch, say in a line that it is on its way, and end your turn. Leave `project` out for work of no project: the thread is then your own, with every tool (browser, web, shell, files). Its report comes back to you."),
        "errorCode": "coordinator_delegates",
        "next": {"tool": "thread_launch", "arguments": {"title": crate::agents::rules::title_of(&prompt), "prompt": prompt}},
    })
}

/// What a coordinator's instructions say of it: the tools it is without are named here, since a tool taken away is not seen to be refused.
pub const COORDINATOR: &str = "\n# You coordinate\n\nThe harness keeps this chat free for the person: it has no shell, web search, browser, file writes or CAD here, and does not wait on threads. For anything that takes more than a quick look, call `thread_launch` once, tell the person in a line what is on its way (link it), and end your turn. Work on a project: name its `project`. Anything else (travel, shopping, research, errands, work across projects): leave `project` out, and the thread is your own, listed under you, with the browser, web, shell and files. Put everything it needs in `prompt`: it sees nothing of this chat. Its report comes back to you.\n";

/// What a bot's worker is told: whose it is, where it works and where its answer goes.
pub fn worker_brief(bot: &str, folder: &str) -> String {
    format!("\n# You work for {bot}\n\n{bot}, one of the person's bots, started this thread for work that belongs to no project. Do the work here yourself, to its end. Your folder is `{folder}`: keep files there, and touch a project's files only when the task names that project. Your last message is what {bot} reads: say what you found or did, with links and full paths. Before you buy, book, send or publish anything, stop and ask the person here (`ask_user`).\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_place_names_its_bot_here_and_on_a_linked_machine() {
        assert_eq!((place("b1"), owner("bot:b1"), owner("L~bot:b1")), ("bot:b1".into(), Some("b1".into()), Some("L~b1".into())));
        for p in ["", "p1", "chats", "bot:", "L~p1", "L~chats", "robot:b1"] { assert_eq!(owner(p), None, "{p}") }
        assert!(owned("bot:b1") && owned("L~bot:b1") && !owned("chats") && !owned("robot:b1"));
    }
    #[test] fn a_launch_that_names_no_project_or_the_bot_itself_is_the_bots_own() {
        for a in ["", "  ", "b1", "bot:b1", "Bub", "bub", "@bub"] { assert!(means_self(a, "b1", "Bub"), "{a:?}") }
        for a in ["backplane", "b2", "bot:b2", "bubble"] { assert!(!means_self(a, "b1", "Bub"), "{a:?}") }
        assert!(!means_self("x", "b1", ""));
    }
    #[test] fn only_the_uberbot_coordinates_until_the_person_says_otherwise() {
        assert!(coordinates("", true) && !coordinates("", false) && coordinates("coordinator", false) && !coordinates("worker", true));
    }
    #[test] fn what_holds_the_chat_is_heavy_and_what_triages_is_not() {
        for t in ["preview_open", "preview_click", "terminal_open", "work_run", "secret_run", "code_run", "kicad_edit", "solidcraft_batch", "blender_render", "files_write", "viewer_render", "thread_wait"] { assert!(heavy(t).is_some(), "{t}") }
        for t in ["thread_launch", "thread_send", "thread_read", "thread_list", "delegate_task", "task_status", "swarm_create", "plane_read", "bot_send", "room_post", "memory_save", "memory_recall", "routine_set", "notify_person", "tell_person",
            "ask_user", "files_read", "files_list", "machine_list", "project_list", "model_list", "tool_search", "harness_guide", "wake_on", "settings_inspect", "link_open", "viewer_show", "kicad_ipc_status", "permission_prompt"] { assert_eq!(heavy(t), None, "{t}") }
    }
    #[test] fn a_tool_nobody_named_is_a_threads_work() {
        for t in ["work_watch", "order_review", "fab_profile", "a_tool_of_next_year", "exec_command", "mcp__pcbparts__jlc_search", "mcp__backplane__work_run", "Bash", "WebSearch", "WebFetch", "Write", "Edit"] { assert!(heavy(t).is_some(), "{t}") }
        for t in ["mcp__backplane__thread_launch", "mcp__notes__search", "Read", "Grep", "AskUserQuestion"] { assert_eq!(heavy(t), None, "{t}") }
        // every tool of the bots, their mail, the person's Google account, plans, wakes, skills and servers is a coordinator's
        for l in [crate::bots::tools::NAMES, crate::bots::ledger::NAMES, &crate::bots::swarm::NAMES, &crate::bots::mail::tools::OWN, &crate::google::tools::NAMES, crate::plan::NAMES, crate::push::widgets::NAMES, crate::skillx::tools::NAMES, crate::mcpx::tools::NAMES] {
            for t in l { assert_eq!(heavy(t), None, "{t}") }
        }
    }
    #[test] fn a_refusal_is_one_call_from_done() {
        let r = refusal("preview_open", "browser work", "find me 3 Airbnbs in Lisbon, May 3-9");
        assert_eq!(r["next"]["tool"], "thread_launch"); assert_eq!(r["next"]["arguments"]["prompt"], "find me 3 Airbnbs in Lisbon, May 3-9");
        assert!(r["next"]["arguments"].get("project").is_none() && r["next"]["arguments"]["title"].as_str().is_some_and(|t| !t.is_empty()));
        assert!(refusal("thread_wait", "waiting", "x").get("next").is_none());
    }
}
