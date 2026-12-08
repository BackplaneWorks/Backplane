//! P2-2 `drc_diff` MCP tool: runs KiCad DRC (`kicad-cli pcb drc --format json`) with optional
//! `--refill-zones` and `--schematic-parity`, summarizes `{errors, warnings, unconnected, parity}`,
//! and diffs against a baseline `drc_report.json` or baseline `.kicad_pcb` to return
//! `new_vs_baseline[]` and `gone_vs_baseline[]`.
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}};

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub errors: usize,
    pub warnings: usize,
    pub unconnected: usize,
    pub parity: usize,
    pub entries: Vec<(String, Value)>, // (fingerprint, compact finding)
}

fn finding_key(section: &str, v: &Value) -> (String, Value) {
    let ty = v["type"].as_str().unwrap_or("");
    let sev = v["severity"].as_str().unwrap_or("");
    let desc = v["description"].as_str().unwrap_or("");
    let mut items: Vec<String> = v["items"].as_array().map(|arr| {
        arr.iter().filter_map(|i| i["description"].as_str().map(String::from)).collect()
    }).unwrap_or_default();
    items.sort();
    let key = format!("{section}|{ty}|{sev}|{desc}|{}", items.join(";"));
    let mut compact = json!({
        "section": section,
        "type": ty,
        "severity": sev,
        "description": desc,
        "items": items,
    });
    if section == "parity" && ty == "missing_footprint" {
        compact["suggested_actions"] = json!([
            "delete_from_schematic",
            "mark_dnp_exclude_from_board",
            "accept_known_difference"
        ]);
    }
    (key, compact)
}

pub fn summarize_report(report: &Value) -> Summary {
    let mut s = Summary::default();
    for v in report["violations"].as_array().into_iter().flatten() {
        match v["severity"].as_str().unwrap_or("") {
            "error" => s.errors += 1,
            "warning" => s.warnings += 1,
            _ => {}
        }
        s.entries.push(finding_key("violation", v));
    }
    for v in report["unconnected_items"].as_array().into_iter().flatten() {
        s.unconnected += 1;
        s.entries.push(finding_key("unconnected", v));
    }
    for v in report["schematic_parity"].as_array().into_iter().flatten() {
        s.parity += 1;
        s.entries.push(finding_key("parity", v));
    }
    s
}

pub fn diff_reports(current: &Value, baseline: Option<&Value>) -> Value {
    let cur = summarize_report(current);
    let mut out = json!({
        "errors": cur.errors,
        "warnings": cur.warnings,
        "unconnected": cur.unconnected,
        "parity": cur.parity,
    });
    if let Some(base_val) = baseline {
        let base = summarize_report(base_val);
        let mut base_counts: HashMap<String, usize> = HashMap::new();
        for (k, _) in &base.entries { *base_counts.entry(k.clone()).or_insert(0) += 1; }
        let mut cur_counts: HashMap<String, usize> = HashMap::new();
        for (k, _) in &cur.entries { *cur_counts.entry(k.clone()).or_insert(0) += 1; }

        let mut new_vs = Vec::new();
        let mut seen_new: HashMap<String, usize> = HashMap::new();
        for (k, v) in &cur.entries {
            let b_n = base_counts.get(k).copied().unwrap_or(0);
            let s_n = seen_new.entry(k.clone()).or_insert(0);
            *s_n += 1;
            if *s_n > b_n { new_vs.push(v.clone()); }
        }
        let mut gone_vs = Vec::new();
        let mut seen_gone: HashMap<String, usize> = HashMap::new();
        for (k, v) in &base.entries {
            let c_n = cur_counts.get(k).copied().unwrap_or(0);
            let s_n = seen_gone.entry(k.clone()).or_insert(0);
            *s_n += 1;
            if *s_n > c_n { gone_vs.push(v.clone()); }
        }
        out["baseline"] = json!({
            "errors": base.errors,
            "warnings": base.warnings,
            "unconnected": base.unconnected,
            "parity": base.parity,
        });
        out["new_vs_baseline_count"] = json!(new_vs.len());
        out["gone_vs_baseline_count"] = json!(gone_vs.len());
        out["new_vs_baseline"] = json!(new_vs.into_iter().take(64).collect::<Vec<_>>());
        out["gone_vs_baseline"] = json!(gone_vs.into_iter().take(64).collect::<Vec<_>>());
    }
    out
}

fn run_kicad_drc(cli: &str, board: &Path, refill_zones: bool, schematic_parity: bool) -> Result<Value, String> {
    let tmp_dir = crate::plat::tmp::dir("bp-drc");
    let tmp = tmp_dir.join(format!("drc-{}.json", crate::files::kicad::watch::fnv(&board.to_string_lossy())));
    let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Local, cli);
    cmd.args(["pcb", "drc", "--format", "json", "--severity-all", "-o"]).arg(&tmp);
    if refill_zones { cmd.arg("--refill-zones"); }
    if schematic_parity { cmd.arg("--schematic-parity"); }
    cmd.arg(board);
    let out = cmd.output().map_err(|e| format!("could not run kicad-cli: {e}"))?;
    let bytes = std::fs::read(&tmp);
    let bytes = bytes.map_err(|_| {
        let err = String::from_utf8_lossy(&out.stderr);
        format!("kicad-cli pcb drc produced no report (exit {:?}): {}", out.status.code(), err.trim())
    })?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid DRC JSON report: {e}"))
}

fn resolve_path(cwd: &str, raw: &str) -> PathBuf {
    let p = Path::new(raw.trim());
    if p.is_absolute() || cwd.is_empty() { p.to_path_buf() } else { Path::new(cwd).join(p) }
}

pub fn def() -> Value {
    json!({
        "name": "drc_diff",
        "description": "Run KiCad DRC on a board (using Backplane's selected kicad-cli) and optionally diff against a baseline drc_report.json or baseline .kicad_pcb. Returns exact counts (errors, warnings, unconnected, parity) plus new_vs_baseline and gone_vs_baseline findings.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "board": { "type": "string", "description": "Path to the .kicad_pcb file" },
                "baseline": { "type": "string", "description": "Optional path to a baseline drc_report.json or baseline .kicad_pcb" },
                "refill_zones": { "type": "boolean", "description": "Refill zones before DRC (default true)" },
                "schematic_parity": { "type": "boolean", "description": "Check schematic parity (default true)" }
            },
            "required": ["board"]
        }
    })
}

pub async fn call(hub: &std::sync::Arc<crate::hub::Hub>, cwd: &str, a: &Value) -> (bool, Value) {
    let raw = a.get("board").and_then(Value::as_str).unwrap_or("").trim();
    if raw.is_empty() { return (false, json!({"error": "board path is required"})) }
    let board = resolve_path(cwd, raw);
    if !board.is_file() { return (false, json!({"error": format!("board not found: {}", board.display())})) }
    let refill = a.get("refill_zones").and_then(Value::as_bool).unwrap_or(true);
    let parity = a.get("schematic_parity").and_then(Value::as_bool).unwrap_or(true);
    let base_raw = a.get("baseline").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let base_path = (!base_raw.is_empty()).then(|| resolve_path(cwd, &base_raw));

    let env = super::ipc::runtime(hub).await;
    if env.cli.is_empty() { return (false, json!({"error": "no kicad-cli runtime configured"})) }
    let cli = env.cli.clone();

    let res = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let cur = run_kicad_drc(&cli, &board, refill, parity)?;
        let base = match base_path {
            Some(ref bp) if bp.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json")) => {
                let b = std::fs::read(bp).map_err(|e| format!("could not read baseline {}: {e}", bp.display()))?;
                Some(serde_json::from_slice(&b).map_err(|e| format!("invalid baseline JSON: {e}"))?)
            }
            Some(ref bp) => Some(run_kicad_drc(&cli, bp, refill, parity)?),
            None => None,
        };
        let mut out = diff_reports(&cur, base.as_ref());
        out["board"] = json!(board.to_string_lossy());
        out["kicad_cli"] = json!(cli);
        Ok(out)
    }).await;

    match res {
        Ok(Ok(v)) => (true, v),
        Ok(Err(e)) => (false, json!({"error": e})),
        Err(e) => (false, json!({"error": format!("drc_diff task failed: {e}")})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_reports_counts_and_identifies_new_and_gone_findings() {
        let baseline = json!({
            "violations": [
                {"type": "silk_over_copper", "severity": "warning", "description": "Silk over pad", "items": [{"description": "R1"}]},
                {"type": "silk_over_copper", "severity": "warning", "description": "Silk over pad", "items": [{"description": "J1"}]}
            ],
            "unconnected_items": [],
            "schematic_parity": [
                {"type": "extra_footprint", "severity": "warning", "description": "Extra footprint", "items": [{"description": "H1"}]}
            ]
        });
        let current = json!({
            "violations": [
                {"type": "silk_over_copper", "severity": "warning", "description": "Silk over pad", "items": [{"description": "R1"}]}
            ],
            "unconnected_items": [],
            "schematic_parity": [
                {"type": "extra_footprint", "severity": "warning", "description": "Extra footprint", "items": [{"description": "H1"}]},
                {"type": "missing_footprint", "severity": "warning", "description": "Missing footprint", "items": [{"description": "J1"}]}
            ]
        });
        let d = diff_reports(&current, Some(&baseline));
        assert_eq!(d["errors"], 0);
        assert_eq!(d["warnings"], 1);
        assert_eq!(d["parity"], 2);
        assert_eq!(d["baseline"]["warnings"], 2);
        assert_eq!(d["baseline"]["parity"], 1);
        assert_eq!(d["new_vs_baseline_count"], 1);
        assert_eq!(d["gone_vs_baseline_count"], 1);
        assert_eq!(d["new_vs_baseline"][0]["type"], "missing_footprint");
        assert_eq!(
            d["new_vs_baseline"][0]["suggested_actions"],
            json!(["delete_from_schematic", "mark_dnp_exclude_from_board", "accept_known_difference"])
        );
        assert_eq!(d["gone_vs_baseline"][0]["items"][0], "J1");
    }
}
