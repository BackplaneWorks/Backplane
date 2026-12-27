//! Thread and project summaries: at a turn's end a due thread is summarized by the
//! text model; its answer is cleaned to one line and kept as `summary.<id>`, and the thread's project is summarized next when it is due. Pure: the
//! input texts, the cleaning and what a finished summary commits. The model call is the `agents` lane's `Summarizer`; when and what to ask is here.
use super::json::*;
use super::turnend::{trim_ws, sum_due};
use crate::state::State;
use serde_json::{json, Value};

fn take(s: &str, n: usize) -> String { s.chars().take(n).collect() }

/// Sum.thread.input: what the writer reads about a thread
pub fn thread_input(title: &str, project_title: &str, earlier: &str, last_user: &str, last_reply: &str) -> String {
    format!("Thread title: {title}\nProject: {project_title}\nEarlier summary: {earlier}\n\nThe user's latest message:\n{}\n\nThe agent's latest reply:\n{}", take(last_user, 2000), take(last_reply, 2000))
}
/// Sum.thread.input over the state: a thread's title, its project's, its summary so far and the newest user message and reply
pub fn thread_input_of(st: &State, id: &str) -> String {
    let t = st.threads.get(id);
    let title = t.map_or("", |t| t.title.as_str());
    let pt = t.and_then(|t| st.projects.get(&t.project)).map_or("", |p| p.title.as_str());
    let x = st.ext.sum.get(id);
    thread_input(title, pt, &st.get(&format!("summary.{id}"), ""), x.map_or("", |x| x.last_user.as_ref()), x.map_or("", |x| x.last_reply.as_ref()))
}
/// Sum.lines + Sum.threads: the newest threads of a project, a line each ("- title" and ": summary" when it has one); archived and deleted ones left out
pub fn project_lines(st: &State, pid: &str) -> Vec<String> {
    let mut ts: Vec<(&str, &crate::state::Thread)> = match st.pebble.project_threads(pid) {
        Some(ids) => ids.iter().filter_map(|id| st.threads.get(id.as_str()).filter(|t| t.project == pid && !t.archived && !t.deleted).map(|t| (id.as_str(), t))).collect(),
        None => Vec::new(),
    };
    let cmp = |a: &(&str, &crate::state::Thread), b: &(&str, &crate::state::Thread)| b.1.activity.cmp(&a.1.activity).then_with(|| a.0.cmp(b.0));
    if ts.len() > 12 {
        ts.select_nth_unstable_by(12, cmp);
        ts.truncate(12);
    }
    ts.sort_unstable_by(cmp);
    ts.into_iter().map(|(id, t)| { let s = st.get(&format!("summary.{id}"), ""); format!("- {}{}", t.title, if s.is_empty() { String::new() } else { format!(": {s}") }) }).collect()
}
/// Sum.project.input: what the writer reads about a project: its folder and newest threads
pub fn project_input(st: &State, pid: &str) -> String {
    let (title, root) = st.projects.get(pid).map_or((String::new(), String::new()), |p| (p.title.clone(), p.root.clone()));
    format!("Project: {title}\nFolder: {root}\n\nIts newest threads:\n{}", project_lines(st, pid).join("\n"))
}
/// Sum.clean: the writer's answer as a summary: its first line, spaces collapsed, at most 200 characters ("" for none)
pub fn clean(answer: &str) -> String {
    let first = trim_ws(answer).split('\n').next().unwrap_or("");
    let l = trim_ws(first).replace('\t', " ").split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if l.chars().count() > 200 { format!("{}...", take(&l, 197)) } else { l }
}

/// A project summary to ask for next (Sum.next): its id and the writer's input
pub struct Next { pub project: String, pub input: String }
/// Sum.got for a finished thread summary: keep it (when not empty), and when the thread has a project that is due, stamp its clock and ask for
/// the project's summary. `st` is the state before; events are committed together.
pub fn thread_done(st: &State, now: u64, id: &str, text: &str) -> (Vec<Value>, Option<Next>) {
    let mut ev = keep(id, text, now);
    let pid = st.threads.get(id).map_or("", |t| t.project.as_str()).to_string();
    if pid.is_empty() || !sum_due(st, &pid, now) { return (ev, None) }
    ev.push(json!({"$": "SettingSet", "key": format!("summary.at.{pid}"), "value": now.to_string(), "at": now}));
    let input = project_input(st, &pid);
    (ev, Some(Next { project: pid, input }))
}
/// Sum.got for a finished project summary
pub fn project_done(now: u64, id: &str, text: &str) -> Vec<Value> { keep(id, text, now) }
/// Sum.keep
fn keep(id: &str, text: &str, now: u64) -> Vec<Value> {
    let c = clean(text);
    if c.is_empty() { vec![] } else { vec![json!({"$": "SettingSet", "key": format!("summary.{id}"), "value": c, "at": now})] }
}
/// whether a summary must be asked for after this batch: the `summary.at.<id>` clocks the end wrote (ids of threads)
pub fn asked(events: &[Value]) -> Vec<String> {
    events.iter().filter(|e| gstr(e, "$", "") == "SettingSet").filter_map(|e| gstr(e, "key", "").strip_prefix("summary.at.").map(String::from)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn project_lines_15k_scale_parity_and_bench() {
        let mut st = State::new();
        st.lean = true;
        for pi in 0..110usize {
            st.apply(&json!({"$":"ProjectCreated","id":format!("p{pi:03}"),"title":format!("Proj {pi}"),"root":format!("/p{pi}"),"at":1}));
        }
        // 15,000 threads across 110 projects (p000 gets 5,000, p001 gets 25, rest spread out)
        for ti in 0..15_000usize {
            let pid = if ti < 5_000 { "p000".to_string() } else if ti < 5_025 { "p001".to_string() } else { format!("p{:03}", 2 + (ti % 108)) };
            let tid = format!("t{ti:05}");
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {ti}"),"at":1000 + ti as u64}));
            if ti % 500 == 0 {
                st.apply(&json!({"$":"SettingSet","key":format!("summary.{tid}"),"value":format!("sum {ti}"),"at":1000 + ti as u64}));
            }
        }
        // Parity against full-map scan on both giant p000 (5k threads) and typical p001 (25 threads)
        for pid in ["p000", "p001"] {
            let mut brute: Vec<(&String, &crate::state::Thread)> = st.threads.iter().filter(|(_, t)| t.project == pid && !t.archived && !t.deleted).collect();
            brute.sort_by(|a, b| b.1.activity.cmp(&a.1.activity).then_with(|| a.0.cmp(b.0)));
            let expected: Vec<String> = brute.into_iter().take(12).map(|(id, t)| {
                let s = st.get(&format!("summary.{id}"), "");
                format!("- {}{}", t.title, if s.is_empty() { String::new() } else { format!(": {s}") })
            }).collect();
            assert_eq!(project_lines(&st, pid), expected, "parity mismatch on {pid}");
        }
        let iters = 50;
        let t0 = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(project_lines(&st, "p001"));
        }
        let fast_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = Instant::now();
        for _ in 0..iters {
            let mut brute: Vec<(&String, &crate::state::Thread)> = st.threads.iter().filter(|(_, t)| t.project == "p001" && !t.archived && !t.deleted).collect();
            brute.sort_by(|a, b| b.1.activity.cmp(&a.1.activity).then_with(|| a.0.cmp(b.0)));
            let _ = std::hint::black_box(brute.into_iter().take(12).map(|(id, _t)| st.get(&format!("summary.{id}"), "")).collect::<Vec<_>>());
        }
        let brute_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("[bench summary::project_lines 15k threads / 110 projects] indexed={fast_us:.1}us vs full_scan={brute_us:.1}us ({:.1}x)", brute_us / fast_us.max(0.1));
    }
}

