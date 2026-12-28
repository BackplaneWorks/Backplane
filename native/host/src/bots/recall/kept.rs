//! A thread's memory tree as the bots world folds it from the log (RecallNoted, RecallView): read by the bots fold, so an input of its checkpoint (fold_inputs.rs).
use serde_json::Value;
use super::tree::Part;

/// A thread's tree as the log holds it: each written line's place (`line`·64 + its place in its RecallNoted, 0 none) by level and
/// index, and the view a batch merge last kept.
#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kept { pub nodes: Vec<Vec<u64>>, pub parts: Vec<Part>,
    #[serde(default)] pub revision: usize,
    #[serde(default)] pub indexed: bool,
    // The pre-filter prefix already has permanent node IDs. Reproduce its
    // numbering even when rebuilding from the log without recall.json.
    #[serde(default)] pub legacy_through: usize,
    #[serde(default)] pub extractive: std::collections::BTreeSet<Part>,
}
impl Kept {
    /// RecallNoted at log line `line` (1-based): its lines, [[l, i, text], ...]
    pub fn noted(&mut self, line: usize, e: &Value) {
        self.revision = line;
        if e["$"] == "RecallNotedV2" && e["filter"] != 2 { self.legacy_through = line; }
        for (k, n) in e["nodes"].as_array().into_iter().flatten().enumerate().take(64) {
            let (Some(l), Some(i)) = (n[0].as_u64(), n[1].as_u64()) else { continue };
            if l > 40 || i > (1 << 40) { continue }
            // A repaired line supersedes any summaries made from its old text.
            if e["$"] == "RecallNotedV2" {
                if i >= line as u64 { continue }
                let part = (l as u32, i);
                if l > 0 && e["model"] != true && n[2].as_str().is_some_and(|s| s.contains(" · ")) {
                    self.extractive.insert(part);
                } else {
                    self.extractive.remove(&part);
                }
                let mut parent = super::tree::parent((l as u32, i));
                while parent.0 < self.nodes.len() as u32 {
                    self.extractive.remove(&parent);
                    if let Some(ptr) = self.nodes[parent.0 as usize].get_mut(parent.1 as usize) { *ptr = 0; }
                    parent = super::tree::parent(parent);
                }
            }
            let (l, i) = (l as usize, i as usize);
            if self.nodes.len() <= l { self.nodes.resize(l + 1, vec![]) }
            if self.nodes[l].len() <= i { self.nodes[l].resize(i + 1, 0) }
            self.nodes[l][i] = ((line as u64) << 6) | k as u64;
        }
    }
    /// RecallView: the kept view, [[l, i], ...]
    pub fn viewed(&mut self, e: &Value) {
        self.indexed |= e["indexed"] == true;
        self.parts = e["parts"].as_array().into_iter().flatten().filter_map(|p| Some((p[0].as_u64()? as u32, p[1].as_u64()?))).collect();
    }
    /// Where a written line is: (log line, 1-based; its place in that event)
    pub fn at(&self, (l, i): Part) -> Option<(usize, usize)> {
        let v = *self.nodes.get(l as usize)?.get(i as usize)?;
        if v == 0 { None } else { Some(((v >> 6) as usize, (v & 63) as usize)) }
    }
    pub fn written(&self) -> usize { self.nodes.iter().map(|l| l.iter().filter(|v| **v != 0).count()).sum() }
    /// All distinct 1-based `RecallNoted` log line numbers referenced by this tree.
    pub fn all_lines(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = self.nodes.iter().flat_map(|l| l.iter().copied()).filter(|&v| v != 0).map(|v| (v >> 6) as usize).collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }
}
