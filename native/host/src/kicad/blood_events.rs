//! What happens in Backplane-eCAD's editor in a Desktop, as embed.rs hears it from regular KiCad: `NextEvents` on `<socket>.events`, waited
//! for there so that it holds up no request. The editor is a view in the Desktop's own window, so nothing here moves windows or frames.
//!
//! A Desktop makes the socket with its editor and says so to nobody: the hub looks for new ones every `LOOK`. The Desktops built from
//! Backplane-eCAD 18.0 have no events socket, and nothing is asked of them.
use super::{blood, embed, ipc};
use crate::hub::Hub;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::{Arc, Mutex}, time::Duration};

const LOOK: Duration = Duration::from_secs(2);
const EVENTS: &str = ".events";
const EMBED: &str = "kiapi.backplane.embed.";
/// A number no event has yet: the answer is then the latest one, and what happened before the hub listened is not told again.
const LATEST: u64 = i64::MAX as u64;
/// On Windows an editor that closed goes on answering on the connections it has, without a frame or an event, while the next one of its
/// project listens under the same name.
const OUTLIVED: bool = cfg!(any(windows, test));

pub fn start(hub: &Arc<Hub>) {
    let hub = Arc::downgrade(hub);
    tokio::spawn(async move {
        let heard: Arc<Mutex<HashSet<String>>> = Default::default();
        loop {
            tokio::time::sleep(LOOK).await;
            let Some(hub) = hub.upgrade() else { return };
            let found = tokio::task::spawn_blocking(blood::events_sockets).await.unwrap_or_default();
            for sock in found {
                if !heard.lock().unwrap().insert(sock.clone()) { continue }
                let (hub, heard) = (hub.clone(), heard.clone());
                tokio::spawn(async move {
                    if let Some(pro) = project_at(&hub, &sock).await { listen(&pro, &sock).await }
                    heard.lock().unwrap().remove(&sock);
                });
            }
        }
    });
}

async fn ask(sock: &str, call: &str, msg: Value, timeout: u64) -> Result<Value, String> {
    let o = embed::ask_socket(sock, &blood::schema(), &format!("{EMBED}{call}"), msg, timeout).await;
    if o["ok"] == true { Ok(o["message"].clone()) } else { Err(o["error"].as_str().unwrap_or("no reply").to_string()) }
}

/// The project whose editor answers at `sock`, when this hub knows it. The socket's name is only a hash of the path, so the editor says
/// which documents it has, and the name of one of their projects must lead back to the same socket. None also while nothing is open yet.
async fn project_at(hub: &Arc<Hub>, sock: &str) -> Option<String> {
    let frames = ask(sock, "GetFrames", json!({}), 5000).await.ok()?;
    let frames = frames["frames"].as_array().map_or(&[][..], Vec::as_slice); // (an empty list is left out of the answer)
    if frames.is_empty() && OUTLIVED { embed::forget_socket(sock) }
    for f in frames {
        let pro = ipc::pro_of(f["document"].as_str().unwrap_or(""));
        if pro.is_empty() || blood::desktop_socket(&pro).as_deref() != Some(sock) { continue }
        let root = std::path::Path::new(&pro).parent()?.to_str()?.to_owned();
        if super::known_root(hub, &root, "").await { return Some(pro) }
    }
    None
}

/// Until the editor is gone.
async fn listen(pro: &str, sock: &str) {
    // An editor whose host polls takes KiCad's own reserved chords (Ctrl+K, Ctrl+J, ...) for it. This one is in Backplane's window, whose
    // shortcuts work there already.
    if let Err(e) = ask(sock, "SetReservedKeys", json!({"chords": []}), 5000).await {
        eprintln!("kicad blood: {pro}: not listening, its shortcuts could not be left to Backplane: {e}");
        return tokio::time::sleep(LOOK * 5).await
    }
    let events = format!("{sock}{EVENTS}");
    let (mut since, mut errs) = (LATEST, 0);
    let mut said = false;
    loop {
        let wait = if since == LATEST { 0 } else { 25_000 };
        let msg = match ask(&events, "NextEvents", json!({"since": since, "wait_ms": wait, "max": 0}), 35_000).await {
            Ok(m) => m,
            Err(e) => {
                errs += 1;
                let gone = { let pro = pro.to_owned(); tokio::task::spawn_blocking(move || blood::desktop_socket(&pro).is_none()).await.unwrap_or(true) };
                if gone || errs > 5 {
                    eprintln!("kicad blood: {pro}: no more events ({})", if gone { "its editor closed" } else { &e });
                    embed::forget_socket(sock);
                    return ended(pro)
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue
            }
        };
        // Another editor may be there by now.
        if errs > 0 && OUTLIVED { embed::forget_socket(sock) }
        errs = 0;
        let first = !said;
        if first { said = true; eprintln!("kicad blood: {pro}: listening to its editor") }
        let lost = msg["lost"] == true;
        // A new editor on the same socket counts from 1 again: its number is taken also when it is lower.
        since = number(&msg["next"]);
        let mut sync = lost;
        for ev in msg["events"].as_array().into_iter().flatten() { sync |= told(pro, ev) }
        if sync || first {
            if let Ok(f) = ask(sock, "GetFrames", json!({}), 5000).await {
                // A job that began before is told of again only when it ends: its end comes after `since`, so none is left here.
                if first || lost { super::progress::running_now(pro, &f["progress"]) }
                if !sync { continue }
                // Asked after its events, the editor cannot be behind them: nothing modified means that the person saved, however short
                // ago they edited (`saw_modified` would hold that for a late answer).
                if f["frames"].as_array().is_some_and(|a| a.iter().any(|f| f["modified"] == true)) { embed::saw_modified(pro, true) } else { embed::clear_unsaved(pro) }
            }
        }
    }
}

/// Its jobs, and what the person had not saved there, went with it.
fn ended(pro: &str) {
    super::progress::gone(pro);
    embed::clear_unsaved(pro);
}

fn number(v: &Value) -> u64 { v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0) }
fn is(ev: &Value, name: &str, n: i64) -> bool { ev["type"] == name || ev["type"].as_i64() == Some(n) }

/// One event, to who acts on it for regular KiCad. True when what is modified may have changed.
fn told(pro: &str, ev: &Value) -> bool {
    if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("kicad blood event: {ev}") }
    super::checkrun::on_event(pro, ev);
    if super::edchecks::on_event(ev) { return false }
    if is(ev, "ET_SELECTION_CHANGED", 14) {
        if let Some((kind, names)) = super::xprobe::selection_event(ev) { super::coedit::person_selected(pro, &kind.to_lowercase(), names.to_json()) }
        super::xprobe::kicad_selected(pro, ev);
        return false
    }
    if embed::is_persons_edit(ev) { embed::note_person_edited(pro); }
    if super::coedit::on_edited(pro, ev) { return false }
    if super::reload::on_event(pro, ev) { embed::notify_project_saved(pro); return true }
    if super::comment::on_event(pro, ev) || super::progress::on_event(pro, ev) { return false }
    if is(ev, "ET_MODIFIED_CHANGED", 6) || is(ev, "ET_DOCUMENT_CHANGED", 13) { embed::notify_project_saved(pro); return true }
    is(ev, "ET_FRAME_CLOSED", 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    // on a runtime: a hub that another test started hears of the jobs too
    #[tokio::test] async fn an_event_goes_to_who_acts_on_it() {
        let pro = "/t/blood-events/a.kicad_pro";
        let edit = |actor: &str| json!({"type": "ET_DOCUMENT_EDITED", "detail": json!({"doc": "pcb", "actor": actor, "description": "Move", "modified": ["u"], "undo": false}).to_string()});
        // an agent's edit is not the person's
        assert!(!told(pro, &edit("agent:t1")));
        assert!(!embed::unsaved_update(pro, |u| u).person);
        assert!(!told(pro, &edit("")));
        assert!(embed::unsaved_update(pro, |u| u).person);
        assert_eq!(super::super::coedit::person_now(pro).unwrap()["recent_edits"][0]["description"], "Move");
        // by name or number: saved, another document, closed
        for ev in [json!({"type": "ET_MODIFIED_CHANGED"}), json!({"type": 13}), json!({"type": "ET_FRAME_CLOSED"})] { assert!(told(pro, &ev), "{ev}") }
        for ev in [json!({"type": "ET_FRAME_SHOWN"}), json!({"type": "ET_TITLE_CHANGED"}), json!({"type": 99})] { assert!(!told(pro, &ev), "{ev}") }
        assert!(!told(pro, &json!({"type": "ET_PROGRESS", "progress": {"id": "4", "title": "Filling zones", "fraction": 0.5}})));
        assert_eq!(super::super::progress::running_for(pro).as_deref(), Some("Filling zones"));
        // the editor closed: nothing of it is left
        ended(pro);
        assert!(!super::super::progress::has_jobs(pro) && !embed::unsaved_update(pro, |u| u).person);
        // one that ran already when the hub came to listen, and its end
        super::super::progress::running_now(pro, &json!([{"id": "7", "title": "Running DRC", "fraction": -1, "cancellable": true}]));
        assert_eq!(super::super::progress::running_for(pro).as_deref(), Some("Running DRC"));
        told(pro, &json!({"type": "ET_PROGRESS", "progress": {"id": "7", "done": true}}));
        assert!(!super::super::progress::has_jobs(pro));
    }

    /// An answer without an error, of KiCad's `ApiResponse`.
    #[cfg(unix)]
    fn answer(ty: &str, body: Value) -> Vec<u8> {
        fn field(n: u8, data: &[u8]) -> Vec<u8> {
            let (mut out, mut len) = (vec![n << 3 | 2], data.len());
            while len > 127 { out.push(len as u8 | 128); len >>= 7 }
            out.push(len as u8);
            [out, data.to_vec()].concat()
        }
        let schema = super::super::proto::builtin();
        let value = super::super::proto::encode_message(&schema.message(ty).unwrap(), &body).unwrap();
        [field(2, &[8, 1]), field(3, &[field(1, format!("type.googleapis.com/{ty}").as_bytes()), field(2, &value)].concat())].concat()
    }

    #[cfg(unix)]
    #[tokio::test] async fn an_editor_opened_again_is_heard_though_the_old_one_still_answers() {
        use super::super::nng::tests as stand_in;
        let dir = crate::plat::tmp::short_dir("ev-again");
        let root = dir.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let pro = root.join("a.kicad_pro");
        std::fs::write(&pro, "{}").unwrap();
        let pro = pro.to_str().unwrap().to_owned();
        let cfg = crate::hub::Cfg { home: dir.join("home"), version: "0.18.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        std::fs::create_dir_all(&cfg.home).unwrap();
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        embed::start(&hub);
        let _ = hub.commit(&json!({"$": "ProjectCreated", "id": "p1", "title": "a", "root": root.to_str().unwrap(), "at": 1})).await;

        let sock = blood::socket_for_test(&pro).unwrap().to_str().unwrap().to_owned();
        let _ = std::fs::remove_file(&sock);
        let listener = crate::plat::ipc::bind(&sock).unwrap();
        let board = pro.replace(".kicad_pro", ".kicad_pcb");
        let served = tokio::spawn(async move {
            // the first connection is the closed editor's, which never hangs up
            let mut frames = json!([]);
            loop {
                let (mut s, _) = stand_in::accept(&listener).await;
                let reply = answer("kiapi.backplane.embed.GetFramesResponse", json!({"frames": frames}));
                tokio::spawn(async move { while let Some((id, _)) = stand_in::read_req(&mut s).await { stand_in::write_rep(&mut s, id, &reply).await } });
                frames = json!([{"kind": "FK_PCB", "document": board, "title": "a", "modified": false, "shown": true}]);
            }
        });
        let old = project_at(&hub, &sock).await;
        let new = project_at(&hub, &sock).await;
        served.abort();
        let _ = std::fs::remove_file(&sock);
        assert_eq!((old, new), (None, Some(pro)));
    }

    #[test] fn numbers_come_as_text_too() {
        assert_eq!((number(&json!("12")), number(&json!(12)), number(&Value::Null)), (12, 12, 0));
    }
}
