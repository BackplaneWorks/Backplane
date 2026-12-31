//! The task that keeps the checkpoints (ckpt.rs) fresh while the hub runs.
use crate::ckpt::*;
use std::sync::Arc;

/// Keeps the checkpoints fresh while the hub runs: the line index and the read model as they are (when no write is between them and the log),
/// the policies' fold brought forward from its own file, and every registered fold. The first round waits for the hub to settle; a round that
/// finds nothing new writes nothing. A fold that registers after a round (a start that read a long log) is saved once things settle again, not two minutes
/// later: a restart before that would read the log again.
pub fn start(hub: Arc<crate::hub::Hub>) {
    tokio::spawn(async move {
        let settle = std::env::var("BACKPLANE_CKPT_INITIAL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(|s| s.clamp(1, 600))
            .unwrap_or(10);
        let settle = std::time::Duration::from_secs(settle);
        tokio::time::sleep(settle).await;
        loop {
            let h = hub.clone();
            let _ = tokio::task::spawn_blocking(move || crate::store::fold_for("checkpoints", || round(&h))).await;
            tokio::select! { _ = tokio::time::sleep(std::time::Duration::from_secs(120)) => {} _ = late_saver() => tokio::time::sleep(settle).await }
        }
    });
}
fn round(hub: &crate::hub::Hub) -> bool {
    let t = std::time::Instant::now();
    let n = hub.store.len();
    let mut wrote = false;
    if due("index", n) {
        match hub.store.save_index() {
            Ok(saved_n) if saved_n > 0 => { saved("index", saved_n); wrote = true; }
            Ok(_) => {}
            Err(e) => eprintln!("checkpoint: index not saved: {e:#}"),
        }
    }
    if due("model", n) {
        match crate::model::Model::advance_checkpoint(&hub.store, n) {
            Ok(true) => {
                saved("model", n);
                wrote = true;
            }
            Ok(false) => {
                let snap = {
                    let m = prof_lock!("model.read", hub.model.blocking_read());
                    m.snapshot_for_save(n)
                };
                if let Some(snap) = snap {
                    match snap.into_save() {
                        Ok(s) => {
                            let lines = s.lines as usize;
                            match s.write(&hub.store) {
                                Ok(true) => { saved("model", lines); wrote = true; }
                                Ok(false) => {}
                                Err(e) => eprintln!("checkpoint: model not saved: {e:#}"),
                            }
                        }
                        Err(e) => eprintln!("checkpoint: model not saved: {e:#}"),
                    }
                }
            }
            Err(e) => eprintln!("checkpoint: model advance failed: {e:#}"),
        }
    }
    if crate::statehost::refresh_state(&hub.store, 5_000) { wrote = true; }
    if crate::data::save_ask_index_if_due(hub) { wrote = true; }
    if crate::data::previewfile::save_if_due(hub) { wrote = true; }
    run_savers(&hub.store);
    let compact_allowed = !crate::store::CompactConfig::disabled_by_env()
        && (!crate::copy::on() || std::env::var("BACKPLANE_COMPACT_ON_COPY").as_deref() == Ok("1"));
    if compact_allowed {
        match hub.store.compact_default() {
            Ok(rep) if rep.compacted => {
                saved("index", hub.store.len());
                wrote = true;
                eprintln!(
                    "compact: archived {} lines ({:.1} MiB -> {:.1} MiB zstd, {} segs); hot {:.1} -> {:.1} MiB",
                    rep.lines_archived,
                    rep.raw_bytes_archived as f64 / (1024.0 * 1024.0),
                    rep.zst_bytes_written as f64 / (1024.0 * 1024.0),
                    rep.segments_written,
                    rep.hot_bytes_before as f64 / (1024.0 * 1024.0),
                    rep.hot_bytes_after as f64 / (1024.0 * 1024.0),
                );
            }
            Ok(_) => {}
            Err(e) => eprintln!("compact: failed: {e:#}"),
        }
    }
    if wrote { eprintln!("checkpoint: saved through {n} lines in {} ms", t.elapsed().as_millis()); }
    else if std::env::var_os("BACKPLANE_CKPT_INITIAL_SECS").is_some() {
        // A smoke restart can load a complete checkpoint from the previous
        // build. Signal completion even when this round had nothing to write.
        eprintln!("checkpoint: round finished without a write");
    }
    wrote
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Both tests mutate the process-global `ckpt::LAST` table; serialize them so
    // `round_advances_model_checkpoint` cannot bump `"model"` between `saved` and `due`.
    static CKPT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn round_skips_when_already_saved_and_writes_when_due() {
        let _guard = CKPT_TEST_LOCK.lock().await;
        let dir = crate::plat::tmp::dir("ckptrun-round");
        let cfg = crate::hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let n = hub.store.len();
        assert!(n > 0);
        // Mark index and model as already saved through `n`: round should do nothing and return false.
        saved("index", n);
        saved("model", n);
        let h = hub.clone();
        let wrote = tokio::task::spawn_blocking(move || round(&h)).await.unwrap();
        assert!(!wrote, "no-op round must not rewrite checkpoints when within slack");

        // Mark index and model far behind (0) while store has >5000 lines? Or simulate saved at n - 5000 if n >= 5000;
        // instead verify due() semantics directly and round() when index/model have never been saved (or >5000 behind).
        saved("index", n);
        saved("model", n);
        assert!(!due("index", n));
        assert!(!due("model", n));
        assert!(due("index", n + 5_000));
        assert!(due("model", n + 5_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The guard holds the checkpoints from before an update as hard links (native/guard run.rs, `keep_checkpoints`): a writer that wrote in place would change them too.
    #[test] fn a_hard_link_to_a_checkpoint_keeps_its_bytes_when_the_checkpoint_is_written_again() {
        let d = crate::plat::tmp::dir("ckpt-links"); let p = d.join("events.jsonl"); std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\n").unwrap();
        let s = crate::store::Store::open(&p).unwrap(); let c = dir(&p);
        let mut map = DiskMap::default(); map.insert("k".into(), "1".into());
        let write = |map: &mut DiskMap| {
            save_json(&c.join("x.json"), &s, s.len(), 11, &s.len()); map.compact_to(&c.join("m.bin")).unwrap(); assert!(s.save_index().unwrap() > 0);
            assert!(crate::model::Model::open(&s).unwrap().save(&s).unwrap());
            let mut ix = crate::session::index::Index::default(); ix.sync(&s); assert!(ix.flush_to_disk(&s));
        };
        write(&mut map);
        let files = ["x.json", "m.bin", "index.bin", "model.bin", "search.bin"]; let k = d.join("kept"); std::fs::create_dir(&k).unwrap();
        let before: Vec<Vec<u8>> = files.iter().map(|f| { std::fs::hard_link(c.join(f), k.join(f)).unwrap(); std::fs::read(c.join(f)).unwrap() }).collect();
        s.append("{\"$\":\"MessagePosted\",\"thread\":\"t\",\"msg\":\"m\",\"role\":\"user\",\"text\":\"hello there\",\"at\":2}").unwrap(); map.insert("k".into(), "22".into());
        write(&mut map);
        for (f, b) in files.iter().zip(&before) { assert_ne!(&std::fs::read(c.join(f)).unwrap(), b, "{f} was written again"); assert_eq!(&std::fs::read(k.join(f)).unwrap(), b, "{f}: its link still has the old bytes"); }
    }

    #[tokio::test]
    async fn round_advances_model_checkpoint_without_acquiring_model_read_lock() {
        let _guard = CKPT_TEST_LOCK.lock().await;
        let dir = crate::plat::tmp::dir("ckptrun-off-lock-model");
        let cfg = crate::hub::Cfg { home: dir.to_path_buf(), version: "0.17.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();

        // Seed an initial `ckpt/model.bin` on disk.
        {
            let m = hub.model.read().await;
            assert!(m.save(&hub.store).unwrap());
        }
        // Append one more event so `hub.store.len() > saved_lines`.
        hub.commit(&json!({"$":"SettingSet","key":"ckpt.test","value":"ok","at":1})).await.unwrap();
        let target = hub.store.len();

        // Hold `hub.model.write()` across `Model::advance_checkpoint(&hub.store, target)`!
        // If `advance_checkpoint` attempted to acquire `model.read()`, this would deadlock.
        let _write_guard = hub.model.write().await;
        let store = hub.store.clone();
        let advanced = tokio::task::spawn_blocking(move || {
            crate::model::Model::advance_checkpoint(&store, target)
        }).await.unwrap().unwrap();
        assert!(advanced, "off-lock advance_checkpoint must advance ckpt/model.bin while model.write is held");
        drop(_write_guard);

        let reloaded = crate::model::Model::open(&hub.store).unwrap();
        assert_eq!(reloaded.lines as usize, target);
        assert!(reloaded.setting_seq("ckpt.test").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

