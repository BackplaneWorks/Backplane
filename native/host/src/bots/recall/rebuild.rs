//! Rebuild an existing V1 history without a burst of provider requests. Only
//! messages from the archive-aware V2 index enter the new tree. Partial writes
//! are resumable. Subsequent turns use the configured one-shot writer.
use super::{compact, now_s, tree, Kept, Leaf, Part, Reader, Recall, Store, BATCH};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Audit {
    pub(super) through: usize,
    pub(super) bad: HashSet<Part>,
}

impl Audit {
    // Check every referenced event once after restart, then just new pointers.
    // An invalid child invalidates all ancestors, even if their wording looks OK.
    fn update(&mut self, store: &Store, kept: &Kept, leaves: &[Leaf]) {
        let r = Reader::new(store, kept, leaves);
        let mut changed = Vec::new();
        for (level, row) in kept.nodes.iter().enumerate() {
            for (i, ptr) in row.iter().enumerate() {
                if (*ptr >> 6) as usize > self.through {
                    changed.push((level as u32, i as u64));
                }
            }
        }
        let mut needed = changed.clone();
        let mut original = Vec::new();
        for &p in &changed {
            needed.extend(tree::halves(p));
            if p.0 == 0 {
                original.push(p);
            }
        }
        r.preload_parts(&needed);
        r.preload_messages(&original);
        for p in changed {
            let ok = r
                .line(p)
                .zip(r.source(p))
                .is_some_and(|(line, src)| compact::valid(p, &line, &src))
                && tree::halves(p).iter().all(|h| !self.bad.contains(h));
            if ok {
                self.bad.remove(&p);
            } else {
                let mut node = p;
                while node.0 <= 40 {
                    if kept.at(node).is_some() {
                        self.bad.insert(node);
                    }
                    node = tree::parent(node);
                }
            }
        }
        self.through = kept.revision;
    }

    fn mask(&self, kept: &mut Kept, count: usize) {
        for &(l, i) in &self.bad {
            if let Some(ptr) = kept
                .nodes
                .get_mut(l as usize)
                .and_then(|row| row.get_mut(i as usize))
            {
                *ptr = 0;
            }
        }
        let mut next = 0;
        for &p in &kept.parts {
            if p.0 > 40
                || p.1 >= count as u64
                || tree::span(p).0 != next
                || tree::span(p).1 >= count as u64
                || (p.0 > 0 && kept.at(p).is_none())
            {
                kept.parts.clear();
                break;
            }
            next = tree::span(p).1 + 1;
        }
    }
}

impl Reader<'_> {
    fn preload_messages(&self, parts: &[Part]) {
        for chunk in parts.chunks(256) {
            let idxs: Vec<_> = chunk
                .iter()
                .filter_map(|p| self.leaves.get(p.1 as usize).map(|l| l.seq as usize - 1))
                .collect();
            if let Ok(lines) = self.store.get_many(&idxs) {
                let mut pm = self.parsed_msgs.borrow_mut();
                for (idx, line) in idxs.into_iter().zip(lines) {
                    if let Some(parsed) = super::message_of(&line) {
                        pm.insert(idx + 1, std::sync::Arc::new(parsed));
                    }
                }
            }
        }
    }

    fn historical(&mut self, th: &str) -> Vec<Value> {
        let count = self.leaves.len() as u64;
        let mut events = vec![];
        let now = now_s();
        let mut needed = vec![];
        for l in 0..=40 {
            for i in 0..(count >> l) {
                if l == 0 || self.kept.at((l, i)).is_some() {
                    needed.push((l, i));
                }
            }
        }
        self.preload_parts(&needed);
        for l in 0..=40 {
            if count >> l == 0 {
                break;
            }
            let mut level = Vec::new();
            for i in 0..(count >> l) {
                let p = (l, i);
                if self.built(p) {
                    continue;
                }
                let Some(line) = self.source(p).and_then(|src| compact::extract(p, &src)) else {
                    continue;
                };
                level.push(json!([l, i, line]));
                self.draft.insert(p, line);
            }
            for nodes in level.chunks(BATCH) {
                events.push(json!({"$":"RecallNotedV2","thread":th,"nodes":nodes,"at":now}));
            }
        }
        events
    }
}

impl Recall {
    pub(super) async fn kept(&self, th: &str, leaves: &[Leaf]) -> Kept {
        let Some(b) = self.bots.upgrade() else {
            return Kept::default();
        };
        let Some(mut kept) = b.world_read().await.recall_v2.get(th).cloned() else {
            return Kept::default();
        };
        let mut guard = self.audit.lock().await;
        let audit = guard.entry(th.to_owned()).or_default();
        if audit.through != kept.revision {
            let mut next = if audit.through > kept.revision {
                Audit::default()
            } else {
                audit.clone()
            };
            let (store, rows) = (self.hub.store.clone(), leaves.to_vec());
            let Ok((checked, updated)) = tokio::task::spawn_blocking(move || {
                next.update(&store, &kept, &rows);
                (kept, next)
            })
            .await
            else {
                return Kept::default();
            };
            kept = checked;
            *audit = updated;
            self.mark_ckpt_dirty();
        }
        audit.mask(&mut kept, leaves.len());
        kept
    }

    pub(super) async fn migrate(&self, th: &str) {
        let Some(b) = self.bots.upgrade() else { return };
        {
            let w = b.world_read().await;
            if !w.recall.contains_key(th) || w.recall_v2.get(th).is_some_and(|k| k.indexed) {
                return;
            }
        }
        let leaves = self.leaves(th).await;
        if leaves.is_empty() {
            return;
        }
        let kept = self.kept(th, &leaves).await;
        let (store, id) = (self.hub.store.clone(), th.to_string());
        let Ok(events) = tokio::task::spawn_blocking(move || {
            Reader::new(&store, &kept, &leaves).historical(&id)
        })
        .await
        else {
            return;
        };
        for chunk in events.chunks(64) {
            if !self.on(th) {
                return;
            }
            if let Err(e) = self.hub.commit_many(chunk).await {
                eprintln!("recall: {th}: migration paused: {e:#}");
                return;
            }
        }
        // Write a completion marker even for a small tree that needs no merges.
        let _ = self.view(th).await;
        let parts = b
            .world_read()
            .await
            .recall_v2
            .get(th)
            .map(|k| k.parts.clone())
            .unwrap_or_default();
        if let Err(e) = self
            .hub
            .commit_many(&[
                json!({"$":"RecallViewV2","thread":th,"parts":parts,"indexed":true,"at":now_s()}),
            ])
            .await
        {
            eprintln!("recall: {th}: migration marker failed: {e:#}");
        }
    }
}
