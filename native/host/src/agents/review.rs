//! review_comment / review_comments: review comments as Acts of tone `review` filed under the thread; the pure rules are the files lane's (kicad/review.rs).
use super::{hub_id, lines::s, now_s, Agents};
use crate::files::kicad::{bj::J, review as rv};
use serde_json::{json, Value};
use std::sync::Arc;

impl Agents {
    /// review_comment {op: add|resolve|reopen|edit|drop, text, id, ...anchor}: one op, logged as an Act.
    pub async fn tool_review_comment(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let op = s(a, "op").to_string(); let p = J::of(a);
        if !rv::op_ok(&op, &p) { return (false, json!({"error":"review_comment needs op (add, resolve, reopen, edit, drop), text for add and edit, id for the rest"})) }
        let (now, by) = (now_s(), self.world().await.threads.get(thread).map(|t| t.provider.clone()).unwrap_or_default());
        let aid = hub_id("r", now, self.seq_n());
        let id = if op == "add" { aid.clone() } else { s(a, "id").to_string() };
        if let Err(e) = self.stored(vec![json!({"$":"ActivityLogged","thread":thread,"act":aid,"tone":rv::TONE,"kind":op,"summary":rv::op_summary(&op, &aid, &p, &by),"at":now})]).await { return (false, json!({"error":e})) }
        (true, json!({"id":id}))
    }
    /// A thread's review comments, folded from the ops the world keeps per thread (caught up with the log first, so a comment just committed is in it).
    pub async fn review_list(&self, thread: &str) -> Vec<rv::Comment> {
        let rows = self.world().await.reviews.get(thread).cloned().unwrap_or_default(); let long = rows.len() > 200;
        let read = move || rv::fold(&rows.iter().filter_map(|(k, sm, at)| rv::of(rv::TONE, k, sm, *at)).collect::<Vec<_>>());
        // a long review is folded off the async workers
        if long { tokio::task::spawn_blocking(read).await.unwrap_or_default() } else { read() }
    }
    /// review_comments: the open comments as the agent would read them, and the counts.
    pub async fn tool_review_comments(self: &Arc<Self>, thread: &str) -> (bool, Value) {
        let cs = self.review_list(thread).await; let text = rv::prompt(&cs);
        (true, json!({"open":rv::count_open(&cs),"resolved":rv::resolved(&cs).len(),"text":if text.is_empty() { "No open comments.".to_string() } else { text }}))
    }
}

