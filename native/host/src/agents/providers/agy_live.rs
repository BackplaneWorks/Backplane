//! The steps Antigravity's own CLI has done but not said yet.
//!
//! While a command runs in the background, `agy` (1.6.2) holds every later step back from its stdout and says them all when that command ends: the thread showed nothing for
//! minutes while the agent worked. The conversation's own `transcript.jsonl` has each step at once, under the step number stdout uses later. So while a tool is open and stdout
//! has been quiet for `QUIET`, what was added to that file is read, and the tool steps in it are shown as stdout's would be. stdout stays the authority: it opens and
//! closes tools, brings the texts, and ends the turn; a step shown from here is not shown again when it comes.
//!
//! The file is only read, a bounded part at a time and off the workers. Its form is not documented: whatever is not as known ends the reading for the turn, said once in the log.
use super::agy_cli::LINE_KEYS;
use crate::plat::dirs::{self, Os};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};
use tokio::sync::oneshot::{self, error::TryRecvError};

pub const QUIET: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 15 });
const EVERY: Duration = Duration::from_millis(2000);
/// The most one look reads; a line longer than this is passed over.
pub const LOOK: usize = 256 * 1024;

/// The conversation's file under `home`, where the CLI keeps it on every system (as its MCP settings, `agy_cli::mcp_config`). None for an id that is not a plain name.
pub fn file(os: Os, home: &str, id: &str) -> Option<String> {
    let plain = !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    (plain && !home.is_empty()).then(|| dirs::join(os, home, &[".gemini", "antigravity-cli", "brain", id, ".system_generated", "logs", "transcript.jsonl"]))
}

/// What is taken of a line. A tool's output, the texts and the thinking stand in other fields and are never kept.
#[derive(Deserialize)]
struct Line { step_index: i64, #[serde(rename = "type")] kind: String, #[serde(default)] source: String, #[serde(default)] tool_calls: Option<Vec<Call>> }
#[derive(Deserialize, Debug)]
struct Call { name: String, #[serde(default)] args: Map<String, Value> }
/// A tool step: its number, and the tool as stdout's `tool_info` has it.
#[derive(Debug, PartialEq)]
pub struct Step { pub idx: i64, pub name: String, pub info: Value }

/// The call as stdout has it. Each argument is JSON in a string; one cut short is none. None when the row would show it: stdout brings that step whole.
fn step(idx: i64, c: &Call) -> Option<Step> {
    let mut p = Map::new(); let shell = super::acp::is_shell_name(&c.name);
    for (k, v) in &c.args {
        match v { Value::String(t) => match serde_json::from_str(t) { Ok(v) => { p.insert(k.clone(), v); } Err(_) if shell || LINE_KEYS.contains(&k.as_str()) || k == "ToolName" => return None, Err(_) => {} }, v => { p.insert(k.clone(), v.clone()); } }
    }
    Some(Step { idx, name: c.name.clone(), info: json!({"name": c.name, "parameters": p}) })
}

/// Where the reading of one file is: `skip` the rest of a line begun before it, `plan` the last answer's number and the calls it made.
#[derive(Debug)]
pub struct Reader { path: String, at: Option<u64>, skip: bool, last: i64, plan: Option<(i64, Vec<Call>)> }
impl Reader {
    pub fn new(path: String) -> Reader { Reader { path, at: None, skip: false, last: -1, plan: None } }
    /// The tool steps in what was added since the last look (the first: in the file's last `LOOK` bytes). A last line without its end waits.
    pub fn look(&mut self) -> Result<Vec<Step>, String> {
        let io = |e: std::io::Error| e.kind().to_string();
        let m = std::fs::metadata(&self.path).map_err(io)?; if !m.is_file() { return Err("not a file".into()) }
        let len = m.len(); let at = match self.at { Some(a) => a, None => { let a = len.saturating_sub(LOOK as u64); self.skip = a > 0; a } }; self.at = Some(at);
        if len < at { return Err("shorter than before".into()) } if len == at { return Ok(vec![]) }
        let mut f = std::fs::File::open(&self.path).map_err(io)?; f.seek(SeekFrom::Start(at)).map_err(io)?;
        let mut b = vec![]; f.take(LOOK as u64).read_to_end(&mut b).map_err(io)?;
        let (mut pos, mut out) = (0, vec![]);
        while let Some(n) = b[pos..].iter().position(|c| *c == b'\n') {
            let l = &b[pos..pos + n]; pos += n + 1;
            if std::mem::take(&mut self.skip) { self.plan = None } else { self.line(l, &mut out)? }
        }
        if pos == 0 && b.len() == LOOK { self.skip = true; pos = LOOK }
        self.at = Some(at + pos as u64); Ok(out)
    }
    fn line(&mut self, l: &[u8], out: &mut Vec<Step>) -> Result<(), String> {
        let l: Line = serde_json::from_slice(l).map_err(|_| "a line of another form")?;
        if l.step_index <= self.last { return Err("a step number that goes back".into()) } self.last = l.step_index;
        match l.kind.as_str() {
            "PLANNER_RESPONSE" => self.plan = Some((l.step_index, l.tool_calls.unwrap_or_default())),
            // the calls of an answer are the steps right after it, in their order
            "GENERIC" => if l.source == "MODEL" { if let Some(c) = self.plan.as_ref().and_then(|(p, cs)| cs.get((l.step_index - p - 1) as usize)) { out.extend(step(l.step_index, c)) } },
            "USER_INPUT" | "SYSTEM_MESSAGE" | "CHECKPOINT" => self.plan = None,
            _ => return Err("a kind of step not known".into()),
        }
        Ok(())
    }
}

/// One turn's reading. `top`: the highest step stdout has brought in it (none: nothing is read), so no earlier turn's step is above it; `shown`: the steps shown from the file.
#[derive(Debug, Default)]
pub struct Live { home: String, pub top: i64, pub shown: BTreeSet<i64>, over: bool, last: Option<Instant>, rd: Option<Reader>, job: Option<oneshot::Receiver<(Reader, Result<Vec<Step>, String>)>> }
impl Live {
    pub fn new(home: &str) -> Live { Live { home: home.into(), ..Default::default() } }
    /// For the next turn of the same process.
    pub fn next(&mut self) -> Live { Live { home: std::mem::take(&mut self.home), shown: std::mem::take(&mut self.shown), ..Default::default() } }
    fn end(&mut self, why: &str) { self.over = true; self.rd = None; eprintln!("agents: Antigravity's own list of steps is not read for the rest of this turn: {why}") }
    /// Once a second while the turn runs: the steps the last look found that stdout has not brought, and the next look's start when it is due.
    pub fn beat(&mut self, session: &str, open: bool, quiet: Duration) -> Vec<Step> {
        if self.over { return vec![] }
        let mut out = vec![];
        if let Some(j) = &mut self.job {
            match j.try_recv() {
                Err(TryRecvError::Empty) => return out,
                Err(TryRecvError::Closed) => { self.job = None; self.end("the look failed"); return out }
                Ok((rd, r)) => { self.job = None; self.rd = Some(rd); match r { Ok(v) => out = v, Err(e) => { self.end(&e); return out } } }
            }
            out.retain(|s| s.idx > self.top && self.shown.insert(s.idx));
        }
        if !open || self.top < 1 || quiet < QUIET || self.last.is_some_and(|t| t.elapsed() < EVERY) { return out }
        let Some(mut rd) = self.rd.take().or_else(|| file(dirs::OS, &self.home, session).map(Reader::new)) else { self.end("no place for this conversation"); return out };
        let (tx, rx) = oneshot::channel(); self.job = Some(rx); self.last = Some(Instant::now());
        tokio::task::spawn_blocking(move || { let r = rd.look(); let _ = tx.send((rd, r)); });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::agy_cli::{self, beat, St};
    use super::*;
    use std::io::Write;
    const Q: Duration = QUIET;
    struct T { d: crate::plat::tmp::TempDir, p: std::path::PathBuf, s: St }
    /// A turn of conversation `c-1` whose stdout has said: step 11, the first tool, is open.
    fn turn() -> T {
        let d = crate::plat::tmp::dir("agy-live"); let p = std::path::PathBuf::from(file(dirs::OS, &d.to_string_lossy(), "c-1").unwrap()); std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut s = St { session: "c-1".into(), live: Live::new(&d.to_string_lossy()), ..Default::default() };
        agy_cli::line(&mut s, &out(11, "ACTIVE", "sleep 240")); T { d, p, s }
    }
    fn out(i: i64, state: &str, cmd: &str) -> Value { json!({"event":"step_update","step_update":{"conversation_id":"c-1","step_index":i,"state":state,"step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":cmd}}}}) }
    fn call(cmd: &str) -> Value { json!({"name":"run_command","args":{"CommandLine":json!(cmd).to_string(),"WaitMsBeforeAsync":"10000"}}) }
    fn plan(i: i64, cs: &[Value]) -> String { json!({"step_index":i,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"A TEXT","thinking":"HIDDEN","tool_calls":cs}).to_string() + "\n" }
    fn done(i: i64) -> String { json!({"step_index":i,"source":"MODEL","type":"GENERIC","status":"DONE","content":"TOOL OUTPUT"}).to_string() + "\n" }
    fn sys(i: i64, kind: &str) -> String { json!({"step_index":i,"source":"SYSTEM","type":kind,"status":"DONE","content":"HIDDEN"}).to_string() + "\n" }
    fn ran(i: i64, cmd: &str) -> String { plan(i - 1, &[call(cmd)]) + &done(i) }
    impl T {
        fn add(&self, t: &str) { std::fs::OpenOptions::new().create(true).append(true).open(&self.p).unwrap().write_all(t.as_bytes()).unwrap() }
        /// A look and what it shows.
        async fn look(&mut self) -> Vec<Value> {
            self.s.live.last = None; let mut v = beat(&mut self.s, Q); let end = Instant::now() + Duration::from_secs(20);
            while self.s.live.job.is_some() { assert!(Instant::now() < end); tokio::time::sleep(Duration::from_millis(2)).await; v.extend(beat(&mut self.s, Duration::ZERO)) }
            v
        }
        async fn cmds(&mut self) -> Vec<String> { self.look().await.iter().map(|v| v["item"]["command"].as_str().unwrap().to_string()).collect() }
    }

    #[tokio::test] async fn a_held_back_step_is_the_row_stdout_would_make_and_comes_once() {
        let mut t = turn(); let odd = "/bin/bash -lc 'curl -H \"Authorization: Bearer abcdefghijklmnop\" x'";
        let read = json!({"name":"read_file","args":{"AbsolutePath":"\"/w/a.rs\"","EndLine":"9"}});
        t.add(&(ran(11, "sleep 240") + &plan(12, &[call(odd), read]) + &done(13) + &done(14) + &sys(15, "SYSTEM_MESSAGE")));
        let got = t.look().await; let mut other = St { session: "c-1".into(), ..Default::default() };
        let mut rd = out(14, "ACTIVE", ""); rd["step_update"]["tool_name"] = json!("read_file"); rd["step_update"]["tool_info"] = json!({"name":"read_file","parameters":{"AbsolutePath":"/w/a.rs","EndLine":9}});
        let want: Vec<Value> = [out(13, "ACTIVE", odd), rd].iter().flat_map(|l| agy_cli::line(&mut other, l)).collect();
        assert_eq!(got, want); assert!(!format!("{got:?}").contains("HIDDEN") && !format!("{got:?}").contains("OUTPUT") && !format!("{got:?}").contains("TEXT"));
        assert!(t.look().await.is_empty(), "nothing new");
        // stdout brings it at last: no second row, but the call is open from then to its end
        let l = agy_cli::line(&mut t.s, &out(13, "ACTIVE", odd)); assert_eq!(l, [json!({"type":"item.completed","item":{"type":"step_shown","id":"agy-c-1-13"}})]);
        let mut open = crate::agents::toolwait::Tools::default(); open.see("antigravity", &l[0]); assert!(open.holds("antigravity"));
        assert_eq!(agy_cli::line(&mut t.s, &out(13, "DONE", odd))[0]["type"], "tool.done");
        // the same number in a conversation of a sub-agent is another step
        let mut sub = out(14, "ACTIVE", "ls"); sub["step_update"]["conversation_id"] = json!("c-2"); assert_eq!(agy_cli::line(&mut t.s, &sub)[0]["item"]["command"], "ls");
    }
    #[tokio::test] async fn a_normal_turn_reads_nothing_and_shows_nothing_more() {
        let mut t = turn(); t.add(&(ran(11, "sleep 240") + &ran(13, "ls")));
        assert!(beat(&mut t.s, Q - Duration::from_millis(1)).is_empty() && t.s.live.job.is_none(), "stdout spoke just now");
        agy_cli::line(&mut t.s, &out(13, "ACTIVE", "ls")); assert!(t.look().await.is_empty(), "stdout has brought all there is");
        beat(&mut t.s, Q); assert!(t.s.live.job.is_none(), "not twice within 2 s");
        for i in [11, 13] { agy_cli::line(&mut t.s, &out(i, "DONE", "")); } t.s.live.last = None; beat(&mut t.s, Q); assert!(t.s.live.job.is_none(), "no tool is open");
    }
    #[tokio::test] async fn a_command_the_file_cuts_short_is_left_to_stdout() {
        let mut t = turn(); let cut = json!({"name":"run_command","args":{"CommandLine":"\"echo aaa\n<truncated 900 bytes>"}}); let big = json!({"name":"write_file","args":{"TargetFile":"\"/w/b\"","Content":"\"aaa\n<truncated 900 bytes>"}});
        t.add(&(plan(12, &[cut, big]) + &done(13) + &done(14))); assert_eq!(t.cmds().await, ["write_file /w/b"]);
        assert_eq!(agy_cli::line(&mut t.s, &out(13, "ACTIVE", "echo aaa and all the rest"))[0]["item"]["command"], "echo aaa and all the rest");
    }
    /// After a Stop, a steer or a restart of the hub another process goes on with the conversation; a kept process goes on by itself.
    #[tokio::test] async fn no_step_of_an_earlier_turn_is_shown() {
        let mut t = turn(); t.add(&(ran(11, "sleep 240") + &ran(13, "old 1"))); assert_eq!(t.cmds().await, ["old 1"]); t.add(&ran(15, "old 2, never shown"));
        for kept in [true, false] {
            let live = if kept { t.s.live.next() } else { Live::new(&t.d.to_string_lossy()) }; t.s = St { session: "c-1".into(), live, ..Default::default() };
            let i = if kept { 17 } else { 22 }; t.add(&(sys(i - 1, "USER_INPUT") + &ran(i + 1, "sleep 9")));
            let mut sub = out(3, "ACTIVE", "x"); sub["step_update"]["conversation_id"] = json!("c-2"); agy_cli::line(&mut t.s, &sub); assert!(t.look().await.is_empty(), "no step of this turn is known yet");
            agy_cli::line(&mut t.s, &out(i + 1, "ACTIVE", "sleep 9")); assert!(t.look().await.is_empty(), "kept {kept}");
            t.add(&ran(i + 3, "new")); assert_eq!(t.cmds().await, ["new"], "kept {kept}");
        }
    }
    #[tokio::test] async fn a_look_is_bounded_and_a_half_line_waits() {
        let mut t = turn(); let long = |i| plan(i, &[call(&"x".repeat(3 * LOOK))]);
        t.add(&(long(8) + &done(9) + &ran(11, "sleep 240") + &ran(13, "one"))); assert_eq!(t.cmds().await, ["one"], "the first look begins inside a line");
        t.add(&(long(14) + &done(15) + &ran(17, "two"))); let mut got = vec![];
        for _ in 0..5 { let at = t.s.live.rd.as_ref().unwrap().at.unwrap(); got.extend(t.cmds().await); assert!(t.s.live.rd.as_ref().unwrap().at.unwrap() - at <= LOOK as u64) }
        assert_eq!(got, ["two"], "the long line and its step are passed over");
        let l = ran(19, "three"); t.add(&l[..l.len() - 9]); assert!(t.look().await.is_empty()); t.add(&l[l.len() - 9..]); assert_eq!(t.cmds().await, ["three"]);
    }
    #[tokio::test] async fn whatever_is_not_as_known_ends_the_reading_for_the_turn() {
        let ok = ran(13, "ls");
        for (n, bad) in [("no file", String::new()), ("no JSON", "half a word\n".into()), ("no number", "{}\n".into()), ("another kind", sys(12, "NEW_KIND")), ("goes back", sys(12, "CHECKPOINT") + &sys(12, "CHECKPOINT"))] {
            let mut t = turn(); if !bad.is_empty() { t.add(&bad); } assert!(t.look().await.is_empty(), "{n}"); assert!(t.s.live.over, "{n}");
            let _ = std::fs::remove_file(&t.p); t.add(&ok); assert!(t.look().await.is_empty() && t.s.live.job.is_none(), "{n}: not read again");
            t.s.live = t.s.live.next(); t.s.live.top = 11; assert_eq!(t.cmds().await, ["ls"], "{n}: the next turn tries again");
        }
        let mut t = turn(); t.add(&ok); assert_eq!(t.cmds().await, ["ls"]); std::fs::write(&t.p, "").unwrap(); t.look().await; assert!(t.s.live.over, "shorter");
        let mut t = turn(); std::fs::create_dir(&t.p).unwrap(); t.look().await; assert!(t.s.live.over, "a folder");
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let mut t = turn(); t.add(&ok); std::fs::set_permissions(&t.p, std::fs::Permissions::from_mode(0)).unwrap(); if std::fs::File::open(&t.p).is_err() { t.look().await; assert!(t.s.live.over, "permission") } }
        let mut t = turn(); t.s.session = "../c-1".into(); t.look().await; assert!(t.s.live.over, "an id that is a path");
    }
    #[test] fn the_file_of_a_conversation_on_every_system() {
        let f = |os, h, id| file(os, h, id); let end = ".gemini/antigravity-cli/brain/3f-a/.system_generated/logs/transcript.jsonl";
        assert_eq!(f(Os::Linux, "/home/p", "3f-a").unwrap(), format!("/home/p/{end}")); assert_eq!(f(Os::Mac, "/Users/p/", "3f-a").unwrap(), format!("/Users/p/{end}"));
        assert_eq!(f(Os::Windows, "C:\\Users\\p", "3f-a").unwrap(), format!("C:\\Users\\p\\{}", end.replace('/', "\\")));
        for id in ["", "..", "a/b", "a\\b", "../x", "C:x", "a.b", "a\0"] { assert_eq!(f(Os::Linux, "/home/p", id), None, "{id:?}") } assert_eq!(f(Os::Linux, "", "3f-a"), None);
    }
}
