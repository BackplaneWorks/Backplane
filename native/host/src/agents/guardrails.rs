//! P1-3 Agent guardrails:
//! 1. Intent-declared read-only paths (`never edit:` / `read-only:` / `do not edit:` in `.backplane/intent.md`)
//!    enforced at the MCP tool layer so agents cannot modify or drop scratch files into protected design folders.
//! 2. Per-turn repeated-read detection: hashes `(path, range)` per thread and emits a nudge on the 3rd+
//!    identical read in a single turn.
//! 3. Default per-project scratch folder (`<cwd>/.backplane/scratch/`) guidance.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) { s.to_ascii_lowercase() } else { s }
}

fn is_under(target: &str, rule: &str) -> bool {
    if target.is_empty() || rule.is_empty() { return false }
    target == rule || (target.len() > rule.len() && target.starts_with(rule) && target.as_bytes()[rule.len()] == b'/')
}

/// Extract protected paths from `.backplane/intent.md` lines like:
/// `never edit: hardware/rev_a, hardware/rev_a_antenna`
/// `- Read-only: \`ref_board\`, \`golden/\``
pub fn parse_readonly_rules(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches(['-', '*', '>', ' ']);
        let low = trimmed.to_ascii_lowercase();
        let rest = ["never edit:", "read-only:", "readonly:", "do not edit:", "do not modify:", "protected:"]
            .iter()
            .find_map(|prefix| low.starts_with(prefix).then(|| &trimmed[prefix.len()..]));
        let Some(rest) = rest else { continue };
        for raw in rest.split([',', ';']) {
            let tok = raw.trim().trim_matches(['`', '"', '\'', '(', ')', '.']).trim();
            if tok.is_empty() || tok.contains("http://") || tok.contains("https://") { continue }
            // Drop trailing parenthetical comments like "foo (reference only)"
            let tok = tok.split(" (").next().unwrap_or(tok).trim().trim_matches('`');
            if !tok.is_empty() { out.push(tok.to_string()); }
        }
    }
    out
}

fn resolve_rule(cwd: &Path, rule: &str) -> Vec<PathBuf> {
    let p = Path::new(rule);
    if p.is_absolute() { return vec![p.to_path_buf()] }
    let mut cands = vec![cwd.join(p)];
    if let Some(parent) = cwd.parent() {
        cands.push(parent.join(p));
        if let Some(gp) = parent.parent() {
            cands.push(gp.join(p));
        }
    }
    cands
}

/// Check whether writing `target` is forbidden by `<cwd>/.backplane/intent.md` read-only rules.
pub fn check_write(cwd: &str, target: &str) -> Result<(), String> {
    if cwd.is_empty() || target.is_empty() { return Ok(()) }
    let cwd_p = Path::new(cwd);
    let intent_p = cwd_p.join(".backplane").join("intent.md");
    let Ok(text) = std::fs::read_to_string(&intent_p) else { return Ok(()) };
    let rules = parse_readonly_rules(&text);
    if rules.is_empty() { return Ok(()) }

    let tgt_p = {
        let p = Path::new(target);
        if p.is_absolute() { p.to_path_buf() } else { cwd_p.join(p) }
    };
    let tgt_norm = norm(&tgt_p);
    let tgt_canon = crate::plat::fs::canonicalize(&tgt_p).ok().map(|p| norm(&p));

    for rule in rules {
        for cand in resolve_rule(cwd_p, &rule) {
            let r_norm = norm(&cand);
            if is_under(&tgt_norm, &r_norm) {
                return Err(format!("Refused by .backplane/intent.md read-only rule (never edit `{rule}`): `{target}` is inside a protected path. Use `.backplane/scratch/` for throwaway scripts."));
            }
            if let (Some(ref tc), Ok(rc)) = (&tgt_canon, crate::plat::fs::canonicalize(&cand)) {
                let rc_norm = norm(&rc);
                if is_under(tc, &rc_norm) {
                    return Err(format!("Refused by .backplane/intent.md read-only rule (never edit `{rule}`): `{target}` is inside a protected path. Use `.backplane/scratch/` for throwaway scripts."));
                }
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct TurnReads {
    step: usize,
    seen: HashMap<String, (usize, usize)>, // key -> (first_step, count)
}

fn reads_map() -> &'static Mutex<HashMap<String, TurnReads>> {
    static M: OnceLock<Mutex<HashMap<String, TurnReads>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// Clear the per-turn read tracker when a new turn begins on `thread`.
pub fn reset_turn(thread: &str) {
    if thread.is_empty() { return }
    let mut m = reads_map().lock().unwrap();
    m.remove(thread);
}

/// Record a read of `(path, range)` on `thread`. On the 3rd+ identical read in one turn,
/// returns a short nudge telling the agent which step already read it.
pub fn note_read(thread: &str, path: &str, range: &str) -> Option<String> {
    if thread.is_empty() || path.is_empty() { return None }
    let mut m = reads_map().lock().unwrap();
    if m.len() > 512 && !m.contains_key(thread) { m.clear(); }
    let tr = m.entry(thread.to_string()).or_default();
    tr.step += 1;
    let key = format!("{}|{}", norm(Path::new(path)), range.trim());
    let entry = tr.seen.entry(key).or_insert((tr.step, 0));
    entry.1 += 1;
    if entry.1 >= 3 {
        Some(format!(
            "Note: you already read `{path}` ({}) at step {} of this turn ({} times now). Reuse what you already read instead of re-reading.",
            if range.trim().is_empty() { "full file" } else { range.trim() },
            entry.0,
            entry.1,
        ))
    } else {
        None
    }
}

/// Concise scratch-folder guidance for the agent prompt (emitted only when the project has a `.backplane/` folder).
pub fn scratch_prompt(cwd: &str) -> String {
    if cwd.is_empty() { return String::new() }
    let bp = Path::new(cwd).join(".backplane");
    if !bp.is_dir() { return String::new() }
    let scratch = bp.join("scratch");
    format!("\n<backplane_scratch>Put any throwaway or one-off inspection scripts in `{}` (never inside design or reference folders).</backplane_scratch>", scratch.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readonly_rule_in_intent_refuses_protected_writes_and_allows_scratch() {
        let root = crate::plat::tmp::dir("guardrails-ro");
        let work = root.join("hardware").join("rev_f");
        let prot = root.join("hardware").join("rev_e_antenna");
        std::fs::create_dir_all(work.join(".backplane")).unwrap();
        std::fs::create_dir_all(&prot).unwrap();
        std::fs::write(
            work.join(".backplane/intent.md"),
            "# Notes\n- never edit: hardware/rev_e, hardware/rev_e_antenna\n",
        ).unwrap();

        let bad = prot.join("scratch_segs.py");
        let err = check_write(&work.to_string_lossy(), &bad.to_string_lossy()).unwrap_err();
        assert!(err.contains("never edit"), "names the rule: {err}");
        assert!(err.contains("rev_e_antenna"), "names the path: {err}");

        let ok_scratch = work.join(".backplane/scratch/check.py");
        assert!(check_write(&work.to_string_lossy(), &ok_scratch.to_string_lossy()).is_ok());
    }

    #[test]
    fn repeated_read_nudges_on_third_read_and_resets_per_turn() {
        let th = "th-repeat-read-test";
        reset_turn(th);
        assert!(note_read(th, "board.kicad_pcb", "1..100").is_none());
        assert!(note_read(th, "board.kicad_pcb", "1..100").is_none());
        let nudge = note_read(th, "board.kicad_pcb", "1..100").expect("3rd read nudges");
        assert!(nudge.contains("step 1") && nudge.contains("3 times"), "{nudge}");
        assert!(note_read(th, "board.kicad_pcb", "101..200").is_none(), "different range does not nudge");
        reset_turn(th);
        assert!(note_read(th, "board.kicad_pcb", "1..100").is_none(), "reset clears history");
    }

    #[test]
    fn scratch_prompt_only_emits_when_backplane_dir_exists() {
        let root = crate::plat::tmp::dir("guardrails-scratch");
        assert!(scratch_prompt(&root.to_string_lossy()).is_empty());
        std::fs::create_dir_all(root.join(".backplane")).unwrap();
        let p = scratch_prompt(&root.to_string_lossy());
        assert!(p.contains("<backplane_scratch>") && p.contains(".backplane"), "{p}");
    }
}
