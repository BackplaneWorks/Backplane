//! A live SexyRendr camera for a browser. The renderer runs headless (`--serve`),
//! takes camera moves on stdin and answers each with a JPEG on stdout. A client
//! long-polls `frame`, so a slow link skips frames instead of queueing them.
use super::*;
use crate::{files::blob, net::pairing};
use base64::Engine;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::ChildStdout,
    sync::{mpsc, watch, Notify, Semaphore},
};

/// Each session holds a GPU scene of its own.
static SLOTS: Semaphore = Semaphore::const_new(3);
static LIVE: LazyLock<Mutex<HashMap<String, Arc<Session>>>> = LazyLock::new(Default::default);
const POLL: Duration = Duration::from_secs(12);
/// A closed tab stops asking for frames; its renderer goes this long after.
const IDLE: Duration = Duration::from_secs(40);
const MAX_JPEG: usize = 12 << 20;
/// Renderer switches a browser may set.
const TOGGLES: &[&str] = &["ortho", "components", "solder", "silk", "mask", "copper", "mat", "dof", "flip"];

#[derive(Clone, Default)]
struct Picture {
    /// Counts every change; `at` is the count when `jpeg` last changed.
    seq: u64,
    at: u64,
    meta: Value,
    jpeg: Arc<Vec<u8>>,
}

struct Session {
    id: String,
    home: PathBuf,
    client: u64,
    thread: String,
    input: mpsc::Sender<String>,
    picture: watch::Sender<Picture>,
    touched: Mutex<Instant>,
    stop: Notify,
    /// The last update the browser cancelled (`update` in the picture's fields, 0 once the renderer loads the scene): the picture there is
    /// stays, and that save is not prepared again.
    skip: watch::Sender<u64>,
}

impl Session {
    fn set(&self, fields: Value) {
        self.show(fields, None);
    }
    fn show(&self, fields: Value, jpeg: Option<Vec<u8>>) {
        self.picture.send_modify(|p| {
            p.seq += 1;
            if let Some(jpeg) = jpeg {
                p.at = p.seq;
                p.jpeg = Arc::new(jpeg);
            }
            if !p.meta.is_object() {
                p.meta = json!({});
            }
            for (k, v) in fields.as_object().into_iter().flatten() {
                p.meta[k] = v.clone();
            }
        });
    }
    fn touch(&self) {
        *self.touched.lock().unwrap() = Instant::now();
    }
}

/// One browser move as one renderer line. Only finite numbers and known words
/// pass, so no text of the client's reaches the renderer's stdin.
fn line(cmd: &Value) -> Result<String> {
    let word = |i: usize| cmd[i].as_str().unwrap_or("");
    let num = |i: usize, max: f64| -> Result<f64> {
        let n = cmd[i].as_f64().context("Missing number")?;
        ensure!(n.is_finite() && n.abs() <= max, "Out of range");
        Ok(n)
    };
    Ok(match word(0) {
        "orbit" => format!("orbit {:.3} {:.3}", num(1, 20000.0)?, num(2, 20000.0)?),
        "pan" => format!("pan {:.5} {:.5}", num(1, 50.0)?, num(2, 50.0)?),
        "zoom" => {
            let by = num(1, 100.0)?;
            ensure!(by >= 0.01, "Out of range");
            format!("zoom {by:.5} {:.5} {:.5}", num(2, 10.0)?, num(3, 10.0)?)
        }
        "size" => format!("size {:.0} {:.0}", num(1, 8192.0)?, num(2, 8192.0)?),
        "fit" => "fit".into(),
        "shot" if SHOTS.contains(&word(1)) => format!("shot {}", word(1)),
        "set" if TOGGLES.contains(&word(1)) => format!("set {} {}", word(1), u8::from(cmd[2] == true)),
        _ => bail!("Unknown camera command"),
    })
}

/// `frame <bytes> <w> <h> <samples> <ortho> <shot>`
fn header(text: &str) -> Option<(usize, Value)> {
    let mut it = text.trim().strip_prefix("frame ")?.split(' ');
    let len = it.next()?.parse().ok().filter(|n| (1..=MAX_JPEG).contains(n))?;
    let mut n = || it.next()?.parse::<u32>().ok();
    let (w, h, samples, ortho) = (n()?, n()?, n()?, n()?);
    Some((len, json!({"phase":"frame","w":w,"h":h,"samples":samples,"ortho":ortho == 1,"shot":it.next()?})))
}

async fn read_pictures(session: &Session, out: ChildStdout) -> Result<()> {
    let mut out = BufReader::with_capacity(1 << 18, out);
    let mut text = Vec::new();
    loop {
        text.clear();
        if out.read_until(b'\n', &mut text).await? == 0 {
            return Ok(());
        }
        let row = String::from_utf8_lossy(&text);
        if let Some((len, meta)) = header(&row) {
            let mut jpeg = vec![0; len];
            out.read_exact(&mut jpeg).await?;
            session.show(meta, Some(jpeg));
        } else if row.trim() == "loaded" {
            // not that of a later save, still prepared
            let newer = session.picture.borrow().meta["update"].as_u64().unwrap_or(0) > 0;
            if !newer { session.set(json!({"updating":false})); }
        } else if let Some(state) = row.trim().strip_prefix("png ") {
            let path = png_path(session);
            let home = session.home.clone();
            let saved = state == "ok";
            let blob = tokio::task::spawn_blocking(move || {
                let kept = saved.then(|| blob::register_file(&home, path.clone(), "image/png")).flatten();
                (kept, path)
            })
            .await?;
            session.set(match blob.0 {
                Some((sha, _)) => json!({"png":format!("/blob/{sha}")}),
                None => json!({"png":"failed"}),
            });
        }
    }
}

fn png_path(session: &Session) -> PathBuf {
    // One still per session at a time: the next one replaces it.
    session.home.join("cache").join("sexcrandr").join(format!("live-{}.png", session.id))
}

/// Reload the scene after a save of the board, keeping the camera.
async fn follow(hub: &Arc<Hub>, session: &Session, inst: &runtime::Installation, root: &Path, pcb: &Path, mut revision: String) {
    let (mut update, mut skip) = (0u64, session.skip.subscribe());
    loop {
        tokio::time::sleep(Duration::from_millis(650)).await;
        let Ok(reply) = mobile::check_revision(&session.home, root, pcb.to_str(), &revision).await else { continue };
        match reply["phase"].as_str() {
            Some("board") => {
                revision.clear();
                session.set(json!({"missing":true}));
            }
            Some("changed") => {
                update += 1;
                session.set(json!({"missing":false,"updating":true,"update":update}));
                let made = tokio::select! {
                    made = ensure_scene(hub, inst, pcb, false, None) => made,
                    _ = skip.wait_for(|n| *n >= update) => Err(anyhow::anyhow!("Cancelled")),
                };
                match made {
                    Ok((scene, meta)) => {
                        revision = meta["revision"].as_str().unwrap_or_default().into();
                        session.set(json!({"standins":standins(&meta),"update":0}));
                        // `updating` ends when the renderer answers `loaded`.
                        if let Some(scene) = scene.to_str().filter(|s| !s.contains(['\n', '\r'])) {
                            let _ = session.input.send(format!("load {scene}")).await;
                        }
                    }
                    // Not a board right now (half an edit), or cancelled: wait for the next save.
                    Err(_) => {
                        revision = reply["revision"].as_str().unwrap_or_default().into();
                        session.set(json!({"updating":false,"update":0}));
                    }
                }
            }
            _ => (),
        }
    }
}

struct Opening {
    root: PathBuf,
    pcb: PathBuf,
    inst: runtime::Installation,
    shot: String,
    size: (i64, i64),
}

async fn drive(hub: &Arc<Hub>, session: &Session, open: &Opening, input: &mut mpsc::Receiver<String>) -> Result<()> {
    let progress = |phase: &str, step: u32, total: u32| session.set(json!({"phase":phase,"step":step,"total":total}));
    let capture = Capture { path: Path::new(""), progress: &progress, prepared: &|_| () };
    let (scene, meta) = ensure_scene(hub, &open.inst, &open.pcb, false, Some(&capture)).await?;
    session.set(json!({"standins":standins(&meta)}));
    progress("render", 0, 0);
    let mut cmd = tokio_cmd(Kind::Shell, &open.inst.bin);
    cmd.env("SEXCRANDR_ASSETS_DIR", &open.inst.assets)
        .arg("--serve")
        .arg("--scene")
        .arg(&scene)
        .arg("--assets")
        .arg(&open.inst.assets)
        .args(["--shot", &open.shot, "--width", &open.size.0.to_string(), "--height", &open.size.1.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let mut pipe = child.stdin.take().context("Missing renderer stdin")?;
    let out = child.stdout.take().context("Missing renderer stdout")?;
    let write = async {
        while let Some(text) = input.recv().await {
            if pipe.write_all(format!("{text}\n").as_bytes()).await.is_err() {
                break;
            }
        }
    };
    let revision = meta["revision"].as_str().unwrap_or_default().to_owned();
    tokio::select! {
        r = read_pictures(session, out) => r?,
        _ = write => (),
        _ = follow(hub, session, &open.inst, &open.root, &open.pcb, revision) => (),
    }
    bail!("SexyRendr exited")
}

async fn idle(session: &Session) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if session.touched.lock().unwrap().elapsed() > IDLE {
            break;
        }
    }
}

fn find(home: &Path, client: u64, thread: &str, p: &Value) -> Result<Arc<Session>> {
    let id = p["session"].as_str().context("Missing session")?;
    LIVE.lock()
        .unwrap()
        .get(id)
        .filter(|s| s.home == home && s.client == client && s.thread == thread)
        .cloned()
        .context("Unknown session")
}

async fn open(hub: &Arc<Hub>, client: u64, thread: &str, p: &Value) -> Result<Value> {
    let home = &hub.cfg.home;
    let Some(inst) = runtime::probe(home).filter(|i| i.is_wgpu && i.prep_cli.is_some()) else {
        return Ok(json!({"phase":"unavailable"}));
    };
    let root = crate::files::root_of(hub, thread).await.context("Missing project")?;
    let Ok(pcb) = resolve_pcb(&root, p["pcb"].as_str().filter(|s| !s.is_empty())) else {
        return Ok(json!({"phase":"board"}));
    };
    let Ok(slot) = SLOTS.try_acquire() else {
        return Ok(json!({"phase":"busy"}));
    };
    let size = |k: &str, or: i64, max: i64| p[k].as_i64().unwrap_or(or).clamp(128, max);
    let opening = Opening {
        root,
        pcb,
        inst,
        shot: p["shot"].as_str().filter(|s| SHOTS.contains(s)).unwrap_or("hero").into(),
        size: (size("width", 1280, 2560), size("height", 720, 1600)),
    };
    let (input, mut moves) = mpsc::channel(256);
    let id = hex::encode(pairing::urandom(16));
    let session = Arc::new(Session {
        id: id.clone(),
        home: home.clone(),
        client,
        thread: thread.to_owned(),
        input,
        picture: watch::Sender::new(Picture { seq: 1, meta: json!({"phase":"prepare"}), ..Default::default() }),
        touched: Mutex::new(Instant::now()),
        stop: Notify::new(),
        skip: watch::Sender::new(0),
    });
    LIVE.lock().unwrap().insert(id.clone(), session.clone());
    let reply = json!({"phase":"live","session":id,"shots":SHOTS});
    let hub = hub.clone();
    tokio::spawn(async move {
        tokio::select! {
            r = drive(&hub, &session, &opening, &mut moves) => if let Err(e) = r {
                // Before a first picture the client still has the stills to fall back on.
                let shown = session.picture.borrow().at > 0;
                eprintln!("SexyRendr session ended: {e:#}");
                session.set(json!({"phase": if shown { "failed" } else { "unavailable" }}));
                // Keep the last word readable for a client between two polls.
                tokio::time::sleep(Duration::from_secs(5)).await;
            },
            _ = session.stop.notified() => (),
            _ = idle(&session) => (),
        }
        drop(slot);
        LIVE.lock().unwrap().remove(&id);
        let _ = tokio::fs::remove_file(png_path(&session)).await;
    });
    Ok(reply)
}

/// The next picture after `seen`, or `same` when nothing changed for a while.
async fn frame(session: &Session, seen: u64) -> Value {
    session.touch();
    let mut rx = session.picture.subscribe();
    let picture = match timeout(POLL, rx.wait_for(|p| p.seq > seen)).await {
        Ok(Ok(p)) => p.clone(),
        _ => return json!({"phase":"same","seq":seen}),
    };
    session.touch();
    let mut out = picture.meta;
    out["seq"] = json!(picture.seq);
    if picture.at > seen {
        out["jpeg"] = json!(base64::engine::general_purpose::STANDARD.encode(&*picture.jpeg));
    }
    out
}

/// Actions `live`, `input`, `frame`, `png`, and `cancel` with a session (`update`: only that one of its preparations after a save).
pub(super) async fn call(hub: &Arc<Hub>, client: u64, p: &Value) -> Result<Value> {
    let thread = p["thread"].as_str().context("Missing thread")?;
    let action = p["action"].as_str().unwrap_or("");
    if action == "live" {
        return open(hub, client, thread, p).await;
    }
    let Ok(session) = find(&hub.cfg.home, client, thread, p) else {
        return Ok(json!({"phase":"gone"}));
    };
    match action {
        "frame" => Ok(frame(&session, p["seen"].as_u64().unwrap_or(0)).await),
        "input" => {
            let moves = p["moves"].as_array().filter(|m| m.len() <= 32).context("Missing moves")?;
            let lines = moves.iter().map(line).collect::<Result<Vec<_>>>()?;
            for text in lines {
                // Full means the renderer is still starting: drop, never wait on the socket.
                if session.input.try_send(text).is_err() {
                    return Ok(json!({"phase":"busy"}));
                }
            }
            Ok(json!({"phase":"ok"}))
        }
        "png" => {
            let path = png_path(&session);
            let text = path.to_str().filter(|s| !s.contains(['\n', '\r'])).context("Unusable cache path")?;
            session.set(json!({"png":"rendering"}));
            session.input.try_send(format!("png {text}")).ok().context("Renderer is starting")?;
            Ok(json!({"phase":"ok"}))
        }
        "cancel" => {
            // by its number: a late press does not end the update after it
            match p["update"].as_u64() { Some(n) => { session.skip.send_replace(n); } None => session.stop.notify_one() }
            Ok(json!({"phase":"cancelled"}))
        }
        _ => bail!("Unknown action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(client: u64) -> (Arc<Session>, mpsc::Receiver<String>) {
        let (input, rx) = mpsc::channel(4);
        let s = Session {
            id: "test".into(), home: "/h".into(), client, thread: "t".into(), input,
            picture: watch::Sender::new(Picture { seq: 1, meta: json!({"phase":"prepare"}), ..Default::default() }),
            touched: Mutex::new(Instant::now()),
            stop: Notify::new(),
            skip: watch::Sender::new(0),
        };
        (Arc::new(s), rx)
    }

    #[test]
    fn a_browser_reaches_the_renderer_only_through_known_moves() {
        assert_eq!(line(&json!(["orbit", 3, -4.5])).unwrap(), "orbit 3.000 -4.500");
        assert_eq!(line(&json!(["zoom", 1.2, 0, 0.25])).unwrap(), "zoom 1.20000 0.00000 0.25000");
        assert_eq!(line(&json!(["set", "ortho", true])).unwrap(), "set ortho 1");
        assert_eq!(line(&json!(["shot", "bottom"])).unwrap(), "shot bottom");
        for bad in [
            json!(["load", "/etc/passwd"]), json!(["png", "/tmp/x.png"]), json!(["shot", "x\nload /a"]),
            json!(["set", "measure", true]), json!(["zoom", 0, 0, 0]), json!(["orbit", "1\nload /a", 1]),
            json!(["orbit", 1]), json!("orbit"), json!(null),
        ] {
            assert!(line(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn frame_headers_bound_the_bytes_that_follow() {
        let (n, m) = header("frame 98350 1280 720 32 1 hero\n").unwrap();
        assert_eq!(n, 98350);
        assert_eq!(m, json!({"phase":"frame","w":1280,"h":720,"samples":32,"ortho":true,"shot":"hero"}));
        assert!(header("frame 99999999999 1 1 0 0 hero").is_none());
        assert!(header("frame 10 1 1 0").is_none());
        assert!(header("[sexcrandr_wgpu] Render + GPU wait: 3 ms").is_none());
    }

    #[tokio::test]
    async fn a_poll_gets_the_newest_picture_once() {
        let (s, _rx) = session(1);
        assert_eq!(frame(&s, 0).await["phase"], "prepare");
        let waiting = tokio::spawn({ let s = s.clone(); async move { frame(&s, 1).await } });
        tokio::task::yield_now().await;
        s.show(json!({"phase":"frame","w":2}), Some(vec![1, 2, 3]));
        let got = waiting.await.unwrap();
        assert_eq!((got["phase"].as_str(), got["seq"].as_u64()), (Some("frame"), Some(2)));
        // A later change that is not a picture carries no bytes again.
        s.set(json!({"updating":true}));
        let next = frame(&s, 2).await;
        assert_eq!(next["updating"], true);
        assert!(next["jpeg"].is_null());
        assert_eq!(frame(&s, 0).await["jpeg"], "AQID");
    }

    /// A save of the board starts a preparation; Cancel ends it, the session and its picture stay, and the same save is not prepared again.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_update_keeps_the_session_and_waits_for_the_next_save() {
        let (hub, board, pids) = crate::agents::sexcrandr::pane::tests::stuck("live-cancel").await;
        let home = hub.cfg.home.clone();
        let inst = runtime::probe(&home).unwrap();
        let root = board.parent().unwrap().to_path_buf();
        let (s, _rx) = session(1);
        // the revision check looks below the session's own home
        let s = Arc::new(Session { home: home.clone(), id: s.id.clone(), client: 1, thread: "t".into(), input: s.input.clone(),
            picture: watch::Sender::new(Picture { seq: 1, at: 1, meta: json!({"phase":"frame"}), ..Default::default() }),
            touched: Mutex::new(Instant::now()), stop: Notify::new(), skip: watch::Sender::new(0) });
        let following = tokio::spawn({ let (hub, s) = (hub.clone(), s.clone()); async move { follow(&hub, &s, &inst, &root, &board, "before".into()).await } });
        let mut rx = s.picture.subscribe();
        timeout(Duration::from_secs(20), rx.wait_for(|p| p.meta["updating"] == true)).await.expect("an update").unwrap();
        let exporter = crate::agents::sexcrandr::pane::tests::started(&pids).await;
        assert_eq!(rx.borrow().meta["update"], 1);
        s.skip.send_replace(0);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(crate::plat::proc::alive(exporter), "a cancel of an update before this one");
        s.skip.send_replace(1);
        timeout(Duration::from_secs(20), rx.wait_for(|p| p.meta["updating"] == false)).await.expect("its end").unwrap();
        crate::agents::sexcrandr::pane::tests::ended(exporter).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(s.picture.borrow().meta["updating"], false, "the same save again");
        assert!(!following.is_finished());
        following.abort();
    }

    #[test]
    fn a_session_is_private_to_its_socket_and_thread() {
        let (s, _rx) = session(7);
        LIVE.lock().unwrap().insert("private-test".into(), s);
        let p = json!({"session":"private-test"});
        assert!(find(Path::new("/h"), 7, "t", &p).is_ok());
        assert!(find(Path::new("/h"), 8, "t", &p).is_err());
        assert!(find(Path::new("/h"), 7, "x", &p).is_err());
        assert!(find(Path::new("/x"), 7, "t", &p).is_err());
        LIVE.lock().unwrap().remove("private-test");
    }
}
