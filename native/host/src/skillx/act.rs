//! Settings > Skills presses (`act`) and RPC handler (`skill.page`, `skill.page.act`),
//! shared by the desktop presenter and web/mobile clients.
use super::{
    model::{detect_scripts, ensure_frontmatter, skill_dir, skill_md, CustomSkill},
    page::{self, Ui},
    svc::{self, Skillx},
};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Map, Value};
use std::{collections::HashMap, sync::Arc};

fn split3(v: &str) -> (&str, &str, &str) {
    let mut it = v.splitn(3, '|');
    (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""))
}
fn ui_s(ui: &Ui, k: &str) -> String { (ui.get)(k).unwrap_or_default() }

fn cleared(view: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("view".into(), json!(view));
    m.insert("rm".into(), json!(""));
    m.insert("err".into(), json!(""));
    for f in page::FIELDS { m.insert(f.into(), Value::Null); }
    m
}

async fn set(hub: &Arc<Hub>, k: &str, v: &str) -> Result<(), String> {
    hub.commit(&json!({"$": "SettingSet", "key": k, "value": v, "at": svc::now_s()}))
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:#}"))
}

pub async fn act(s: &Arc<Skillx>, action: &str, value: &str, ui: &Ui<'_>) -> Result<Map<String, Value>, String> {
    if let Some(p) = page::step(ui, action, value) { return Ok(p) }
    match action {
        "skill-add" => {
            let mode = ui_s(ui, "mode");
            crate::enterprise::policy::check_skill_install(&s.home, mode == "git")
                .map_err(|d| d.message)?;
            let name = ui_s(ui, "skname");
            let desc = ui_s(ui, "skdesc");
            let body = ui_s(ui, "skbody");
            let path = ui_s(ui, "skpath");
            let git = ui_s(ui, "skgit");
            let git_ref = ui_s(ui, "skref");
            let subpath = ui_s(ui, "sksub");

            let tag = format!("ui-{}-{}", svc::now_s(), s.agents().map_or(0, |ag| ag.seq_n()));
            let staged = s.staging_dir(&tag);
            let clone_tmp = s.staging_dir(&format!("git-{tag}"));
            let taken = s.reg().ids();
            let user_home = s.user_home.clone();

            let staged_c = staged.clone();
            let prep_res = tokio::task::spawn_blocking(move || {
                match mode.as_str() {
                    "local" => svc::prepare_from_local(&staged_c, &taken, &path, &user_home, &name, &desc),
                    "git" => svc::prepare_from_git(&staged_c, &clone_tmp, &taken, &git, &git_ref, &subpath, &name, &desc),
                    _ => svc::prepare_from_content(&staged_c, &taken, &name, &name, &desc, &body, &HashMap::new(), "manual"),
                }
            }).await.unwrap_or_else(|_| Err("Failed to prepare skill".into()));

            let prep = match prep_res {
                Ok(p) => p,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&staged);
                    return Err(e);
                }
            };
            let saved = s.commit_staged(&staged, prep.skill, false).await;
            let _ = std::fs::remove_dir_all(&staged);
            let saved = saved?;
            Ok(cleared(&format!("open:{}", saved.id)))
        }
        "skill-save" => {
            crate::enterprise::policy::check_skill_install(&s.home, false)
                .map_err(|d| d.message)?;
            let id = value;
            let old = s.reg().get(id).cloned().ok_or_else(|| format!("No custom skill {id}"))?;
            let desc = if (ui.get)("skdesc").is_some() { ui_s(ui, "skdesc").trim().to_string() } else { old.description.clone() };
            let body_opt = (ui.get)("skbody").map(|b| b);
            let mut next = old.clone();
            next.description = desc.clone();
            next.updated_at = svc::now_s();

            if let Some(body) = body_opt {
                if body.trim().is_empty() { return Err("SKILL.md cannot be empty".into()) }
                let md = ensure_frontmatter(&old.id, &old.name, &desc, &body);
                let md_path = skill_md(&s.home, id);
                let dir = skill_dir(&s.home, id);
                let scripts = tokio::task::spawn_blocking(move || -> Result<Vec<String>, String> {
                    // A stale editor must not write a preview over a larger or unreadable file.
                    let current = std::fs::read_to_string(&md_path).map_err(|e| format!("Could not read SKILL.md: {e}"))?;
                    if current.len() > svc::EDIT_LIMIT { return Err("SKILL.md is too large to edit here.".into()) }
                    crate::kept::replace_text(&md_path, &md, None).map_err(|e| e.to_string())?;
                    Ok(detect_scripts(&dir))
                }).await.unwrap_or_else(|_| Err("Failed to write SKILL.md".into()))?;
                next.scripts = scripts;
            }
            s.change(|reg| {
                let x = reg.skills.iter_mut().find(|x| x.id == id).ok_or_else(|| format!("No custom skill {id}"))?;
                *x = next.clone();
                Ok(())
            }).await?;
            Ok(cleared(&format!("open:{id}")))
        }
        "skill-toggle" => {
            s.change(|reg| {
                let x = reg.skills.iter_mut().find(|x| x.id == value).ok_or_else(|| format!("No custom skill {value}"))?;
                x.enabled = !x.enabled;
                x.updated_at = svc::now_s();
                Ok(())
            }).await?;
            Ok(Map::new())
        }
        "skill-bundled-toggle" => {
            let bundled_dir = crate::agents::bundled::dir(&s.home);
            let known = crate::agents::bundled::catalog(&bundled_dir).iter().any(|(n, _, _, _)| n == value);
            if !known { return Err(format!("No bundled skill {value}")) }
            s.change(|reg| {
                if let Some(i) = reg.disabled_bundled.iter().position(|x| x == value) {
                    reg.disabled_bundled.remove(i);
                } else {
                    reg.disabled_bundled.push(value.to_string());
                }
                Ok(())
            }).await?;
            Ok(Map::new())
        }
        "skill-scope" => {
            let (id, what, x) = split3(value);
            s.change(|reg| {
                let sk: &mut CustomSkill = reg.skills.iter_mut().find(|s| s.id == id).ok_or_else(|| format!("No custom skill {id}"))?;
                let flip = |v: &mut Vec<String>, item: &str| {
                    if item.is_empty() { v.clear(); }
                    else if let Some(i) = v.iter().position(|y| y == item) { v.remove(i); }
                    else { v.push(item.into()); }
                };
                match what {
                    "prov" => flip(&mut sk.providers, x),
                    "proj" => flip(&mut sk.projects, x),
                    "bot" => match x {
                        "*" => sk.bots = None,
                        "-" => sk.bots = Some(vec![]),
                        b => {
                            let mut v = sk.bots.clone().unwrap_or_default();
                            flip(&mut v, b);
                            sk.bots = Some(v);
                        }
                    },
                    _ => return Err("scope: prov, proj or bot".into()),
                }
                sk.updated_at = svc::now_s();
                Ok(())
            }).await?;
            Ok(Map::new())
        }
        "skill-remove" => {
            s.remove(value).await?;
            Ok(cleared(""))
        }
        "skill-allow" => {
            let (p, v) = value.split_once('=').ok_or("project=allow|ask")?;
            let info = s.info().await;
            if !info["projects"].as_array().into_iter().flatten().any(|x| x[0] == p) {
                return Err("no such project".into());
            }
            set(&s.hub, &svc::allow_key(p), if v == "allow" { "allow" } else { "" }).await?;
            s.publish().await;
            Ok(Map::new())
        }
        "skill-err" => {
            s.set_notice("");
            s.publish().await;
            Ok(Map::new())
        }
        _ => Err(format!("unknown press {action}")),
    }
}

fn ui_of<'a>(p: &'a Value) -> impl Fn(&str) -> Option<String> + Sync + 'a {
    move |k: &str| {
        let src = if page::UI_KEYS.contains(&k) { &p["ui"] } else { &p["fields"] };
        src.get(k).and_then(|v| v.as_str().map(str::to_string))
    }
}

pub struct PageRpc;
impl RpcHandler for PageRpc {
    fn methods(&self) -> &'static [&'static str] { &["skill.page", "skill.page.act"] }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let Some(s) = svc::get() else {
                return vec![json!({"t": "reply", "id": id, "ok": false, "error": "Skills registry is not running on this hub"})];
            };
            let get = ui_of(p);
            let mut ui_state: Map<String, Value> = p["ui"].as_object().cloned().unwrap_or_default();
            let mut cleared_fields: Vec<String> = vec![];
            if method == "skill.page.act" {
                let str_arg = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let from_desktop = p["desktop"] == true;
                match act(&s, &str_arg("action"), &str_arg("value"), &Ui { get: &get }).await {
                    Ok(patch) => {
                        for (k, v) in patch {
                            if v.is_null() {
                                cleared_fields.push(k.clone());
                                ui_state.remove(&k);
                            } else {
                                ui_state.insert(k, v);
                            }
                        }
                        if !from_desktop { s.set_notice(""); }
                    }
                    Err(e) => {
                        if from_desktop {
                            s.set_notice(&e);
                            s.publish().await;
                        }
                        return vec![json!({"t": "reply", "id": id, "ok": false, "error": e})];
                    }
                }
            }
            let info = s.info().await;
            let ui_v = Value::Object(ui_state.clone());
            let mut fields = p["fields"].clone();
            if let Some(o) = fields.as_object_mut() {
                for k in &cleared_fields { o.remove(k); }
            }
            let get2 = move |k: &str| {
                let src = if page::UI_KEYS.contains(&k) { &ui_v } else { &fields };
                src.get(k).and_then(|v| v.as_str().map(str::to_string))
            };
            let rows = page::rows(&info, &Ui { get: &get2 });
            vec![json!({"t": "reply", "id": id, "ok": true, "rows": rows, "ui": ui_state})]
        })
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn short_write_preserves_the_edited_skill() {
    use crate::store::short_write;
    if !short_write::child() { return }
    let home = crate::plat::tmp::dir("skill-full");
    let hub = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    let agents = crate::agents::Agents::start_host(hub.clone(), crate::agents::proc::Cli::standin(&home.join("bin")),
        crate::agents::host::HostInfo { home: home.to_path_buf(), ..Default::default() }).await.unwrap();
    let s = Skillx::new(&hub, &agents, home.to_path_buf());
    s.change(|r| { r.skills.push(CustomSkill { id: "sample".into(), name: "Sample".into(), ..Default::default() }); Ok(()) }).await.unwrap();
    let file = skill_md(&home, "sample");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "original instructions").unwrap();
    let ui = Ui { get: &|k| (k == "skbody").then(|| "new instructions".to_string()) };
    let cap = short_write::limit(5);
    let saved = act(&s, "skill-save", "sample", &ui).await;
    drop(cap);
    assert!(saved.is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "original instructions");
    act(&s, "skill-save", "sample", &ui).await.unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("new instructions"));
    agents.shutdown();
}
