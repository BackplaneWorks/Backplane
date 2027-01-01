//! Desktop requests a prepared scene or the same headless capture used by data/1.
//! Only the desktop may start an interactive process, on its own display.
use super::*;

pub(crate) async fn request(hub: &Arc<Hub>, client: u64, p: &Value) -> Result<Value> {
    let thread = p["thread"].as_str().context("Missing thread")?;
    if crate::net::far::is(thread) || crate::copy::on() {
        return Ok(json!({"phase":"unavailable"}));
    }
    if p["action"] == "cancel" && p["job"].as_str().unwrap_or("").is_empty() {
        cancel_scenes(hub, client);
        return Ok(json!({"phase":"cancelled"}));
    }
    if matches!(p["action"].as_str(), Some("cancel" | "poll" | "revision")) {
        return mobile::call(hub, client, p).await;
    }
    let root = crate::files::root_of(hub, thread)
        .await
        .context("Missing project")?;
    let pcb = resolve_pcb(&root, p["pcb"].as_str())?;
    if p["action"] != "scene" {
        let mut args = p.clone();
        args["pcb"] = json!(pcb);
        return mobile::call(hub, client, &args).await;
    }
    ensure!(
        crate::enterprise::policy::check_tool(&hub.cfg.home, "sexcrandr_open", p).is_ok(),
        "Studio disabled"
    );
    let inst = runtime::probe(&hub.cfg.home)
        .filter(|i| i.is_wgpu)
        .context("Missing renderer")?;

    let (scene, meta) = ensure_scene(hub, &inst, &pcb, p["force"] == true, None).await?;
    Ok(
        json!({"phase":"scene","scene":scene,"home":hub.cfg.home,"pcb":pcb,"revision":meta["revision"],"dependencies":meta["dependencies"],"standins":standins(&meta)}),
    )
}

type Job = (Arc<Hub>, Value, Value, u64);
/// One window's line of scenes, and how often it cancelled: a scene asked for before the last time is not made.
struct Line { jobs: tokio::sync::mpsc::UnboundedSender<Job>, cancels: tokio::sync::watch::Sender<u64> }
type Lines = std::collections::HashMap<(usize, u64), Line>;
static LINES: std::sync::LazyLock<std::sync::Mutex<Lines>> = std::sync::LazyLock::new(Default::default);

fn lines() -> std::sync::MutexGuard<'static, Lines> { LINES.lock().unwrap_or_else(|e| e.into_inner()) }

/// The scene being made for a window and those waiting behind it: dropped, which ends the preparation's process.
fn cancel_scenes(hub: &Arc<Hub>, client: u64) {
    if let Some(line) = lines().get(&(Arc::as_ptr(hub) as usize, client)) { line.cancels.send_modify(|n| *n += 1); }
}

/// A desktop's scene takes seconds: made beside its connection, which goes on, and answered through its outbox when ready. A window's
/// scenes are made one at a time in FIFO send order, as when its connection waited for each. One that has left leaves the scene to who asks next.
pub(crate) fn scene_later(hub: &Arc<Hub>, client: u64, id: &Value, p: &Value) {
    let key = (Arc::as_ptr(hub) as usize, client);
    let mut lines = lines();
    let mut job = (hub.clone(), id.clone(), p.clone(), 0);
    if let Some(line) = lines.get(&key) {
        job.3 = *line.cancels.borrow();
        match line.jobs.send(job) { Ok(()) => return, Err(back) => { job = back.0; job.3 = 0; } }
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    let (cancels, mut cancelled) = tokio::sync::watch::channel(0);
    let _ = tx.send(job);
    lines.insert(key, Line { jobs: tx, cancels });
    drop(lines);
    tokio::spawn(async move {
        let mut last_hub: Option<Arc<Hub>> = None;
        loop {
            let next = match rx.try_recv() {
                Ok(j) => j,
                Err(_) => {
                    let mut lines = self::lines();
                    match rx.try_recv() {
                        Ok(j) => j,
                        Err(_) => { lines.remove(&key); drop(lines); drop(last_hub); return }
                    }
                }
            };
            let (hub, id, p, at) = next;
            let made = crate::wire::beside::answered(id.clone(), async {
                let scene = tokio::select! {
                    biased;
                    _ = cancelled.wait_for(|n| *n > at) => Ok(json!({"phase":"cancelled"})),
                    scene = request(&hub, client, &p) => scene,
                };
                vec![match scene {
                    Ok(result) => json!({"t":"reply","id":id,"ok":true,"result":result}),
                    Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e.to_string()}),
                }]
            });
            for reply in made.await { hub.push(client, reply); }
            last_hub = Some(hub);
        }
    });
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    async fn hub(name: &str) -> crate::hub::TestHub {
        let dir = crate::plat::tmp::dir(name);
        let cfg = crate::hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        crate::hub::TestHub::new(hub, dir)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scene_later_runs_in_fifo_order_and_isolates_hubs() {
        let (hub_a, hub_b) = (hub("pane-fifo-a").await, hub("pane-fifo-b").await);
        let (mut out_a, mut out_b) = (hub_a.attach(7), hub_b.attach(7));
        let p = json!({"thread": "peer~t"});
        for round in 0..50u64 {
            let base = round * 20;
            for i in 0..20u64 {
                scene_later(&hub_a, 7, &json!(base + i), &p);
                scene_later(&hub_b, 7, &json!(base + i), &p);
            }
            for i in 0..20u64 {
                let crate::hub::Out::Value(fa) = out_a.recv().await.unwrap() else { panic!("expected Value") };
                let crate::hub::Out::Value(fb) = out_b.recv().await.unwrap() else { panic!("expected Value") };
                assert_eq!(fa["id"], json!(base + i), "hub_a out of FIFO order at round {round}");
                assert_eq!(fb["id"], json!(base + i), "hub_b out of FIFO order at round {round}");
            }
        }
    }

    /// A renderer in the hub's own folder is offered without starting Python; a cancel ends the preparation it runs, drops the scenes the
    /// window asked for before it, and the next scene does not wait.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancel_ends_the_preparation_and_the_scenes_waiting_behind_it() {
        use crate::hub::Out;
        let (hub, board, pids) = stuck("pane-cancel").await;
        let left = || fs::read_dir(board.parent().unwrap().join(".kicad-mcp/sexcrandr")).unwrap().count();
        let ask = |action: &str| json!({"thread":"t","action":action,"job":"","pcb":"a.kicad_pcb","quick":true});
        assert_eq!(request(&hub, 7, &ask("status")).await.unwrap()["phase"], "ready");
        let (mut out, mut other) = (hub.attach(7), hub.attach(8));
        for i in 0..3 { scene_later(&hub, 7, &json!(i), &ask("scene")); }
        let exporter = started(&pids).await;
        assert!(crate::plat::proc::alive(exporter));
        assert_eq!(left(), 1);
        request(&hub, 8, &ask("cancel")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(crate::plat::proc::alive(exporter), "another window's cancel");
        assert_eq!(request(&hub, 7, &ask("cancel")).await.unwrap()["phase"], "cancelled");
        let far = json!({"thread":"peer~t"});
        scene_later(&hub, 7, &json!(3), &far);
        scene_later(&hub, 8, &json!(4), &far);
        for (id, phase) in [(0, "cancelled"), (1, "cancelled"), (2, "cancelled"), (3, "unavailable")] {
            let Out::Value(v) = timeout(Duration::from_secs(20), out.recv()).await.unwrap().unwrap() else { panic!("expected Value") };
            assert_eq!((v["id"].as_i64(), v["result"]["phase"].as_str()), (Some(id), Some(phase)), "{v}");
        }
        let Out::Value(v) = timeout(Duration::from_secs(20), other.recv()).await.unwrap().unwrap() else { panic!("expected Value") };
        assert_eq!(v["id"], 4);
        ended(exporter).await;
        for _ in 0..200 {
            if left() == 0 { return }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("its folder stays in the project");
    }

    /// A hub with a renderer in its own folder whose preparation starts a program of its own (kicad-cli's place) and never ends: the board,
    /// and the file that gets that program's id.
    #[cfg(unix)]
    pub(crate) async fn stuck(name: &str) -> (crate::hub::TestHub, PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let hub = hub(name).await;
        let (home, board) = (hub.cfg.home.clone(), hub.cfg.home.join("board"));
        let program = |rel: &str, text: &str| {
            let p = home.join("sexcrandr").join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, text).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        };
        fs::create_dir_all(&board).unwrap();
        fs::write(board.join("a.kicad_pcb"), "(kicad_pcb)").unwrap();
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p","title":"P","root":board,"at":1}),
            json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        ]).await.unwrap();
        let status = json!({"thread":"t","action":"status","pcb":"a.kicad_pcb","quick":true});
        assert_eq!(request(&hub, 7, &status).await.unwrap()["absent"], true);
        program("backplane-sexcrandr", "");
        program("assets/shaders/pathtrace.wgsl", "");
        program("py/cli.py", "");
        // the import check passes
        let pids = home.join("pids");
        program("sexcrandr-venv/bin/python", &format!("#!/bin/sh\n[ \"$2\" = -c ] && exit 0\nwork=\"$(dirname \"$5\")/.kicad-mcp/sexcrandr/.tmp_x_${{BACKPLANE_SCENE_RUN}}z\"\nmkdir -p \"$work\" && echo part > \"$work/board.glb\"\nsleep 600 &\necho $! > '{0}.new'; mv '{0}.new' '{0}'\nwait\n", pids.display()));
        (hub, board.join("a.kicad_pcb"), pids)
    }

    #[cfg(unix)]
    pub(crate) async fn started(pids: &Path) -> u32 {
        timeout(Duration::from_secs(60), async {
            loop {
                if let Ok(t) = fs::read_to_string(pids) { break t.trim().parse().unwrap() }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("the preparation started")
    }

    #[cfg(unix)]
    pub(crate) async fn ended(exporter: u32) {
        for _ in 0..200 {
            if !crate::plat::proc::alive(exporter) { return }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the preparation's own program still runs");
    }
}
