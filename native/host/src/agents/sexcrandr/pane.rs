//! Desktop requests a prepared scene or the same headless capture used by data/1.
//! Only the desktop may start an interactive process, on its own display.
use super::*;

pub(crate) async fn request(hub: &Arc<Hub>, client: u64, p: &Value) -> Result<Value> {
    let thread = p["thread"].as_str().context("Missing thread")?;
    if crate::net::far::is(thread) || crate::copy::on() {
        return Ok(json!({"phase":"unavailable"}));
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
        json!({"phase":"scene","scene":scene,"pcb":pcb,"revision":meta["revision"],"dependencies":meta["dependencies"],"standins":standins(&meta)}),
    )
}

/// A desktop's scene takes seconds: made beside its connection, which goes on, and answered through its outbox when ready. A window's
/// scenes are made one at a time, as when its connection waited for each. One that has left leaves the scene to who asks next.
pub(crate) fn scene_later(hub: &Arc<Hub>, client: u64, id: &Value, p: &Value) {
    let (hub, id, p) = (hub.clone(), id.clone(), p.clone());
    let turn = client_turn(client);
    tokio::spawn(async move {
        let _turn = turn.lock().await;
        let made = crate::wire::beside::answered(id.clone(), async {
            vec![match request(&hub, client, &p).await {
                Ok(result) => json!({"t":"reply","id":id,"ok":true,"result":result}),
                Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e.to_string()}),
            }]
        });
        for reply in made.await { hub.push(client, reply); }
    });
}

fn client_turn(client: u64) -> Arc<tokio::sync::Mutex<()>> {
    use std::{collections::HashMap, sync::{LazyLock, Mutex, Weak}};
    static TURNS: LazyLock<Mutex<HashMap<u64, Weak<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
    let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
    turns.retain(|_, t| t.strong_count() > 0);
    let slot = turns.entry(client).or_default();
    slot.upgrade().unwrap_or_else(|| {
        let turn = Arc::new(tokio::sync::Mutex::new(()));
        *slot = Arc::downgrade(&turn);
        turn
    })
}
