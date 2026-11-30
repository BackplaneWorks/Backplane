//! Settings > Skills, the hub's half: pure rows from `info["skills"]` + typed drafts (`page.rs`)
//! and page transitions (`step`), shared by desktop presenter (present/settings.rs) and Web/RPC (`skill.page`).
use super::model::CustomSkill;
use serde_json::{json, Map, Value};

pub struct Ui<'a> {
    pub get: &'a (dyn Fn(&str) -> Option<String> + Sync),
}
impl<'a> Ui<'a> {
    fn s(&self, k: &str) -> String { (self.get)(k).unwrap_or_default() }
    fn has(&self, k: &str) -> bool { (self.get)(k).is_some() }
}

pub const UI_KEYS: [&str; 4] = ["view", "mode", "rm", "err"];
pub const FIELDS: [&str; 7] = ["skname", "skdesc", "skbody", "skpath", "skgit", "skref", "sksub"];

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value {
    json!({"label": label, "action": action, "value": value, "on": on})
}
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value {
    json!({"label": label, "note": note, "buttons": buttons})
}
fn field(name: &str, hint: &str, value: &str, lines: u32) -> Value {
    let mut f = json!({"name": name, "hint": hint, "secret": false, "value": value});
    if lines > 1 { f["lines"] = json!(lines); }
    f
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn plural(n: usize, one: &str) -> String { format!("{n} {one}{}", if n == 1 { "" } else { "s" }) }

fn hsl(h: u32) -> String {
    let (s, l) = (0.45f32, 0.42f32);
    let c = (1. - (2. * l - 1.).abs()) * s;
    let hp = h as f32 / 60.;
    let x = c * (1. - (hp % 2. - 1.).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = l - c / 2.;
    format!("#{:02x}{:02x}{:02x}", ((r + m) * 255.) as u8, ((g + m) * 255.) as u8, ((b + m) * 255.) as u8)
}

pub fn icon(id: &str, title: &str, bg_override: Option<&str>) -> Value {
    let text = title
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "S".into());
    let bg = bg_override.map(str::to_string).unwrap_or_else(|| {
        let h = id.bytes().fold(13u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32)) % 360;
        hsl(h)
    });
    json!({"text": text, "bg": bg})
}

fn scope_line(sk: &CustomSkill, info: &Value) -> String {
    let mut parts = vec![];
    if !sk.providers.is_empty() { parts.push(sk.providers.join(", ")); }
    if !sk.projects.is_empty() {
        let names: Vec<String> = sk.projects.iter().map(|id| {
            info["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|x| x[0] == id.as_str())
                .and_then(|x| x[1].as_str())
                .unwrap_or(id)
                .to_string()
        }).collect();
        parts.push(names.join(", "));
    }
    if sk.bots.as_ref().is_some_and(Vec::is_empty) { parts.push("no bots".into()); }
    if !sk.model_pattern.is_empty() { parts.push(format!("model {}", sk.model_pattern)); }
    parts.join(" · ")
}

pub fn rows(info: &Value, ui: &Ui) -> Vec<Value> {
    let view = ui.s("view");
    let custom: Vec<Value> = info["custom"].as_array().cloned().unwrap_or_default();
    let bundled: Vec<Value> = info["bundled"].as_array().cloned().unwrap_or_default();
    let mut v = vec![];

    let n = custom.len();
    let lead = if n == 0 {
        "Custom and built-in skills for every agent Backplane runs: Claude, Codex, Antigravity, Grok, Muse, OpenCode, Pi, and Oh My Pi. Changes apply from each thread's next turn.".to_string()
    } else {
        format!("{} registered for every agent Backplane runs. Changes apply from each thread's next turn.", plural(n, "custom skill"))
    };
    v.push(json!({
        "kind": "head",
        "label": "Skills",
        "note": lead,
        "buttons": [btn("Add", "skill-view", if view == "add" { "" } else { "add" }, view == "add")],
        "primary": 0,
    }));

    let err = {
        let e = ui.s("err");
        if e.is_empty() { s(info, "notice").to_string() } else { e }
    };
    if !err.is_empty() {
        v.push(json!({
            "kind": "notice",
            "label": err,
            "note": "",
            "tone": "bad",
            "buttons": [btn("Dismiss", "skill-err", "", false)],
        }));
    }

    if view == "add" {
        add_rows(&mut v, ui);
    } else if let Some(id) = view.strip_prefix("edit:") {
        if let Some(x) = custom.iter().find(|x| x["skill"]["id"] == id) {
            edit_rows(&mut v, x, ui);
        }
    }

    v.push(json!({"kind": "group", "label": "Custom skills", "note": "", "buttons": []}));
    if custom.is_empty() && view.is_empty() {
        v.push(json!({
            "kind": "empty",
            "icon": "zap",
            "label": "No custom skills yet",
            "note": "Add a SKILL.md from markdown, a local folder, or a git repository to expose it across all providers and $skill autocomplete.",
            "buttons": [],
        }));
    }
    for x in &custom {
        custom_card_rows(&mut v, x, info, ui);
    }

    v.push(json!({"kind": "group", "label": "Built in", "note": "", "buttons": []}));
    for b in &bundled {
        bundled_card_rows(&mut v, b, ui);
    }

    let projects = info["projects"].as_array().cloned().unwrap_or_default();
    if !projects.is_empty() {
        v.push(json!({"kind": "group", "label": "Agents adding scripted skills", "note": "", "buttons": []}));
        let allow: Vec<&str> = info["allow"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        v.push(row(
            "Ask me first",
            "An agent can add markdown skills at once with skill_add. Skills with executable scripts wait for your one-tap OK unless their project allows it.",
            vec![],
        ));
        for p in projects.iter().take(40) {
            let (id, title) = (p[0].as_str().unwrap_or(""), p[1].as_str().unwrap_or(""));
            let on = allow.contains(&id);
            v.push(row(
                title,
                if on { "Its agents add scripted skills without asking." } else { "Its agents ask first." },
                vec![btn("ask", "skill-allow", &format!("{id}=ask"), !on), btn("allow", "skill-allow", &format!("{id}=allow"), on)],
            ));
        }
    }
    v
}

fn custom_card_rows(v: &mut Vec<Value>, x: &Value, info: &Value, ui: &Ui) {
    let sk: CustomSkill = serde_json::from_value(x["skill"].clone()).unwrap_or_default();
    let id = sk.id.as_str();
    let open = ui.s("view") == format!("open:{id}");
    let has_scripts = !sk.scripts.is_empty();
    let (pill_text, pill_tone) = if sk.enabled { ("On", "ok") } else { ("Off", "dim") };
    let mut meta = vec![format!("${id}")];
    if has_scripts { meta.push(plural(sk.scripts.len(), "script")); }
    let sc = scope_line(&sk, info);
    if !sc.is_empty() { meta.push(sc); }

    v.push(json!({
        "kind": "card",
        "id": id,
        "label": sk.title(),
        "note": format!("{pill_text} · {}", meta.join(" · ")),
        "title": sk.title(),
        "sub": if sk.description.is_empty() { s(x, "path") } else { sk.description.as_str() },
        "icon": icon(id, sk.title(), None),
        "pill": {"text": pill_text, "tone": pill_tone},
        "meta": meta.join(" · "),
        "open": open,
        "badge": if has_scripts { "Scripts" } else { "" },
        "press": {"action": "skill-view", "value": if open { String::new() } else { format!("open:{id}") }},
        "toggle": {"on": sk.enabled, "action": "skill-toggle", "value": id},
        "buttons": [
            btn(if sk.enabled { "on" } else { "off" }, "skill-toggle", id, sk.enabled),
            btn(if open { "Close" } else { "Open" }, "skill-view", &if open { String::new() } else { format!("open:{id}") }, open),
        ],
    }));

    if !open { return; }
    let from = v.len();

    if has_scripts {
        v.push(json!({
            "kind": "notice",
            "label": format!("Executable scripts: {}", sk.scripts.join(", ")),
            "note": "Agents may run these scripts in your environment.",
            "tone": "warn",
            "buttons": [],
        }));
    }

    let mut provs = vec![btn("all", "skill-scope", &format!("{id}|prov|"), sk.providers.is_empty())];
    for p in ["claude", "codex", "antigravity", "grok", "opencode", "muse", "pi", "omp"] {
        provs.push(btn(p, "skill-scope", &format!("{id}|prov|{p}"), sk.providers.iter().any(|x| x == p)));
    }
    v.push(row("Agents", "Which providers get it.", provs));

    let projects = info["projects"].as_array().cloned().unwrap_or_default();
    if !projects.is_empty() {
        let mut b = vec![btn("all", "skill-scope", &format!("{id}|proj|"), sk.projects.is_empty())];
        for p in projects.iter().take(24) {
            let pid = p[0].as_str().unwrap_or("");
            b.push(btn(p[1].as_str().unwrap_or(pid), "skill-scope", &format!("{id}|proj|{pid}"), sk.projects.iter().any(|x| x == pid)));
        }
        v.push(row("Projects", "Which projects' threads get it.", b));
    }

    let bots = info["bots"].as_array().cloned().unwrap_or_default();
    if !bots.is_empty() {
        let mut b = vec![
            btn("all", "skill-scope", &format!("{id}|bot|*"), sk.bots.is_none()),
            btn("none", "skill-scope", &format!("{id}|bot|-"), sk.bots.as_ref().is_some_and(Vec::is_empty)),
        ];
        for p in bots.iter().take(24) {
            let bid = p[0].as_str().unwrap_or("");
            b.push(btn(p[1].as_str().unwrap_or(bid), "skill-scope", &format!("{id}|bot|{bid}"), sk.bots.as_ref().is_some_and(|x| x.iter().any(|y| y == bid))));
        }
        v.push(row("Bots", "Which bots' agents get it.", b));
    }

    let preview = s(x, "preview");
    if !preview.is_empty() {
        v.push(json!({"kind": "code", "label": "SKILL.md", "note": "", "text": preview, "buttons": []}));
    }

    let rm = ui.s("rm") == id;
    v.push(json!({
        "kind": "actions",
        "label": "",
        "note": if rm { "Remove this skill from every agent? Press Remove again." } else { "" },
        "buttons": [
            btn("Edit", "skill-view", &format!("edit:{id}"), false),
            btn(if rm { "Remove for good" } else { "Remove" }, "skill-remove", id, rm),
        ],
    }));
    for r in v[from..].iter_mut() { r["in"] = json!(true); }
}

fn bundled_card_rows(v: &mut Vec<Value>, b: &Value, ui: &Ui) {
    let name = s(b, "name");
    let desc = s(b, "description");
    let enabled = b["enabled"] != false;
    let open = ui.s("view") == format!("bundled:{name}");
    v.push(json!({
        "kind": "card",
        "id": format!("bundled-{name}"),
        "label": name,
        "note": desc,
        "title": name,
        "sub": desc,
        "icon": icon(name, name, Some("#2f6f5e")),
        "compact": true,
        "open": open,
        "pill": if enabled { json!({"text": "On", "tone": "ok"}) } else { json!({"text": "Off", "tone": "dim"}) },
        "meta": format!("${name} · built in"),
        "press": {"action": "skill-view", "value": if open { String::new() } else { format!("bundled:{name}") }},
        "toggle": {"on": enabled, "action": "skill-bundled-toggle", "value": name},
        "buttons": [
            btn(if enabled { "on" } else { "off" }, "skill-bundled-toggle", name, enabled),
            btn(if open { "Close" } else { "Preview" }, "skill-view", &if open { String::new() } else { format!("bundled:{name}") }, open),
        ],
    }));
    if !open { return; }
    let from = v.len();
    let preview = s(b, "preview");
    if !preview.is_empty() {
        v.push(json!({"kind": "code", "label": "SKILL.md", "note": "", "text": preview, "buttons": []}));
    }
    v.push(json!({
        "kind": "actions",
        "label": "",
        "note": s(b, "path"),
        "buttons": [btn("Close", "skill-view", "", false)],
    }));
    for r in v[from..].iter_mut() { r["in"] = json!(true); }
}

fn add_rows(v: &mut Vec<Value>, ui: &Ui) {
    let mode = {
        let m = ui.s("mode");
        if m.is_empty() { "content".to_string() } else { m }
    };
    v.push(json!({
        "kind": "panel",
        "label": "Add a skill",
        "note": "",
        "buttons": [
            btn("Markdown", "skill-mode", "content", mode == "content"),
            btn("Local folder", "skill-mode", "local", mode == "local"),
            btn("Git repo", "skill-mode", "git", mode == "git"),
        ],
    }));

    match mode.as_str() {
        "local" => {
            v.push(json!({"label": "Folder or SKILL.md path", "note": "Local folder containing SKILL.md, or a SKILL.md file.", "fields": [field("skpath", "~/skills/my-skill", &ui.s("skpath"), 1)], "buttons": []}));
            v.push(json!({"label": "Name (optional)", "note": "Empty: read from SKILL.md or folder name.", "fields": [field("skname", "my-skill", &ui.s("skname"), 1)], "buttons": []}));
        }
        "git" => {
            v.push(json!({"label": "Git URL", "note": "Repository URL to clone.", "fields": [field("skgit", "https://github.com/org/skills.git", &ui.s("skgit"), 1)], "buttons": []}));
            v.push(json!({"label": "Branch or tag (optional)", "note": "Empty: repository default branch.", "fields": [field("skref", "main", &ui.s("skref"), 1)], "buttons": []}));
            v.push(json!({"label": "Subpath (optional)", "note": "Subdirectory inside the repository containing SKILL.md.", "fields": [field("sksub", "skills/my-skill", &ui.s("sksub"), 1)], "buttons": []}));
            v.push(json!({"label": "Name (optional)", "note": "Empty: read from SKILL.md.", "fields": [field("skname", "my-skill", &ui.s("skname"), 1)], "buttons": []}));
        }
        _ => {
            v.push(json!({"label": "Name", "note": "What agents and $autocomplete call it (lower-case slug).", "fields": [field("skname", "board-checklist", &ui.s("skname"), 1)], "buttons": []}));
            v.push(json!({"label": "Description", "note": "Short trigger sentence shown in <available_skills>.", "fields": [field("skdesc", "Use when reviewing board layout before fab.", &ui.s("skdesc"), 1)], "buttons": []}));
            v.push(json!({"kind": "paste", "label": "SKILL.md", "note": "Markdown instructions (YAML frontmatter is added automatically if omitted).", "fields": [field("skbody", "---\nname: board-checklist\ndescription: ...\n---\n\n# Steps", &ui.s("skbody"), 8)], "buttons": []}));
        }
    }
    v.push(json!({
        "kind": "actions",
        "label": "",
        "note": "Exposed to all in-scope providers from the next turn.",
        "buttons": [btn("Add skill", "skill-add", "", true), btn("Cancel", "skill-view", "", false)],
    }));
}

fn edit_rows(v: &mut Vec<Value>, x: &Value, ui: &Ui) {
    let sk: CustomSkill = serde_json::from_value(x["skill"].clone()).unwrap_or_default();
    let val = |k: &str, cur: String| if ui.has(k) { ui.s(k) } else { cur };
    let body = if !s(x, "content").is_empty() { s(x, "content") } else { s(x, "preview") };
    v.push(json!({"kind": "panel", "label": format!("Edit {}", sk.title()), "note": format!("${}", sk.id), "buttons": []}));
    v.push(json!({"label": "Description", "note": "Trigger summary shown to agents.", "fields": [field("skdesc", "Short description", &val("skdesc", sk.description.clone()), 1)], "buttons": []}));
    v.push(json!({"kind": "paste", "label": "SKILL.md", "note": "Edit markdown instructions.", "fields": [field("skbody", "", &val("skbody", body.to_string()), 10)], "buttons": []}));
    v.push(json!({
        "kind": "actions",
        "label": "",
        "note": "",
        "buttons": [btn("Save", "skill-save", &sk.id, true), btn("Cancel", "skill-view", &format!("open:{}", sk.id), false)],
    }));
}

pub fn step(ui: &Ui, action: &str, value: &str) -> Option<Map<String, Value>> {
    let mut m = Map::new();
    let mut put = |k: &str, v: &str| { m.insert(k.into(), json!(v)); };
    match action {
        "skill-view" => {
            put("view", value);
            put("rm", "");
            put("err", "");
            if value.starts_with("edit:") || value.is_empty() || value == "add" {
                for f in FIELDS { m.insert(f.into(), Value::Null); }
            }
        }
        "skill-mode" => put("mode", value),
        "skill-err" => put("err", ""),
        "skill-remove" if ui.s("rm") != value => put("rm", value),
        _ => return None,
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn ui<'a>(m: &'a HashMap<&'a str, &'a str>) -> impl Fn(&str) -> Option<String> + Sync + 'a {
        move |k| m.get(k).map(|x| x.to_string())
    }

    fn info() -> Value {
        let sk = CustomSkill {
            id: "pcb-audit".into(),
            name: "PCB Audit".into(),
            description: "Audit board layout".into(),
            enabled: true,
            scripts: vec!["scripts/check.py".into()],
            ..Default::default()
        };
        json!({
            "custom": [{"skill": sk, "path": "/h/skills/pcb-audit/SKILL.md", "preview": "---\nname: pcb-audit\n---\nCheck DRC.", "content": "---\nname: pcb-audit\n---\nCheck DRC.", "files": ["SKILL.md", "scripts/check.py"]}],
            "bundled": [{"name": "add-mcp-server", "description": "Add MCP servers", "path": "/h/bundled/skills/add-mcp-server/SKILL.md", "enabled": true, "preview": "# add-mcp-server"}],
            "projects": [["p1", "Board"]],
            "bots": [["b1", "Scout"]],
            "allow": [],
            "notice": "",
        })
    }

    #[test]
    fn lists_custom_and_bundled_skills_and_expands_opened_card() {
        let m = HashMap::new();
        let get = ui(&m);
        let r = rows(&info(), &Ui { get: &get });
        assert_eq!(r[0]["kind"], "head");
        assert!(r.iter().any(|x| x["kind"] == "card" && x["id"] == "pcb-audit" && x["badge"] == "Scripts"));
        assert!(r.iter().any(|x| x["kind"] == "card" && x["id"] == "bundled-add-mcp-server"));

        // Empty custom list shows empty row with zap icon
        let empty_info = json!({"custom": [], "bundled": [], "projects": [], "bots": [], "allow": []});
        let r_empty = rows(&empty_info, &Ui { get: &get });
        let e = r_empty.iter().find(|x| x["kind"] == "empty").unwrap();
        assert_eq!(e["icon"], "zap");

        // Opened custom card includes scope chips, script warning, code preview, and actions
        let open_m: HashMap<&str, &str> = [("view", "open:pcb-audit")].into();
        let get_open = ui(&open_m);
        let r_open = rows(&info(), &Ui { get: &get_open });
        assert!(r_open.iter().any(|x| x["kind"] == "notice" && x["tone"] == "warn" && x["in"] == true));
        assert!(r_open.iter().any(|x| x["label"] == "Agents" && x["in"] == true));
        assert!(r_open.iter().any(|x| x["kind"] == "code" && x["in"] == true));
        assert!(r_open.iter().any(|x| x["kind"] == "actions" && x["in"] == true));

        // Opened bundled card expands preview and closes cleanly with actions
        let bun_m: HashMap<&str, &str> = [("view", "bundled:add-mcp-server")].into();
        let get_bun = ui(&bun_m);
        let r_bun = rows(&info(), &Ui { get: &get_bun });
        assert!(r_bun.iter().any(|x| x["kind"] == "code" && x["in"] == true && x["text"] == "# add-mcp-server"));
    }

    #[test]
    fn step_handles_navigation_and_double_tap_remove() {
        let m = HashMap::new();
        let get = ui(&m);
        let u = Ui { get: &get };
        assert_eq!(step(&u, "skill-view", "add").unwrap()["view"], "add");
        assert_eq!(step(&u, "skill-mode", "git").unwrap()["mode"], "git");
        assert_eq!(step(&u, "skill-remove", "pcb-audit").unwrap()["rm"], "pcb-audit");
        let rm_m: HashMap<&str, &str> = [("rm", "pcb-audit")].into();
        let get_rm = ui(&rm_m);
        assert!(step(&Ui { get: &get_rm }, "skill-remove", "pcb-audit").is_none());
    }
}
