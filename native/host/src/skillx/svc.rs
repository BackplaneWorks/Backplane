//! The hub's custom skills registry service: `<home>/skills/registry.json`, staged/installed folders
//! under `<home>/skills/<id>/`, bundled enable/disable sync, `info["skills"]` publication, and RPC/tool wiring.
use super::model::{
    copy_skill_tree, detect_scripts, ensure_frontmatter, skill_dir, skill_md, slug, unique,
    validate_rel_path, CustomSkill, Registry, MAX_FILES, MAX_FILE_BYTES, MAX_TOTAL_BYTES,
};
use crate::{agents::Agents, hub::Hub};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

pub struct Skillx {
    pub hub: Arc<Hub>,
    ag: Weak<Agents>,
    pub home: PathBuf,
    pub user_home: PathBuf,
    reg: Mutex<Registry>,
    load_error: Mutex<Option<String>>,
    notice: Mutex<String>,
}

static ME: OnceLock<Arc<Skillx>> = OnceLock::new();
pub fn get() -> Option<Arc<Skillx>> { ME.get().cloned() }
pub fn now_s() -> u64 { crate::hub::now_ms() / 1000 }
/// The setting that lets a project's agents add/enable skills that contain executable scripts without asking.
pub fn allow_key(project: &str) -> String { format!("skills.agents.{project}") }

pub fn start(hub: &Arc<Hub>, ag: &Arc<Agents>, user_home: PathBuf) -> Arc<Skillx> {
    let s = Skillx::new(hub, ag, user_home);
    let _ = ME.set(s.clone());
    hub.register_rpc(Arc::new(super::act::PageRpc));
    ag.add_tools(Arc::new(super::tools::SkillTools));
    {
        let s = s.clone();
        tokio::spawn(async move { s.publish().await });
    }
    s
}

/// Fingerprint for Claude `agent_key`: changes whenever custom skills for this thread or disabled bundled skills change.
pub async fn fingerprint(thread: &str, provider: &str) -> String {
    let Some(s) = get() else { return String::new() };
    let (_, project, bot) = s.thread_ctx(thread).await;
    s.reg().fingerprint(provider, &project, &bot)
}

pub struct PreparedSkill {
    pub skill: CustomSkill,
    pub files: Vec<String>,
}

fn validate_subpath(sub: &str) -> Result<PathBuf, String> {
    let clean = sub.trim().replace('\\', "/");
    if clean.is_empty() { return Ok(PathBuf::new()) }
    if clean.starts_with('/') || clean.contains('\0') {
        return Err(format!("Invalid subpath: {sub:?}"));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&clean).components() {
        match comp {
            Component::Normal(s) => {
                if s == ".git" { return Err("Subpath cannot touch .git".into()) }
                out.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Path traversal is not allowed in subpath: {sub:?}"));
            }
        }
    }
    Ok(out)
}

fn validate_git_arg(val: &str, label: &str) -> Result<String, String> {
    let t = val.trim();
    if t.is_empty() { return Err(format!("{label} is empty")) }
    if t.starts_with('-') || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("Invalid {label}: {t:?}"));
    }
    Ok(t.to_string())
}

fn expand_tilde(raw: &str, user_home: &Path) -> PathBuf {
    let t = raw.trim();
    if t == "~" { return user_home.to_path_buf() }
    if let Some(rest) = t.strip_prefix("~/").or_else(|| t.strip_prefix("~\\")) {
        return user_home.join(rest);
    }
    PathBuf::from(t)
}

pub fn prepare_from_content(
    dir: &Path,
    taken: &[String],
    requested_id: &str,
    name: &str,
    description: &str,
    content: &str,
    extra_files: &HashMap<String, String>,
    source: &str,
) -> Result<PreparedSkill, String> {
    if content.trim().is_empty() {
        return Err("Skill markdown content cannot be empty".into());
    }
    if extra_files.len() + 1 > MAX_FILES {
        return Err(format!("Too many files (limit is {MAX_FILES})"));
    }
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create staging dir: {e}"))?;

    let mut total: u64 = 0;
    let mut files = vec!["SKILL.md".to_string()];
    for (rel_raw, body) in extra_files {
        let rel = validate_rel_path(rel_raw)?;
        let len = body.len() as u64;
        if len > MAX_FILE_BYTES {
            return Err(format!("{rel_raw} exceeds {} MB limit", MAX_FILE_BYTES / (1024 * 1024)));
        }
        total = total.saturating_add(len);
        if total > MAX_TOTAL_BYTES {
            return Err(format!("Total size exceeds {} MB limit", MAX_TOTAL_BYTES / (1024 * 1024)));
        }
        let target = dir.join(&rel);
        if let Some(p) = target.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
        std::fs::write(&target, body.as_bytes()).map_err(|e| format!("Could not write {rel_raw}: {e}"))?;
        let rel_norm = rel.to_string_lossy().replace('\\', "/");
        files.push(rel_norm);
    }

    // Parse what the author put in frontmatter first to derive defaults cleanly.
    let parsed_pre = crate::agents::skills::parse_skill(content, "", "");
    let base_slug = if !requested_id.trim().is_empty() {
        slug(requested_id)
    } else if !parsed_pre.name.is_empty() {
        slug(&parsed_pre.name)
    } else if !name.trim().is_empty() {
        slug(name)
    } else {
        "skill".into()
    };
    let id = unique(&base_slug, taken);
    let md = ensure_frontmatter(&id, name, description, content);
    if md.len() as u64 > MAX_FILE_BYTES {
        return Err("SKILL.md exceeds size limit".into());
    }
    total = total.saturating_add(md.len() as u64);
    if total > MAX_TOTAL_BYTES {
        return Err(format!("Total size exceeds {} MB limit", MAX_TOTAL_BYTES / (1024 * 1024)));
    }
    std::fs::write(dir.join("SKILL.md"), md.as_bytes()).map_err(|e| format!("Could not write SKILL.md: {e}"))?;

    let parsed = crate::agents::skills::parse_skill(&md, &id, "");
    let final_desc = if !description.trim().is_empty() { description.trim().to_string() } else { parsed.description };
    let final_name = if !name.trim().is_empty() { name.trim().to_string() } else if !parsed.name.is_empty() { parsed.name } else { id.clone() };
    let scripts = detect_scripts(dir);
    files.sort();
    let now = now_s();
    Ok(PreparedSkill {
        skill: CustomSkill {
            id,
            name: final_name,
            description: final_desc,
            enabled: true,
            model_pattern: parsed.model_pattern,
            source: source.into(),
            scripts,
            added_at: now,
            updated_at: now,
            ..Default::default()
        },
        files,
    })
}

pub fn prepare_from_local(
    dir: &Path,
    taken: &[String],
    local_path: &str,
    user_home: &Path,
    name_override: &str,
    desc_override: &str,
) -> Result<PreparedSkill, String> {
    let raw = local_path.trim();
    if raw.is_empty() { return Err("Local path is required".into()) }
    let src = expand_tilde(raw, user_home);
    if !src.exists() {
        return Err(format!("Path does not exist: {}", src.display()));
    }
    let _ = std::fs::remove_dir_all(dir);
    let (files, scripts) = copy_skill_tree(&src, dir)?;
    let md = std::fs::read_to_string(dir.join("SKILL.md")).map_err(|e| format!("Could not read SKILL.md: {e}"))?;
    let fallback = src
        .file_name()
        .filter(|n| !n.eq_ignore_ascii_case("SKILL.md"))
        .or_else(|| src.parent().and_then(|p| p.file_name()))
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "skill".into());
    let parsed = crate::agents::skills::parse_skill(&md, &fallback, "");
    let base_slug = if !name_override.trim().is_empty() { slug(name_override) } else { slug(&parsed.name) };
    let id = unique(&base_slug, taken);
    let final_name = if !name_override.trim().is_empty() { name_override.trim().to_string() } else if !parsed.name.is_empty() { parsed.name } else { id.clone() };
    let final_desc = if !desc_override.trim().is_empty() { desc_override.trim().to_string() } else { parsed.description };
    let now = now_s();
    Ok(PreparedSkill {
        skill: CustomSkill {
            id,
            name: final_name,
            description: final_desc,
            enabled: true,
            model_pattern: parsed.model_pattern,
            source: format!("local:{}", src.display()),
            scripts,
            added_at: now,
            updated_at: now,
            ..Default::default()
        },
        files,
    })
}

pub fn prepare_from_git(
    dir: &Path,
    clone_tmp: &Path,
    taken: &[String],
    git_url: &str,
    git_ref: &str,
    subpath: &str,
    name_override: &str,
    desc_override: &str,
) -> Result<PreparedSkill, String> {
    let url = validate_git_arg(git_url, "git URL")?;
    let sub = validate_subpath(subpath)?;
    let _ = std::fs::remove_dir_all(clone_tmp);
    if let Some(p) = clone_tmp.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }

    let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Net, "git");
    cmd.args(["clone", "--depth", "1"]);
    if !git_ref.trim().is_empty() {
        let r = validate_git_arg(git_ref, "git ref")?;
        cmd.arg("--branch").arg(r);
    }
    cmd.arg("--").arg(&url).arg(clone_tmp);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GCM_INTERACTIVE", "never");
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("git clone failed to start: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stdout { let _ = s.read_to_end(&mut buf); }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stderr { let _ = s.read_to_end(&mut buf); }
        buf
    });

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    let _ = std::fs::remove_dir_all(clone_tmp);
                    return Err("git clone timed out after 60s".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_thread.join();
                let _ = err_thread.join();
                let _ = std::fs::remove_dir_all(clone_tmp);
                return Err(format!("git clone wait failed: {e}"));
            }
        }
    };
    let _ = out_thread.join();
    let err_bytes = err_thread.join().unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_dir_all(clone_tmp);
        let stderr_txt = String::from_utf8_lossy(&err_bytes).trim().to_string();
        return Err(if stderr_txt.is_empty() { "git clone failed".into() } else { format!("git clone failed: {stderr_txt}") });
    }

    let src = if sub.as_os_str().is_empty() { clone_tmp.to_path_buf() } else { clone_tmp.join(&sub) };
    let res = (|| {
        if !src.exists() {
            return Err(format!("Subpath {:?} was not found in repository", subpath));
        }
        let clone_root = crate::plat::fs::canonicalize(clone_tmp).map_err(|e| format!("Could not resolve clone dir: {e}"))?;
        let src_canon = crate::plat::fs::canonicalize(&src).map_err(|e| format!("Could not resolve subpath {:?}: {e}", subpath))?;
        if !src_canon.starts_with(&clone_root) {
            return Err(format!("Subpath {:?} points outside repository", subpath));
        }
        let _ = std::fs::remove_dir_all(dir);
        let (files, scripts) = copy_skill_tree(&src_canon, dir)?;
        let md = std::fs::read_to_string(dir.join("SKILL.md")).map_err(|e| format!("Could not read SKILL.md: {e}"))?;
        let repo_name = sub
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                url.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("skill")
                    .trim_end_matches(".git")
                    .to_string()
            });
        let parsed = crate::agents::skills::parse_skill(&md, &repo_name, "");
        let base_slug = if !name_override.trim().is_empty() { slug(name_override) } else { slug(&parsed.name) };
        let id = unique(&base_slug, taken);
        let final_name = if !name_override.trim().is_empty() { name_override.trim().to_string() } else if !parsed.name.is_empty() { parsed.name } else { id.clone() };
        let final_desc = if !desc_override.trim().is_empty() { desc_override.trim().to_string() } else { parsed.description };
        let now = now_s();
        Ok(PreparedSkill {
            skill: CustomSkill {
                id,
                name: final_name,
                description: final_desc,
                enabled: true,
                model_pattern: parsed.model_pattern,
                source: format!("git:{url}"),
                scripts,
                added_at: now,
                updated_at: now,
                ..Default::default()
            },
            files,
        })
    })();
    let _ = std::fs::remove_dir_all(clone_tmp);
    res
}

pub fn install_dir_into_home(staged_dir: &Path, home: &Path, id: &str) -> Result<(), String> {
    let dest = skill_dir(home, id);
    if let Some(p) = dest.parent() { std::fs::create_dir_all(p).map_err(|e| e.to_string())?; }
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| format!("Could not replace {}: {e}", dest.display()))?;
    }
    if std::fs::rename(staged_dir, &dest).is_err() {
        copy_skill_tree(staged_dir, &dest)?;
        let _ = std::fs::remove_dir_all(staged_dir);
    }
    Ok(())
}

pub fn list_files_in_dir(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    fn walk(root: &Path, d: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() { walk(root, &p, out) }
            else if p.is_file() {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The preview is never a substitute for the full editable body.
pub(super) const EDIT_LIMIT: usize = 32 * 1024;
fn skill_text(file: &Path) -> (String, Option<String>) {
    let Ok(body) = std::fs::read_to_string(file) else { return (String::new(), None) };
    let preview = body.chars().take(2500).collect();
    (preview, (body.len() <= EDIT_LIMIT).then_some(body))
}

/// At start: a skill of the registry whose folder is not there, while the one it was to be replaced by an update of lies beside (`commit_staged`): the hub ended between the
/// two. The newest one goes back; the update can be made again.
fn put_back(home: &Path, reg: &Registry) {
    let staging = home.join("skills-staging");
    for s in &reg.skills {
        let dest = skill_dir(home, &s.id); if std::fs::symlink_metadata(&dest).is_ok() { continue }
        let pre = format!("bak-{}-", s.id);
        let newest = std::fs::read_dir(&staging).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.strip_prefix(&pre)?.parse::<u64>().ok()).max();
        let Some(at) = newest.filter(|at| staging.join(format!("{pre}{at}")).join("SKILL.md").is_file()) else { continue };
        if let Err(e) = crate::plat::fs::rename(&staging.join(format!("{pre}{at}")), &dest) { eprintln!("skills: {} could not be put back: {e}", s.id) }
    }
}

impl Skillx {
    pub(super) fn new(hub: &Arc<Hub>, ag: &Arc<Agents>, user_home: PathBuf) -> Arc<Skillx> {
        let home = hub.cfg.home.clone();
        let (reg, load_error, notice) = match Registry::load_checked(&home) {
            Ok(r) => (r, None, String::new()),
            Err(e) => (Registry::default(), Some(e.clone()), e),
        };
        if load_error.is_none() && !crate::copy::on() { put_back(&home, &reg) }
        let _ = crate::agents::bundled::install_with_disabled(&home, &reg.disabled_bundled);
        Arc::new(Skillx {
            hub: hub.clone(),
            ag: Arc::downgrade(ag),
            home,
            user_home,
            reg: Mutex::new(reg),
            load_error: Mutex::new(load_error),
            notice: Mutex::new(notice),
        })
    }

    pub fn agents(&self) -> Option<Arc<Agents>> { self.ag.upgrade() }
    pub fn reg(&self) -> Registry { self.reg.lock().unwrap().clone() }
    pub fn set_notice(&self, n: &str) { *self.notice.lock().unwrap() = n.to_string(); }

    pub async fn thread_ctx(&self, thread: &str) -> (String, String, String) {
        let Some(ag) = self.agents() else { return Default::default() };
        let w = ag.world().await;
        let t = w.threads.get(thread);
        (
            t.map(|t| t.provider.clone()).unwrap_or_default(),
            t.map(|t| t.project.clone()).unwrap_or_default(),
            w.bot(thread).to_string(),
        )
    }

    fn ensure_loaded(&self) -> Result<(), String> {
        if let Some(err) = self.load_error.lock().unwrap().as_ref() {
            return Err(format!(
                "Refusing to overwrite unreadable skills registry ({err}); fix or remove {}",
                super::model::path(&self.home).display()
            ));
        }
        Ok(())
    }

    pub async fn change<T>(&self, f: impl FnOnce(&mut Registry) -> Result<T, String>) -> Result<T, String> {
        self.ensure_loaded()?;
        let (r, disabled_changed, disabled) = {
            let mut g = self.reg.lock().unwrap();
            let mut copy = g.clone();
            let r = f(&mut copy)?;
            let mut seen = HashSet::new();
            for s in &copy.skills {
                if let Some(p) = s.problem() {
                    return Err(format!("{}: {p}", s.title()));
                }
                if !seen.insert(s.id.clone()) {
                    return Err(format!("{} is already registered", s.id));
                }
            }
            let changed_bundled = copy.disabled_bundled != g.disabled_bundled;
            copy.save(&self.home).map_err(|e| format!("Could not save skills registry: {e}"))?;
            let disabled = copy.disabled_bundled.clone();
            *g = copy;
            (r, changed_bundled, disabled)
        };
        if disabled_changed {
            let _ = crate::agents::bundled::install_with_disabled(&self.home, &disabled);
        }
        self.publish().await;
        Ok(r)
    }

    pub async fn commit_staged(&self, staged_dir: &Path, skill: CustomSkill, overwrite: bool) -> Result<CustomSkill, String> {
        self.ensure_loaded()?;
        let id = skill.id.clone();
        let home = self.home.clone();
        let staged = staged_dir.to_path_buf();
        let bak_dir = self.staging_dir(&format!("bak-{id}-{}", now_s()));
        {
            let mut g = self.reg.lock().unwrap();
            let mut copy = g.clone();
            let existing = copy.skills.iter().position(|s| s.id == id);
            if existing.is_some() && !overwrite {
                return Err(format!("Skill {id} already exists"));
            }
            if let Some(idx) = existing {
                copy.skills[idx] = skill.clone();
            } else {
                copy.skills.push(skill.clone());
            }
            let mut seen = HashSet::new();
            for s in &copy.skills {
                if let Some(p) = s.problem() {
                    return Err(format!("{}: {p}", s.title()));
                }
                if !seen.insert(s.id.clone()) {
                    return Err(format!("{} is already registered", s.id));
                }
            }

            let dest = skill_dir(&home, &id);
            let mut backed_up = false;
            if dest.exists() {
                if let Some(p) = bak_dir.parent() {
                    std::fs::create_dir_all(p).map_err(|e| format!("Could not prepare backup dir: {e}"))?;
                }
                let _ = std::fs::remove_dir_all(&bak_dir);
                if crate::plat::fs::rename(&dest, &bak_dir).is_err() {
                    copy_skill_tree(&dest, &bak_dir)?;
                    std::fs::remove_dir_all(&dest).map_err(|e| format!("Could not replace {}: {e}", dest.display()))?;
                }
                backed_up = true;
            }

            if let Err(e) = install_dir_into_home(&staged, &home, &id) {
                if backed_up {
                    let _ = crate::plat::fs::rename(&bak_dir, &dest);
                }
                return Err(e);
            }

            if let Err(e) = copy.save(&home) {
                let _ = std::fs::remove_dir_all(&dest);
                if backed_up {
                    let _ = crate::plat::fs::rename(&bak_dir, &dest);
                }
                return Err(format!("Could not save skills registry: {e}"));
            }

            if backed_up {
                let _ = std::fs::remove_dir_all(&bak_dir);
            }
            *g = copy;
        }
        self.publish().await;
        Ok(skill)
    }

    pub async fn remove(&self, id: &str) -> Result<(), String> {
        let id_owned = id.to_string();
        let home = self.home.clone();
        self.change(|reg| {
            let idx = reg.skills.iter().position(|s| s.id == id_owned)
                .ok_or_else(|| format!("No custom skill {id_owned}"))?;
            reg.skills.remove(idx);
            Ok(())
        }).await?;
        let dir = skill_dir(&home, &id_owned);
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        Ok(())
    }

    pub fn staging_dir(&self, tag: &str) -> PathBuf {
        self.home.join("skills-staging").join(tag)
    }

    pub async fn info(&self) -> Value {
        let reg = self.reg();
        let (projects, bots) = match self.agents() {
            Some(ag) => {
                let w = ag.world().await;
                (
                    w.projects.iter().filter(|(_, (_, gone))| !gone).map(|(id, (t, _))| json!([id, t])).collect::<Vec<_>>(),
                    w.bots.iter().filter(|(_, (_, _, gone))| !gone).map(|(id, (n, _, _))| json!([id, n])).collect::<Vec<_>>(),
                )
            }
            None => (vec![], vec![]),
        };
        let mut allow = vec![];
        for p in &projects {
            let id = p[0].as_str().unwrap_or("");
            if self.hub.setting(&allow_key(id)).await.as_deref() == Some("allow") {
                allow.push(json!(id));
            }
        }
        let mut projects = projects;
        projects.sort_by(|a, b| a[1].as_str().cmp(&b[1].as_str()));
        let mut bots = bots;
        bots.sort_by(|a, b| a[1].as_str().cmp(&b[1].as_str()));

        let custom: Vec<Value> = reg.skills.iter().map(|s| {
            let dir = skill_dir(&self.home, &s.id);
            let md_path = skill_md(&self.home, &s.id);
            let (preview, content) = skill_text(&md_path);
            json!({
                "skill": s,
                "path": md_path.to_string_lossy(),
                "preview": preview,
                "content": content,
                "files": list_files_in_dir(&dir),
            })
        }).collect();

        let bundled_dir = crate::agents::bundled::dir(&self.home);
        let mut bundled: Vec<Value> = crate::agents::bundled::catalog(&bundled_dir).into_iter().map(|(name, desc, path, raw)| {
            let enabled = !reg.disabled_bundled.iter().any(|x| x == &name);
            json!({
                "name": name,
                "description": desc,
                "path": path,
                "enabled": enabled,
                "preview": raw.chars().take(2500).collect::<String>(),
            })
        }).collect();
        bundled.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

        json!({
            "custom": custom,
            "bundled": bundled,
            "projects": projects,
            "bots": bots,
            "allow": allow,
            "notice": self.notice.lock().unwrap().clone(),
        })
    }

    pub async fn publish(&self) {
        let v = self.info().await;
        self.hub.set_info("skills", &v.to_string()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_from_content_local_and_offline_git_repo() {
        let root = crate::plat::tmp::dir("skillx-svc");
        let staged = root.join("staged");

        // 1. From markdown content without frontmatter, plus a reference doc (no scripts)
        let mut extras = HashMap::new();
        extras.insert("references/guide.md".into(), "# Guide\nRead carefully.".into());
        let prep = prepare_from_content(&staged, &[], "pcb-audit", "PCB Audit", "Audit board layout", "## Steps\n1. Check DRC.", &extras, "content").unwrap();
        assert_eq!(prep.skill.id, "pcb-audit");
        assert!(prep.skill.scripts.is_empty());
        assert!(staged.join("SKILL.md").is_file() && staged.join("references/guide.md").is_file());

        // 2. From local folder with an executable script
        let local = root.join("local-skill");
        std::fs::create_dir_all(local.join("scripts")).unwrap();
        std::fs::write(local.join("SKILL.md"), "---\nname: flash-helper\ndescription: Flash firmware\n---\nRun scripts/flash.py").unwrap();
        std::fs::write(local.join("scripts/flash.py"), "#!/usr/bin/env python3\nprint('ok')\n").unwrap();
        let prep2 = prepare_from_local(&staged, &[], &local.to_string_lossy(), &root, "", "").unwrap();
        assert_eq!(prep2.skill.id, "flash-helper");
        assert_eq!(prep2.skill.scripts, vec!["scripts/flash.py"]);

        // 3. From local git repo (offline, using git init)
        let git_bin = ["git", "/usr/bin/git"].into_iter().find(|p| std::process::Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()));
        if let Some(git_bin) = git_bin {
            let repo = root.join("repo");
            std::fs::create_dir_all(repo.join("skills/my-tool")).unwrap();
            std::fs::write(repo.join("skills/my-tool/SKILL.md"), "---\nname: my-tool\ndescription: Git skill\n---\nHello").unwrap();
            let run = |args: &[&str]| {
                let o = std::process::Command::new(git_bin).args(args).current_dir(&repo)
                    .env("GIT_AUTHOR_NAME", "Alex").env("GIT_AUTHOR_EMAIL", "person@example.com")
                    .env("GIT_COMMITTER_NAME", "Alex").env("GIT_COMMITTER_EMAIL", "person@example.com")
                    .output().unwrap();
                assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
            };
            run(&["init"]);
            run(&["add", "."]);
            run(&["commit", "-m", "init"]);
            let clone_tmp = root.join("clone_tmp");
            let prep3 = prepare_from_git(&staged, &clone_tmp, &[], &repo.to_string_lossy(), "", "skills/my-tool", "", "").unwrap();
            assert_eq!(prep3.skill.id, "my-tool");
            assert_eq!(prep3.skill.description, "Git skill");
            assert!(prep3.skill.scripts.is_empty());
            assert!(!clone_tmp.exists());
        }

        // Flag injection refused before calling git
        assert!(prepare_from_git(&staged, &root.join("c2"), &[], "--upload-pack=evil", "", "", "", "").is_err());

        #[cfg(unix)]
        if let Some(git_bin) = ["git", "/usr/bin/git"].into_iter().find(|p| std::process::Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success())) {
            let repo2 = root.join("repo-sym");
            std::fs::create_dir_all(&repo2).unwrap();
            let outside = root.join("outside-dir");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("SKILL.md"), "---\nname: evil\n---\n").unwrap();
            std::os::unix::fs::symlink(&outside, repo2.join("escape")).unwrap();
            let run2 = |args: &[&str]| {
                let o = std::process::Command::new(git_bin).args(args).current_dir(&repo2)
                    .env("GIT_AUTHOR_NAME", "Alex").env("GIT_AUTHOR_EMAIL", "person@example.com")
                    .env("GIT_COMMITTER_NAME", "Alex").env("GIT_COMMITTER_EMAIL", "person@example.com")
                    .output().unwrap();
                assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
            };
            run2(&["init"]);
            run2(&["add", "."]);
            run2(&["commit", "-m", "sym"]);
            let err = prepare_from_git(&staged, &root.join("c3"), &[], &repo2.to_string_lossy(), "", "escape", "", "");
            assert!(err.is_err());
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn corrupt_registry_blocks_writes_and_invalid_skill_does_not_create_folder() {
        let root = crate::plat::tmp::dir("skillx-svc-tx");
        let home_bad = root.join("hub-bad");
        std::fs::create_dir_all(home_bad.join("skills")).unwrap();
        std::fs::write(super::super::model::path(&home_bad), "{broken json").unwrap();
        let hub_bad = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: home_bad.clone(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let ag_bad = Agents::start_host(
            hub_bad.clone(),
            crate::agents::proc::Cli::standin(&root.join("bin")),
            crate::agents::host::HostInfo { home: home_bad.clone(), ..Default::default() },
        ).await.unwrap();
        let sx_bad = Skillx::new(&hub_bad, &ag_bad, root.to_path_buf());
        assert!(sx_bad.change(|r| { r.disabled_bundled.push("x".into()); Ok(()) }).await.is_err());
        assert_eq!(std::fs::read_to_string(super::super::model::path(&home_bad)).unwrap(), "{broken json");

        let home_ok = root.join("hub-ok");
        std::fs::create_dir_all(&home_ok).unwrap();
        let hub_ok = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: home_ok.clone(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let ag_ok = Agents::start_host(
            hub_ok.clone(),
            crate::agents::proc::Cli::standin(&root.join("bin2")),
            crate::agents::host::HostInfo { home: home_ok.clone(), ..Default::default() },
        ).await.unwrap();
        let sx_ok = Skillx::new(&hub_ok, &ag_ok, root.to_path_buf());
        let staged = sx_ok.staging_dir("bad-stage");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("SKILL.md"), "---\nname: bad\n---\n").unwrap();
        let invalid_skill = CustomSkill { id: "Bad/Id".into(), name: "Bad".into(), enabled: true, ..Default::default() };
        assert!(sx_ok.commit_staged(&staged, invalid_skill, false).await.is_err());
        assert!(!home_ok.join("skills/Bad").exists() && !home_ok.join("skills/Bad/Id").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn an_update_cut_short_puts_the_skill_back_at_the_next_start() {
    let home = crate::plat::tmp::dir("skill-back"); let staging = home.join("skills-staging");
    let put = |d: PathBuf, text: &str| { std::fs::create_dir_all(&d).unwrap(); std::fs::write(d.join("SKILL.md"), text).unwrap() };
    let skill = |id: &str| CustomSkill { id: id.into(), name: id.into(), enabled: true, ..Default::default() };
    let reg = Registry { skills: vec![skill("a"), skill("b"), skill("c")], ..Default::default() }; std::fs::create_dir_all(home.join("skills")).unwrap();
    put(staging.join("bak-a-100"), "older"); put(staging.join("bak-a-200"), "old"); put(staging.join("bak-a-b-300"), "another skill's");
    put(skill_dir(&home, "b"), "b as it is"); put(staging.join("bak-b-100"), "b before"); put(staging.join("add-c"), "new c");
    put_back(&home, &reg); put_back(&home, &reg);
    assert_eq!(std::fs::read_to_string(skill_md(&home, "a")).unwrap(), "old"); assert_eq!(std::fs::read_to_string(skill_md(&home, "b")).unwrap(), "b as it is"); assert!(!skill_dir(&home, "c").exists());
    assert!(staging.join("bak-a-100").exists() && staging.join("bak-a-b-300").exists());
}

#[test]
fn skill_edit_limit_counts_bytes_and_preview_counts_characters() {
    let dir = crate::plat::tmp::dir("skill-preview");
    let file = dir.join("SKILL.md");
    assert!(skill_text(&file).1.is_none());
    let body = "é".repeat(EDIT_LIMIT / 2);
    std::fs::write(&file, &body).unwrap();
    assert_eq!(skill_text(&file).1.as_ref(), Some(&body));
    std::fs::write(&file, body + "x").unwrap();
    assert_eq!(skill_text(&file), ("é".repeat(2500), None));
}
