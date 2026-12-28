//! Build the header from the displayed page and verified source facts.
use super::{files_trail_at, page_root_crumb, s};
use serde_json::{json, Value};

/// Normalize separators on behalf of Windows peers too. Accept an absolute path
/// only when it names a descendant of this particular project.
pub(super) fn relative(root: &str, path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    let rel = path.strip_prefix(&format!("{}/", root.trim_end_matches('/')))
        .filter(|_| !root.is_empty()).unwrap_or(&path);
    if rel.is_empty() || rel.split('/').any(|p| p.is_empty() || matches!(p,"."|"..") || p.contains(':') || p.chars().any(char::is_control)) { return None }
    Some(rel.to_owned())
}

pub(super) struct Sources<'a> {
    pub root: &'a str, pub board: &'a str, pub schematic: &'a str,
    pub file: &'a str, pub sheet: &'a str, pub directory: &'a str,
    pub root_sheet: &'a str, pub has_board: Option<bool>, pub has_sheet: Option<bool>, pub has_set: Option<bool>,
    pub set: &'a str, pub made_at: Option<u64>,
    pub mech_rel: &'a str,
}

pub(super) fn identity(page: &str, viewer: &Value, sources: &Sources, exists: &impl Fn(&str) -> Option<bool>) -> Value {
    let label = match page {
        "board"=>"Board", "schematic"=>"Schematic", "3d"=>"3D", "gerbers"=>"Gerbers",
        "split"=>"Split", "mech"=>"Mech", "files"=>"Files", "review"=>"Review", "diff"=>"Diff",
        "image"=>"Image", "pdf"=>"PDF", "text"=>"Text", "browser"=>"Browser", "simulation"=>"Simulation", "system"=>"System", _=>return Value::Null,
    };
    let mut out = json!({"page":page,"label":label});
    let path = match page {
        "board"|"3d"=>sources.board, "schematic"|"simulation"=>sources.schematic,
        "gerbers"=>sources.set,
        "mech"=>if !sources.mech_rel.is_empty() { sources.mech_rel } else { s(&viewer["mech"], "rel") },
        "files"=>sources.directory,
        "image"|"pdf"|"text"=>sources.file, _=>"",
    };
    if page == "files" {
        let dir = relative(sources.root, path);
        out["trail"] = json!(files_trail_at(page_root_crumb(viewer), dir.as_deref().unwrap_or("")));
    }
    if !matches!(page,"review"|"diff"|"browser"|"split"|"system") && !(page=="files" && path.is_empty()) {
        match relative(sources.root,path) {
            Some(rel) => match exists(&rel) {
                Some(true) => {
                    out["source"] = json!({"rel":rel, "name":rel.rsplit('/').next()});
                    match page {
                        "schematic" if relative(sources.root, sources.sheet).as_deref() == Some(rel.as_str())
                            && relative(sources.root, sources.root_sheet).is_some_and(|root| root != rel) => out["sheet"] = json!(rel),
                        "mech" => out["part"] = json!(rel),
                        "gerbers" => out["set"] = json!({"rel":rel,"madeAt":sources.made_at}),
                        _ => {}
                    }
                }
                Some(false) => out["missing"] = json!(true),
                None => {}
            },
            None if path.is_empty() => {
                let available = match page {
                    "board" | "3d" => sources.has_board,
                    "schematic" | "simulation" => sources.has_sheet,
                    "gerbers" => sources.has_set,
                    _ => Some(false),
                };
                if available == Some(false) { out["missing"] = json!(true); }
            }
            None => out["missing"] = json!(true),
        }
    }
    match page {
        "split" => out["panes"] = json!(["schematic","board","3d"].map(|p| identity(p,viewer,sources,exists))),
        "diff" => out["scope"] = json!("Thread changes"),
        "review" => {
            let tab = viewer["review"]["tabs"].as_array().and_then(|tabs|
                tabs.iter().find(|tab| tab["on"] == true)).and_then(|tab| tab["page"].as_str());
            match tab {
                Some("bom") => {
                    let versions = viewer["designPanels"]["bom"]["versions"].as_array();
                    let scope = versions.filter(|v| !v.is_empty()).map(|versions| versions.iter()
                        .map(|v| v.as_str().filter(|s| !s.is_empty()).unwrap_or("Working copy"))
                        .collect::<Vec<_>>().join(" → ")).unwrap_or_else(|| "Working copy".into());
                    out["scope"] = json!(scope);
                }
                Some("checks") => out["scope"] = json!("Working copy"),
                _ => {}
            }
        }
        _ => {}
    }
    out
}

