//! Desktop requests a prepared scene or the same headless capture used by data/1.
//! Only the desktop may start an interactive process, on its own display.
use super::*;

pub(crate) async fn request(hub: &Arc<Hub>, client: u64, p: &Value) -> Result<Value> {
    let thread = p["thread"].as_str().context("Missing thread")?;
    if crate::net::far::is(thread) || crate::copy::on() {
        return Ok(json!({"phase":"unavailable"}));
    }
    if matches!(p["action"].as_str(), Some("cancel" | "poll")) {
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
    let modified = std::fs::metadata(&pcb)?.modified()?;
    let (scene, meta) = ensure_scene(hub, &inst, &pcb, p["force"] == true, None).await?;
    let dependencies = meta.and_then(|mut m| m.get_mut("dependencies").map(Value::take));
    Ok(json!({"phase":"scene","scene":scene,"pcb":pcb,"modified":modified,"dependencies":dependencies}))
}
