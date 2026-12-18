//! Checkpointed fold of `TaskSet`/`TaskDeleted` log events for `term::driver::Driver`.
use crate::store::Store;
use serde_json::Value;
use std::{collections::HashMap, path::PathBuf};

mod task_pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::HashMap;
    pub fn serialize<S: Serializer>(m: &HashMap<(String, String), String>, s: S) -> Result<S::Ok, S::Error> {
        m.iter().collect::<Vec<_>>().serialize(s)
    }
    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<HashMap<(String, String), String>, D::Error> {
        Ok(Vec::<((String, String), String)>::deserialize(d)?.into_iter().collect())
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TaskFold {
    pub seen: usize,
    #[serde(with = "task_pairs")]
    pub tasks: HashMap<(String, String), String>,
}

impl TaskFold {
    pub fn path(store: &Store) -> PathBuf {
        crate::ckpt::dir(store.path()).join("term_tasks.json")
    }
    pub fn load(store: &Store) -> Option<Self> {
        let f = crate::ckpt::load_json(&Self::path(store), store, crate::ckpt::stamps::TERM_TASKS, |f: &Self| f.seen);
        if let Some(f) = &f {
            crate::ckpt::saved("term_tasks", f.seen);
            if crate::ckpt::check_on() {
                let (s, n, a) = (store.clone(), f.seen, serde_json::to_value(f).unwrap_or_default());
                std::thread::spawn(move || {
                    let mut g = Self::default();
                    let _ = g.sync_to(&s, n);
                    crate::ckpt::check("term_tasks fold", a, serde_json::to_value(&g).unwrap_or_default());
                });
            }
        }
        f
    }
    pub fn save(&self, store: &Store) {
        if crate::ckpt::due("term_tasks", self.seen) {
            crate::ckpt::save_json(&Self::path(store), store, self.seen, crate::ckpt::stamps::TERM_TASKS, self);
            crate::ckpt::saved("term_tasks", self.seen);
        }
    }
    #[cfg(test)]
    pub fn save_now(&self, store: &Store) {
        crate::ckpt::save_json(&Self::path(store), store, self.seen, crate::ckpt::stamps::TERM_TASKS, self);
        crate::ckpt::saved("term_tasks", self.seen);
    }
    pub fn parse_line(line: &str) -> Option<(bool, String, String, String)> {
        if !(line.contains("\"TaskSet\"") || line.contains("\"TaskDeleted\"")) { return None }
        let v = serde_json::from_str::<Value>(line).ok()?;
        let kind = v.get("$").and_then(Value::as_str).unwrap_or("");
        let set = kind == "TaskSet";
        if !(set || kind == "TaskDeleted") { return None }
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Some((set, s("bot"), s("slug"), s("json")))
    }
    pub fn apply_event(&mut self, set: bool, bot: String, slug: String, js: String) {
        if set {
            self.tasks.insert((bot, slug), js);
        } else {
            self.tasks.remove(&(bot, slug));
        }
    }
    /// Scan `[from..to)` in 4,000-line chunks, returning `(events, chunks_read)`.
    pub fn scan_range(store: &Store, from: usize, to: usize) -> Result<(Vec<(bool, String, String, String)>, usize), String> {
        let mut out = vec![];
        let mut chunks = 0usize;
        let mut a = from;
        while a < to {
            let b = (a + 4000).min(to);
            chunks += 1;
            for line in store.range(a, b).map_err(|e| format!("{e:#}"))? {
                if let Some(ev) = Self::parse_line(&line) {
                    out.push(ev);
                }
            }
            a = b;
        }
        Ok((out, chunks))
    }
    pub fn sync_to(&mut self, store: &Store, to: usize) -> Result<usize, String> {
        if self.seen >= to { return Ok(0) }
        let (evs, chunks) = Self::scan_range(store, self.seen, to)?;
        for (set, bot, slug, js) in evs {
            self.apply_event(set, bot, slug, js);
        }
        self.seen = to;
        Ok(chunks)
    }
}
