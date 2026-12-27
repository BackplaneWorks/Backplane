//! A review changes what is highlighted, never the document. Only clients that
//! requested this file's review receive its callouts, including on reconnect.
use super::{blood, ipc};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct Reviews {
    viewers: HashMap<u64, VecDeque<String>>,
    active: VecDeque<Value>,
}

impl Reviews {
    pub fn detach(&mut self, client: u64) {
        self.viewers.remove(&client);
    }

    fn watch(&mut self, client: u64, path: &str) -> Value {
        let paths = self.viewers.entry(client).or_default();
        paths.retain(|p| p != path);
        paths.push_front(path.to_owned());
        paths.truncate(32);
        self.active
            .iter()
            .find(|v| v["path"] == path)
            .cloned()
            .unwrap_or_else(|| json!({"active":false,"path":path}))
    }

    fn update(&mut self, path: &str, spec: Option<Value>) -> (Value, Vec<u64>) {
        self.active.retain(|v| v["path"] != path);
        let mut focus = json!({"active":false,"path":path});
        if let Some(mut v) = spec {
            v["path"] = json!(path);
            v["active"] = json!(true);
            self.active.push_front(v.clone());
            self.active.truncate(64);
            focus = v;
        }
        let clients = self
            .viewers
            .iter()
            .filter(|(_, paths)| paths.iter().any(|p| p == path))
            .map(|(&id, _)| id)
            .collect();
        (focus, clients)
    }
}

fn native_spec(web: &Value) -> Value {
    // W2 uses an opacity and refs. The Web editor uses a switch and footprints.
    let mut spec = web.clone();
    // Desktop accepts "footprints" as an alias; sending both fails deserialization.
    spec.as_object_mut().unwrap().remove("footprints");
    spec["refs"] = web.get("footprints").cloned().unwrap_or_else(|| json!([]));
    spec["dim_others"] = if web["dim_others"] == false {
        json!(1.0)
    } else {
        json!(0.18)
    };
    spec["ratsnest"] = json!(web["show_ratsnest"] == true);
    spec["markers"] = json!(web["show_drc"] == true);
    spec["legend"] = json!(web["show_legend"] != false);
    spec["zoom"] = json!(web["focus"] != "board");
    spec
}

pub(super) async fn socket(hub: &Arc<Hub>, path: &str) -> Option<String> {
    let pro = ipc::pro_of(path);
    if pro.is_empty()
        || hub.setting("kicad.ipc").await.as_deref() == Some("off")
        || hub.setting("kicad.engine").await.as_deref() == Some("legacy")
    {
        return None;
    }
    if let Some(sock) = blood::desktop_socket(&pro) {
        return Some(sock);
    }
    let sock = ipc::ready_socket(&pro).await?;
    blood::is_cli(&ipc::runtime(hub).await.cli).then_some(sock)
}

async fn publish(hub: &Arc<Hub>, path: &str, spec: Option<Value>, actor: String) -> Value {
    let mut result = json!({});
    let cmd = if spec.is_some() {
        "SetReviewFocus"
    } else {
        "ClearReviewFocus"
    };
    let args = spec
        .as_ref()
        .map(|s| json!({"spec":native_spec(s)}))
        .unwrap_or_else(|| json!({}));
    let (focus, clients) = hub.reviews.lock().unwrap().update(path, spec);
    let frame = json!({"t":"d","k":"kicad.review.focus","v":focus});
    let sent = clients
        .into_iter()
        .filter(|&id| hub.push(id, frame.clone()))
        .count();
    result["web_clients"] = json!(sent);
    if let Some(sock) = socket(hub, path).await {
        match blood::v2::as_client(&sock, path, cmd, args, actor).await {
            Ok(v) if v["ok"] == true => result["blood_revision"] = v["revision"].clone(),
            Ok(_) => result["blood_error"] = json!("Review focus was rejected"),
            Err(e) => result["blood_error"] = json!(e),
        }
    }
    result
}

pub(crate) async fn sync(hub: &Arc<Hub>, thread: &str, path: &str, args: &Value, meta: &mut Value) {
    let src = args
        .get("review_view")
        .or_else(|| args.get("review"))
        .unwrap_or(args);
    if src.get("sync_editor").or_else(|| args.get("sync_editor")) != Some(&Value::Bool(true)) {
        return;
    }
    let Some(mut spec) = meta.get("review_view").filter(|v| v.is_object()).cloned() else {
        return;
    };
    let Ok(file) = crate::plat::fs::canonicalize(path) else {
        return;
    };
    let Some(path) = file.to_str() else { return };
    if !super::known_root(
        hub,
        file.parent().and_then(Path::to_str).unwrap_or(""),
        path,
    )
    .await
    {
        meta["editor_sync"] = json!({"error":"Review file is outside an open project"});
        return;
    }
    spec["focus"] = src
        .get("focus")
        .or_else(|| args.get("focus"))
        .cloned()
        .unwrap_or(json!("auto"));
    if spec.to_string().len() > 240 * 1024 {
        meta["editor_sync"] = json!({"error":"Review focus exceeds 240 KiB"});
        return;
    }
    meta["editor_sync"] = publish(hub, path, Some(spec), format!("agent:{thread}")).await;
}

pub(super) async fn rpc(hub: &Arc<Hub>, client: u64, p: &Value) -> Result<Value, String> {
    let root = crate::plat::fs::canonicalize(p["root"].as_str().ok_or("Missing project root")?)
        .map_err(|e| e.to_string())?;
    let file = crate::plat::fs::canonicalize(root.join(p["path"].as_str().ok_or("Missing file")?))
        .map_err(|e| e.to_string())?;
    let path = file.to_str().ok_or("Invalid path")?;
    if !file.starts_with(&root)
        || !file.is_file()
        || !(path.ends_with(".kicad_pcb") || path.ends_with(".kicad_sch"))
        || !super::known_root(hub, root.to_str().unwrap_or(""), path).await
    {
        return Err("Expected a board or schematic in an open project".into());
    }
    if p["clear"] == true {
        let mut result = publish(hub, path, None, blood::person()).await;
        result["active"] = json!(false);
        return Ok(result);
    }
    Ok(hub.reviews.lock().unwrap().watch(client, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_is_document_scoped_recoverable_and_clearable() {
        let mut state = Reviews::default();
        assert_eq!(state.watch(1, "a")["active"], false);
        state.watch(2, "b");
        let spec =
            json!({"nets":["GND"],"footprints":["U1"],"dim_others":true,"show_ratsnest":true});
        let (focus, ids) = state.update("a", Some(spec.clone()));
        assert_eq!(ids, [1]);
        assert_eq!(state.watch(3, "a"), focus);
        assert_eq!(state.watch(2, "b")["active"], false);
        state.detach(1);
        let (cleared, ids) = state.update("a", None);
        assert_eq!(ids, [3]);
        assert_eq!(state.watch(3, "a"), cleared);
        let native = native_spec(&spec);
        assert!(native.get("footprints").is_none());
        assert_eq!(native["refs"], json!(["U1"]));
        assert_eq!(native["dim_others"], 0.18);
        assert_eq!(native["ratsnest"], true);
    }
}

#[cfg(all(test, unix))]
pub(super) async fn test_transport(socket: &str, path: &str, render: bool) {
    let send = |cmd, args| blood::v2::as_client(socket, path, cmd, args, "agent:fixture".into());
    let spec =
        native_spec(&json!({"nets":["GND"], "footprints":["U1"], "layers":[], "dim_others":true}));
    let set = send("SetReviewFocus", json!({"spec":spec})).await.unwrap();
    assert_eq!(set["ok"], true, "{set}");
    let current = send("GetReviewFocus", json!({})).await.unwrap();
    assert_eq!(current["spec"], spec);
    if render {
        let p = super::vrender::Params::parse(path,&json!({"review_view":{"nets":["GND*"],"footprints":["U*"],"callouts":[{"ref":"U1","label":"Check escape"}]}})).unwrap();
        let cache = crate::plat::tmp::dir("live-review");
        let image =
            super::vrender::live_review(socket, path, &p, p.review_view.as_ref().unwrap(), &cache)
                .await
                .unwrap();
        assert_eq!(image["seq"], set["seq"]);
        println!(
            "Live review PNG {} x {} refs {}",
            image["width"],
            image["height"],
            image["matched_refs"].as_array().unwrap().len()
        );
    }
    let clear = send(
        "ClearReviewFocus",
        json!({"if_revision":current["revision"]}),
    )
    .await
    .unwrap();
    assert_eq!(clear["ok"], true, "{clear}");
    assert!(clear["spec"].is_null());
    assert_eq!(clear["seq"], set["seq"]);
    println!(
        "Blood review focus set/read/clear at document sequence {}",
        set["seq"]
    );
}
