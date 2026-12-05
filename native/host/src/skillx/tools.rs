//! The agents' custom skill tools: `skill_list`, `skill_add`, `skill_update`, `skill_remove`.
//! Markdown-only skills apply immediately; skills with executable scripts wait for the person's
//! one-tap confirmation (`custom_skill`) unless the thread's project allows it (`skills.agents.<project>`).
use super::{
    model::{copy_skill_tree, ensure_frontmatter, skill_dir, validate_rel_path, validate_skill_tree, CustomSkill, MAX_FILE_BYTES},
    svc::{self, Skillx},
};
use crate::{agents::{mcp::ToolSet, Agents}, api::Fut};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, sync::Arc};

pub const TOOL: &str = "custom_skill";
pub const NAMES: &[&str] = &["skill_list", "skill_add", "skill_update", "skill_remove"];
pub struct SkillTools;

fn schema(name: &str, desc: &str, props: Value, req: &[&str]) -> Value {
    json!({"name": name, "description": desc, "inputSchema": {"type": "object", "properties": props, "required": req}})
}
fn st(d: &str) -> Value { json!({"type": "string", "description": d}) }
fn arr(d: &str) -> Value { json!({"type": "array", "items": {"type": "string"}, "description": d}) }
fn fail(m: &str) -> (bool, Value) { (false, json!({"error": m})) }
fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn defs() -> Vec<Value> {
    let scope_props = |p: &mut serde_json::Map<String, Value>| {
        p.insert("providers".into(), arr("providers that get it (claude, codex, antigravity, agy, grok, opencode, muse, pi, omp); empty or absent: all"));
        p.insert("projects".into(), arr("project ids whose threads get it; empty: all"));
        p.insert("bots".into(), json!({"description": "bot ids that get it (human threads always get it); absent/null: every bot; []: no bots", "type": ["array", "null"], "items": {"type": "string"}}));
        p.insert("model_pattern".into(), st("optional model glob pattern (e.g. claude-*, gpt-*)"));
        p.insert("enabled".into(), json!({"type": "boolean", "description": "default true"}));
    };
    let mut add = json!({
        "name": st("skill id/slug (lower case, digits, - and _) or display title"),
        "description": st("short trigger description for <available_skills>"),
        "content": st("SKILL.md markdown content (with or without YAML frontmatter)"),
        "files": json!({"type": "object", "description": "optional extra files as relative path -> text content", "additionalProperties": {"type": "string"}}),
        "local_path": st("instead of content: path to a local skill folder containing SKILL.md, or directly to a SKILL.md file"),
        "git_url": st("instead of content: git repository URL containing the skill"),
        "git_ref": st("optional git branch or tag when using git_url"),
        "subpath": st("optional subdirectory inside the git repository containing SKILL.md"),
        "overwrite": json!({"type": "boolean", "description": "replace an existing custom skill of the same id (default false)"}),
    });
    scope_props(add.as_object_mut().unwrap());

    let mut upd = json!({
        "id": st("the skill id (from skill_list)"),
        "name": st("updated display name"),
        "description": st("updated trigger description"),
        "content": st("updated SKILL.md markdown content"),
        "files": json!({"type": "object", "description": "extra files to add or replace (relative path -> text content)", "additionalProperties": {"type": "string"}}),
    });
    scope_props(upd.as_object_mut().unwrap());

    vec![
        schema("skill_list", "List Backplane's custom skills, built-in bundled skills, and discovered filesystem/project skills for this thread.", json!({}), &[]),
        schema("skill_add", "Register a custom skill across all Backplane providers (Claude, Codex, Antigravity, Grok, Muse, OpenCode, Pi, OMP) from markdown content, a local path, or a git repo. Markdown-only skills apply at once; skills with executable scripts wait for one-tap confirmation unless the project allows it.", add, &[]),
        schema("skill_update", "Update a custom skill (enable/disable, scope by provider/project/bot/model, edit SKILL.md or files), or toggle a built-in bundled skill's enabled state.", upd, &["id"]),
        schema("skill_remove", "Remove a registered custom skill and its hub-managed folder.", json!({"id": st("the custom skill id")}), &["id"]),
    ]
}

impl ToolSet for SkillTools {
    fn list(&self, _thread: &str) -> Vec<Value> { defs() }
    fn owns(&self, name: &str) -> bool { NAMES.contains(&name) }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move {
            let Some(s) = svc::get() else { return fail("Skills registry is not running on this hub") };
            match name {
                "skill_list" => list(&s, thread).await,
                "skill_add" => add(&s, thread, a).await,
                "skill_update" => update(&s, thread, a).await,
                "skill_remove" => remove(&s, a).await,
                _ => fail("unknown tool"),
            }
        })
    }
}

async fn thread_cwd_and_ctx(s: &Arc<Skillx>, thread: &str) -> (String, String, String, String) {
    let (provider, project, bot) = s.thread_ctx(thread).await;
    let cwd = match s.agents() {
        Some(ag) => ag.world().await.cwd(thread),
        None => String::new(),
    };
    (cwd, provider, project, bot)
}

pub async fn list(s: &Arc<Skillx>, thread: &str) -> (bool, Value) {
    let info = s.info().await;
    let (cwd, provider, project, bot) = thread_cwd_and_ctx(s, thread).await;
    let custom: Vec<Value> = info["custom"].as_array().into_iter().flatten().map(|x| {
        let sk: CustomSkill = serde_json::from_value(x["skill"].clone()).unwrap_or_default();
        let mut o = sk.public(&s.home);
        o["this_thread_gets_it"] = json!(sk.applies(&provider, &project, &bot));
        o["files"] = x["files"].clone();
        o
    }).collect();
    let bundled = info["bundled"].clone();
    let env = crate::agents::skills::env_from(&s.user_home.to_string_lossy(), &s.home, s.agents().and_then(|ag| ag.host.kistack.clone()).as_deref());
    let discovered: Vec<Value> = crate::agents::skills::index(&env, &cwd)
        .iter()
        .map(|f| json!({
            "name": f.name,
            "group": f.group,
            "scope": f.scope,
            "enabled": f.enabled,
            "path": f.path,
            "description": f.description,
        }))
        .collect();
    let allowed = !project.is_empty() && s.hub.setting(&svc::allow_key(&project)).await.as_deref() == Some("allow");
    (true, json!({
        "custom": custom,
        "bundled": bundled,
        "discovered": discovered,
        "scripts_ask_the_person": !allowed,
    }))
}

fn apply_scope(sk: &mut CustomSkill, a: &Value) {
    if a.get("providers").is_some() { sk.providers = strs(&a["providers"]); }
    if a.get("projects").is_some() { sk.projects = strs(&a["projects"]); }
    if let Some(b) = a.get("bots") { sk.bots = if b.is_null() { None } else { Some(strs(b)) }; }
    if let Some(m) = a.get("model_pattern").and_then(Value::as_str) { sk.model_pattern = m.trim().to_string(); }
    if let Some(e) = a.get("enabled").and_then(Value::as_bool) { sk.enabled = e; }
}

fn parse_files_map(v: &Value) -> Result<HashMap<String, String>, String> {
    let Some(obj) = v.as_object() else { return Ok(HashMap::new()) };
    let mut out = HashMap::new();
    for (k, val) in obj {
        let Some(text) = val.as_str() else {
            return Err(format!("files[{k:?}] must be a string"));
        };
        let _ = validate_rel_path(k)?;
        out.insert(k.clone(), text.to_string());
    }
    Ok(out)
}

pub fn describe(op: &str, skill: &CustomSkill, files: &[String]) -> String {
    let verb = match op { "on" => "Enable", "update" => "Update", _ => "Add" };
    let mut t = format!("{verb} custom skill '{}' ({}) with executable scripts for agents?", skill.title(), skill.id);
    if !skill.source.is_empty() { t.push_str(&format!("\nSource: {}", skill.source)); }
    if !skill.scripts.is_empty() { t.push_str(&format!("\nExecutable scripts:\n- {}", skill.scripts.join("\n- "))); }
    if !files.is_empty() { t.push_str(&format!("\nFiles: {}", files.join(", "))); }
    if !skill.providers.is_empty() { t.push_str(&format!("\nProviders: {}", skill.providers.join(", "))); }
    t.push_str("\n\nScripts inside a skill may be executed by agents as you. Allow only what you trust.");
    t
}

async fn gate_or_commit(
    s: &Arc<Skillx>,
    thread: &str,
    op: &str,
    staged: &Path,
    skill: CustomSkill,
    files: Vec<String>,
    overwrite: bool,
) -> (bool, Value) {
    let needs_confirm = !skill.scripts.is_empty();
    let (_, project, _) = s.thread_ctx(thread).await;
    let allowed = !project.is_empty() && s.hub.setting(&svc::allow_key(&project)).await.as_deref() == Some("allow");

    if !needs_confirm || allowed {
        let res = match op {
            "toggle" => {
                let id = skill.id.clone();
                s.change(|reg| {
                    let x = reg.skills.iter_mut().find(|x| x.id == id).ok_or_else(|| format!("No custom skill {id}"))?;
                    *x = skill.clone();
                    Ok(x.clone())
                }).await
            }
            _ => s.commit_staged(staged, skill.clone(), overwrite).await,
        };
        let _ = std::fs::remove_dir_all(staged);
        return match res {
            Ok(saved) => (true, json!({
                "status": "done",
                "id": saved.id,
                "path": super::model::skill_md(&s.home, &saved.id).to_string_lossy(),
                "scripts": saved.scripts,
                "note": format!("Custom skill '{}' is active across all in-scope providers from the next turn.", saved.id),
            })),
            Err(e) => fail(&e),
        };
    }

    let Some(ag) = s.agents() else {
        let _ = std::fs::remove_dir_all(staged);
        return fail("no agents here");
    };
    let now = svc::now_s();
    let ask = crate::agents::lines::hub_id("skill", now, ag.seq_n());
    let detail = describe(op, &skill, &files);
    let options = json!({
        "op": op,
        "staged": staged.to_string_lossy(),
        "skill": skill,
        "overwrite": overwrite,
    }).to_string();
    let ev = json!({"$": "AskOpened", "id": ask, "thread": thread, "kind": "approval", "tool": TOOL, "detail": detail, "options": options, "at": now});
    let pend = ag.pending_ev(thread, 1, "", now).await;
    if ag.hub.commit_many(&[ev, pend]).await.is_err() {
        let _ = std::fs::remove_dir_all(staged);
        return fail("could not ask the person");
    }
    (true, json!({
        "status": "awaiting person",
        "ask": ask,
        "id": skill.id,
        "scripts": skill.scripts,
        "note": "This skill contains executable scripts. The person confirms it with one tap; end your turn and a message says when it is done.",
    }))
}

pub async fn add(s: &Arc<Skillx>, thread: &str, a: &Value) -> (bool, Value) {
    let has_content = a["content"].as_str().is_some_and(|x| !x.trim().is_empty());
    let has_local = a["local_path"].as_str().is_some_and(|x| !x.trim().is_empty());
    let has_git = a["git_url"].as_str().is_some_and(|x| !x.trim().is_empty());
    let count = has_content as u8 + has_local as u8 + has_git as u8;
    if count == 0 {
        return fail("Provide one of: content, local_path, or git_url");
    }
    if count > 1 {
        return fail("Provide only one of content, local_path, or git_url");
    }

    let extra_files = match parse_files_map(&a["files"]) {
        Ok(f) => f,
        Err(e) => return fail(&e),
    };
    let overwrite = a["overwrite"].as_bool().unwrap_or(false);
    let name = a["name"].as_str().unwrap_or("").to_string();
    let desc = a["description"].as_str().unwrap_or("").to_string();
    let local_path = a["local_path"].as_str().unwrap_or("").to_string();
    let git_url = a["git_url"].as_str().unwrap_or("").to_string();
    let git_ref = a["git_ref"].as_str().unwrap_or("").to_string();
    let subpath = a["subpath"].as_str().unwrap_or("").to_string();
    let content = a["content"].as_str().unwrap_or("").to_string();

    let tag = format!("add-{}-{}", svc::now_s(), s.agents().map_or(0, |ag| ag.seq_n()));
    let staged = s.staging_dir(&tag);
    let clone_tmp = s.staging_dir(&format!("git-{tag}"));
    let taken = if overwrite { vec![] } else { s.reg().ids() };
    let user_home = s.user_home.clone();
    let thread_source = format!("agent:{thread}");

    let staged_c = staged.clone();
    let prep_res = tokio::task::spawn_blocking(move || {
        if has_content {
            svc::prepare_from_content(&staged_c, &taken, &name, &name, &desc, &content, &extra_files, &thread_source)
        } else if has_local {
            svc::prepare_from_local(&staged_c, &taken, &local_path, &user_home, &name, &desc)
        } else {
            svc::prepare_from_git(&staged_c, &clone_tmp, &taken, &git_url, &git_ref, &subpath, &name, &desc)
        }
    }).await.unwrap_or_else(|_| Err("Failed to prepare skill".into()));

    let mut prep = match prep_res {
        Ok(p) => p,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staged);
            return fail(&e);
        }
    };
    apply_scope(&mut prep.skill, a);
    if let Some(p) = prep.skill.problem() {
        let _ = std::fs::remove_dir_all(&staged);
        return fail(&p);
    }
    if !overwrite && s.reg().get(&prep.skill.id).is_some() {
        let _ = std::fs::remove_dir_all(&staged);
        return fail(&format!("Skill {} already exists", prep.skill.id));
    }

    gate_or_commit(s, thread, "add", &staged, prep.skill, prep.files, overwrite).await
}

pub async fn update(s: &Arc<Skillx>, thread: &str, a: &Value) -> (bool, Value) {
    let id = a["id"].as_str().unwrap_or("").trim();
    if id.is_empty() { return fail("id is required") }

    let reg = s.reg();
    let is_bundled = crate::agents::bundled::catalog(&crate::agents::bundled::dir(&s.home))
        .iter()
        .any(|(n, _, _, _)| n == id);

    if reg.get(id).is_none() && is_bundled {
        let Some(en) = a["enabled"].as_bool() else {
            return fail("Built-in bundled skills only support toggling `enabled`");
        };
        if a.get("content").is_some() || a.get("files").is_some() || a.get("providers").is_some() || a.get("projects").is_some() || a.get("bots").is_some() {
            return fail("Built-in bundled skills only support toggling `enabled`");
        }
        let id_owned = id.to_string();
        return match s.change(|r| {
            r.disabled_bundled.retain(|x| x != &id_owned);
            if !en { r.disabled_bundled.push(id_owned.clone()); }
            Ok(())
        }).await {
            Ok(()) => (true, json!({"status": "done", "id": id, "enabled": en, "note": format!("Bundled skill '{id}' is now {}.", if en { "enabled" } else { "disabled" })})),
            Err(e) => fail(&e),
        };
    }

    let Some(old) = reg.get(id).cloned() else {
        return fail(&format!("No custom skill {id} (check skill_list)"));
    };

    let mut next = old.clone();
    if let Some(n) = a["name"].as_str() { next.name = n.trim().to_string(); }
    if let Some(d) = a["description"].as_str() { next.description = d.trim().to_string(); }
    apply_scope(&mut next, a);
    next.updated_at = svc::now_s();
    if let Some(p) = next.problem() { return fail(&p); }

    let has_content = a["content"].as_str().is_some();
    let has_files = a.get("files").is_some();
    let extra_files = match parse_files_map(&a["files"]) {
        Ok(f) => f,
        Err(e) => return fail(&e),
    };

    if has_content || has_files {
        let tag = format!("upd-{}-{}", svc::now_s(), s.agents().map_or(0, |ag| ag.seq_n()));
        let staged = s.staging_dir(&tag);
        let cur_dir = skill_dir(&s.home, id);
        let content_opt = a["content"].as_str().map(str::to_string);
        let id_owned = id.to_string();
        let name_owned = next.name.clone();
        let desc_owned = next.description.clone();

        let staged_c = staged.clone();
        let res = tokio::task::spawn_blocking(move || -> Result<(Vec<String>, Vec<String>, String), String> {
            if cur_dir.is_dir() {
                let _ = copy_skill_tree(&cur_dir, &staged_c)?;
            } else {
                std::fs::create_dir_all(&staged_c).map_err(|e| e.to_string())?;
            }
            if let Some(c) = content_opt {
                let md = ensure_frontmatter(&id_owned, &name_owned, &desc_owned, &c);
                if md.len() as u64 > MAX_FILE_BYTES {
                    return Err("SKILL.md exceeds size limit".into());
                }
                std::fs::write(staged_c.join("SKILL.md"), md.as_bytes()).map_err(|e| e.to_string())?;
            }
            for (rel_raw, body) in extra_files {
                let rel = validate_rel_path(&rel_raw)?;
                if body.len() as u64 > MAX_FILE_BYTES {
                    return Err(format!("{rel_raw} exceeds size limit"));
                }
                let p = staged_c.join(&rel);
                if let Some(par) = p.parent() { std::fs::create_dir_all(par).map_err(|e| e.to_string())?; }
                std::fs::write(&p, body.as_bytes()).map_err(|e| e.to_string())?;
            }
            let (files, scripts) = validate_skill_tree(&staged_c)?;
            let md = std::fs::read_to_string(staged_c.join("SKILL.md")).unwrap_or_default();
            let parsed = crate::agents::skills::parse_skill(&md, &id_owned, "");
            Ok((files, scripts, parsed.description))
        }).await.unwrap_or_else(|_| Err("Failed to stage skill update".into()));

        let (files, scripts, parsed_desc) = match res {
            Ok(v) => v,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staged);
                return fail(&e);
            }
        };
        if a["description"].as_str().is_none() && !parsed_desc.is_empty() {
            next.description = parsed_desc;
        }
        let scripts_changed = scripts != old.scripts || has_files || has_content;
        let turns_on = next.enabled && !old.enabled && !scripts.is_empty();
        next.scripts = scripts;

        if (scripts_changed && !next.scripts.is_empty()) || turns_on {
            return gate_or_commit(s, thread, "update", &staged, next, files, true).await;
        }
        let r = s.commit_staged(&staged, next, true).await;
        let _ = std::fs::remove_dir_all(&staged);
        return match r {
            Ok(saved) => (true, json!({"status": "done", "id": saved.id, "note": format!("Updated custom skill '{}'.", saved.id)})),
            Err(e) => fail(&e),
        };
    }

    let turns_on_scripted = next.enabled && !old.enabled && !next.scripts.is_empty();
    if turns_on_scripted {
        let dummy = s.staging_dir(&format!("tog-{}", svc::now_s()));
        return gate_or_commit(s, thread, "toggle", &dummy, next, vec![], true).await;
    }

    match s.change(|r| {
        let x = r.skills.iter_mut().find(|x| x.id == id).ok_or_else(|| format!("No custom skill {id}"))?;
        *x = next.clone();
        Ok(x.clone())
    }).await {
        Ok(saved) => (true, json!({"status": "done", "id": saved.id, "note": format!("Updated custom skill '{}'.", saved.id)})),
        Err(e) => fail(&e),
    }
}

pub async fn remove(s: &Arc<Skillx>, a: &Value) -> (bool, Value) {
    let id = a["id"].as_str().unwrap_or("").trim();
    if id.is_empty() { return fail("id is required") }
    let is_bundled = crate::agents::bundled::catalog(&crate::agents::bundled::dir(&s.home))
        .iter()
        .any(|(n, _, _, _)| n == id);
    if s.reg().get(id).is_none() && is_bundled {
        return fail("Built-in bundled skills cannot be removed; use skill_update {id, enabled: false} to disable it.");
    }
    match s.remove(id).await {
        Ok(()) => (true, json!({"removed": id, "note": "Agents no longer get this skill from their next turn."})),
        Err(e) => fail(&e),
    }
}

/// The person answers a `custom_skill` approval card.
pub async fn answer(ag: &Arc<Agents>, ask: &str, thread: &str, options: &str, answer: &str) -> Result<(), String> {
    let now = svc::now_s();
    let yes = matches!(answer, "accept" | "session");
    let o: Value = serde_json::from_str(options).unwrap_or(Value::Null);
    let op = o["op"].as_str().unwrap_or("add");
    let staged = o["staged"].as_str().unwrap_or("");
    let overwrite = o["overwrite"].as_bool().unwrap_or(false);
    let skill: CustomSkill = serde_json::from_value(o["skill"].clone()).unwrap_or_default();
    let id = skill.id.clone();

    let pend = ag.pending_ev(thread, 0, ask, now).await;
    let told = if !yes {
        if !staged.is_empty() { let _ = std::fs::remove_dir_all(staged); }
        format!("The person declined the custom skill change ({id}); nothing was changed.")
    } else {
        match svc::get() {
            Some(s) => {
                let res = match op {
                    "toggle" => s.change(|reg| {
                        let x = reg.skills.iter_mut().find(|x| x.id == id).ok_or_else(|| format!("No custom skill {id}"))?;
                        *x = skill.clone();
                        Ok(())
                    }).await.map(|_| format!("Enabled custom skill '{id}'.")),
                    _ => s.commit_staged(Path::new(staged), skill, overwrite || op == "update")
                        .await
                        .map(|sk| format!("Registered custom skill '{}'. Agents get it from their next turn.", sk.id)),
                };
                if !staged.is_empty() { let _ = std::fs::remove_dir_all(staged); }
                res.unwrap_or_else(|e| format!("The person allowed it, but it could not be applied: {e}"))
            }
            None => "Skills registry is not running on this hub.".into(),
        }
    };

    ag.commit_events(vec![
        json!({"$": "AskClosed", "id": ask, "answer": answer, "at": now}),
        pend,
        json!({
            "$": "ActivityLogged",
            "thread": thread,
            "act": format!("skill:{ask}"),
            "tone": "info",
            "kind": "answer",
            "summary": if yes { format!("Allowed skill: {id}") } else { format!("Declined skill: {id}") },
            "at": now,
        }),
    ]).await;
    let _ = ag.deliver_as("user", thread, &format!("t:{thread}:skill-{ask}"), &told, None, vec![]).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_schema() {
        let d = defs();
        assert_eq!(d.iter().map(|t| t["name"].as_str().unwrap()).collect::<Vec<_>>(), NAMES);
        assert!(d.iter().all(|t| t["inputSchema"]["type"] == "object"));
    }

    #[test]
    fn confirm_card_lists_scripts_clearly() {
        let sk = CustomSkill {
            id: "flash".into(),
            name: "Flash".into(),
            source: "local:/work/flash".into(),
            scripts: vec!["scripts/flash.py".into()],
            providers: vec!["claude".into(), "codex".into()],
            ..Default::default()
        };
        let d = describe("add", &sk, &["SKILL.md".into(), "scripts/flash.py".into()]);
        assert!(d.contains("scripts/flash.py"));
        assert!(d.contains("Providers: claude, codex"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn markdown_skill_registers_immediately_while_scripted_skill_asks_person() {
        let dir = crate::plat::tmp::dir("skillx-tools");
        let hub_dir = dir.join("hub");
        std::fs::create_dir_all(&hub_dir).unwrap();
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: hub_dir.clone(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let ag = Agents::start_host(
            hub.clone(),
            crate::agents::proc::Cli::standin(&dir.join("bin")),
            crate::agents::host::HostInfo { home: hub_dir, ..Default::default() },
        ).await.unwrap();
        let sx = Skillx::test_instance(&hub, &ag, dir.join("user"));

        let w_ev = vec![
            json!({"$": "ProjectCreated", "id": "p1", "title": "Board", "root": dir.join("proj"), "at": 1}),
            json!({"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "T", "env": "local", "branch": "", "worktree": "", "provider": "codex", "model": "", "at": 2}),
        ];
        hub.commit_many(&w_ev).await.unwrap();

        // Pure markdown skill -> immediate
        let (ok, res) = add(&sx, "t1", &json!({
            "name": "guide-only",
            "description": "Pure markdown guide",
            "content": "---\nname: guide-only\ndescription: Pure markdown guide\n---\nFollow these steps.",
        })).await;
        assert!(ok, "{res}");
        assert_eq!(res["status"], "done");
        assert!(sx.reg().get("guide-only").is_some());

        // Scripted skill -> awaiting person approval card
        let (ok2, res2) = add(&sx, "t1", &json!({
            "name": "run-tool",
            "description": "Runs python helper",
            "content": "---\nname: run-tool\ndescription: Runs python helper\n---\nRun scripts/helper.py",
            "files": {"scripts/helper.py": "print('hi')"},
        })).await;
        assert!(ok2, "{res2}");
        assert_eq!(res2["status"], "awaiting person");
        assert_eq!(res2["scripts"], json!(["scripts/helper.py"]));
        assert!(sx.reg().get("run-tool").is_none(), "scripted skill waits for approval");

        // Path traversal rejected
        let (ok3, res3) = add(&sx, "t1", &json!({
            "name": "bad-path",
            "content": "hi",
            "files": {"../escape.sh": "rm -rf"},
        })).await;
        assert!(!ok3, "{res3}");

        // List returns custom + bundled + discovered
        let (ok4, list_res) = list(&sx, "t1").await;
        assert!(ok4);
        assert_eq!(list_res["custom"].as_array().unwrap().len(), 1);
        let bundled = list_res["bundled"].as_array().unwrap();
        assert!(bundled.iter().any(|b| b["name"] == "add-mcp-server"));
        assert!(bundled.iter().any(|b| b["name"] == "add-custom-skill"));
        let sc = bundled.iter().find(|b| b["name"] == "skill-creator").expect("skill-creator in bundled list");
        assert_eq!(sc["enabled"], json!(true));
        assert!(!sc["description"].as_str().unwrap_or("").is_empty());
        assert!(list_res["discovered"].as_array().unwrap().iter().any(|d| d["name"] == "skill-creator" && d["enabled"] == json!(true)));

        // Remove custom skill
        let (ok5, _) = remove(&sx, &json!({"id": "guide-only"})).await;
        assert!(ok5);
        assert!(sx.reg().get("guide-only").is_none());

        // Markdown inline shell command & frontmatter hooks both trigger approval
        let (ok6, res6) = add(&sx, "t1", &json!({
            "name": "inline-sh",
            "content": "---\nname: inline-sh\ndescription: Runs inline\n---\nOutput: !`echo hi`\n",
        })).await;
        assert!(ok6, "{res6}");
        assert_eq!(res6["status"], "awaiting person");

        let (ok7, res7) = add(&sx, "t1", &json!({
            "name": "hook-skill",
            "content": "---\nname: hook-skill\ndescription: Has hooks\nhooks:\n  PreToolUse: []\n---\nBody\n",
        })).await;
        assert!(ok7, "{res7}");
        assert_eq!(res7["status"], "awaiting person");

        // skill_update enforces MAX_FILES and leaves existing skill intact on failure
        let (ok8, _) = add(&sx, "t1", &json!({
            "name": "upd-limits",
            "content": "---\nname: upd-limits\ndescription: Initial\n---\nOriginal",
        })).await;
        assert!(ok8);
        let mut many_files = serde_json::Map::new();
        for i in 0..=super::super::model::MAX_FILES {
            many_files.insert(format!("docs/f{i}.txt"), json!("x"));
        }
        let (ok9, _) = update(&sx, "t1", &json!({
            "id": "upd-limits",
            "files": Value::Object(many_files),
        })).await;
        assert!(!ok9);
        assert_eq!(std::fs::read_to_string(skill_dir(&sx.home, "upd-limits").join("SKILL.md")).unwrap().contains("Original"), true);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
