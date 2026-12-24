//! The small Settings requests: `models.refresh` sends the models info again and asks the CLIs once more (models_probe.rs); a list that changed
//! follows on its own. (`update.check` and `app.update` are in `update/svc.rs`.)
use super::models;
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

pub struct SettingsMisc;
impl RpcHandler for SettingsMisc {
    fn methods(&self) -> &'static [&'static str] { &["models.refresh"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let _ = method;
            hub.push_all(&json!({"t":"info","info":{"models":models::info(),"models.all":models::all()}}));
            if models::live() { let h = hub.clone(); tokio::spawn(async move { super::models_probe::refresh(&h).await; }); }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}

