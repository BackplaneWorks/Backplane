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
/// scenes are made one at a time in FIFO send order, as when its connection waited for each. One that has left leaves the scene to who asks next.
pub(crate) fn scene_later(hub: &Arc<Hub>, client: u64, id: &Value, p: &Value) {
    type Job = (Arc<Hub>, Value, Value);
    use std::{collections::HashMap, sync::{LazyLock, Mutex}};
    static QUEUES: LazyLock<Mutex<HashMap<(usize, u64), tokio::sync::mpsc::UnboundedSender<Job>>>> = LazyLock::new(Default::default);
    let key = (Arc::as_ptr(hub) as usize, client);
    let job = (hub.clone(), id.clone(), p.clone());
    let mut queues = QUEUES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tx) = queues.get(&key) {
        if tx.send(job.clone()).is_ok() { return }
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    let _ = tx.send(job);
    queues.insert(key, tx);
    drop(queues);
    tokio::spawn(async move {
        let mut last_hub: Option<Arc<Hub>> = None;
        loop {
            let next = match rx.try_recv() {
                Ok(j) => j,
                Err(_) => {
                    let mut queues = QUEUES.lock().unwrap_or_else(|e| e.into_inner());
                    match rx.try_recv() {
                        Ok(j) => j,
                        Err(_) => { queues.remove(&key); drop(queues); drop(last_hub); return }
                    }
                }
            };
            let (hub, id, p) = next;
            let made = crate::wire::beside::answered(id.clone(), async {
                vec![match request(&hub, client, &p).await {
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
mod tests {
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
}
