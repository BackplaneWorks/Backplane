//! Rebuild an existing V1 history without a burst of provider requests. Only
//! messages from the archive-aware V2 index enter the new tree. Partial writes
//! are resumable. Subsequent turns use the configured one-shot writer.
use super::{compact, now_s, tree, Kept, Leaf, LeafTexts, NotedLens, NotedTexts, Part, Reader, Recall, Store, BATCH};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::{Arc, OnceLock}};

/// A validated tree and its immutable index. Keep both out of the checkpoint.
#[derive(Default)]
pub(super) struct Snapshot {
    tree: Kept,
    lines: OnceLock<Vec<usize>>,
    written: OnceLock<usize>,
}
impl std::ops::Deref for Snapshot {
    type Target = Kept;
    fn deref(&self) -> &Kept { &self.tree }
}
impl Snapshot {
    pub(super) fn all_lines(&self) -> &[usize] { self.lines.get_or_init(|| self.tree.all_lines()) }
    pub(super) fn written(&self) -> usize { *self.written.get_or_init(|| self.tree.written()) }
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Audit {
    pub(super) through: usize,
    pub(super) bad: HashSet<Part>,
    #[serde(skip)]
    cached: Option<Arc<Snapshot>>,
}

impl Audit {
    // Check every referenced event once after restart, then just new pointers.
    // An invalid child invalidates all ancestors, even if their wording looks OK.
    fn update(
        &mut self,
        store: &Store,
        kept: &Kept,
        leaves: &[Leaf],
        noted_lens: &NotedLens,
        noted_texts: &NotedTexts,
        leaf_texts: &LeafTexts,
    ) {
        let r = Reader::with_caches(store, kept, leaves, noted_lens, Some(noted_texts), Some(leaf_texts));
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
    pub(super) fn preload_messages(&self, parts: &[Part]) {
        let q = self.store.quarantine_count();
        let mut msg_lines: Vec<usize> = Vec::new();
        {
            let mut pm = self.parsed_msgs.borrow_mut();
            let mut shared_leaf = self.leaf_texts.map(|lt| lt.lock().unwrap());
            for p in parts {
                if let Some(l) = self.leaves.get(p.1 as usize) {
                    let line = l.seq as usize;
                    if line > 0 && !pm.contains_key(&line) {
                        if let Some(hit) = shared_leaf.as_mut().and_then(|c| c.get(q, line)) {
                            pm.insert(line, hit);
                        } else {
                            msg_lines.push(line);
                        }
                    }
                }
            }
        }
        if msg_lines.is_empty() {
            return;
        }
        msg_lines.sort_unstable();
        msg_lines.dedup();
        let mut newly_leaves: Vec<(usize, std::sync::Arc<(u8, String, u64)>)> = Vec::with_capacity(msg_lines.len());
        for chunk in msg_lines.chunks(256) {
            let idxs: Vec<_> = chunk.iter().map(|&line| line - 1).collect();
            if let Ok(lines) = self.store.get_many(&idxs) {
                let mut pm = self.parsed_msgs.borrow_mut();
                for (&line, raw) in chunk.iter().zip(lines) {
                    if let Some(parsed) = super::message_of(&raw) {
                        let arc = std::sync::Arc::new(parsed);
                        pm.insert(line, std::sync::Arc::clone(&arc));
                        newly_leaves.push((line, arc));
                    }
                }
            }
        }
        if !newly_leaves.is_empty() {
            if let Some(shared) = self.leaf_texts {
                let mut c = shared.lock().unwrap();
                for (line, msg) in newly_leaves {
                    c.put(q, line, msg);
                }
            }
        }
    }

    pub(super) fn historical(&mut self, th: &str) -> Vec<Value> {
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
                events.push(json!({"$":"RecallNotedV2","filter":2,"thread":th,"nodes":nodes,"at":now}));
            }
        }
        events
    }
}

impl Recall {
    pub(super) async fn kept(&self, th: &str, leaves: &[Leaf]) -> Arc<Snapshot> {
        let Some(b) = self.bots.upgrade() else { return Default::default() };
        let mut guard = self.audit.lock().await;
        let audit = guard.entry(th.to_owned()).or_default();
        let mut kept = {
            let world = b.world_read().await;
            let Some(tree) = world.recall_v2.get(th) else {
                *audit = Audit::default();
                return Default::default();
            };
            if let Some(hit) = &audit.cached {
                if hit.revision == tree.revision && hit.parts == tree.parts
                    && super::tree::end(&hit.parts) <= leaves.len() as u64 {
                    return hit.clone();
                }
            }
            tree.clone()
        };
        audit.cached = None;
        if audit.through != kept.revision {
            let mut next = if audit.through > kept.revision {
                Audit::default()
            } else {
                audit.clone()
            };
            let (store, rows, noted_lens, noted_texts, leaf_texts) = (
                self.hub.store.clone(),
                leaves.to_vec(),
                self.noted_lens.clone(),
                self.noted_texts.clone(),
                self.leaf_texts.clone(),
            );
            let Ok((checked, updated)) = tokio::task::spawn_blocking(move || {
                next.update(&store, &kept, &rows, &noted_lens, &noted_texts, &leaf_texts);
                (kept, next)
            })
            .await
            else {
                return Default::default();
            };
            kept = checked;
            *audit = updated;
            self.mark_ckpt_dirty();
        }
        audit.mask(&mut kept, leaves.len());
        let snapshot = Arc::new(Snapshot { tree: kept, ..Default::default() });
        audit.cached = Some(snapshot.clone());
        snapshot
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
        let (store, id, noted_lens, noted_texts, leaf_texts) = (
            self.hub.store.clone(),
            th.to_string(),
            self.noted_lens.clone(),
            self.noted_texts.clone(),
            self.leaf_texts.clone(),
        );
        let Ok(events) = tokio::task::spawn_blocking(move || {
            Reader::with_caches(&store, &kept, &leaves, &noted_lens, Some(&noted_texts), Some(&leaf_texts)).historical(&id)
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
