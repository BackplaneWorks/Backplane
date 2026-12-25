//! Incremental checkpointed index of open asks (`AskOpened` / `AskClosed`).
//! Persisted to `<home>/ckpt/asks.json` so hub restarts replay only newly
//! committed lines past the checkpoint instead of scanning archived zstd segments.
use crate::ckpt;
use crate::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

/// Minimum lines scanned on a cold boot before writing `<home>/ckpt/asks.json` immediately
/// so the next restart does not repeat the archive scan.
pub(crate) const COLD_SAVE_LINES: usize = 5_000;

/// One index per live log. Only a close removes a pending card. Replay streams
/// bounded batches on first use (resuming from `ckpt/asks.json` when valid) and
/// reads only the newly committed lines thereafter.
#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct AskIndex {
    pub(crate) upto: usize,
    pub(crate) open: HashMap<String, (String, usize)>,
    #[serde(skip)]
    pub(crate) loaded: bool,
}

impl AskIndex {
    pub(crate) fn path(store: &Store) -> PathBuf {
        ckpt::dir(store.path()).join("asks.json")
    }

    pub(crate) fn load(store: &Store) -> Option<Self> {
        let mut ix: Self = ckpt::load_json(&Self::path(store), store, ckpt::stamps::ASKS, |x: &Self| x.upto)?;
        ix.loaded = true;
        ckpt::saved("asks", ix.upto);
        Some(ix)
    }

    pub(crate) fn save(&self, store: &Store) {
        if self.upto == 0 {
            return;
        }
        ckpt::save_json(&Self::path(store), store, self.upto, ckpt::stamps::ASKS, self);
        ckpt::saved("asks", self.upto);
    }

    pub(crate) fn fold_batch(&mut self, from: usize, lines: &[String]) {
        for (i, l) in lines.iter().enumerate() {
            if !l.contains("\"Ask") {
                continue;
            }
            let Ok(e) = serde_json::from_str::<Value>(l) else {
                continue;
            };
            match e.get("$").and_then(Value::as_str).unwrap_or("") {
                "AskOpened" => {
                    let id = e.get("id").and_then(Value::as_str).unwrap_or("");
                    let th = e.get("thread").and_then(Value::as_str).unwrap_or("");
                    self.open.insert(id.into(), (th.into(), from + i));
                }
                "AskClosed" => {
                    let id = e.get("id").and_then(Value::as_str).unwrap_or("");
                    self.open.remove(id);
                }
                _ => {}
            }
        }
        self.upto = from + lines.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{ask_thread, open_ask_counts, open_ask_index, open_ask_total, quick_approval, thread_has_open_ask};
    use crate::hub::{Cfg, Hub};
    use crate::presenter::Canned;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test(flavor = "multi_thread")]
    async fn ask_index_checkpoint_roundtrip_parity_and_warm_restart_bench() {
        let dir = crate::plat::tmp::dir("asks-ckpt");
        let hub = Hub::start(
            Cfg {
                home: dir.to_path_buf(),
                version: "0.17.3-dev".into(),
                commit: "c".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        // Seed > COLD_SAVE_LINES lines with open & closed asks so the cold scan writes ckpt/asks.json.
        let mut batch = Vec::with_capacity(512);
        batch.push(json!({"$":"AskOpened","id":"a1","thread":"t1","kind":"approval","tool":"Bash","detail":"ls -la","options":"","at":100}));
        batch.push(json!({"$":"AskOpened","id":"a2","thread":"t2","kind":"approval","tool":"Edit","detail":"foo.rs","options":"","at":101}));
        batch.push(json!({"$":"AskClosed","id":"a2","answer":"yes","at":102}));
        hub.commit_many(&batch).await.unwrap();
        for chunk in 0..11 {
            let filler: Vec<Value> = (0..500)
                .map(|i| json!({"$":"SettingSet","key":format!("k{}", (chunk * 500 + i) % 13),"value":format!("{i}"),"at":200 + chunk as u64}))
                .collect();
            hub.commit_many(&filler).await.unwrap();
        }
        hub.commit_many(&[json!({"$":"AskOpened","id":"a3","thread":"t3","kind":"approval","tool":"Read","detail":"bar.rs","options":"","at":300})]).await.unwrap();

        let ckpt_path = AskIndex::path(&hub.store);
        assert!(!ckpt_path.exists(), "checkpoint should not exist before first scan");

        // Cold scan from 0
        let t0 = std::time::Instant::now();
        let cold = open_ask_index(&hub);
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(ckpt_path.exists(), "cold scan >= 5000 lines must persist ckpt/asks.json");
        assert_eq!(cold.len(), 2);
        assert_eq!(open_ask_total(&hub), 2);
        assert_eq!(ask_thread(&hub, "a1").as_deref(), Some("t1"));
        assert_eq!(ask_thread(&hub, "a2"), None);
        assert_eq!(ask_thread(&hub, "a3").as_deref(), Some("t3"));
        assert!(thread_has_open_ask(&hub, "t1"));
        assert!(!thread_has_open_ask(&hub, "t2"));
        assert_eq!(quick_approval(&hub, dir.to_str().unwrap(), "t1", "a1").as_deref(), Some("Bash: ls -la"));
        assert_eq!(quick_approval(&hub, dir.to_str().unwrap(), "t3", "a3").as_deref(), Some("Read: bar.rs"));

        // Warm restart: reset in-memory AskIndex -> loads ckpt/asks.json with 0 replay lines!
        *hub.ask_index.lock().unwrap() = AskIndex::default();
        let t1 = std::time::Instant::now();
        let warm = open_ask_index(&hub);
        let warm_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(warm, cold, "warm restart from ckpt/asks.json must match cold scan exactly");
        assert_eq!(open_ask_counts(&hub).get("t1"), Some(&1));
        assert_eq!(open_ask_counts(&hub).get("t3"), Some(&1));

        // Append tail past checkpoint, simulate restart again -> loads checkpoint + replays only tail
        hub.commit_many(&[
            json!({"$":"AskClosed","id":"a1","answer":"yes","at":400}),
            json!({"$":"AskOpened","id":"a4","thread":"t4","kind":"approval","tool":"Write","detail":"baz.rs","options":"","at":401}),
        ]).await.unwrap();
        *hub.ask_index.lock().unwrap() = AskIndex::default();
        assert_eq!(open_ask_counts(&hub), HashMap::from([("t3".into(), 1), ("t4".into(), 1)]));
        let after_tail = open_ask_index(&hub);
        assert_eq!(after_tail.len(), 2);
        assert_eq!(ask_thread(&hub, "a1"), None);
        assert_eq!(ask_thread(&hub, "a3").as_deref(), Some("t3"));
        assert_eq!(ask_thread(&hub, "a4").as_deref(), Some("t4"));
        assert_eq!(quick_approval(&hub, dir.to_str().unwrap(), "t4", "a4").as_deref(), Some("Write: baz.rs"));

        // A badge read must replay new asks even when their thread is already counted.
        hub.commit_many(&[json!({"$":"AskOpened","id":"a5","thread":"t4","kind":"approval","tool":"Read","detail":"baz.rs","options":"","at":402})]).await.unwrap();
        assert_eq!(open_ask_total(&hub), 3);
        assert_eq!(open_ask_counts(&hub).get("t4"), Some(&2));
        hub.commit_many(&[json!({"$":"AskClosed","id":"a5","answer":"yes","at":403})]).await.unwrap();
        assert_eq!(open_ask_total(&hub), 2);

        // Corrupt checkpoint falls back cleanly to full replay
        std::fs::write(&ckpt_path, b"not-json").unwrap();
        *hub.ask_index.lock().unwrap() = AskIndex::default();
        let recovered = open_ask_index(&hub);
        assert_eq!(recovered, after_tail, "corrupt asks.json must fall back cleanly");

        eprintln!("ASK_INDEX_BENCH (5500+ lines): cold={cold_ms:.3}ms warm={warm_ms:.3}ms");
    }
}
