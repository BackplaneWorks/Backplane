//! Small pure rules the turn machine uses, each named after def it follows (src/core/hub,
//! steer, prompt). Property tests sit beside them.
use serde_json::{json, Value};

/// Steer.head / Steer.tail: a message sent into a streaming reply posts the text up to its last line break first
/// ("" when it has none: an unfinished first line is not cut) and the rest keeps streaming.
pub fn steer_head(text: &str) -> String { match text.rfind('\n') { Some(i) => text[..=i].to_string(), None => String::new() } }
pub fn steer_tail(text: &str) -> String { match text.rfind('\n') { Some(i) => text[i + 1..].to_string(), None => text.to_string() } }

/// Hub.hash: acc = (acc * m + c) mod 2^32 over the code points.
pub fn hub_hash(s: &str, m: u64, seed: u64) -> u64 { s.chars().fold(seed, |acc, c| (acc * m + c as u64) % (1u64 << 32)) }
fn hex(w: usize, n: u64) -> String { let s = format!("{n:x}"); let s = if s.len() < w { format!("{}{s}", "0".repeat(w - s.len())) } else { s }; s[s.len() - w..].to_string() }
/// Hub.uuid: a v4-shaped command id from the time and a hash of what makes it unique (the thread and the message).
pub fn hub_uuid(now: u64, key: &str) -> String {
    let (a, b) = (hub_hash(key, 31, 7), hub_hash(key, 131, 3));
    format!("{}-{}-4{}-8{}-{}{}", hex(8, now), hex(4, a), hex(3, a / 65536), hex(3, b), hex(4, b / 4096), hex(8, a + b))
}

/// Claude.user.u: the user line with the command's uuid first (Claude.tag).
pub fn user_line(text: &str, uuid: &str) -> String {
    let mut o = serde_json::Map::new();
    if !uuid.is_empty() { o.insert("uuid".into(), json!(uuid)); }
    o.insert("type".into(), json!("user")); o.insert("message".into(), json!({"role":"user","content":[{"type":"text","text":text}]}));
    Value::Object(o).to_string()
}
/// Claude.interrupt
pub fn interrupt_line(rid: &str) -> String { json!({"type":"control_request","request_id":rid,"request":{"subtype":"interrupt"}}).to_string() }

/// Hub.title.of: a thread still called "New thread" takes its first line, 60 characters at most.
pub fn title_of(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim().to_string();
    if line.chars().count() > 60 { format!("{}...", line.chars().take(57).collect::<String>()) } else { line }
}

/// Claude.permission
pub fn permission(runtime: &str, interaction: &str) -> &'static str {
    if interaction == "plan" { return "plan" }
    match runtime { "approval-required" => "default", "auto-accept-edits" => "acceptEdits", "auto" => "auto", _ => "bypassPermissions" }
}

/// Environment variable Claude Code reads for its per-MCP-tool-call timeout (ms).
pub const MCP_TOOL_TIMEOUT_VAR: &str = "MCP_TOOL_TIMEOUT";
/// Default Claude MCP tool timeout (24 h in ms), matching Codex's `TOOL_TIMEOUT_SEC = 86_400`.
/// Claude Code's 60 s default otherwise cuts long `kicad_edit` and other hub MCP calls; the
/// hub's own per-call budgets still bound execution.
pub const MCP_TOOL_TIMEOUT_MS: &str = "86400000";

/// Environment passed to a Claude Code turn process (`agents/mod.rs`).
///
/// - Default CLI login (`!person`, empty `acct_env`) and person turns (`person`) receive
///   `MCP_TOOL_TIMEOUT=86400000` whenever the host environment did not set a non-empty
///   `MCP_TOOL_TIMEOUT` explicitly (mirroring Codex's `tool_timeout_sec = 86400`).
/// - Named-account turns keep `acct_env` (which already carries `MCP_TOOL_TIMEOUT`) plus
///   `kicad_env`, falling back to `MCP_TOOL_TIMEOUT=86400000` if neither `acct_env` nor
///   the host environment set a non-empty value.
/// - Person turns omit `acct_env` and `kicad_env` (matching `SIDE-BY-SIDE.md` isolation).
pub fn claude_env(
    person: bool,
    acct_env: &[(String, String)],
    kicad_env: &[(String, String)],
    host_mcp_timeout: Option<&str>,
) -> Vec<(String, String)> {
    let mut env = if person {
        Vec::new()
    } else {
        let mut v = Vec::with_capacity(acct_env.len() + kicad_env.len() + 1);
        v.extend_from_slice(acct_env);
        v.extend_from_slice(kicad_env);
        v
    };
    let has_env = env.iter().any(|(k, v)| k == MCP_TOOL_TIMEOUT_VAR && !v.trim().is_empty());
    if !has_env {
        env.retain(|(k, _)| k != MCP_TOOL_TIMEOUT_VAR);
        if host_mcp_timeout.is_none_or(|v| v.trim().is_empty()) {
            env.push((MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into()));
        }
    }
    env
}

/// Claude.args then Hub.agent_args: effort, thinking, plugins and the MCP config follow.
pub struct ArgsIn<'a> { pub model: &'a str, pub session: &'a str, pub runtime: &'a str, pub interaction: &'a str, pub prompt: &'a str, pub dirs: &'a [String], pub effort: &'a str, pub think: bool, pub plugins: &'a [String], pub mcp_url: &'a str, /** the --mcp-config JSON (mcpx gen::claude); empty: Backplane's own and pcbparts */ pub mcp_json: &'a str, /** tools Claude is told not to use */ pub disallowed: &'a [String], /** the speed dial's mode (agents/speed.rs): "fast" turns Claude Code's fast mode on */ pub speed: &'a str }
pub fn claude_args(a: &ArgsIn) -> Vec<String> {
    let s = |x: &str| x.to_string();
    let mut v: Vec<String> = ["-p", "--verbose", "--input-format", "stream-json", "--output-format", "stream-json", "--include-partial-messages", "--permission-mode"].iter().map(|x| s(x)).collect();
    v.push(s(permission(a.runtime, a.interaction)));
    v.push(s("--disallowedTools")); v.push(std::iter::once("Agent,Task".to_string()).chain(a.disallowed.iter().cloned()).collect::<Vec<_>>().join(","));
    v.push(s("--append-system-prompt")); v.push(s(a.prompt));
    if !(a.runtime == "full-access" && a.interaction == "default") && !a.runtime.is_empty() { v.extend(["--permission-prompt-tool", "mcp__backplane__permission_prompt"].iter().map(|x| s(x))); }
    if !a.model.is_empty() { v.push(s("--model")); v.push(s(a.model)); }
    if !a.session.is_empty() { v.push(s("--resume")); v.push(s(a.session)); }
    for d in a.dirs { v.push(s("--add-dir")); v.push(s(d)); }
    if effort_ok(a.effort) { v.push(s("--effort")); v.push(s(a.effort)); }
    // The CLI's default display ("updates") ships the thinking block empty (a signature alone), so a thinking-heavy turn reads as
    // silence in the thread. "summarized" asks for Anthropic's own summary of the thought — the same thinking, already generated
    // and billed, now said in the stream (agents/lines.rs posts it as the turn's thinking rows). Always on, whatever the
    // thinking dial says: the dial decides nothing else for Claude (effort decides the budget).
    v.push(s("--thinking-display")); v.push(s("summarized"));
    for d in a.plugins { v.push(s("--plugin-dir")); v.push(s(d)); }
    v.push(s("--settings")); v.push(super::speed::claude_settings(a.speed));
    v.push(s("--strict-mcp-config"));
    v.push(s("--mcp-config")); v.push(if a.mcp_json.is_empty() { mcp_config(a.mcp_url) } else { a.mcp_json.to_string() });
    v
}
/// Moves `--append-system-prompt <text>` to `--append-system-prompt-file <private file>` (0700 dir, 0600 file,
/// removed when the process ends) so variable-size instructions never sit on argv on any OS.
pub fn prompt_to_run_file(args: &mut [String], dir: &std::path::Path, name: &str) -> std::io::Result<Option<super::proc::RunFile>> {
    flag_to_run_file(args, "--append-system-prompt", "--append-system-prompt-file", dir, name)
}
/// Moves `--system-prompt <text>` to `--system-prompt-file <private file>` (for one-shot Claude calls).
pub fn system_prompt_to_run_file(args: &mut [String], dir: &std::path::Path, name: &str) -> std::io::Result<Option<super::proc::RunFile>> {
    flag_to_run_file(args, "--system-prompt", "--system-prompt-file", dir, name)
}
fn flag_to_run_file(args: &mut [String], flag: &str, file_flag: &str, dir: &std::path::Path, name: &str) -> std::io::Result<Option<super::proc::RunFile>> {
    let Some(i) = args.iter().position(|a| a == flag) else { return Ok(None) };
    if i + 1 >= args.len() { return Ok(None) }
    let dir = std::path::absolute(dir)?;
    let f = super::proc::RunFile::private(&dir, name, &args[i + 1])?;
    args[i] = file_flag.into(); args[i + 1] = f.path().to_string_lossy().into_owned();
    Ok(Some(f))
}
/// Windows: the system prompt goes to Claude in a file (`--append-system-prompt-file`). A command line there holds 32767 characters,
/// npm's `claude.cmd` (cmd.exe) 8191 and Git's sh keeps 8186 of a quoted argument, while the prompt is 13 to 20 thousand; and a batch
/// file's arguments may not hold the prompt's newlines at all.
pub fn prompt_to_file(args: &mut [String], file: &std::path::Path) -> std::io::Result<()> {
    let Some(i) = args.iter().position(|a| a == "--append-system-prompt") else { return Ok(()) };
    if i + 1 >= args.len() { return Ok(()) }
    if let Some(d) = file.parent() { std::fs::create_dir_all(d)?; }
    let tmp = file.with_extension("tmp"); std::fs::write(&tmp, &args[i + 1])?; std::fs::rename(&tmp, file)?;
    args[i] = "--append-system-prompt-file".into(); args[i + 1] = file.to_string_lossy().into_owned();
    Ok(())
}
/// Windows: Backplane's MCP config goes to Claude as a file (`--mcp-config <path>`, which Claude reads as it does inline JSON), so no
/// launcher between the hub and Claude can change it (Git's sh made the JSON an empty argument: proc.rs `unshim`) and its tokens are on no
/// command line. The file is private and goes when the process ends (`proc::RunFile`, held by its waiter). None: no `--mcp-config` to move.
pub fn mcp_to_file(args: &mut [String], dir: &std::path::Path, name: &str) -> std::io::Result<Option<super::proc::RunFile>> { json_to_file(args, "--mcp-config", dir, name) }
/// Windows: an inline JSON argument (`--mcp-config`, `--settings`) goes to Claude as a private file instead, for the reason above.
pub fn json_to_file(args: &mut [String], flag: &str, dir: &std::path::Path, name: &str) -> std::io::Result<Option<super::proc::RunFile>> {
    let Some(i) = args.iter().position(|a| a == flag) else { return Ok(None) };
    if i + 1 >= args.len() || !args[i + 1].trim_start().starts_with('{') { return Ok(None) }
    // absolute: the process starts in the project's folder, not the hub's
    let dir = std::path::absolute(dir)?;
    let f = super::proc::RunFile::private(&dir, name, &args[i + 1])?;
    args[i + 1] = f.path().to_string_lossy().into_owned();
    Ok(Some(f))
}
/// AG.Effort.of("claude", e): any explicit effort token Claude Code accepts (`low`, `medium`, `high`,
/// `xhigh`, `max`, or future CLI-advertised levels), leaving empty / `auto` / `default` / `off` / `none` unset.
pub fn effort_ok(e: &str) -> bool {
    !matches!(e, "" | "auto" | "default" | "off" | "none") && crate::present::keys::is_valid_effort(e)
}
/// The MCP servers Claude is given: Backplane's own, and pcbparts (a free parts-search MCP).
pub fn mcp_config(url: &str) -> String { format!("{{\"mcpServers\":{{\"backplane\":{{\"type\":\"http\",\"url\":{}}},\"pcbparts\":{{\"type\":\"http\",\"url\":\"https://pcbparts.dev/mcp\"}}}}}}", serde_json::to_string(url).unwrap_or_default()) }
/// Agent.key: what a process was started with; a turn asking for another restarts it.
pub fn agent_key(model: &str, runtime: &str, interaction: &str, think: bool) -> String { format!("{model}|{runtime}|{interaction}{}", if think { "|think" } else { "" }) }

use crate::plat::time::local_tm;
/// Rec.cut: "Backplane restarted at 06:04 during this turn." in the person's zone.
pub fn clock(zone: &str, at: u64) -> String { let tm = local_tm(zone, at); format!("{:02}:{:02}", tm.tm_hour, tm.tm_min) }
/// A coming time for the timeline: "15:40" today, "Nov 8 15:40" on another day.
pub fn when(zone: &str, at: u64, now: u64) -> String {
    let (a, n) = (local_tm(zone, at), local_tm(zone, now));
    if (a.tm_year, a.tm_yday) == (n.tm_year, n.tm_yday) { return format!("{:02}:{:02}", a.tm_hour, a.tm_min) }
    format!("{} {} {:02}:{:02}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][a.tm_mon.clamp(0, 11) as usize], a.tm_mday, a.tm_hour, a.tm_min)
}
pub fn restart_cut(zone: &str, at: u64) -> String { format!("Backplane restarted at {} during this turn.", clock(zone, at)) }
/// A thread at rest whose agent's background work a restart stopped (agents/mod.rs `recover`).
pub fn restart_bg(zone: &str, at: u64, titles: &[String]) -> String { format!("Backplane restarted at {} and stopped this thread's background work: {}.", clock(zone, at), titles.join(", ")) }
/// Carry.cut
pub const CARRY_CUT: &str = "If a tool call was running when it stopped, its result was lost, and what it started may still be running or have partly run: check its effect before running it again.";
/// Rec.quote / Rec.unanswered: what went unanswered when the hub restarted.
pub fn rec_quote(x: &str) -> String { let l = x.split('\n').next().unwrap_or("").trim(); if l.is_empty() { String::new() } else { format!(": \u{201C}{l}\u{201D}") } }
pub fn unanswered(kind: &str, tool: &str, detail: &str) -> String {
    match kind { "input" => format!(" Its question was not answered{}", rec_quote(detail)), "approval" => format!(" Its request to use {tool} was not answered{}", rec_quote(detail)), "plan" => " Its plan was not answered.".into(), _ => " Its request was not answered.".into() }
}
/// Exit.why: a SIGKILL (137) is most likely the kernel taking the process for memory; a SIGTERM (143) is the computer shutting down or logging
/// out (or something stopping the agent from outside), which a person reading "exited with code 143" cannot tell from a failed design.
pub fn exit_why(code: i32) -> String {
    match code {
        137 => "agent was killed (signal 9, likely out of memory)".into(),
        143 => "agent was stopped from outside (signal 15, as when the computer shuts down or logs out). Retry goes on from here.".into(),
        _ => format!("agent exited with code {code}"),
    }
}

/// The look mark for a stop the person pressed (`turn.interrupt`): written after the stop, so `state::visible::looked` holds and the thread
/// stays on its project, not in Needs you with a red Stopped.
pub fn stop_seen(thread: &str, now: u64) -> Value { json!({"$":"SettingSet","key":format!("sidebar.looked.{thread}"),"value":now.to_string(),"at":now}) }

/// Err.scrub: the text with its secrets dropped (token=/key=/secret=/password= values, Bearer tokens, key-shaped words).
pub fn err_scrub(s: &str) -> String {
    const KEYS: [&str; 5] = ["token=", "key=", "secret=", "password=", "Bearer "];
    const STARTS: [&str; 10] = ["sk-", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "AIza"];
    let cs: Vec<char> = s.chars().collect(); let at = |i: usize, k: &str| k.chars().enumerate().all(|(j, c)| cs.get(i + j) == Some(&c));
    let sec = |c: char| c.is_ascii_alphanumeric() || "_-.+/".contains(c);
    let (mut out, mut i, mut edge) = (String::new(), 0, true);
    while i < cs.len() {
        let hit = KEYS.iter().find(|k| at(i, k)).or_else(|| if edge { STARTS.iter().find(|k| at(i, k)) } else { None });
        match hit { Some(k) => { out.push_str(k); out.push('…'); i += k.chars().count(); while i < cs.len() && sec(cs[i]) { i += 1 } edge = false }
                    None => { out.push(cs[i]); edge = !cs[i].is_ascii_alphanumeric(); i += 1 } }
    }
    out
}
/// Exit.say: `<Exit.why's words, else dflt> (exit N | signal N)` and the scrubbed tail of stderr (the last 2048 bytes are kept by the caller).
/// Claude Code's own words when its OAuth refresh lock is taken ("Failed to refresh OAuth token: another Claude Code process is refreshing it", "... is holding the refresh lock").
pub fn sign_in_locked(text: &str) -> bool { let l = text.to_lowercase(); l.contains("another claude code process") && (l.contains("refreshing it") || l.contains("refresh lock")) }
/// A turn that failed on that lock says what it is (#1109): a CLI stopped in the middle of its refresh leaves the lock behind, and every later start on that account fails the
/// same way until it is gone. Backplane never touches the lock itself (its format is Claude Code's own): it says so, once, in plain words. Other text is returned as it is.
pub fn sign_in_lock_say(text: String) -> String {
    if !sign_in_locked(&text) || text.starts_with(SIGN_IN_LOCK) { return text }
    format!("{SIGN_IN_LOCK}: Claude Code would not refresh this account's sign-in because another Claude Code process holds its refresh lock. If no other Claude Code is using this account, the lock was left by a process stopped in the middle of its refresh: sign in to the account again, then send a message (a restart does not clear it). Claude Code said: {}", text.trim())
}
pub const SIGN_IN_LOCK: &str = "Stale sign-in lock in this Claude account";
pub fn exit_say(dflt: &str, code: i32, tail: &str) -> String {
    let why = if code == 137 { "agent was killed (signal 9, likely out of memory)" } else { "" };
    let c = if code >= 128 { format!("signal {}", code - 128) } else { format!("exit {code}") };
    let tl = err_scrub(tail); let tl = tl.trim();
    format!("{} ({c}){}", if why.is_empty() { dflt } else { why }, if tail.trim().is_empty() { String::new() } else { format!(": {tl}") })
}
/// `exit_why(code)` with the scrubbed stderr tail appended when non-empty (so Codex/Claude start or resume failures surface their error).
pub fn exit_why_stderr(code: i32, tail: &str) -> String {
    let base = exit_why(code);
    let tl = err_scrub(tail);
    let tl = tl.trim();
    if tl.is_empty() { base } else { format!("{}: {tl}", base.trim_end_matches('.')) }
}


/// Rules.block: the standing rules ("rule.<id>" settings, oldest first then by id) that apply to a thread: on, for every bot or this thread's bot, for every project or
/// this thread's project. "" when none.
pub fn rules_for(st: &std::collections::HashMap<String, String>, bot: &str, project: &str) -> Vec<Value> {
    let mut rs: Vec<(u64, String, Value)> = st.iter().filter(|(k, _)| k.starts_with("rule.")).filter_map(|(k, v)| {
        let o: Value = serde_json::from_str(v).ok()?; if !o.is_object() { return None }
        let id = o.get("id").and_then(Value::as_str).filter(|i| !i.is_empty()).map(str::to_string).unwrap_or_else(|| k[5..].to_string());
        Some((o.get("at").and_then(Value::as_u64).unwrap_or(0), id, o)) }).collect();
    rs.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let g = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    rs.into_iter().filter_map(|(_, id, mut o)| {
        let on = o.get("on").and_then(Value::as_bool).unwrap_or(true); let (rb, rp) = (g(&o, "bot"), g(&o, "project"));
        if !(on && (rb.is_empty() || rb == bot) && (rp.is_empty() || rp == project)) { return None }
        o["id"] = json!(id); Some(o) }).collect()
}
pub fn rules_block(st: &std::collections::HashMap<String, String>, bot: &str, project: &str) -> String {
    let g = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut lines = String::new();
    for o in &rules_for(st, bot, project) {
        let (tool, word, enforce) = (g(o, "tool"), g(o, "word"), o.get("enforce").and_then(Value::as_bool).unwrap_or(false));
        let tail = if tool.is_empty() { String::new() } else if enforce { if word.is_empty() { format!(" (enforced: {tool} is refused)") } else { format!(" (enforced: {tool} is refused unless the person's latest message says \"{word}\")") } } else { format!(" (when using {tool})") };
        lines += &format!("- {}{tail}\n", g(o, "text"));
    }
    if lines.is_empty() { String::new() } else { format!("<rules>\nStanding rules from the person. Follow them; the enforced ones are checked by Backplane.\n{lines}</rules>") }
}
/// Rules.strip: a tool name without its `mcp__<server>__` prefix: the characters since the last pair of underscores.
pub fn strip_mcp(s: &str) -> String {
    let (mut cur, mut under) = (String::new(), false);
    for c in s.chars() { if under { if c == '_' { cur.clear(); under = false } else { cur.push(c); under = false } } else { cur.push(c); under = c == '_' } }
    cur
}
/// Rules.tool.match: the rule's patterns (split on spaces, commas, tabs, newlines) name the tool: exact, or a prefix before a final `*`, as given or without the MCP prefix.
pub fn tool_matches(pattern: &str, name: &str) -> bool {
    let bare = strip_mcp(name);
    let one = |p: &str, n: &str| p == n || (p.ends_with('*') && n.starts_with(&p[..p.len() - 1]));
    pattern.split(|c: char| c == ' ' || c == ',' || c == '\t' || c == '\n').filter(|p| !p.is_empty()).any(|p| one(p, name) || one(p, &bare))
}
/// Rules.word.in: the word is in the text as a whole word (no letter or digit on either side), in any case.
pub fn word_in(word: &str, text: &str) -> bool {
    if word.is_empty() { return false }
    let (w, t) = (word.to_lowercase(), text.to_lowercase()); let tc: Vec<char> = t.chars().collect(); let wc: Vec<char> = w.chars().collect();
    (0..tc.len()).any(|i| i + wc.len() <= tc.len() && tc[i..i + wc.len()] == wc[..] && (i == 0 || !tc[i - 1].is_ascii_alphanumeric()) && (i + wc.len() == tc.len() || !tc[i + wc.len()].is_ascii_alphanumeric()))
}
/// Rules.refusal: "" when the call is allowed; else why not. An enforced rule that applies, names the tool, and is not unlocked by the person's latest message (a message of theirs, not one
/// delivered from a room, bot, routine, webhook or space: those start with "[") refuses it.
pub fn refusal(rules: &[Value], tool: &str, last: &str) -> String {
    if tool.is_empty() { return String::new() }
    let g = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    for o in rules {
        let (rt, word) = (g(o, "tool"), g(o, "word"));
        if !(o.get("enforce").and_then(Value::as_bool).unwrap_or(false) && !rt.is_empty() && tool_matches(&rt, tool)) { continue }
        if !word.is_empty() && !last.trim().starts_with('[') && word_in(&word, last) { continue }
        let tail = if word.is_empty() { format!("{tool} is not allowed here.") } else { format!("{tool} needs the person's word \"{word}\" in their latest message.") };
        return format!("Refused by a standing rule ({}): \"{}\". {tail}", g(o, "id"), g(o, "text"));
    }
    String::new()
}
/// Rules.agent: a turn's text with the thread's rules before it.
pub fn rules_agent(block: &str, text: &str) -> String { if block.is_empty() { text.to_string() } else { format!("{block}\n\n{text}") } }

#[cfg(test)]
mod tests {
    #[test] fn claudes_mcp_key_is_in_a_private_file_not_argv() {
        let canary = "CANARY0123456789abcdef"; let url = format!("http://127.0.0.1:9/mcp/t1.2?k={canary}");
        let mut a = claude_args(&ArgsIn { model: "", session: "", runtime: "auto", interaction: "default", prompt: "P", dirs: &[], effort: "", think: false, plugins: &[], mcp_url: &url, mcp_json: "", disallowed: &[], speed: "" });
        assert!(a.iter().any(|x| x.contains(canary)), "inline before it is moved");
        let g = crate::plat::tmp::dir("f009"); let d = g.join("mcp"); // a fresh subfolder: mcp_to_file makes it 0700 itself
        let f = mcp_to_file(&mut a, &d, "t1-2.mcp.json").unwrap().expect("moved");
        assert!(!a.iter().any(|x| x.contains(canary)), "{a:?}");
        let i = a.iter().position(|x| x == "--mcp-config").unwrap(); assert_eq!(a[i + 1], f.path().to_string_lossy());
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f.path()).unwrap()).unwrap(); assert_eq!(v["mcpServers"]["backplane"]["url"], url.as_str());
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(f.path()).unwrap().permissions().mode() & 0o777, 0o600); assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700); }
        let p = f.path().to_path_buf(); drop(f); assert!(!p.exists(), "removed when the process ends"); let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_refresh_lock_failure_is_called_a_stale_sign_in_lock_once() { // #1109
        use super::*;
        for m in ["Failed to refresh OAuth token: another Claude Code process is refreshing it", "OAuth access token could not be refreshed: another Claude Code process is holding the refresh lock"] {
            let said = sign_in_lock_say(m.to_string()); assert!(said.starts_with(SIGN_IN_LOCK) && said.ends_with(m), "{said}");
            assert_eq!(sign_in_lock_say(said.clone()), said, "said once, not wrapped again");
            let exit = sign_in_lock_say(exit_say("claude exited before the turn ended", 1, m)); assert!(exit.starts_with(SIGN_IN_LOCK), "{exit}");
        }
        for m in ["API Error: 401", "Failed to authenticate: OAuth session expired and could not be refreshed", "another process is refreshing it"] { assert_eq!(sign_in_lock_say(m.to_string()), m) }
    }
    #[test] fn exit_say_words_the_exit_and_scrubs_the_tail() {
        use super::*;
        assert_eq!(exit_say("grok exited before the turn ended", 1, ""), "grok exited before the turn ended (exit 1)");
        assert_eq!(exit_say("x", 137, ""), "agent was killed (signal 9, likely out of memory) (signal 9)");
        assert_eq!(exit_say("x", 2, " boom token=abc123 and sk-LIVEKEY99 Bearer zzz \n"), "x (exit 2): boom token=… and sk-… Bearer …");
        assert_eq!(exit_why_stderr(3, ""), "agent exited with code 3");
        assert_eq!(exit_why_stderr(3, "   \n\t "), "agent exited with code 3");
        assert_eq!(exit_why_stderr(1, "  Error: thread/resume failed: no rollout found for thread id abc token=secret\n"),
            "agent exited with code 1: Error: thread/resume failed: no rollout found for thread id abc token=…");
        let sig15 = exit_why_stderr(143, "terminated by signal");
        assert!(sig15.ends_with("Retry goes on from here: terminated by signal") && !sig15.contains(".: "), "{sig15}");
        let lock_exit = sign_in_lock_say(exit_why_stderr(1, "Failed to refresh OAuth token: another Claude Code process is holding the refresh lock"));
        assert!(lock_exit.starts_with(SIGN_IN_LOCK), "{lock_exit}");
    }
    use super::*;
    // law steer_head_tail: head ++ tail is the text, head ends at a line break
    #[test] fn steer_head_and_tail_split_the_text_at_its_last_line_break() {
        for t in ["", "abc", "abc\n", "a\nb", "a\nb\nc", "\n\n", "x\ny\n"] {
            assert_eq!(format!("{}{}", steer_head(t), steer_tail(t)), t);
            assert!(steer_head(t).is_empty() || steer_head(t).ends_with('\n')); assert!(!steer_tail(t).contains('\n'));
        }
        assert_eq!(steer_head("one line"), ""); // an unfinished first line is not cut
    }
    #[test] fn uuids_are_v4_shaped_and_deterministic() {
        let u = hub_uuid(1793842119, "t1/m1"); assert_eq!(u, hub_uuid(1793842119, "t1/m1")); assert_ne!(u, hub_uuid(1793842119, "t1/m2"));
        let p: Vec<&str> = u.split('-').collect(); assert_eq!(p.iter().map(|x| x.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        assert!(p[2].starts_with('4') && p[3].starts_with('8')); assert!(u.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
    }
    #[test] fn the_user_line_carries_the_uuid_first() {
        let l = user_line("hi \"x\"", "U"); assert!(l.starts_with("{\"uuid\":\"U\",\"type\":\"user\"")); let v: Value = serde_json::from_str(&l).unwrap(); assert_eq!(v["message"]["content"][0]["text"], "hi \"x\"");
        assert!(user_line("a", "").starts_with("{\"type\""));
    }
    #[test] fn titles_cut_at_sixty_characters() { assert_eq!(title_of("  hello\nworld"), "hello"); let t = title_of(&"é".repeat(80)); assert_eq!(t.chars().count(), 60); assert!(t.ends_with("...")); assert_eq!(title_of(&"a".repeat(60)).len(), 60); }
    #[test] fn claude_env_sets_mcp_tool_timeout_for_default_login_and_person_turns() {
        let kicad = vec![("KICAD_VAR".to_string(), "1".to_string())];
        let acct = vec![
            ("CLAUDE_CONFIG_DIR".to_string(), "/store/a".to_string()),
            (MCP_TOOL_TIMEOUT_VAR.to_string(), MCP_TOOL_TIMEOUT_MS.to_string()),
        ];

        // Default CLI login: Claude's 60 s default would cut a long kicad_edit.
        let def = claude_env(false, &[], &kicad, None);
        assert!(
            def.contains(&(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into())),
            "Claude's 60 s default would cut a long kicad_edit on Default login: {def:?}"
        );
        assert!(def.contains(&("KICAD_VAR".into(), "1".into())));

        // Person turn: receives MCP_TOOL_TIMEOUT=86400000 without leaking acct_env or kicad_env.
        let person = claude_env(true, &acct, &kicad, None);
        assert_eq!(
            person,
            vec![(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into())],
            "Claude's 60 s default would cut a long kicad_edit on a person turn: {person:?}"
        );

        // Blank host values are treated as unset so Claude never falls back to 60 s.
        for blank in ["", "   "] {
            assert!(
                claude_env(false, &[], &[], Some(blank))
                    .contains(&(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into())),
                "blank host MCP_TOOL_TIMEOUT={blank:?} on Default login"
            );
            assert_eq!(
                claude_env(true, &[], &[], Some(blank)),
                vec![(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into())],
                "blank host MCP_TOOL_TIMEOUT={blank:?} on person turn"
            );
        }

        // Explicit custom host value is preserved on Default login and person turns.
        let custom_def = claude_env(false, &[], &kicad, Some("120000"));
        assert!(!custom_def.iter().any(|(k, _)| k == MCP_TOOL_TIMEOUT_VAR), "{custom_def:?}");
        assert!(custom_def.contains(&("KICAD_VAR".into(), "1".into())));
        assert!(claude_env(true, &[], &[], Some("120000")).is_empty());

        // Named account profile: keeps its timeout once without duplicating it.
        let named = claude_env(false, &acct, &kicad, None);
        assert_eq!(
            named.iter().filter(|(k, _)| k == MCP_TOOL_TIMEOUT_VAR).count(),
            1,
            "{named:?}"
        );
        assert!(named.contains(&(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into())));
        assert!(named.contains(&("CLAUDE_CONFIG_DIR".into(), "/store/a".into())));
        assert!(named.contains(&("KICAD_VAR".into(), "1".into())));

        // Profile env missing or blank MCP_TOOL_TIMEOUT falls back safely without clobbering host custom value.
        let no_tmo = vec![("CLAUDE_CONFIG_DIR".to_string(), "/store/b".to_string())];
        assert!(
            claude_env(false, &no_tmo, &[], None)
                .contains(&(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into()))
        );
        assert!(
            !claude_env(false, &no_tmo, &[], Some("120000"))
                .iter()
                .any(|(k, _)| k == MCP_TOOL_TIMEOUT_VAR)
        );
        let blank_acct = vec![(MCP_TOOL_TIMEOUT_VAR.to_string(), String::new())];
        assert!(claude_env(false, &blank_acct, &[], Some("120000")).is_empty());
        assert_eq!(
            claude_env(false, &blank_acct, &[], None),
            vec![(MCP_TOOL_TIMEOUT_VAR.into(), MCP_TOOL_TIMEOUT_MS.into())]
        );
    }
    #[test] fn modes_map_to_claudes_permission_flags() {
        assert_eq!(permission("full-access", "default"), "bypassPermissions"); assert_eq!(permission("approval-required", "default"), "default"); assert_eq!(permission("full-access", "plan"), "plan");
        let mk = |m: &'static str, s: &'static str, r: &'static str| ArgsIn { model: m, session: s, runtime: r, interaction: "default", prompt: "P", dirs: &[], effort: "", think: false, plugins: &[], mcp_url: "http://u", mcp_json: "", disallowed: &[], speed: "" };
        let a = claude_args(&mk("opus", "S", "full-access")); assert!(!a.contains(&"--permission-prompt-tool".to_string())); assert_eq!(&a[a.len() - 11..a.len() - 7], ["--model", "opus", "--resume", "S"], "the thinking display's two words sit after the session");
        assert!(a.windows(2).any(|w| w == ["--thinking-display", "summarized"]), "the CLI's own summary of the thought, whatever the dial says (an off dial's default display ships the block empty: the turn reads as silence)");
        assert_eq!(&a[a.len() - 5..a.len() - 3], ["--settings", r#"{"fastMode":false}"#], "Normal says fast mode off, whatever the person's own settings saved");
        let mut f = mk("opus", "", "full-access"); f.speed = "fast"; let fa = claude_args(&f); assert_eq!(fa[fa.len() - 4], r#"{"fastMode":true}"#);
        assert!(claude_args(&mk("", "", "auto")).contains(&"--permission-prompt-tool".to_string()));
        let mut x = mk("", "", "full-access"); let dirs = vec!["/k".to_string(), "/h/attachments".to_string()]; x.dirs = &dirs; x.effort = "high"; x.think = true; x.plugins = &dirs[..1];
        let a = claude_args(&x); assert_eq!(&a[a.len() - 15..a.len() - 5], ["--add-dir", "/k", "--add-dir", "/h/attachments", "--effort", "high", "--thinking-display", "summarized", "--plugin-dir", "/k"]); assert_eq!(a[a.len() - 2], "--mcp-config");
        let mut y = mk("", "", "full-access"); y.effort = "high"; // the dial off: the flag is there all the same
        assert!(claude_args(&y).windows(2).any(|w| w == ["--thinking-display", "summarized"]));
    }
    #[test] fn the_restart_note_reads_the_person_zone() {
        assert_eq!(clock("", 0), "00:00"); assert_eq!(clock("UTC", 3600 * 5 + 60 * 7), "05:07");
        assert_eq!(restart_cut("", 3600 * 6 + 240), "Backplane restarted at 06:04 during this turn.");
    }
    #[test] fn unanswered_asks_are_named() { assert_eq!(unanswered("approval", "Bash", "ls -la\nx"), " Its request to use Bash was not answered: \u{201C}ls -la\u{201D}"); assert_eq!(unanswered("plan", "", ""), " Its plan was not answered."); assert_eq!(unanswered("input", "", " "), " Its question was not answered"); assert_eq!(unanswered("x", "", ""), " Its request was not answered."); }
    #[test] fn a_stop_the_person_pressed_is_looked_at() { let e = stop_seen("t1", 50); assert_eq!((e["key"].as_str(), e["value"].as_str()), (Some("sidebar.looked.t1"), Some("50"))); }
    #[test] fn a_sigkill_is_named() { assert!(exit_why(137).contains("signal 9")); assert_eq!(exit_why(3), "agent exited with code 3"); }
    #[test] fn a_sigterm_says_it_was_stopped_from_outside_and_that_retry_goes_on() { let w = exit_why(143); assert!(w.contains("signal 15") && w.contains("Retry") && !w.contains("code 143"), "{w}"); }
    #[test] fn the_rules_block_is_text_for_the_rules_that_apply() {
        let mut st = std::collections::HashMap::new();
        st.insert("rule.r1".to_string(), r#"{"id":"r1","text":"Never push to main","at":5}"#.to_string());
        st.insert("rule.r2".to_string(), r#"{"text":"Ask before deleting","tool":"Bash","at":3}"#.to_string());
        st.insert("rule.r3".to_string(), r#"{"id":"r3","text":"No deploys","tool":"deploy_main","enforce":true,"word":"ship it","at":7}"#.to_string());
        st.insert("rule.r4".to_string(), r#"{"id":"r4","text":"Never edit","tool":"Write","enforce":true,"at":8}"#.to_string());
        st.insert("rule.r5".to_string(), r#"{"id":"r5","text":"for bot b9","bot":"b9","at":9}"#.to_string());
        st.insert("rule.r6".to_string(), r#"{"id":"r6","text":"off","on":false,"at":1}"#.to_string());
        st.insert("rule.r7".to_string(), r#"{"id":"r7","text":"project p2 only","project":"p2","at":10}"#.to_string());
        assert_eq!(rules_block(&st, "", "p1"), "<rules>\nStanding rules from the person. Follow them; the enforced ones are checked by Backplane.\n- Ask before deleting (when using Bash)\n- Never push to main\n- No deploys (enforced: deploy_main is refused unless the person's latest message says \"ship it\")\n- Never edit (enforced: Write is refused)\n</rules>");
        assert!(rules_block(&st, "b9", "p2").contains("- for bot b9\n- project p2 only\n"));
        assert_eq!(rules_block(&std::collections::HashMap::new(), "", ""), ""); assert_eq!(rules_agent("", "hi"), "hi"); assert_eq!(rules_agent("<rules>x</rules>", "hi"), "<rules>x</rules>\n\nhi");
    }
    #[test] fn an_enforced_rule_refuses_the_tool_unless_the_persons_word_is_in_their_latest_message() {
        assert_eq!(strip_mcp("mcp__backplane__thread_send"), "thread_send"); assert_eq!(strip_mcp("Bash"), "Bash");
        assert!(tool_matches("Bash", "Bash") && tool_matches("thread_*", "mcp__backplane__thread_send") && tool_matches("Write, Bash", "Bash") && tool_matches("deploy_main\tthread_send", "mcp__backplane__thread_send") && !tool_matches("Bash", "Bashful") && !tool_matches("thread_*", "work_run"));
        assert!(word_in("ship it", "OK, Ship It now") && !word_in("ship", "shipping") && !word_in("", "x") && word_in("go", "go"));
        let mut st = std::collections::HashMap::new();
        st.insert("rule.r3".to_string(), r#"{"id":"r3","text":"No deploys","tool":"deploy_main","enforce":true,"word":"ship it","at":7}"#.to_string());
        st.insert("rule.r4".to_string(), r#"{"id":"r4","text":"Never edit","tool":"Write","enforce":true,"at":8}"#.to_string());
        st.insert("rule.r5".to_string(), r#"{"id":"r5","text":"just words","tool":"Bash","at":9}"#.to_string());
        let rs = rules_for(&st, "", "p1");
        assert_eq!(refusal(&rs, "mcp__backplane__deploy_main", "do it"), "Refused by a standing rule (r3): \"No deploys\". mcp__backplane__deploy_main needs the person's word \"ship it\" in their latest message.");
        assert_eq!(refusal(&rs, "deploy_main", "please SHIP IT"), ""); assert!(!refusal(&rs, "deploy_main", "[from a bot] ship it").is_empty(), "a delivered message cannot unlock");
        assert_eq!(refusal(&rs, "Write", "ship it"), "Refused by a standing rule (r4): \"Never edit\". Write is not allowed here."); assert_eq!(refusal(&rs, "Bash", ""), "", "a rule without enforce is words only"); assert_eq!(refusal(&rs, "", "x"), "");
    }
    #[test] fn a_prompt_too_long_for_a_windows_command_line_goes_in_a_file() {
        let d = crate::plat::tmp::uncreated("pf");
        let long = "line one\n".repeat(3000);
        let mut a: Vec<String> = ["-p", "--append-system-prompt", long.as_str(), "--model", "m"].iter().map(|x| x.to_string()).collect();
        let f = d.join("prompts/t1.md");
        prompt_to_file(&mut a, &f).unwrap();
        assert_eq!(a, vec!["-p".to_string(), "--append-system-prompt-file".into(), f.to_string_lossy().into_owned(), "--model".into(), "m".into()]);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), long, "the whole prompt, newlines and all");
        let mut b: Vec<String> = vec!["-p".into()]; prompt_to_file(&mut b, &f).unwrap(); assert_eq!(b, vec!["-p".to_string()], "no prompt, nothing changes");
    }
}

/// The row a steer leaves in the thread: the message that cut in, so the row never stands without it.
pub fn steer_summary(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.is_empty() { return "Steered: the turn starts again".into() }
    let cut: String = one.chars().take(300).collect();
    format!("Steered: {cut}{}", if one.chars().count() > 300 { "..." } else { "" })
}
#[cfg(test)]
mod steer_summary_tests {
    #[test] fn names_the_message() {
        assert_eq!(super::steer_summary("  fix\nthe  legs "), "Steered: fix the legs");
        assert_eq!(super::steer_summary(" "), "Steered: the turn starts again");
        assert!(super::steer_summary(&"x".repeat(400)).ends_with("..."));
    }
}
