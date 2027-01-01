//! data/1 viewer captures. Only the owning connection and thread can inspect or
//! cancel a job. A phone never chooses a destination or launches a window.
use super::*;
use crate::{enterprise::policy, files::blob, net::pairing};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use tokio::sync::Semaphore;

static GPU: Semaphore = Semaphore::const_new(1);
static JOBS: LazyLock<Mutex<HashMap<String, Arc<Job>>>> = LazyLock::new(Default::default);

struct Job {
    home: PathBuf,
    client: u64,
    thread: String,
    state: Mutex<Value>,
    /// Of the scene it draws, once prepared: a viewer that cancels then has seen this save of the board.
    revision: Mutex<String>,
    cancel: tokio::sync::Notify,
}

impl Job {
    fn owns(&self, home: &Path, client: u64, thread: &str) -> bool {
        self.home == home && self.client == client && self.thread == thread
    }
    fn progress(&self, phase: &str, step: u32, total: u32) {
        let mut state = json!({"phase": phase, "step": step, "total": total});
        let revision = self.revision.lock().unwrap();
        if !revision.is_empty() { state["revision"] = json!(*revision); }
        *self.state.lock().unwrap() = state;
    }
}

fn environments(inst: &runtime::Installation) -> Vec<&'static str> {
    HDRIS
        .iter()
        .copied()
        .filter(|h| h.is_empty() || inst.assets.join("hdris").join(format!("{h}.hdr")).is_file())
        .collect()
}

fn options(p: &Value, hdris: &[&str]) -> Result<Value> {
    let mode = p["mode"].as_str().context("Missing mode")?;
    let shot = p["shot"].as_str().context("Missing shot")?;
    let hdri = p["hdri"].as_str().unwrap_or("");
    ensure!(hdris.contains(&hdri), "Lighting unavailable");
    // The high resolution preset fits the authenticated 16 MiB blob route even
    // for an incompressible RGBA PNG. Keep arbitrary flags and paths out.
    let (width, height) = if p["high"] == true {
        (2560, 1440)
    } else {
        (1280, 720)
    };
    let args = json!({"pcb": p["pcb"].as_str().context("Missing board")?,
        "mode": mode, "shot": shot, "ortho": p["ortho"] == true, "hdri": hdri, "width": width, "height": height,
        "samples": if mode == "deferred" { 1 } else { 32 }});
    validate("render", &args)?;
    Ok(args)
}

/// The plot actor has no subscription for a PNG or a native Studio surface.
/// Check only while a client is showing one, without exporting a legacy mesh.
pub(super) async fn check_revision(
    home: &Path,
    root: &Path,
    requested: Option<&str>,
    expected: &str,
) -> Result<Value> {
    let read = || -> Result<Option<String>> {
        let Ok(pcb) = resolve_pcb(root, requested) else {
            return Ok(None);
        };
        Ok(Some(runtime::scene_revision(home, &pcb)?))
    };
    let first = read()?;
    if first.as_deref().unwrap_or_default() != expected {
        // Require a quiet interval before starting a costly export or
        // reporting a deletion. Resolve the path again after a rename.
        tokio::time::sleep(Duration::from_millis(180)).await;
        if read()? == first {
            return Ok(match first {
                Some(revision) => json!({"phase":"changed","revision":revision}),
                None => json!({"phase":"board"}),
            });
        }
    }
    Ok(json!({"phase":"current"}))
}

pub(crate) async fn call(hub: &Arc<Hub>, client: u64, p: &Value) -> Result<Value> {
    let home = &hub.cfg.home;
    let thread = p["thread"].as_str().context("Missing thread")?;
    let action = p["action"].as_str().context("Missing action")?;
    if crate::copy::on()
        || policy::check_tool(home, "sexcrandr_status", p).is_err()
        || policy::check_tool(home, "sexcrandr_render", p).is_err()
    {
        return Ok(json!({"phase":"unavailable"}));
    }
    if matches!(action, "live" | "frame" | "input" | "png") || (action == "cancel" && p["session"].is_string()) {
        return Box::pin(live::call(hub, client, p)).await;
    }
    if matches!(action, "poll" | "cancel") {
        let id = p["job"].as_str().context("Missing job")?;
        let job = JOBS
            .lock()
            .unwrap()
            .get(id)
            .filter(|j| j.owns(home, client, thread))
            .cloned()
            .context("Unknown capture")?;
        if action == "cancel" {
            job.cancel.notify_one();
            let revision = job.revision.lock().unwrap().clone();
            return Ok(if revision.is_empty() { json!({"phase":"cancelled"}) } else { json!({"phase":"cancelled","revision":revision}) });
        }
        let status = job.state.lock().unwrap().clone();
        return Ok(status);
    }
    if action == "revision" {
        let root = crate::files::root_of(hub, thread)
            .await
            .context("Missing project")?;
        let expected = p["revision"].as_str().context("Missing revision")?;
        return check_revision(home, &root, p["pcb"].as_str(), expected).await;
    }
    ensure!(matches!(action, "status" | "start"), "Unknown action");
    let found = runtime::probe(home);
    // `absent`: the program is not part of this installation, so there is nothing to start and nothing that failed.
    let absent = found.is_none();
    let Some(inst) = found.filter(|i| i.is_wgpu && i.prep_cli.is_some()) else {
        return Ok(json!({"phase":"unavailable","absent":absent}));
    };
    let root = crate::files::root_of(hub, thread)
        .await
        .context("Missing project")?;
    let pcb = p["pcb"].as_str().unwrap_or("");
    if pcb.is_empty() || resolve_pcb(&root, Some(pcb)).is_err() {
        return Ok(json!({"phase":"board"}));
    }
    // A viewer that only offers the choice of renderer: whether there is one, without starting Python or KiCad to see if they work.
    if action == "status" && p["quick"] == true {
        return Ok(json!({"phase":"ready"}));
    }
    let hdris = environments(&inst);
    if action == "status" {
        if ipc::runtime(hub).await.cli.is_empty()
            || !matches!(
                timeout(Duration::from_secs(12), runtime::resolve_python(home)).await,
                Ok(Ok(_))
            )
        {
            return Ok(json!({"phase":"unavailable"}));
        }
        return Ok(json!({"phase":"ready","shots":SHOTS,"hdris":hdris,"modes":MODES}));
    }
    let args = options(p, &hdris)?;
    let Ok(permit) = GPU.try_acquire() else {
        return Ok(json!({"phase":"busy"}));
    };
    let id = hex::encode(pairing::urandom(16));
    let job = Arc::new(Job {
        home: home.clone(),
        client,
        thread: thread.to_owned(),
        state: Mutex::new(json!({"phase":"prepare"})),
        revision: Default::default(),
        cancel: Default::default(),
    });
    {
        let mut jobs = JOBS.lock().unwrap();
        if jobs.len() >= 16 {
            return Ok(json!({"phase":"busy"}));
        }
        jobs.insert(id.clone(), job.clone());
    }
    let reply = json!({"phase":"prepare", "job":id});
    let hub = hub.clone();
    tokio::spawn(async move {
        let path = job
            .home
            .join("cache")
            .join("sexcrandr")
            .join(format!("{id}.png"));
        let update = |phase: &str, step, total| job.progress(phase, step, total);
        let capture = Capture {
            path: &path,
            progress: &update,
            prepared: &|revision| *job.revision.lock().unwrap() = revision.to_owned(),
        };
        let result = tokio::select! {
            _ = job.cancel.notified() => None,
            res = run(&hub, &root, "render", &args, Some(&capture)) => Some(res),
        };
        drop(permit);
        drop(hub);
        let made = result.is_some();
        if let Some(result) = result {
            let state = match result {
                Ok(meta) => {
                    let file = path.clone();
                    let home = job.home.clone();
                    let registered = tokio::task::spawn_blocking(move || {
                        blob::register_file(&home, file, "image/png")
                    })
                    .await
                    .ok()
                    .flatten();
                    match registered {
                        Some((sha, _)) => {
                            json!({"phase":"done","blob":format!("/blob/{sha}"),"revision":meta["revision"],"standins":meta["standins"]})
                        }
                        None => json!({"phase":"failed"}),
                    }
                }
                Err(e) => {
                    eprintln!("SexyRendr capture failed: {e:#}");
                    json!({"phase":"failed"})
                }
            };
            *job.state.lock().unwrap() = state;
        }
        // A picture's file outlives its job: the next render ends that, and when it is cancelled this picture is back and may be saved.
        let kept = tokio::time::sleep(if made { Duration::from_secs(180) } else { Duration::ZERO });
        tokio::pin!(kept);
        tokio::select! {
            _ = job.cancel.notified(), if made => (),
            _ = &mut kept => (),
        }
        JOBS.lock().unwrap().remove(&id);
        kept.await;
        let _ = tokio::fs::remove_file(path).await;
    });
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn revision_follows_atomic_saves_bursts_delete_and_recreate() {
        let root = crate::plat::tmp::dir("studio-watch");
        let board = root.join("live.kicad_pcb");
        let staged = root.join("incoming");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/files/fixtures/plot");
        let save = |name: &str| {
            fs::copy(fixture.join(name), &staged).unwrap();
            fs::rename(&staged, &board).unwrap();
        };
        save("ecc83-pp.kicad_pcb");
        let expected = runtime::scene_revision(&root, &board).unwrap();
        let check = || check_revision(&root, &root, board.to_str(), &expected);
        assert_eq!(check().await.unwrap()["phase"], "current");
        save("microwave.kicad_pcb");
        let (during, ()) = tokio::join!(check(), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            save("ecc83-pp.kicad_pcb");
        });
        assert_eq!(during.unwrap()["phase"], "current");
        let changed = check().await.unwrap();
        assert_eq!(changed["phase"], "changed");
        assert_eq!(
            changed["revision"],
            runtime::scene_revision(&root, &board).unwrap()
        );
        fs::remove_file(&board).unwrap();
        assert_eq!(check().await.unwrap()["phase"], "board");
        save("microwave.kicad_pcb");
        assert_eq!(
            check_revision(&root, &root, board.to_str(), "")
                .await
                .unwrap()["phase"],
            "changed"
        );
        // Editing only the sibling .fab.json triggers live Studio reload too.
        let fab = root.join("live.fab.json");
        let before_fab = runtime::scene_revision(&root, &board).unwrap();
        fs::write(&fab, br#"{"kind":"pcb","source":"live.kicad_pcb","options":{"color":"black"}}"#).unwrap();
        let after_create = check_revision(&root, &root, board.to_str(), &before_fab).await.unwrap();
        assert_eq!(after_create["phase"], "changed");
        let with_fab = after_create["revision"].as_str().unwrap().to_owned();
        fs::write(&fab, br#"{"kind":"pcb","source":"live.kicad_pcb","options":{"color":"red"}}"#).unwrap();
        assert_eq!(
            check_revision(&root, &root, board.to_str(), &with_fab).await.unwrap()["phase"],
            "changed"
        );
        fs::remove_file(&fab).unwrap();
        assert_eq!(
            check_revision(&root, &root, board.to_str(), &with_fab).await.unwrap()["phase"],
            "changed"
        );
    }

    #[test]
    fn options_only_accept_known_presets_and_bound_the_output() {
        let mut p = json!({"mode":"deferred","shot":"hero","pcb":"a.kicad_pcb","high":true,
            "width":99999,"out":"../outside.png","force_prepare":true});
        let a = options(&p, &[""]).unwrap();
        assert_eq!(a["width"], 2560);
        assert_eq!(a["samples"], 1);
        assert_eq!(a["ortho"], false);
        p["ortho"] = json!(true);
        assert_eq!(options(&p, &[""]).unwrap()["ortho"], true);
        assert!(a.get("out").is_none() && a.get("force_prepare").is_none());
        for (key, bad) in [
            ("mode", "shell"),
            ("shot", "bad"),
            ("hdri", "studio_small_09"),
        ] {
            let mut edited = p.clone();
            edited[key] = json!(bad);
            assert!(options(&edited, &[""]).is_err());
        }
        p["mode"] = json!("pathtrace");
        p["high"] = json!(false);
        let a = options(&p, &[""]).unwrap();
        assert_eq!(a["samples"], 32);
        assert_eq!(a["width"], 1280);
    }
    #[test]
    fn status_is_private_to_the_hub_socket_and_thread() {
        let j = Job {
            home: "a".into(),
            client: 1,
            thread: "t".into(),
            state: Default::default(),
            cancel: Default::default(),
            revision: Default::default(),
        };
        assert!(j.owns(Path::new("a"), 1, "t"));
        assert!(!j.owns(Path::new("b"), 1, "t"));
        assert!(!j.owns(Path::new("a"), 2, "t"));
        assert!(!j.owns(Path::new("a"), 1, "x"));
        j.progress("samples", 8, 32);
        assert_eq!(
            *j.state.lock().unwrap(),
            json!({"phase":"samples","step":8,"total":32})
        );
    }
}
